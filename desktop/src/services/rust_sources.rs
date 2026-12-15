//! Pure-Rust + embedded QuickJS source engine (`kuroha-sources`) with Ed25519 verification,
//! Brand-Model grouping (1 brand = 1 source with language & domain preferences), and fast concurrent fetches.

use crate::host::BridgeError;
use kuroha_sources::error::SourceError;
use kuroha_sources::http::BrowserFetcher;
use kuroha_sources::model::{Chapter, Manga, Page, ParserTier, SearchFilters, SignedIndex, SourceConfig};
use kuroha_sources::{ConfiguredSource, MangaSource, SourceRegistry};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;

/// Pinned Ed25519 public key used to verify user-supplied activation index links.
/// No catalog URL or source list is ever bundled in the binary.
pub const PINNED_PUBLIC_KEY_B64: &str = "EG2W/egtclLiX7eOmdGYz5vf/HNIqqrIKDJIp6KAaqY=";
pub const RUST_PKG_PREFIX: &str = "kuroha.rust.";
pub const RUST_SOURCE_PREFIX: &str = "rs:";
pub const RUST_REPO_KEY: &str = "kuroha-rust";

fn catalog_http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(30)))
            .build()
            .new_agent()
    })
}

fn fetch_catalog_text(url: &str, timeout_secs: u64) -> Result<String, String> {
    match fetch_catalog_conditional(url, timeout_secs, None)? {
        Some((body, _)) => Ok(body),
        None => Err("unexpected 304 Not Modified without ETag".into()),
    }
}

fn fetch_catalog_conditional(
    url: &str,
    timeout_secs: u64,
    if_none_match: Option<&str>,
) -> Result<Option<(String, Option<String>)>, String> {
    if !url.starts_with("https://") && !url.starts_with("http://") {
        return Err("fetch catalog failed: URL must start with http:// or https://".into());
    }
    let mut req = catalog_http_agent()
        .get(url)
        .config()
        .timeout_global(Some(Duration::from_secs(timeout_secs)))
        .build()
        .header("User-Agent", "Kuroha-Desktop/0.8.5")
        .header("Accept-Encoding", "gzip, deflate");
    if let Some(etag) = if_none_match.filter(|s| !s.trim().is_empty()) {
        req = req.header("If-None-Match", etag.trim());
    }
    let mut resp = req
        .call()
        .map_err(|e| format!("fetch catalog failed: {e}"))?;
    if resp.status().as_u16() == 304 {
        return Ok(None);
    }
    let etag = resp
        .headers()
        .get("etag")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string);
    let content_encoding = resp
        .headers()
        .get("content-encoding")
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let bytes = resp
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("read catalog failed: {e}"))?;
    let decoded = if bytes.starts_with(&[0x1f, 0x8b]) || content_encoding.contains("gzip") {
        use std::io::Read;
        let mut gz = flate2::read::GzDecoder::new(bytes.as_slice());
        let mut out = Vec::new();
        gz.read_to_end(&mut out)
            .map_err(|e| format!("gunzip catalog failed: {e}"))?;
        out
    } else if content_encoding.contains("deflate") {
        use std::io::Read;
        let mut dec = flate2::read::ZlibDecoder::new(bytes.as_slice());
        let mut out = Vec::new();
        dec.read_to_end(&mut out)
            .map_err(|e| format!("inflate catalog failed: {e}"))?;
        out
    } else {
        bytes
    };
    let text = String::from_utf8(decoded).map_err(|e| format!("catalog is not valid UTF-8: {e}"))?;
    Ok(Some((text, etag)))
}

fn url_path_ends_with_pb(url: &str) -> bool {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    without_query
        .rsplit('/')
        .next()
        .is_some_and(|leaf| leaf.to_ascii_lowercase().ends_with(".pb"))
}

/// Probe a user-supplied URL to see if it is an Ed25519-signed Kuroha Rust catalog (`SignedIndex`).
/// Returns `Ok(Some((name, brand_count)))` if verified, `Ok(None)` if it's not a Rust signed index
/// (so caller can fall back to Mihon/Keiyoushi repo registration), or `Err` if verification failed.
pub fn probe_signed_repo(url: &str) -> Result<Option<(String, usize)>, String> {
    let target = url.trim();
    if target.is_empty() || url_path_ends_with_pb(target) {
        return Ok(None);
    }
    // Any transport, decompression, or non-UTF-8 error (e.g. binary/protobuf Mihon repos)
    // simply means this URL is not a Kuroha signed JSON catalog — fall back to Mihon registration.
    let Ok(body) = fetch_catalog_text(target, 20) else {
        return Ok(None);
    };
    let Ok(val) = serde_json::from_str::<Value>(&body) else {
        return Ok(None);
    };
    let is_signed_shape = val.get("data").and_then(Value::as_str).is_some()
        && val.get("sig").and_then(Value::as_str).is_some();
    if !is_signed_shape {
        return Ok(None);
    }
    let signed: SignedIndex =
        serde_json::from_value(val).map_err(|e| format!("invalid signed catalog: {e}"))?;
    let reg = SourceRegistry::from_signed_index(&signed, PINNED_PUBLIC_KEY_B64, 20)
        .map_err(|e| format!("Ed25519 signature verification failed: {e}"))?;
    let brands = group_into_brands(reg.configs());
    Ok(Some(("Kuroha Rust Sources".to_string(), brands.len())))
}

const DEFAULT_BROWSER_UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

pub fn is_rust_source_id(id: &str) -> bool {
    id.starts_with(RUST_SOURCE_PREFIX)
}

pub fn is_rust_pkg(pkg: &str) -> bool {
    pkg.starts_with(RUST_PKG_PREFIX)
}

pub fn rust_pkg_id(brand_id: &str) -> String {
    format!("{RUST_PKG_PREFIX}{brand_id}")
}

pub fn rust_source_id(brand_id: &str, lang: &str) -> String {
    format!("{RUST_SOURCE_PREFIX}{brand_id}::{lang}")
}

pub fn strip_rust_pkg(pkg: &str) -> Option<&str> {
    pkg.strip_prefix(RUST_PKG_PREFIX)
}

pub fn parse_rust_source_id(id: &str) -> Option<(&str, &str)> {
    let rest = id.strip_prefix(RUST_SOURCE_PREFIX)?;
    if let Some((brand, lang)) = rest.split_once("::") {
        Some((brand, lang))
    } else {
        Some((rest, ""))
    }
}

#[derive(Clone, Debug)]
pub struct BrandGroup {
    pub brand_id: String,
    pub name: String,
    pub langs: Vec<String>,
    pub domains: Vec<String>,
    pub nsfw: bool,
    pub mixed: bool,
    pub badge_url: String,
    pub tier_label: &'static str,
    pub variants: Vec<SourceConfig>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct BrandPrefs {
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub custom_base_url: String,
}

static GLOBAL_BROWSER_FETCHER: OnceLock<Arc<dyn BrowserFetcher>> = OnceLock::new();

pub fn register_global_browser_fetcher(fetcher: Arc<dyn BrowserFetcher>) {
    let _ = GLOBAL_BROWSER_FETCHER.set(fetcher);
}

pub struct RustSourceEngine {
    rt: Arc<tokio::runtime::Runtime>,
    registry: RwLock<Option<Arc<SourceRegistry>>>,
    brands: RwLock<Vec<BrandGroup>>,
    brand_index: RwLock<HashMap<String, usize>>,
    brand_prefs: RwLock<HashMap<String, BrandPrefs>>,
    domain_uas: Mutex<HashMap<String, String>>,
    domain_cookies: Mutex<HashMap<String, (String, String)>>,
    browser_only_hosts: Mutex<HashSet<String>>,
    cache_dir: PathBuf,
    tmp_seq: AtomicU64,
}

fn build_brand_index(brands: &[BrandGroup]) -> HashMap<String, usize> {
    let mut idx = HashMap::with_capacity(brands.len() * 2);
    for (i, brand) in brands.iter().enumerate() {
        idx.insert(brand.brand_id.clone(), i);
        for v in &brand.variants {
            idx.entry(v.id.clone()).or_insert(i);
        }
    }
    idx
}

fn atomic_write(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path).or_else(|err| {
        let _ = std::fs::remove_file(&tmp);
        Err(err)
    })
}

fn cleanup_stale_tmp_files(tmp_dir: PathBuf) {
    let own_prefix = format!("img-{}-", std::process::id());
    std::thread::spawn(move || {
        let Ok(entries) = std::fs::read_dir(&tmp_dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            if name_str.starts_with("img-") && !name_str.starts_with(&own_prefix) {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    });
}

impl RustSourceEngine {
    pub fn new(data_dir: PathBuf) -> Self {
        let rt = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(4)
            .thread_stack_size(1024 * 1024)
            .thread_name("kuroha-rust-src")
            .enable_all()
            .build()
            .expect("build tokio runtime for kuroha-sources");
        let cache_dir = data_dir.join("rust-sources");
        let tmp_dir = cache_dir.join("tmp");
        let _ = std::fs::create_dir_all(&tmp_dir);
        cleanup_stale_tmp_files(tmp_dir);
        let prefs = load_brand_prefs(&cache_dir);
        Self {
            rt: Arc::new(rt),
            registry: RwLock::new(None),
            brands: RwLock::new(Vec::new()),
            brand_index: RwLock::new(HashMap::new()),
            brand_prefs: RwLock::new(prefs),
            domain_uas: Mutex::new(HashMap::new()),
            domain_cookies: Mutex::new(HashMap::new()),
            browser_only_hosts: Mutex::new(HashSet::new()),
            cache_dir,
            tmp_seq: AtomicU64::new(1),
        }
    }

    pub fn set_browser_fetcher(&self, fetcher: Arc<dyn BrowserFetcher>) {
        register_global_browser_fetcher(fetcher.clone());
        if let Some(reg) = self.registry.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
            reg.http_client().set_browser_fetcher(fetcher);
        }
    }

    pub fn mark_browser_only(&self, url: &str) {
        if let Some(host) = extract_host(url) {
            self.browser_only_hosts
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(host);
        }
        if let Some(reg) = self.registry.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
            reg.http_client().mark_browser_only(url);
        }
    }

    pub fn user_agent_for_url(&self, url: &str) -> String {
        if let Some(host) = extract_host(url) {
            if let Some(ua) = self
                .domain_uas
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&host)
                .cloned()
            {
                return ua;
            }
        }
        DEFAULT_BROWSER_UA.to_string()
    }

    fn index_cache_path(&self) -> PathBuf {
        self.cache_dir.join("index.json")
    }

    fn etag_cache_path(&self) -> PathBuf {
        self.cache_dir.join("index.etag")
    }

    pub fn is_cache_fresh(&self, max_age: Duration) -> bool {
        let check_path = if self.etag_cache_path().exists() {
            self.etag_cache_path()
        } else {
            self.index_cache_path()
        };
        std::fs::metadata(&check_path)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|mtime| mtime.elapsed().ok())
            .is_some_and(|age| age < max_age)
    }

    pub fn clear(&self) {
        *self.registry.write().unwrap_or_else(|e| e.into_inner()) = None;
        self.brands.write().unwrap_or_else(|e| e.into_inner()).clear();
        self.brand_index.write().unwrap_or_else(|e| e.into_inner()).clear();
        crate::reclaim_memory();
    }

    pub fn load_from_cache(&self) -> Result<Vec<BrandGroup>, String> {
        let path = self.index_cache_path();
        let raw = std::fs::read_to_string(&path).map_err(|e| format!("no cached rust index: {e}"))?;
        self.install_signed_json(&raw, false)
    }

    pub fn fetch_and_load(&self, url: &str) -> Result<Vec<BrandGroup>, String> {
        let target = url.trim();
        if target.is_empty() {
            self.clear();
            return Err("No activation link configured".into());
        }
        let (body, etag) = fetch_catalog_conditional(target, 30, None)?
            .ok_or_else(|| "unexpected empty catalog response".to_string())?;
        if let Some(tag) = etag {
            let _ = atomic_write(&self.etag_cache_path(), tag.as_bytes());
        }
        self.install_signed_json(&body, true)
    }

    /// Fetch catalog using `If-None-Match` when an ETag is cached.
    /// Returns `Ok(None)` on `304 Not Modified` without rebuilding the registry or HTTP pool.
    pub fn fetch_and_load_if_changed(&self, url: &str) -> Result<Option<Vec<BrandGroup>>, String> {
        let target = url.trim();
        if target.is_empty() {
            self.clear();
            return Err("No activation link configured".into());
        }
        let cached_etag = std::fs::read_to_string(self.etag_cache_path()).ok();
        let Some((body, etag)) =
            fetch_catalog_conditional(target, 30, cached_etag.as_deref())?
        else {
            if let Some(tag) = cached_etag {
                let _ = atomic_write(&self.etag_cache_path(), tag.as_bytes());
            }
            return Ok(None);
        };
        if let Some(tag) = etag {
            let _ = atomic_write(&self.etag_cache_path(), tag.as_bytes());
        }
        self.install_signed_json(&body, true).map(Some)
    }

    fn install_signed_json(&self, raw: &str, persist_cache: bool) -> Result<Vec<BrandGroup>, String> {
        let signed: SignedIndex =
            serde_json::from_str(raw).map_err(|e| format!("invalid signed index JSON: {e}"))?;
        let existing_http = self
            .registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .map(|r| r.http_client().clone());
        let reg = if let Some(http) = existing_http {
            SourceRegistry::from_signed_index_with_http(&signed, PINNED_PUBLIC_KEY_B64, http)
        } else {
            SourceRegistry::from_signed_index(&signed, PINNED_PUBLIC_KEY_B64, 25)
        }
        .map_err(|e| format!("Ed25519 verification failed: {e}"))?;
        drop(signed);
        // Re-hydrate any previously solved Cloudflare clearances & browser-only hosts into the new HttpClient.
        if let Some(fetcher) = GLOBAL_BROWSER_FETCHER.get() {
            reg.http_client().set_browser_fetcher(fetcher.clone());
        }
        {
            let bo_hosts = self.browser_only_hosts.lock().unwrap_or_else(|e| e.into_inner());
            for host in bo_hosts.iter() {
                reg.http_client().mark_browser_only(host);
            }
        }
        {
            let cookies = self.domain_cookies.lock().unwrap_or_else(|e| e.into_inner());
            let uas = self.domain_uas.lock().unwrap_or_else(|e| e.into_inner());
            for (host, (url, cookie_header)) in cookies.iter() {
                let ua = uas
                    .get(host)
                    .cloned()
                    .unwrap_or_else(|| DEFAULT_BROWSER_UA.to_string());
                reg.http_client()
                    .set_domain_clearance(url, cookie_header.clone(), ua);
            }
        }
        let grouped = group_into_brands(reg.configs());
        let index = build_brand_index(&grouped);
        if persist_cache {
            let _ = atomic_write(&self.index_cache_path(), raw.as_bytes());
        }
        *self.registry.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(reg));
        *self.brands.write().unwrap_or_else(|e| e.into_inner()) = grouped.clone();
        *self.brand_index.write().unwrap_or_else(|e| e.into_inner()) = index;
        crate::reclaim_memory();
        Ok(grouped)
    }

    pub fn brands(&self) -> Vec<BrandGroup> {
        self.brands.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    pub fn set_user_agent(&self, url: &str, ua: String) {
        if let Some(host) = extract_host(url) {
            self.domain_uas
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(host.clone(), ua.clone());
            // If cookies were already set for this host before setUserAgent arrived,
            // re-apply clearance so HttpClient uses the matching browser User-Agent.
            let existing = self
                .domain_cookies
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&host)
                .cloned();
            if let Some((cookie_url, cookie_header)) = existing {
                if let Some(reg) = self.registry.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
                    reg.http_client()
                        .set_domain_clearance(&cookie_url, cookie_header, ua);
                }
            }
        }
    }

    pub fn set_domain_clearance(&self, url: &str, cookies: &[String]) {
        let cookie_header = cookies
            .iter()
            .filter_map(|c| c.split(';').next().map(str::trim))
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        if cookie_header.is_empty() {
            return;
        }
        if let Some(host) = extract_host(url) {
            self.domain_cookies
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(host.clone(), (url.to_string(), cookie_header.clone()));
            let ua = self
                .domain_uas
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&host)
                .cloned()
                .unwrap_or_else(|| DEFAULT_BROWSER_UA.to_string());
            if let Some(reg) = self.registry.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
                reg.http_client().set_domain_clearance(url, cookie_header, ua);
            }
        }
    }

    fn pick_variant(brand: &BrandGroup, lang: &str, prefs: &BrandPrefs) -> Result<SourceConfig, BridgeError> {
        let mut cfg = if !prefs.domain.is_empty() {
            brand
                .variants
                .iter()
                .find(|v| v.base_url == prefs.domain && (lang.is_empty() || v.lang == lang))
                .or_else(|| brand.variants.iter().find(|v| v.base_url == prefs.domain))
                .or_else(|| brand.variants.iter().find(|v| v.lang == lang))
                .or_else(|| brand.variants.first())
                .cloned()
        } else {
            brand
                .variants
                .iter()
                .find(|v| !lang.is_empty() && v.lang == lang)
                .or_else(|| brand.variants.iter().find(|v| v.lang == "en"))
                .or_else(|| brand.variants.first())
                .cloned()
        }
        .ok_or_else(|| BridgeError::Failed(format!("No variants for brand {}", brand.name)))?;

        if !prefs.custom_base_url.trim().is_empty() {
            cfg.base_url = prefs.custom_base_url.trim().trim_end_matches('/').to_string();
        } else if !prefs.domain.is_empty() {
            cfg.base_url = prefs.domain.clone();
        }
        Ok(cfg)
    }

    fn resolve_config(&self, source_field: &str) -> Result<SourceConfig, BridgeError> {
        let (brand_or_raw, lang) = parse_rust_source_id(source_field)
            .ok_or_else(|| BridgeError::Failed(format!("not a rust source: {source_field}")))?;

        let brands = self.brands.read().unwrap_or_else(|e| e.into_inner());
        let idx = self.brand_index.read().unwrap_or_else(|e| e.into_inner());
        let brand = idx
            .get(brand_or_raw)
            .and_then(|&i| brands.get(i))
            .ok_or_else(|| BridgeError::Failed(format!("Rust source not found: {brand_or_raw}")))?;

        let prefs = self
            .brand_prefs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&brand.brand_id)
            .cloned()
            .unwrap_or_default();

        Self::pick_variant(brand, lang, &prefs)
    }

    fn resolve_brand_and_config(&self, source_field: &str) -> Result<(BrandGroup, SourceConfig), BridgeError> {
        let (brand_or_raw, lang) = parse_rust_source_id(source_field)
            .ok_or_else(|| BridgeError::Failed(format!("not a rust source: {source_field}")))?;

        let brand = {
            let brands = self.brands.read().unwrap_or_else(|e| e.into_inner());
            let idx = self.brand_index.read().unwrap_or_else(|e| e.into_inner());
            idx.get(brand_or_raw)
                .and_then(|&i| brands.get(i))
                .cloned()
                .ok_or_else(|| BridgeError::Failed(format!("Rust source not found: {brand_or_raw}")))?
        };

        let prefs = self
            .brand_prefs
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&brand.brand_id)
            .cloned()
            .unwrap_or_default();

        let cfg = Self::pick_variant(&brand, lang, &prefs)?;
        Ok((brand, cfg))
    }

    pub async fn call(&self, op: &str, params: Value) -> Result<Value, BridgeError> {
        let source_field = params["source"].as_str().unwrap_or_default().to_string();

        if op == "settings" {
            let (brand, _) = self.resolve_brand_and_config(&source_field)?;
            let prefs = self
                .brand_prefs
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .get(&brand.brand_id)
                .cloned()
                .unwrap_or_default();
            let mut items = Vec::new();
            if brand.domains.len() > 1 {
                let current = if prefs.domain.is_empty() {
                    brand.domains[0].clone()
                } else {
                    prefs.domain.clone()
                };
                let labels: Vec<String> = brand
                    .domains
                    .iter()
                    .map(|d| extract_host(d).unwrap_or_else(|| d.clone()))
                    .collect();
                items.push(json!({
                    "key": "domain",
                    "type": "list",
                    "title": "Domain / Mirror",
                    "summary": "Switch active mirror domain for this source.",
                    "entries": labels,
                    "values": brand.domains,
                    "value": current,
                }));
            }
            items.push(json!({
                "key": "custom_base_url",
                "type": "text",
                "title": "Custom mirror URL",
                "summary": format!("Optional override (default: {}).", brand.domains.first().map(String::as_str).unwrap_or("")),
                "value": prefs.custom_base_url,
            }));
            return Ok(Value::Array(items));
        }

        if op == "updateExtensionPref" {
            let (brand, _) = self.resolve_brand_and_config(&source_field)?;
            let key = params["key"].as_str().unwrap_or_default();
            let val = params["value"].as_str().unwrap_or_default().to_string();
            {
                let mut guard = self.brand_prefs.write().unwrap_or_else(|e| e.into_inner());
                let entry = guard.entry(brand.brand_id.clone()).or_default();
                match key {
                    "domain" => entry.domain = val,
                    "custom_base_url" => entry.custom_base_url = val,
                    _ => {}
                }
                save_brand_prefs(&self.cache_dir, &guard);
            }
            return Ok(json!(true));
        }

        let cfg = self.resolve_config(&source_field)?;
        let reg = self
            .registry
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
            .ok_or_else(|| BridgeError::Failed("No Kuroha Rust catalog loaded. Paste an activation link in Settings.".into()))?;

        let configured = ConfiguredSource::new(cfg, reg.http_client().clone());
        let op_owned = op.to_string();
        let cache_dir = self.cache_dir.join("tmp");
        let seq = self.tmp_seq.fetch_add(1, Ordering::Relaxed);
        let rt = self.rt.clone();

        let (tx, rx) = futures::channel::oneshot::channel();
        rt.spawn(async move {
            let res = dispatch_op(configured, &op_owned, params, cache_dir, seq).await;
            let _ = tx.send(res);
        });

        rx.await
            .unwrap_or_else(|_| Err(BridgeError::Failed("Rust source worker cancelled".into())))
    }
}

fn group_into_brands(configs: &[SourceConfig]) -> Vec<BrandGroup> {
    let mut map: BTreeMap<String, Vec<SourceConfig>> = BTreeMap::new();
    let mut host_to_key: HashMap<String, String> = HashMap::new();
    for cfg in configs {
        let raw_key = normalize_brand_key(&cfg.name, &cfg.base_url);
        let host = extract_host(&cfg.base_url)
            .map(|h| h.strip_prefix("www.").unwrap_or(&h).to_string())
            .unwrap_or_default();
        let key = if !host.is_empty() {
            if let Some(existing) = host_to_key.get(&host) {
                existing.clone()
            } else {
                host_to_key.insert(host, raw_key.clone());
                raw_key
            }
        } else {
            raw_key
        };
        map.entry(key).or_default().push(cfg.clone());
    }

    let mut groups: Vec<BrandGroup> = map
        .into_iter()
        .map(|(brand_id, variants)| {
            let display_name = pick_brand_display_name(&variants);
            let mut langs: Vec<String> = variants.iter().map(|v| v.lang.clone()).collect();
            langs.sort_by_key(|l| (l != "en", l != "all", l.clone()));
            langs.dedup();

            let mut domains: Vec<String> = variants
                .iter()
                .map(|v| v.base_url.trim_end_matches('/').to_string())
                .filter(|u| !u.is_empty())
                .collect();
            domains.sort();
            domains.dedup();

            let any_nsfw = variants.iter().any(|v| v.nsfw);
            let any_sfw = variants.iter().any(|v| !v.nsfw);
            let nsfw = any_nsfw && !any_sfw;
            let mixed = any_nsfw && any_sfw;

            let primary_host = domains
                .first()
                .and_then(|u| extract_host(u))
                .unwrap_or_default();
            let badge_url = if primary_host.is_empty() {
                String::new()
            } else {
                format!("https://www.google.com/s2/favicons?domain={primary_host}&sz=128")
            };

            let tier_label = match variants[0].tier() {
                ParserTier::Tier1Cms => "Rust · CMS",
                ParserTier::Tier2Declarative => "Rust · Decl",
                ParserTier::Tier3QuickJs => "Rust · JS",
            };

            BrandGroup {
                brand_id,
                name: display_name,
                langs,
                domains,
                nsfw,
                mixed,
                badge_url,
                tier_label,
                variants,
            }
        })
        .collect();

    groups.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    groups
}

fn strip_trailing_tld(name: &str) -> String {
    const TLDS: &[&str] = &[
        "com", "net", "org", "io", "to", "me", "tv", "gg", "cc", "art", "mobi", "xyz", "club",
        "live", "app", "info", "biz", "top", "vip", "pro", "site", "online", "fun", "co", "id",
        "ru", "fr", "es", "jp", "uk", "sh", "ws", "sx", "ac", "ai", "la", "ch", "bz", "re", "li",
        "eu", "de", "br", "in", "tw", "kr", "vn", "th", "tr", "pl", "cz", "ro", "nl", "se", "no",
        "fi", "dk", "it", "pt", "ar", "mx", "cl", "pe", "one", "moe", "ink", "lol", "pics", "xxx",
        "porn", "sexy", "uno", "world", "space", "cloud", "rocks", "tube", "city", "life", "best",
        "click", "link", "dev", "page", "blog", "store", "shop", "wiki", "today", "zone", "team",
        "news", "press", "media", "digital", "network", "stream", "video", "games", "su", "im",
        "pw", "sc", "is", "fm", "ag", "so", "st", "gs", "vg", "ms", "tc", "vc", "gd", "lc", "dm",
        "as", "tk", "ml", "ga", "cf", "gq", "asia", "lat", "cfd", "sbs", "icu", "buzz", "cam",
        "work", "fit",
    ];
    let mut s = name.trim().to_string();
    loop {
        if let Some(dot) = s.rfind('.') {
            let prefix = s[..dot].trim();
            let suffix = s[dot + 1..].trim().to_ascii_lowercase();
            if prefix.len() >= 3 && TLDS.contains(&suffix.as_str()) {
                s = prefix.to_string();
                continue;
            }
        }
        break;
    }
    s
}

fn clean_brand_name(raw: &str) -> String {
    let mut s = raw.trim().to_string();
    // Strip trailing parentheticals like "(unoriginal)", "(EN)", "(Clone)", etc.
    while let Some(open) = s.rfind('(') {
        if s.ends_with(')') {
            let inside = s[open + 1..s.len() - 1].trim().to_ascii_lowercase();
            if inside.len() <= 14
                || inside.contains("unoriginal")
                || inside.contains("clone")
                || inside.contains("mirror")
                || inside.contains("official")
            {
                s = s[..open].trim().to_string();
                continue;
            }
        }
        break;
    }
    s = strip_trailing_tld(&s);
    if s.is_empty() {
        raw.trim().to_string()
    } else {
        s
    }
}

fn normalize_brand_key(name: &str, base_url: &str) -> String {
    let cleaned = clean_brand_name(name);
    let collapsed: String = cleaned
        .to_ascii_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect();
    if !collapsed.is_empty() {
        collapsed
    } else {
        extract_host(base_url)
            .unwrap_or_else(|| "source".into())
            .replace('.', "_")
    }
}

fn pick_brand_display_name(variants: &[SourceConfig]) -> String {
    // Prefer English variant's cleaned name, else shortest cleaned name.
    if let Some(en) = variants.iter().find(|v| v.lang == "en") {
        return clean_brand_name(&en.name);
    }
    variants
        .iter()
        .map(|v| clean_brand_name(&v.name))
        .min_by_key(|n| n.len())
        .unwrap_or_else(|| variants[0].name.clone())
}

fn brand_prefs_path(cache_dir: &Path) -> PathBuf {
    cache_dir.join("brand_prefs.json")
}

fn load_brand_prefs(cache_dir: &Path) -> HashMap<String, BrandPrefs> {
    std::fs::read_to_string(brand_prefs_path(cache_dir))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_brand_prefs(cache_dir: &Path, prefs: &HashMap<String, BrandPrefs>) {
    if let Ok(json) = serde_json::to_string_pretty(prefs) {
        let _ = atomic_write(&brand_prefs_path(cache_dir), json.as_bytes());
    }
}

async fn dispatch_op(
    src: ConfiguredSource,
    op: &str,
    params: Value,
    tmp_dir: PathBuf,
    seq: u64,
) -> Result<Value, BridgeError> {
    let base_url = src.config().base_url.clone();
    match op {
        "filters" => Ok(json!([])),
        "popular" => {
            let page = params["page"].as_u64().unwrap_or(1).max(1) as u32;
            let items = src.popular(page).await.map_err(|e| map_err(e, &base_url))?;
            let has_next = !items.is_empty();
            let mangas: Vec<Value> = items.into_iter().map(manga_to_json).collect();
            Ok(json!({ "mangas": mangas, "hasNextPage": has_next }))
        }
        "latest" => {
            let page = params["page"].as_u64().unwrap_or(1).max(1) as u32;
            let filters = SearchFilters {
                sort: Some("latest".into()),
                ..Default::default()
            };
            let items = match src.search("", page, &filters).await {
                Ok(v) if !v.is_empty() => v,
                _ => src.popular(page).await.map_err(|e| map_err(e, &base_url))?,
            };
            let has_next = !items.is_empty();
            let mangas: Vec<Value> = items.into_iter().map(manga_to_json).collect();
            Ok(json!({ "mangas": mangas, "hasNextPage": has_next }))
        }
        "search" => {
            let page = params["page"].as_u64().unwrap_or(1).max(1) as u32;
            let query = params["query"].as_str().unwrap_or_default();
            let filters = SearchFilters::default();
            let items = src
                .search(query, page, &filters)
                .await
                .map_err(|e| map_err(e, &base_url))?;
            let has_next = !items.is_empty();
            let mangas: Vec<Value> = items.into_iter().map(manga_to_json).collect();
            Ok(json!({ "mangas": mangas, "hasNextPage": has_next }))
        }
        "update" => {
            let mut manga_val = params["manga"].clone();
            let url = manga_val["url"].as_str().unwrap_or_default().to_string();
            let needs_details = params["needsDetails"].as_bool().unwrap_or(true)
                || manga_val["description"].as_str().unwrap_or_default().is_empty();

            // Run details + chapters concurrently; HttpClient deduplicates identical GET URLs.
            let (details_res, chaps_res) = if needs_details {
                let (d, c) = tokio::join!(src.details(&url), src.chapters(&url));
                (Some(d), c)
            } else {
                (None, src.chapters(&url).await)
            };

            if let Some(Ok(details)) = details_res {
                merge_manga_details(&mut manga_val, details);
            }
            let chaps = chaps_res.map_err(|e| map_err(e, &url))?;
            // Filter navigation junk & deduplicate identical chapter numbers (e.g. multi-language / multi-group dupes)
            let mut deduped = Vec::with_capacity(chaps.len());
            let mut seen_urls = std::collections::HashSet::new();
            let mut seen_nums = std::collections::HashSet::new();
            for c in chaps {
                if kuroha_sources::html::is_badge_text(&c.name) {
                    continue;
                }
                if !seen_urls.insert(c.url.clone()) {
                    continue;
                }
                let num = c
                    .number
                    .filter(|n| n.is_finite() && *n >= 0.0)
                    .or_else(|| extract_num_from_url(&c.url));
                if let Some(n) = num {
                    let key = (n * 100.0).round() as i64;
                    if !seen_nums.insert(key) {
                        continue;
                    }
                }
                deduped.push((num, c));
            }
            // If most chapters have numeric numbers, enforce consistent descending order (newest first)
            let numeric_count = deduped.iter().filter(|(n, _)| n.is_some()).count();
            if numeric_count * 2 >= deduped.len() && deduped.len() > 1 {
                deduped.sort_by(|a, b| {
                    let na = a.0.unwrap_or(-1.0);
                    let nb = b.0.unwrap_or(-1.0);
                    nb.partial_cmp(&na).unwrap_or(std::cmp::Ordering::Equal)
                });
            }
            let total = deduped.len();
            let chapters: Vec<Value> = deduped
                .into_iter()
                .enumerate()
                .map(|(i, (_, c))| chapter_to_json(c, total.saturating_sub(i)))
                .collect();
            Ok(json!({ "manga": manga_val, "chapters": chapters }))
        }
        "pages" => {
            let chapter_url = params["chapter"]["url"]
                .as_str()
                .or_else(|| params["url"].as_str())
                .unwrap_or_default()
                .to_string();
            let pages = src
                .pages(&chapter_url)
                .await
                .map_err(|e| map_err(e, &chapter_url))?;
            let out: Vec<Value> = pages
                .into_iter()
                .map(|p| {
                    json!({
                        "index": p.index,
                        "url": p.image_url,
                        "imageUrl": p.image_url,
                        "referer": p.referer,
                        "headers": p.headers,
                    })
                })
                .collect();
            Ok(Value::Array(out))
        }
        "download" => {
            let page = if let Some(page_obj) = params.get("page").filter(|v| v.is_object()) {
                let image_url = page_obj["imageUrl"]
                    .as_str()
                    .or_else(|| page_obj["url"].as_str())
                    .unwrap_or_default()
                    .to_string();
                let referer = page_obj["referer"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| Some(base_url.clone()));
                let mut headers = HashMap::new();
                if let Some(map) = page_obj["headers"].as_object() {
                    for (k, v) in map {
                        if let Some(s) = v.as_str() {
                            headers.insert(k.clone(), s.to_string());
                        }
                    }
                }
                Page {
                    index: page_obj["index"].as_u64().unwrap_or(0) as usize,
                    image_url,
                    referer,
                    headers,
                }
            } else {
                let url = params["url"].as_str().unwrap_or_default().to_string();
                Page {
                    index: 0,
                    image_url: url,
                    referer: Some(base_url.clone()),
                    headers: HashMap::new(),
                }
            };
            let flight_key = format!("{}::{}", src.config().id, page.image_url);
            static IMAGE_FLIGHTS: std::sync::LazyLock<
                crate::services::flights::Flights<Result<Value, BridgeError>>,
            > = std::sync::LazyLock::new(crate::services::flights::Flights::new);
            let flight = match IMAGE_FLIGHTS.claim(flight_key).await {
                Ok(f) => f,
                Err(cached) => return cached,
            };
            let outcome: Result<Value, BridgeError> = (|| async {
                let img = src
                    .fetch_image(&page)
                    .await
                    .map_err(|e| map_err(e, &page.image_url))?;
                let ext = match img.format {
                    kuroha_sources::model::ImageFormat::Jpeg => "jpg",
                    kuroha_sources::model::ImageFormat::Png => "png",
                    kuroha_sources::model::ImageFormat::WebP => "webp",
                    kuroha_sources::model::ImageFormat::Gif => "gif",
                    kuroha_sources::model::ImageFormat::Avif => "avif",
                };
                let file_path = tmp_dir.join(format!("img-{}-{seq}.{ext}", std::process::id()));
                if let Err(err) = std::fs::write(&file_path, &img.bytes) {
                    if err.kind() == std::io::ErrorKind::NotFound {
                        let _ = std::fs::create_dir_all(&tmp_dir);
                        std::fs::write(&file_path, &img.bytes)
                            .map_err(|e| BridgeError::Failed(format!("write temp image failed: {e}")))?;
                    } else {
                        return Err(BridgeError::Failed(format!("write temp image failed: {err}")));
                    }
                }
                Ok(Value::String(file_path.to_string_lossy().into_owned()))
            })()
            .await;
            flight.finish(outcome)
        }
        other => Err(BridgeError::Failed(format!("unsupported rust source op: {other}"))),
    }
}

fn map_err(err: SourceError, fallback_url: &str) -> BridgeError {
    match err {
        SourceError::HttpStatus {
            status,
            url,
            cloudflare,
        } if cloudflare || status == 403 || status == 503 => BridgeError::Challenge {
            url: if url.is_empty() {
                fallback_url.to_string()
            } else {
                url
            },
            user_agent: DEFAULT_BROWSER_UA.to_string(),
        },
        other => BridgeError::Failed(other.to_string()),
    }
}

fn status_code(status: Option<&str>) -> i64 {
    let Some(s) = status else {
        return 0;
    };
    let lower = s.to_ascii_lowercase();
    if lower.contains("ongoing") || lower.contains("releasing") {
        1
    } else if lower.contains("completed") || lower.contains("finished") {
        2
    } else if lower.contains("cancel") || lower.contains("dropped") {
        5
    } else if lower.contains("hiatus") {
        6
    } else {
        0
    }
}

fn manga_to_json(m: Manga) -> Value {
    json!({
        "url": m.url,
        "title": m.title,
        "thumbnailUrl": m.cover_url.unwrap_or_default(),
        "author": m.author.unwrap_or_default(),
        "description": m.description.unwrap_or_default(),
        "genre": m.genres.join(", "),
        "status": status_code(m.status.as_deref()),
    })
}

fn merge_manga_details(dst: &mut Value, d: Manga) {
    if !d.title.is_empty() && !kuroha_sources::html::is_badge_text(&d.title) {
        dst["title"] = json!(d.title);
    }
    if let Some(cover) = d.cover_url.filter(|s| !s.is_empty()) {
        let low = cover.to_ascii_lowercase();
        let is_logo = low.contains("logo") || low.contains("favicon") || low.contains("icon");
        let has_existing = !dst["thumbnailUrl"].as_str().unwrap_or_default().is_empty();
        if !is_logo || !has_existing {
            dst["thumbnailUrl"] = json!(cover);
        }
    }
    if let Some(author) = d.author.filter(|s| !s.is_empty()) {
        dst["author"] = json!(author);
    }
    if let Some(desc) = d.description.filter(|s| !s.is_empty()) {
        dst["description"] = json!(desc);
    }
    if !d.genres.is_empty() {
        dst["genre"] = json!(d.genres.join(", "));
    }
    let st = status_code(d.status.as_deref());
    if st != 0 {
        dst["status"] = json!(st);
    }
}

fn is_opaque_token(tok: &str) -> bool {
    let t = tok.trim_matches(|c: char| !c.is_ascii_alphanumeric() && c != '-' && c != '_');
    if t.len() < 7 {
        return false;
    }
    // UUID pattern: 8-4-4-4-12 hex
    if t.len() >= 32 && t.chars().all(|c| c.is_ascii_hexdigit() || c == '-') {
        return true;
    }
    // Pure hex string (8+ chars, e.g. 67a3f9b2 or 24-char ObjectId) with both digits and hex letters
    let digits = t.chars().filter(|c| c.is_ascii_digit()).count();
    let hex_letters = t.chars().filter(|c| matches!(c, 'a'..='f' | 'A'..='F')).count();
    if t.len() >= 8
        && t.chars().all(|c| c.is_ascii_hexdigit())
        && digits >= 2
        && hex_letters >= 2
    {
        return true;
    }
    // Base62 / NanoID / opaque alphanumeric token (10+ chars, mixed digits + letters, no dictionary word)
    let letters = t.chars().filter(|c| c.is_ascii_alphabetic()).count();
    if t.len() >= 10
        && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        && digits >= 3
        && letters >= 3
    {
        let lower = t.to_ascii_lowercase();
        if !lower.starts_with("chapter") && !lower.starts_with("episode") && !lower.starts_with("volume") {
            return true;
        }
    }
    false
}

fn looks_like_random_id(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return true;
    }
    if is_opaque_token(t) {
        return true;
    }
    // Also catch "Chapter <random_id>" or "Ch. <random_id>"
    let lower = t.to_ascii_lowercase();
    for prefix in ["chapter ", "ch. ", "ch ", "ep. ", "ep "] {
        if let Some(rest) = lower.strip_prefix(prefix) {
            let rest_orig = &t[prefix.len()..].trim();
            if is_opaque_token(rest_orig) || rest.trim().is_empty() {
                return true;
            }
        }
    }
    false
}

fn extract_num_from_url(url: &str) -> Option<f32> {
    let seg = url.trim_end_matches('/').rsplit('/').next()?;
    let lower = seg.to_ascii_lowercase();
    for prefix in ["chapter-", "chapter_", "ch-", "ch_", "ep-", "episode-"] {
        if let Some(rest) = lower.split(prefix).nth(1) {
            let num_str: String = rest
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(n) = num_str.trim_end_matches('.').parse::<f32>() {
                return Some(n);
            }
        }
    }
    None
}

fn format_chapter_num(n: f32) -> String {
    if (n - n.round()).abs() < 0.001 {
        format!("Chapter {}", n.round() as i64)
    } else {
        format!("Chapter {n}")
    }
}

fn parse_date_ms(raw: Option<&str>) -> i64 {
    let Some(s) = raw.map(str::trim).filter(|s| !s.is_empty()) else {
        return 0;
    };
    if let Ok(n) = s.parse::<i64>() {
        return if n > 10_000_000_000 { n } else { n * 1000 };
    }
    // Parse ISO-8601 prefix YYYY-MM-DD (guard ASCII to avoid UTF-8 char-boundary panics)
    let bytes = s.as_bytes();
    if bytes.len() >= 10
        && bytes[..10].is_ascii()
        && bytes[4] == b'-'
        && bytes[7] == b'-'
    {
        if let (Ok(y), Ok(m), Ok(d)) = (
            s[0..4].parse::<i64>(),
            s[5..7].parse::<i64>(),
            s[8..10].parse::<i64>(),
        ) {
            return ymd_to_epoch_ms(y, m, d);
        }
    }
    0
}

fn ymd_to_epoch_ms(year: i64, month: i64, day: i64) -> i64 {
    // Howard Hinnant's civil-from-days inverse (UTC midnight)
    let y = year - if month <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = month + if month > 2 { -3 } else { 9 };
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    days.saturating_mul(86_400_000)
}

fn chapter_to_json(c: Chapter, fallback_idx: usize) -> Value {
    let cleaned_name: String = c
        .name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let num = c.number.or_else(|| extract_num_from_url(&c.url));
    let final_name = if looks_like_random_id(&cleaned_name) {
        if let Some(n) = num {
            format_chapter_num(n)
        } else {
            format!("Chapter {fallback_idx}")
        }
    } else if let Some(n) = num {
        // Strip trailing date / view-count noise glued onto Madara/HTML chapter text
        let low = cleaned_name.to_ascii_lowercase();
        if low.contains(" views")
            || low.contains("2025")
            || low.contains("2026")
            || low.contains("2024")
            || low.contains(" ago")
        {
            format_chapter_num(n)
        } else {
            cleaned_name
        }
    } else {
        cleaned_name
    };
    let date_ms = parse_date_ms(c.date_upload.as_deref());
    json!({
        "url": c.url,
        "name": final_name,
        "chapterNumber": num.unwrap_or(-1.0),
        "dateUpload": date_ms,
        "scanlator": "",
    })
}

pub fn extract_host(url: &str) -> Option<String> {
    let after = url.split("://").nth(1).unwrap_or(url);
    let host = after.split('/').next()?.split(':').next()?;
    if host.is_empty() {
        None
    } else {
        Some(host.to_ascii_lowercase())
    }
}
