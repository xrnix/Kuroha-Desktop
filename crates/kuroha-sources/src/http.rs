use crate::error::{Result, SourceError};
use crate::model::{ImageData, Page};
use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, RwLock};
use std::time::Duration;
use tokio::sync::Semaphore;
use url::Url;
use wreq::header::{HeaderMap, HeaderName, HeaderValue, ACCEPT, ACCEPT_LANGUAGE, COOKIE, REFERER, USER_AGENT};
use wreq::{Client, Response};
use wreq_util::Emulation;

const CFSOLVE_SAFARI_UA: &str = "Mozilla/5.0 (iPhone; CPU iPhone OS 18_7 like Mac OS X) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/26.6.3 Mobile/15E148 Safari/604.1";

static CF_SOLVE_SEM: OnceLock<Semaphore> = OnceLock::new();
static CF_SOLVE_COUNTER: AtomicU64 = AtomicU64::new(1);

fn cfsolve_paths() -> Option<(PathBuf, PathBuf)> {
    if let (Ok(bin), Ok(prof)) = (
        std::env::var("KUROHA_CFSOLVE_BIN"),
        std::env::var("KUROHA_CFSOLVE_PROFILE"),
    ) {
        let b = PathBuf::from(bin);
        let p = PathBuf::from(prof);
        if b.is_file() && p.is_file() {
            return Some((b, p));
        }
    }
    let candidates = [
        PathBuf::from("_reference_repos/cfsolve"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../_reference_repos/cfsolve"),
    ];
    for root in candidates {
        let bin = root.join("target/release/challenge");
        let prof = root.join("profiles/safari-26-ios.json");
        if bin.is_file() && prof.is_file() {
            return Some((bin, prof));
        }
    }
    None
}

/// Per-host concurrency gate. Source catalogs contain many language variants of
/// the same website; verifying them all at once makes those sites return 429.
/// Two in-flight requests per host keeps parity behavior realistic.
struct HostGate {
    sem: Arc<Semaphore>,
    reduced: AtomicBool,
}

static HOST_GATES: OnceLock<Mutex<HashMap<String, Arc<HostGate>>>> = OnceLock::new();

const HOST_GATE_PERMITS: usize = 6;

fn host_gate(url: &str) -> Arc<HostGate> {
    let key = Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| url.to_string());
    let gates = HOST_GATES.get_or_init(|| Mutex::new(HashMap::new()));
    let mut gates = gates.lock().unwrap();
    gates
        .entry(key)
        .or_insert_with(|| {
            Arc::new(HostGate {
                sem: Arc::new(Semaphore::new(HOST_GATE_PERMITS)),
                reduced: AtomicBool::new(false),
            })
        })
        .clone()
}

impl HostGate {
    /// A site that answered 429 gets permanently throttled to one in-flight
    /// request. No host names are stored in the binary; this adapts per host.
    fn throttle(&self) {
        if !self.reduced.swap(true, Ordering::SeqCst) {
            self.sem.forget_permits(HOST_GATE_PERMITS.saturating_sub(1));
        }
    }
}

pub type BoxFuture<'a, T> =
    std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;

/// Optional browser-backed HTTP fetcher (e.g. offscreen WebView) used when
/// Cloudflare binds `cf_clearance` to the WebView's TLS fingerprint.
pub trait BrowserFetcher: Send + Sync {
    fn fetch_text<'a>(
        &'a self,
        url: &'a str,
        headers: &'a HashMap<String, String>,
        referer: Option<&'a str>,
    ) -> BoxFuture<'a, Result<String>>;

    fn fetch_bytes<'a>(
        &'a self,
        url: &'a str,
        headers: &'a HashMap<String, String>,
        referer: Option<&'a str>,
    ) -> BoxFuture<'a, Result<Vec<u8>>>;
}

#[derive(Clone)]
pub struct HttpClient {
    client: Client,
    timeout_secs: u64,
    fallback_client: Arc<OnceLock<Client>>,
    insecure_client: Arc<OnceLock<Client>>,
    /// Per-host `(cookie_header, user_agent)` injected by cfsolve / external CF solver.
    clearance: Arc<RwLock<HashMap<String, (String, String)>>>,
    /// Hosts already attempted with cfsolve in this client instance.
    cf_attempted: Arc<RwLock<HashSet<String>>>,
    /// Per-host mutex to serialize concurrent cfsolve attempts for the same host.
    cf_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    /// Short-lived GET text cache (30s TTL) so `details` + `chapters` on the same URL share one fetch.
    text_cache: Arc<RwLock<HashMap<String, (std::time::Instant, String)>>>,
    /// Per-URL in-flight lock so concurrent `details` + `chapters` deduplicate into 1 network request.
    url_locks: Arc<Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    /// Optional WebView-backed fetcher for TLS-bound Cloudflare clearances.
    browser_fetcher: Arc<OnceLock<Arc<dyn BrowserFetcher>>>,
    /// Hosts routed through `browser_fetcher` after `wreq` replay returned 403/503.
    browser_only_hosts: Arc<RwLock<HashSet<String>>>,
}

impl HttpClient {
    pub fn new(timeout_secs: u64) -> Result<Self> {
        let client = Client::builder()
            .emulation(Emulation::Chrome137)
            .cookie_store(true)
            .timeout(Duration::from_secs(timeout_secs))
            .connect_timeout(Duration::from_secs(10))
            .pool_max_idle_per_host(12)
            .pool_idle_timeout(Duration::from_secs(120))
            .redirect(wreq::redirect::Policy::limited(8))
            .build()
            .map_err(|e| SourceError::Config(format!("failed to build wreq client: {e}")))?;

        Ok(Self {
            client,
            timeout_secs,
            fallback_client: Arc::new(OnceLock::new()),
            insecure_client: Arc::new(OnceLock::new()),
            clearance: Arc::new(RwLock::new(HashMap::new())),
            cf_attempted: Arc::new(RwLock::new(HashSet::new())),
            cf_locks: Arc::new(Mutex::new(HashMap::new())),
            text_cache: Arc::new(RwLock::new(HashMap::new())),
            url_locks: Arc::new(Mutex::new(HashMap::new())),
            browser_fetcher: Arc::new(OnceLock::new()),
            browser_only_hosts: Arc::new(RwLock::new(HashSet::new())),
        })
    }

    fn fallback_client(&self) -> &Client {
        self.fallback_client.get_or_init(|| {
            Client::builder()
                .emulation(Emulation::SafariIos26_2)
                .cookie_store(false)
                .timeout(Duration::from_secs(self.timeout_secs))
                .connect_timeout(Duration::from_secs(10))
                .pool_max_idle_per_host(12)
                .pool_idle_timeout(Duration::from_secs(120))
                .redirect(wreq::redirect::Policy::limited(8))
                .build()
                .unwrap_or_else(|_| self.client.clone())
        })
    }

    fn insecure_client(&self) -> &Client {
        self.insecure_client.get_or_init(|| {
            Client::builder()
                .emulation(Emulation::Chrome137)
                .cookie_store(true)
                .tls_cert_verification(false)
                .timeout(Duration::from_secs(self.timeout_secs))
                .connect_timeout(Duration::from_secs(10))
                .pool_max_idle_per_host(12)
                .pool_idle_timeout(Duration::from_secs(120))
                .redirect(wreq::redirect::Policy::limited(8))
                .build()
                .unwrap_or_else(|_| self.client.clone())
        })
    }

    fn lookup_clearance<'a>(
        guard: &'a HashMap<String, (String, String)>,
        host: &str,
    ) -> Option<&'a (String, String)> {
        if let Some(found) = guard.get(host) {
            return Some(found);
        }
        if let Some(stripped) = host.strip_prefix("www.") {
            if let Some(found) = guard.get(stripped) {
                return Some(found);
            }
        } else {
            let www = format!("www.{host}");
            if let Some(found) = guard.get(&www) {
                return Some(found);
            }
        }
        let mut candidate = host;
        while let Some((_, parent)) = candidate.split_once('.') {
            if parent.contains('.') {
                if let Some(found) = guard.get(parent) {
                    return Some(found);
                }
            }
            candidate = parent;
        }
        None
    }

    fn has_clearance(&self, url: &str) -> bool {
        let Some(host) = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
        else {
            return false;
        };
        let Ok(guard) = self.clearance.read() else {
            return false;
        };
        Self::lookup_clearance(&guard, &host).is_some()
    }

    fn active_client(&self, url: &str) -> &Client {
        if let Some(host) = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
        {
            if let Ok(guard) = self.clearance.read() {
                if let Some((_cookie, ua)) = Self::lookup_clearance(&guard, &host) {
                    if !ua.is_empty() && !ua.contains("Chrome/") {
                        return self.fallback_client();
                    }
                    return &self.client;
                }
            }
        }
        &self.client
    }

    async fn try_solve_cloudflare(&self, url: &str) -> bool {
        if std::env::var("KUROHA_DISABLE_CFSOLVE").is_ok() {
            return false;
        }
        let Some((bin, prof)) = cfsolve_paths() else {
            return false;
        };
        let Some(host) = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
        else {
            return false;
        };
        if self.has_clearance(url) {
            return true;
        }
        let lock = {
            let mut map = self.cf_locks.lock().unwrap();
            map.entry(host.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        let _guard = lock.lock().await;
        if self.has_clearance(url) {
            return true;
        }
        {
            let mut att = self.cf_attempted.write().unwrap();
            if !att.insert(host.clone()) {
                return false;
            }
        }
        let sem = CF_SOLVE_SEM.get_or_init(|| Semaphore::new(4));
        let Ok(_permit) = sem.acquire().await else {
            return false;
        };
        let id = CF_SOLVE_COUNTER.fetch_add(1, Ordering::Relaxed);
        let work_dir = std::env::temp_dir().join(format!("kuroha_cfsolve_{}_{}", std::process::id(), id));
        let _ = std::fs::remove_dir_all(&work_dir);
        let target_url = url.to_string();
        let output = tokio::time::timeout(
            Duration::from_secs(18),
            tokio::process::Command::new(&bin)
                .arg("--page")
                .arg(&target_url)
                .arg(&work_dir)
                .arg("--solve")
                .arg("--fingerprint")
                .arg(&prof)
                .output(),
        )
        .await;
        let _ = std::fs::remove_dir_all(&work_dir);
        let Ok(Ok(out)) = output else {
            return false;
        };
        if !out.status.success() {
            return false;
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        for line in stdout.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("cf_clearance=") {
                self.set_domain_clearance(&host, trimmed.to_string(), CFSOLVE_SAFARI_UA.to_string());
                return true;
            }
        }
        false
    }

    /// Register a browser-backed HTTP fetcher (e.g. offscreen WebView) for hosts whose
    /// `cf_clearance` is bound to the WebView TLS fingerprint.
    pub fn set_browser_fetcher(&self, fetcher: Arc<dyn BrowserFetcher>) {
        let _ = self.browser_fetcher.set(fetcher);
    }

    fn normalize_host(url_or_host: &str) -> String {
        Url::parse(url_or_host)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
            .unwrap_or_else(|| url_or_host.trim_start_matches('.').to_ascii_lowercase())
    }

    fn host_matches_domain(candidate: &str, domain: &str) -> bool {
        if candidate == domain {
            return true;
        }
        let c_root = candidate.strip_prefix("www.").unwrap_or(candidate);
        let d_root = domain.strip_prefix("www.").unwrap_or(domain);
        c_root == d_root || candidate.ends_with(&format!(".{d_root}"))
    }

    fn evict_host_cache(&self, host: &str) {
        if let Ok(mut cache) = self.text_cache.write() {
            cache.retain(|cached_url, _| {
                Url::parse(cached_url)
                    .ok()
                    .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
                    .is_none_or(|h| !Self::host_matches_domain(&h, host))
            });
        }
        if let Ok(mut att) = self.cf_attempted.write() {
            att.retain(|h| !Self::host_matches_domain(h, host));
        }
    }

    /// Route future requests for `url_or_host` through the registered `BrowserFetcher`.
    pub fn mark_browser_only(&self, url_or_host: &str) {
        let host = Self::normalize_host(url_or_host);
        if host.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.browser_only_hosts.write() {
            guard.insert(host.clone());
        }
        self.evict_host_cache(&host);
    }

    fn is_browser_only(&self, url: &str) -> bool {
        let Some(host) = Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
        else {
            return false;
        };
        let Ok(guard) = self.browser_only_hosts.read() else {
            return false;
        };
        guard.iter().any(|d| Self::host_matches_domain(&host, d))
    }

    /// Inject external CF clearance cookies & User-Agent for a host (e.g. from WebView, kuroha-wry, or FlareSolverr).
    pub fn set_domain_clearance(&self, url_or_host: &str, cookie_header: String, user_agent: String) {
        let host = Self::normalize_host(url_or_host);
        if host.is_empty() {
            return;
        }
        if let Ok(mut guard) = self.clearance.write() {
            guard.insert(host.clone(), (cookie_header, user_agent));
        }
        self.evict_host_cache(&host);
    }

    fn build_headers(
        &self,
        url: &str,
        base_headers: &HashMap<String, String>,
        referer: Option<&str>,
    ) -> HeaderMap {
        let mut map = HeaderMap::new();
        map.insert(
            ACCEPT,
            HeaderValue::from_static(
                "text/html,application/xhtml+xml,application/xml;q=0.9,image/avif,image/webp,*/*;q=0.8",
            ),
        );
        map.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9"));
        if let Some(r) = referer
            && let Ok(hv) = HeaderValue::from_str(r)
        {
            map.insert(REFERER, hv);
        }
        for (k, v) in base_headers {
            if let (Ok(hn), Ok(hv)) = (
                HeaderName::from_bytes(k.to_ascii_lowercase().as_bytes()),
                HeaderValue::from_str(v),
            ) {
                map.insert(hn, hv);
            }
        }
        if let Some(host) = url::Url::parse(url)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()))
        {
            if let Ok(guard) = self.clearance.read() {
                if let Some((cookie, ua)) = Self::lookup_clearance(&guard, &host) {
                    if let Ok(hv) = HeaderValue::from_str(cookie) {
                        map.insert(COOKIE, hv);
                    }
                    if !ua.is_empty()
                        && let Ok(hv) = HeaderValue::from_str(ua)
                    {
                        map.insert(USER_AGENT, hv);
                    }
                    // Match iOS Safari document Accept header only when using iOS/cfsolve clearance
                    if ua.contains("iPhone") || ua.contains("iPad") {
                        map.insert(
                            ACCEPT,
                            HeaderValue::from_static(
                                "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
                            ),
                        );
                    }
                }
            }
        }
        map
    }

    pub async fn get_text(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
        referer: Option<&str>,
    ) -> Result<String> {
        let cache_key = url.to_string();
        if let Ok(guard) = self.text_cache.read()
            && let Some((ts, body)) = guard.get(&cache_key)
            && ts.elapsed() < Duration::from_secs(30)
        {
            return Ok(body.clone());
        }

        let lock = {
            let mut locks = self.url_locks.lock().unwrap();
            if locks.len() > 256 {
                locks.clear();
            }
            locks
                .entry(cache_key.clone())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        let _in_flight = lock.lock().await;

        if let Ok(guard) = self.text_cache.read()
            && let Some((ts, body)) = guard.get(&cache_key)
            && ts.elapsed() < Duration::from_secs(30)
        {
            return Ok(body.clone());
        }

        let text = if self.is_browser_only(url)
            && let Some(fetcher) = self.browser_fetcher.get()
        {
            fetcher.fetch_text(url, headers, referer).await?
        } else {
            match self.send_get(url, headers, referer).await {
                Ok(resp) => resp.text().await.map_err(|e| SourceError::Network {
                    url: url.to_string(),
                    message: e.to_string(),
                    is_dns: false,
                })?,
                Err(SourceError::HttpStatus { status, cloudflare, .. })
                    if (cloudflare || status == 403 || status == 503)
                        && self.has_clearance(url)
                        && self.browser_fetcher.get().is_some() =>
                {
                    let fetcher = self.browser_fetcher.get().unwrap();
                    self.mark_browser_only(url);
                    fetcher.fetch_text(url, headers, referer).await?
                }
                Err(err) => return Err(err),
            }
        };

        if let Ok(mut guard) = self.text_cache.write() {
            if guard.len() >= 128 {
                let cutoff = Duration::from_secs(30);
                guard.retain(|_, (ts, _)| ts.elapsed() < cutoff);
                if guard.len() >= 128 {
                    guard.clear();
                }
            }
            guard.insert(cache_key, (std::time::Instant::now(), text.clone()));
        }

        Ok(text)
    }

    pub async fn get_bytes(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
        referer: Option<&str>,
    ) -> Result<Vec<u8>> {
        if self.is_browser_only(url)
            && let Some(fetcher) = self.browser_fetcher.get()
        {
            return fetcher.fetch_bytes(url, headers, referer).await;
        }
        match self.send_get(url, headers, referer).await {
            Ok(resp) => resp
                .bytes()
                .await
                .map(|b| b.to_vec())
                .map_err(|e| SourceError::Network {
                    url: url.to_string(),
                    message: e.to_string(),
                    is_dns: false,
                }),
            Err(SourceError::HttpStatus { status, cloudflare, .. })
                if (cloudflare || status == 403 || status == 503)
                    && self.has_clearance(url)
                    && self.browser_fetcher.get().is_some() =>
            {
                let fetcher = self.browser_fetcher.get().unwrap();
                self.mark_browser_only(url);
                fetcher.fetch_bytes(url, headers, referer).await
            }
            Err(err) => Err(err),
        }
    }

    pub async fn get_bytes_and_header(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
        referer: Option<&str>,
        header_name: &str,
    ) -> Result<(Vec<u8>, Option<String>)> {
        let resp = self.send_get(url, headers, referer).await?;
        let hdr_val = resp
            .headers()
            .get(header_name)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let bytes = resp
            .bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| SourceError::Network {
                url: url.to_string(),
                message: e.to_string(),
                is_dns: false,
            })?;
        Ok((bytes, hdr_val))
    }

    pub async fn get_json<T: serde::de::DeserializeOwned>(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
        referer: Option<&str>,
    ) -> Result<T> {
        let mut hdrs = headers.clone();
        hdrs.entry("Accept".to_string())
            .or_insert_with(|| "application/json, text/plain, */*".to_string());
        let text = self.get_text(url, &hdrs, referer).await?;
        serde_json::from_str(&text).map_err(|e| {
            let preview: String = text.chars().take(120).collect();
            SourceError::ParseMismatch(format!("JSON decode error for {url}: {e} (body: {preview})"))
        })
    }

    pub async fn post_form_bytes(
        &self,
        url: &str,
        form: &[(&str, &str)],
        headers: &HashMap<String, String>,
        referer: Option<&str>,
    ) -> Result<Vec<u8>> {
        let mut hdrs = self.build_headers(url, headers, referer);
        hdrs.insert(
            wreq::header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        let body = {
            let mut ser = url::form_urlencoded::Serializer::new(String::new());
            for (k, v) in form {
                ser.append_pair(k, v);
            }
            ser.finish()
        };
        let resp = match self.active_client(url).post(url).headers(hdrs.clone()).body(body.clone()).send().await {
            Ok(r) => r,
            Err(e) => {
                let dbg = format!("{e:?}").to_ascii_lowercase();
                if dbg.contains("certificate") || dbg.contains("tls") || dbg.contains("verify") {
                    self.insecure_client()
                        .post(url)
                        .headers(hdrs)
                        .body(body)
                        .send()
                        .await
                        .map_err(|e2| map_wreq_err(url, e2))?
                } else {
                    return Err(map_wreq_err(url, e));
                }
            }
        };
        let resp = check_response(url, resp).await?;
        resp.bytes()
            .await
            .map(|b| b.to_vec())
            .map_err(|e| SourceError::Network {
                url: url.to_string(),
                message: e.to_string(),
                is_dns: false,
            })
    }

    pub async fn post_form_text(
        &self,
        url: &str,
        form: &[(&str, &str)],
        headers: &HashMap<String, String>,
        referer: Option<&str>,
    ) -> Result<String> {
        let mut hdrs = self.build_headers(url, headers, referer);
        hdrs.insert(
            wreq::header::CONTENT_TYPE,
            HeaderValue::from_static("application/x-www-form-urlencoded"),
        );
        let body = {
            let mut ser = url::form_urlencoded::Serializer::new(String::new());
            for (k, v) in form {
                ser.append_pair(k, v);
            }
            ser.finish()
        };
        let resp = match self.active_client(url).post(url).headers(hdrs.clone()).body(body.clone()).send().await {
            Ok(r) => r,
            Err(e) => {
                let dbg = format!("{e:?}").to_ascii_lowercase();
                if dbg.contains("certificate") || dbg.contains("tls") || dbg.contains("verify") {
                    self.insecure_client()
                        .post(url)
                        .headers(hdrs)
                        .body(body)
                        .send()
                        .await
                        .map_err(|e2| map_wreq_err(url, e2))?
                } else {
                    return Err(map_wreq_err(url, e));
                }
            }
        };
        let resp = check_response(url, resp).await?;
        resp.text().await.map_err(|e| SourceError::Network {
            url: url.to_string(),
            message: e.to_string(),
            is_dns: false,
        })
    }

    pub async fn post_json_text(
        &self,
        url: &str,
        body: &str,
        headers: &HashMap<String, String>,
        referer: Option<&str>,
    ) -> Result<String> {
        let mut hdrs = self.build_headers(url, headers, referer);
        hdrs.insert(
            wreq::header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        if !hdrs.contains_key(wreq::header::ACCEPT) {
            hdrs.insert(
                wreq::header::ACCEPT,
                HeaderValue::from_static("application/json, text/plain, */*"),
            );
        }
        let resp = match self.active_client(url).post(url).headers(hdrs.clone()).body(body.to_string()).send().await {
            Ok(r) => r,
            Err(e) => {
                let dbg = format!("{e:?}").to_ascii_lowercase();
                if dbg.contains("certificate") || dbg.contains("tls") || dbg.contains("verify") {
                    self.insecure_client()
                        .post(url)
                        .headers(hdrs)
                        .body(body.to_string())
                        .send()
                        .await
                        .map_err(|e2| map_wreq_err(url, e2))?
                } else {
                    return Err(map_wreq_err(url, e));
                }
            }
        };
        let resp = check_response(url, resp).await?;
        resp.text().await.map_err(|e| SourceError::Network {
            url: url.to_string(),
            message: e.to_string(),
            is_dns: false,
        })
    }

    pub async fn fetch_image(
        &self,
        page: &Page,
        source_headers: &HashMap<String, String>,
        base_url: &str,
    ) -> Result<ImageData> {
        let mut merged = source_headers.clone();
        for (k, v) in &page.headers {
            merged.insert(k.clone(), v.clone());
        }
        let raw_url = page.image_url.split('#').next().unwrap_or(&page.image_url);
        let req_url = crate::html::resolve_url(base_url, raw_url).unwrap_or_else(|| raw_url.to_string());
        let is_mangadex_cdn = req_url.contains("uploads.mangadex.org") || req_url.contains(".mangadex.network");
        let referer = if is_mangadex_cdn {
            None
        } else {
            page.referer.as_deref().or(Some(base_url))
        };
        if is_mangadex_cdn {
            merged.insert("User-Agent".to_string(), "kuroha-sources/0.1".to_string());
        }
        let mut hdrs = self.build_headers(&req_url, &merged, referer);
        hdrs.insert(
            ACCEPT,
            HeaderValue::from_static("image/avif,image/webp,image/png,image/jpeg,*/*;q=0.8"),
        );

        let mut resp = match self.active_client(&req_url).get(&req_url).headers(hdrs.clone()).send().await {
            Ok(r) => r,
            Err(e) => {
                let dbg = format!("{e:?}").to_ascii_lowercase();
                if dbg.contains("certificate") || dbg.contains("tls") || dbg.contains("verify") {
                    self.insecure_client()
                        .get(&req_url)
                        .headers(hdrs.clone())
                        .send()
                        .await
                        .map_err(|e2| map_wreq_err(&req_url, e2))?
                } else {
                    return Err(map_wreq_err(&req_url, e));
                }
            }
        };
        if matches!(resp.status().as_u16(), 401 | 403) && req_url.starts_with("http://") {
            let https_url = req_url.replacen("http://", "https://", 1);
            if let Ok(r_https) = self.active_client(&https_url).get(&https_url).headers(hdrs.clone()).send().await {
                if r_https.status().is_success() {
                    resp = r_https;
                }
            }
        }
        // Retry without Referer on 401/403 (many CDNs reject cross-origin/hotlink Referer headers)
        if matches!(resp.status().as_u16(), 401 | 403) && referer.is_some() {
            let mut no_ref = self.build_headers(&req_url, &merged, None);
            no_ref.insert(
                ACCEPT,
                HeaderValue::from_static("image/avif,image/webp,image/png,image/jpeg,*/*;q=0.8"),
            );
            if let Ok(r2) = self.active_client(&req_url).get(&req_url).headers(no_ref).send().await {
                if r2.status().is_success() {
                    resp = r2;
                }
            }
        }
        if matches!(resp.status().as_u16(), 401 | 403) {
            // Retry 1: exact base_url origin with trailing slash (e.g. 2xstorage / Cloudflare hotlink rules)
            let base_slash = format!("{}/", base_url.trim_end_matches('/'));
            let mut base_hdrs = hdrs.clone();
            if let Ok(hv) = HeaderValue::from_str(&base_slash) {
                base_hdrs.insert(REFERER, hv);
            }
            if let Ok(r_base) = self.active_client(&req_url).get(&req_url).headers(base_hdrs).send().await {
                if r_base.status().is_success() {
                    resp = r_base;
                }
            }
        }
        let resp_is_html = resp
            .headers()
            .get(wreq::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .is_some_and(|ct| ct.to_ascii_lowercase().contains("text/html"));
        if matches!(resp.status().as_u16(), 401 | 403) || resp_is_html {
            // Retry 2: without Referer (many CDNs reject cross-origin referers or redirect to HTML challenge)
            let mut no_ref = hdrs.clone();
            no_ref.remove(REFERER);
            if let Ok(r2) = self.client.get(&req_url).headers(no_ref).send().await {
                if r2.status().is_success() {
                    resp = r2;
                } else if matches!(r2.status().as_u16(), 401 | 403) {
                    // Retry 3: same-origin Referer + fallback browser emulation
                    if let Ok(parsed) = Url::parse(&req_url) {
                        let origin_ref = format!(
                            "{}://{}/",
                            parsed.scheme(),
                            parsed.host_str().unwrap_or_default()
                        );
                        let mut orig_hdrs = hdrs.clone();
                        if let Ok(hv) = HeaderValue::from_str(&origin_ref) {
                            orig_hdrs.insert(REFERER, hv);
                        }
                        if let Ok(r3) = self.fallback_client().get(&req_url).headers(orig_hdrs).send().await {
                            if r3.status().is_success() {
                                resp = r3;
                            }
                        }
                    }
                }
            }
        }
        let resp = check_response(&req_url, resp).await?;
        let content_type = resp
            .headers()
            .get(wreq::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());
        let mut bytes = resp
            .bytes()
            .await
            .map_err(|e| SourceError::Network {
                url: page.image_url.clone(),
                message: e.to_string(),
                is_dns: false,
            })?
            .to_vec();

        if let Some(plain) = decrypt_fragment_payload(&page.image_url, &bytes) {
            bytes = plain;
        }

        if bytes.is_empty() {
            return Err(SourceError::InvalidImage {
                url: page.image_url.clone(),
                reason: "empty body".into(),
            });
        }
        let format = ImageData::detect_format(&bytes).ok_or_else(|| SourceError::InvalidImage {
            url: page.image_url.clone(),
            reason: format!(
                "unrecognized magic bytes (content-type={:?}, len={})",
                content_type,
                bytes.len()
            ),
        })?;

        Ok(ImageData {
            bytes,
            format,
            content_type,
        })
    }

    /// Probe a URL and return `(final_url, status_code, is_cloudflare)`.
    pub async fn probe_url(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
    ) -> Result<(String, u16, bool)> {
        let hdrs = self.build_headers(url, headers, Some(url));
        let resp = match self.client.get(url).headers(hdrs.clone()).send().await {
            Ok(r) => r,
            Err(e) => {
                let dbg = format!("{e:?}").to_ascii_lowercase();
                if dbg.contains("certificate") || dbg.contains("tls") || dbg.contains("verify") {
                    self.insecure_client()
                        .get(url)
                        .headers(hdrs)
                        .send()
                        .await
                        .map_err(|e2| map_wreq_err(url, e2))?
                } else {
                    return Err(map_wreq_err(url, e));
                }
            }
        };
        let final_url = resp.uri().to_string();
        let status = resp.status().as_u16();
        let cf_hdr = resp.headers().contains_key("cf-mitigated");
        let body = resp.text().await.unwrap_or_default();
        let cf_body = is_cloudflare_body(&body);
        Ok((final_url, status, cf_hdr || cf_body))
    }

    async fn send_get(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
        referer: Option<&str>,
    ) -> Result<Response> {
        let gate = host_gate(url);
        let _permit = gate.sem.acquire().await.unwrap();
        let mut attempt = 0u32;
        loop {
            let hdrs = self.build_headers(url, headers, referer);
            let sent = self.active_client(url).get(url).headers(hdrs.clone()).send().await;
            let resp = match sent {
                Ok(resp) if resp.status().as_u16() == 429 && attempt < 4 => {
                    attempt += 1;
                    gate.throttle();
                    let wait_ms = resp
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.trim().parse::<u64>().ok())
                        .map(|secs| secs.clamp(1, 6) * 1000)
                        .unwrap_or(600 * (1u64 << (attempt - 1)).min(6));
                    tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                    continue;
                }
                Ok(resp) if matches!(resp.status().as_u16(), 403 | 503) => {
                    let is_cf_hdr = resp.headers().contains_key("cf-mitigated")
                        || resp
                            .headers()
                            .get("server")
                            .and_then(|v| v.to_str().ok())
                            .is_some_and(|s| s.to_ascii_lowercase().contains("cloudflare"));
                    if !self.has_clearance(url) {
                        // First try Safari26_2 fallback client (fast, often passes soft CF rules)
                        let mut fb_hdrs = hdrs.clone();
                        fb_hdrs.remove(REFERER);
                        if let Ok(r2) = self.fallback_client().get(url).headers(fb_hdrs).send().await {
                            if r2.status().is_success() {
                                return Ok(r2);
                            }
                        }
                        // If Cloudflare challenge, invoke native pure-Rust cfsolve solver
                        if is_cf_hdr && self.try_solve_cloudflare(url).await {
                            let solved_hdrs = self.build_headers(url, headers, referer);
                            if let Ok(r3) = self.fallback_client().get(url).headers(solved_hdrs).send().await {
                                return check_response(url, r3).await;
                            }
                        }
                    }
                    resp
                }
                Ok(resp) => resp,
                Err(e) => {
                    let dbg = format!("{e:?}").to_ascii_lowercase();
                    if dbg.contains("certificate") || dbg.contains("tls") || dbg.contains("verify") {
                        self.insecure_client()
                            .get(url)
                            .headers(hdrs)
                            .send()
                            .await
                            .map_err(|e2| map_wreq_err(url, e2))?
                    } else {
                        return Err(map_wreq_err(url, e));
                    }
                }
            };
            return check_response(url, resp).await;
        }
    }
}

async fn check_response(url: &str, resp: Response) -> Result<Response> {
    let status = resp.status().as_u16();
    if resp.status().is_success() {
        return Ok(resp);
    }
    let cf_hdr = resp.headers().contains_key("cf-mitigated")
        || resp
            .headers()
            .get("server")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|s| s.to_ascii_lowercase().contains("cloudflare"));
    let body = resp.text().await.unwrap_or_default();
    let cf = cf_hdr && (status == 403 || status == 503 || status == 429) || is_cloudflare_body(&body);
    Err(SourceError::HttpStatus {
        status,
        url: url.to_string(),
        cloudflare: cf,
    })
}

fn is_cloudflare_body(body: &str) -> bool {
    body.contains("cf-browser-verification")
        || body.contains("challenges.cloudflare.com")
        || body.contains("Just a moment...")
        || body.contains("Attention Required! | Cloudflare")
        || body.contains("_cf_chl_opt")
}

/// Decrypt an AES-CBC image payload when the URL carries a `#<hex-key>:<hex-iv>` fragment.
fn decrypt_fragment_payload(url: &str, data: &[u8]) -> Option<Vec<u8>> {
    let fragment = url.split_once('#')?.1;
    if !fragment.contains(':') {
        // MangaPlus-style repeating XOR key, hex encoded.
        let key = hex::decode(fragment.trim()).ok()?;
        if key.is_empty() {
            return None;
        }
        return Some(
            data.iter()
                .enumerate()
                .map(|(i, b)| b ^ key[i % key.len()])
                .collect(),
        );
    }
    let (key_hex, iv_hex) = fragment.split_once(':')?;
    let key = hex::decode(key_hex.trim()).ok()?;
    let iv = hex::decode(iv_hex.trim()).ok()?;
    if iv.len() != 16 {
        return None;
    }
    let mut buf = data.to_vec();
    let plain = match key.len() {
        16 => cbc::Decryptor::<aes::Aes128>::new_from_slices(&key, &iv)
            .ok()?
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .ok()?
            .to_vec(),
        24 => cbc::Decryptor::<aes::Aes192>::new_from_slices(&key, &iv)
            .ok()?
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .ok()?
            .to_vec(),
        32 => cbc::Decryptor::<aes::Aes256>::new_from_slices(&key, &iv)
            .ok()?
            .decrypt_padded_mut::<Pkcs7>(&mut buf)
            .ok()?
            .to_vec(),
        _ => return None,
    };
    if plain.is_empty() {
        None
    } else {
        Some(plain)
    }
}

fn map_wreq_err(url: &str, e: wreq::Error) -> SourceError {
    let msg = e.to_string();
    let dbg = format!("{e:?}").to_ascii_lowercase();
    let is_dns = dbg.contains("dns error")
        || dbg.contains("failed to lookup address")
        || dbg.contains("name or service not known")
        || dbg.contains("nodename nor servname")
        || dbg.contains("connection refused");
    SourceError::Network {
        url: url.to_string(),
        message: msg,
        is_dns,
    }
}
