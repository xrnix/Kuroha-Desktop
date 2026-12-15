use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use flate2::read::DeflateDecoder;
use regex::Regex;
use rquickjs::{Context, Runtime};
use scraper::{Html, Selector};
use serde_json::Value;
use std::collections::HashMap;
use std::io::Read;
use std::sync::OnceLock;
use std::time::{Duration, Instant};
use tokio::sync::Mutex;
use url::Url;

const MASK_SIZE: usize = 1024;
const MATERIAL_LEN: usize = 64 + MASK_SIZE;

const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

#[derive(Clone)]
struct SiteKey {
    id: String,
    inner: [u32; 8],
    outer: [u32; 8],
    mask: [u8; MASK_SIZE],
}

impl SiteKey {
    fn from_material(id: String, material: &[u8]) -> Result<Self> {
        if material.len() != MATERIAL_LEN {
            return Err(SourceError::ParseMismatch(format!(
                "Comix key material length {} != {MATERIAL_LEN}",
                material.len()
            )));
        }
        let mut inner = [0u32; 8];
        let mut outer = [0u32; 8];
        for i in 0..8 {
            inner[i] = u32::from_be_bytes([
                material[i * 4],
                material[i * 4 + 1],
                material[i * 4 + 2],
                material[i * 4 + 3],
            ]);
            outer[i] = u32::from_be_bytes([
                material[32 + i * 4],
                material[32 + i * 4 + 1],
                material[32 + i * 4 + 2],
                material[32 + i * 4 + 3],
            ]);
        }
        let mut mask = [0u8; MASK_SIZE];
        mask.copy_from_slice(&material[64..MATERIAL_LEN]);
        Ok(Self {
            id,
            inner,
            outer,
            mask,
        })
    }

    fn sign(&self, url: &Url) -> String {
        let msg = format!("z|{}", canonical(url));
        let d1 = compress(&self.inner, msg.as_bytes());
        let d2 = compress(&self.outer, &d1);
        format!("{}~{}", self.id, URL_SAFE_NO_PAD.encode(&d2[..12]))
    }

    fn decrypt(&self, data: &[u8]) -> Result<String> {
        if data.len() < 2 {
            return Err(SourceError::ParseMismatch(
                "Comix encrypted response too short".into(),
            ));
        }
        let start = ((data[0] as usize) << 8) | (data[1] as usize);
        let rot = start % MASK_SIZE;
        let mut deflated = Vec::with_capacity(data.len() - 2);
        for (i, &b) in data[2..].iter().enumerate() {
            deflated.push(b ^ self.mask[(rot + i) % MASK_SIZE]);
        }
        let mut decoder = DeflateDecoder::new(&deflated[..]);
        let mut out = String::new();
        decoder
            .read_to_string(&mut out)
            .map_err(|e| SourceError::ParseMismatch(format!("Comix inflate failed: {e}")))?;
        Ok(out)
    }
}

fn canonical(url: &Url) -> String {
    let raw_path = url.path();
    let path = raw_path.strip_prefix("/api/v1").unwrap_or(raw_path);
    let mut indexes: HashMap<String, usize> = HashMap::new();
    let mut params: Vec<(String, String, usize, String)> = Vec::new();
    for (name_cow, value_cow) in url.query_pairs() {
        let name = name_cow.as_ref();
        if name == "_" {
            continue;
        }
        let value = value_cow.as_ref();
        let base = name.split('[').next().unwrap_or(name).to_string();
        if name.ends_with("[]") {
            let idx = *indexes
                .entry(base.clone())
                .and_modify(|v| *v += 1)
                .or_insert(0);
            let text = format!("{base}[{idx}]={value}");
            params.push((base, String::new(), idx, text));
        } else {
            let nested = name[base.len()..].to_string();
            let text = format!("{name}={value}");
            params.push((base, nested, 0, text));
        }
    }
    params.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
    if params.is_empty() {
        path.to_string()
    } else {
        let joined: Vec<&str> = params.iter().map(|p| p.3.as_str()).collect();
        format!("{path}?{}", joined.join("&"))
    }
}

fn compress(iv: &[u32; 8], message: &[u8]) -> [u8; 32] {
    let blocks = (message.len() + 8) / 64 + 1;
    let mut padded = vec![0u8; blocks * 64];
    padded[..message.len()].copy_from_slice(message);
    padded[message.len()] = 0x80;
    let bit_len = (message.len() as u64 + 64) * 8;
    padded[blocks * 64 - 8..].copy_from_slice(&bit_len.to_be_bytes());

    let mut h = *iv;
    let mut w = [0u32; 64];
    for block in 0..blocks {
        let off = block * 64;
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                padded[off + i * 4],
                padded[off + i * 4 + 1],
                padded[off + i * 4 + 2],
                padded[off + i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh] = h;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }

    let mut out = [0u8; 32];
    for i in 0..8 {
        out[i * 4..i * 4 + 4].copy_from_slice(&h[i].to_be_bytes());
    }
    out
}

struct CachedKey {
    host: String,
    key: SiteKey,
    fetched_at: Instant,
}

static KEY_CACHE: OnceLock<Mutex<Option<CachedKey>>> = OnceLock::new();

fn key_cache() -> &'static Mutex<Option<CachedKey>> {
    KEY_CACHE.get_or_init(|| Mutex::new(None))
}

async fn invalidate_key() {
    let mut guard = key_cache().lock().await;
    *guard = None;
}

fn eval_secure_js(base_url: &str, host: &str, secure_js: &str) -> Result<SiteKey> {
    let export_re = Regex::new(r"(?s)export\s*\{[^}]*\}\s*;?\s*$").unwrap();
    let stripped = export_re.replace(secure_js, "");

    let base_json = serde_json::to_string(base_url).unwrap_or_else(|_| "\"https://comix.li\"".into());
    let host_json = serde_json::to_string(host).unwrap_or_else(|_| "\"comix.li\"".into());

    let preamble = format!(
        r#"
var window = globalThis;
var self = globalThis;
var navigator = {{ userAgent: "Mozilla/5.0", appCodeName: "Mozilla", platform: "Linux x86_64", language: "en-US", languages: ["en-US"] }};
var location = {{ href: {base_json} + "/", origin: {base_json}, host: {host_json}, hostname: {host_json}, protocol: "https:", pathname: "/", search: "", hash: "" }};
var document = {{
  cookie: "",
  referrer: {base_json} + "/",
  location: location,
  documentElement: {{ style: {{}}, dataset: {{}} }},
  head: {{ appendChild: function(){{}} }},
  body: {{ appendChild: function(){{}} }},
  createElement: function(t) {{ return {{ tagName: String(t).toUpperCase(), style: {{}}, setAttribute: function(){{}}, getAttribute: function(){{ return null; }}, appendChild: function(){{}}, addEventListener: function(){{}} }}; }},
  querySelector: function() {{ return null; }},
  querySelectorAll: function() {{ return []; }},
  getElementsByTagName: function() {{ return []; }},
  addEventListener: function(){{}},
  removeEventListener: function(){{}}
}};
var screen = {{ width: 1920, height: 1080, colorDepth: 24 }};
var performance = {{ now: function() {{ return Date.now(); }} }};
var localStorage = {{ getItem: function(){{ return null; }}, setItem: function(){{}}, removeItem: function(){{}} }};
var setTimeout = function() {{ return 0; }};
var clearTimeout = function() {{}};
var setInterval = function() {{ return 0; }};
var clearInterval = function() {{}};
var console = {{ log: function(){{}}, warn: function(){{}}, error: function(){{}} }};
"#
    );

    let find_key = r#"
(() => {
  for (const name of Object.getOwnPropertyNames(globalThis)) {
    let holder;
    try { holder = globalThis[name]; } catch (e) { continue; }
    if (!holder || typeof holder !== 'object') continue;
    const proto = Object.getPrototypeOf(holder);
    if (proto !== null && proto !== Object.prototype) continue;
    for (const key of Object.getOwnPropertyNames(holder)) {
      let value;
      try { value = holder[key]; } catch (e) { continue; }
      if (!value || typeof value !== 'object' || typeof value.kid !== 'string' || typeof value.material !== 'function') continue;
      const material = value.material();
      if (material && material.length === 1088) {
        return value.kid + ',' + Array.from(material).join(',');
      }
    }
  }
  return "";
})()
"#;

    let rt = Runtime::new()
        .map_err(|e| SourceError::ParseMismatch(format!("Comix QuickJS init failed: {e}")))?;
    let ctx = Context::full(&rt)
        .map_err(|e| SourceError::ParseMismatch(format!("Comix QuickJS ctx failed: {e}")))?;
    let raw: String = ctx
        .with(|ctx| -> rquickjs::Result<String> {
            ctx.eval::<(), _>(preamble)?;
            ctx.eval::<(), _>(stripped.as_ref())?;
            ctx.eval::<String, _>(find_key)
        })
        .map_err(|e| SourceError::ParseMismatch(format!("Comix QuickJS eval failed: {e}")))?;

    if raw.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Comix secure key not found in JS runtime".into(),
        ));
    }
    let mut parts = raw.split(',');
    let kid = parts
        .next()
        .ok_or_else(|| SourceError::ParseMismatch("Comix missing kid".into()))?
        .to_string();
    let material: Vec<u8> = parts
        .map(|s| s.trim().parse::<u8>())
        .collect::<std::result::Result<Vec<u8>, _>>()
        .map_err(|e| SourceError::ParseMismatch(format!("Comix invalid material byte: {e}")))?;
    SiteKey::from_material(kid, &material)
}

async fn get_site_key(http: &HttpClient, cfg: &SourceConfig) -> Result<SiteKey> {
    let b = cfg.base_url.trim_end_matches('/');
    let home_url = Url::parse(b)
        .map_err(|e| SourceError::ParseMismatch(format!("Invalid Comix base_url {b}: {e}")))?;
    let host = home_url.host_str().unwrap_or("comix.li").to_string();

    {
        let guard = key_cache().lock().await;
        if let Some(cached) = guard.as_ref() {
            if cached.host == host && cached.fetched_at.elapsed() < Duration::from_secs(300) {
                return Ok(cached.key.clone());
            }
        }
    }

    let html = http.get_text(b, &cfg.headers, None).await?;
    let main_src = {
        let doc = Html::parse_document(&html);
        let sel = Selector::parse("script[src*='/dist/main-']").unwrap();
        doc.select(&sel)
            .next()
            .and_then(|el| el.value().attr("src"))
            .map(|s| s.to_string())
            .ok_or_else(|| {
                SourceError::ParseMismatch("Comix missing /dist/main- script tag".into())
            })?
    };
    let main_url = home_url
        .join(&main_src)
        .map_err(|e| SourceError::ParseMismatch(format!("Invalid main.js url: {e}")))?;
    let main_js = http.get_text(main_url.as_str(), &cfg.headers, Some(b)).await?;

    let secure_re = Regex::new(r"\./(secure-[\w-]+\.js)").unwrap();
    let secure_rel = secure_re
        .captures(&main_js)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .ok_or_else(|| SourceError::ParseMismatch("Comix missing secure-*.js import".into()))?;
    let secure_url = main_url
        .join(&secure_rel)
        .map_err(|e| SourceError::ParseMismatch(format!("Invalid secure.js url: {e}")))?;
    let secure_js = http
        .get_text(secure_url.as_str(), &cfg.headers, Some(b))
        .await?;

    let key = eval_secure_js(b, &host, &secure_js)?;
    let mut guard = key_cache().lock().await;
    *guard = Some(CachedKey {
        host,
        key: key.clone(),
        fetched_at: Instant::now(),
    });
    Ok(key)
}

async fn api_get(
    http: &HttpClient,
    cfg: &SourceConfig,
    path_and_query: &str,
    referer: &str,
) -> Result<Value> {
    let b = cfg.base_url.trim_end_matches('/');
    for attempt in 0..2 {
        let key = get_site_key(http, cfg).await?;
        let raw_url = format!("{b}{path_and_query}");
        let parsed = Url::parse(&raw_url)
            .map_err(|e| SourceError::ParseMismatch(format!("Invalid Comix API url: {e}")))?;
        let sig = key.sign(&parsed);
        let sep = if raw_url.contains('?') { '&' } else { '?' };
        let signed_url = format!("{raw_url}{sep}_={sig}");

        let mut hdrs = cfg.headers.clone();
        hdrs.insert("Accept".into(), "application/json".into());
        hdrs.insert("X-Requested-With".into(), "XMLHttpRequest".into());
        hdrs.insert("X-Rt".into(), "0".into());

        let (bytes, x_enc) = match http
            .get_bytes_and_header(&signed_url, &hdrs, Some(referer), "x-enc")
            .await
        {
            Ok(v) => v,
            Err(SourceError::HttpStatus { status: 403 | 503, .. }) => {
                return Err(SourceError::HttpStatus {
                    status: 403,
                    url: format!("{b}/@waf/challenge"),
                    cloudflare: true,
                });
            }
            Err(e) => return Err(e),
        };
        let text = if x_enc.as_deref() == Some("3") {
            key.decrypt(&bytes)?
        } else {
            String::from_utf8_lossy(&bytes).into_owned()
        };
        let json: Value = serde_json::from_str(&text).map_err(|e| {
            let preview: String = text.chars().take(120).collect();
            SourceError::ParseMismatch(format!("Comix JSON decode error: {e} ({preview})"))
        })?;

        if let Some(code) = json.get("code").and_then(|v| v.as_str()) {
            if (code == "key_retired" || code == "invalid_token") && attempt == 0 {
                invalidate_key().await;
                continue;
            }
            return Err(SourceError::ParseMismatch(format!("Comix API error: {code}")));
        }
        return Ok(json);
    }
    Err(SourceError::ParseMismatch("Comix API retry exhausted".into()))
}

fn abs_url(base: &str, u: &str) -> String {
    if u.starts_with("http://") || u.starts_with("https://") {
        u.to_string()
    } else if u.starts_with('/') {
        format!("{base}{u}")
    } else {
        format!("{base}/{u}")
    }
}

fn extract_manga_id(url: &str) -> &str {
    let s = url.split("://").nth(1).map(|rest| {
        rest.find('/').map(|i| &rest[i..]).unwrap_or("")
    }).unwrap_or(url);
    let s = s.trim_start_matches('/');
    let s = s.strip_prefix("title/").unwrap_or(s);
    let s = s.split('?').next().unwrap_or(s);
    let s = s.split('/').next().unwrap_or(s);
    s.split('-').next().unwrap_or(s)
}

fn parse_manga_list(base: &str, json: &Value) -> Result<Vec<Manga>> {
    let items = json
        .get("result")
        .and_then(|r| r.get("items"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Comix missing result.items".into()))?;
    let out = items
        .iter()
        .filter_map(|m| {
            let title = m.get("title")?.as_str()?.trim().to_string();
            let raw_url = m.get("url")?.as_str()?.to_string();
            let full_url = abs_url(base, &raw_url);
            let id = extract_manga_id(&raw_url).to_string();
            let cover_url = m
                .get("poster")
                .and_then(|p| p.get("large").or_else(|| p.get("medium")))
                .and_then(|v| v.as_str())
                .map(|u| abs_url(base, u));
            Some(Manga {
                id,
                title,
                url: full_url,
                cover_url,
                author: None,
                description: None,
                genres: vec![],
                status: None,
            })
        })
        .collect();
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let b = cfg.base_url.trim_end_matches('/');
    let referer = format!("{b}/browse");
    let path = format!("/api/v1/manga?order[score]=desc&page={page}&limit=28");
    let json = api_get(http, cfg, &path, &referer).await?;
    let out = parse_manga_list(b, &json)?;
    if out.is_empty() && page == 1 {
        return Err(SourceError::ParseMismatch(
            "Comix popular returned 0 items".into(),
        ));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let b = cfg.base_url.trim_end_matches('/');
    let referer = format!("{b}/browse");
    let path = if query.trim().is_empty() {
        format!("/api/v1/manga?order[chapter_updated_at]=desc&page={page}&limit=28")
    } else {
        let enc: String = url::form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
        format!("/api/v1/manga?keyword={enc}&page={page}&limit=28")
    };
    let json = api_get(http, cfg, &path, &referer).await?;
    parse_manga_list(b, &json)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let b = cfg.base_url.trim_end_matches('/');
    let id = extract_manga_id(url);
    let referer = abs_url(b, url);
    let path = format!("/api/v1/manga/{id}");
    let json = api_get(http, cfg, &path, &referer).await?;
    let m = json
        .get("result")
        .ok_or_else(|| SourceError::ParseMismatch("Comix details missing result".into()))?;
    let title = m
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    let cover_url = m
        .get("poster")
        .and_then(|p| p.get("large").or_else(|| p.get("medium")))
        .and_then(|v| v.as_str())
        .map(|u| abs_url(b, u));
    let description = m
        .get("synopsis")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let author = m
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|x| x.get("title").and_then(|t| t.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty());
    let mut genres = Vec::new();
    for key in ["genres", "tags", "demographics", "formats"] {
        if let Some(arr) = m.get(key).and_then(|v| v.as_array()) {
            for g in arr {
                if let Some(t) = g.get("title").and_then(|v| v.as_str()) {
                    let s = t.trim().to_string();
                    if !s.is_empty() && !genres.contains(&s) {
                        genres.push(s);
                    }
                }
            }
        }
    }
    let status = m
        .get("status")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let full_url = m
        .get("url")
        .and_then(|v| v.as_str())
        .map(|u| abs_url(b, u))
        .unwrap_or_else(|| referer);

    Ok(Manga {
        id: id.to_string(),
        title,
        url: full_url,
        cover_url,
        author,
        description,
        genres,
        status,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let b = cfg.base_url.trim_end_matches('/');
    let id = extract_manga_id(url);
    let referer = abs_url(b, url);
    let mut out = Vec::new();
    let mut seen_cids = std::collections::HashSet::new();
    let mut page = 1u32;

    loop {
        if page > 1 {
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
        let path = format!("/api/v1/manga/{id}/chapters?page={page}&limit=100&order[number]=desc&v=0&w=0");
        let json = match api_get(http, cfg, &path, &referer).await {
            Ok(j) => j,
            Err(_) if page > 1 => {
                tokio::time::sleep(Duration::from_millis(1500)).await;
                match api_get(http, cfg, &path, &referer).await {
                    Ok(j) => j,
                    Err(_) if !out.is_empty() => break,
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        };
        let res = json
            .get("result")
            .ok_or_else(|| SourceError::ParseMismatch("Comix chapters missing result".into()))?;
        let items = res
            .get("items")
            .and_then(|v| v.as_array())
            .ok_or_else(|| SourceError::ParseMismatch("Comix chapters missing items".into()))?;
        if items.is_empty() {
            break;
        }
        let prev_len = out.len();
        for c in items {
            let cid = c
                .get("id")
                .and_then(|v| v.as_i64().map(|n| n.to_string()).or_else(|| v.as_str().map(|s| s.to_string())))
                .unwrap_or_default();
            if cid.is_empty() || !seen_cids.insert(cid.clone()) {
                continue;
            }
            let num = c.get("number").and_then(|v| v.as_f64()).map(|n| n as f32);
            let cname = c.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
            let vol = c.get("volume").and_then(|v| v.as_i64()).unwrap_or(0);
            let mut label = String::new();
            if vol > 0 {
                label.push_str(&format!("Vol. {vol} "));
            }
            if let Some(n) = num {
                if (n - n.round()).abs() < 1e-4 {
                    label.push_str(&format!("Ch. {}", n as i64));
                } else {
                    label.push_str(&format!("Ch. {n}"));
                }
            }
            if !cname.is_empty() {
                if !label.is_empty() {
                    label.push_str(" - ");
                }
                label.push_str(cname);
            }
            if label.is_empty() {
                label = format!("Chapter {cid}");
            }
            let date_upload = c
                .get("createdAtFormatted")
                .or_else(|| c.get("created_at"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            let ch_url = format!("{b}/api/v1/chapters/{cid}");
            out.push(Chapter {
                id: cid,
                name: label,
                url: ch_url,
                number: num,
                date_upload,
            });
        }

        let last_page = res
            .get("pagination")
            .and_then(|p| p.get("last_page"))
            .and_then(|v| v.as_u64())
            .map(|lp| lp as u32);
        let done = match last_page {
            Some(lp) => page >= lp,
            None => items.len() < 100 || out.len() == prev_len,
        };
        if done || page >= 50 {
            break;
        }
        page += 1;
    }

    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = cfg.base_url.trim_end_matches('/');
    let clean = url.split('?').next().unwrap_or(url).trim_end_matches('/');
    let cid = clean.rsplit('/').next().unwrap_or(clean);
    let referer = format!("{b}/");
    let path = format!("/api/v1/chapters/{cid}?v=0&w=0");
    let json = api_get(http, cfg, &path, &referer).await?;
    let items = json
        .get("result")
        .and_then(|r| r.get("pages"))
        .and_then(|p| p.get("items"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Comix pages missing result.pages.items".into()))?;
    let out: Vec<Page> = items
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| {
            let img = p
                .get("url")
                .or_else(|| p.get("alt"))
                .and_then(|v| v.as_str())?
                .to_string();
            Some(Page {
                index: idx,
                image_url: abs_url(b, &img),
                referer: Some(referer.clone()),
                headers: HashMap::new(),
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("Comix returned 0 pages".into()));
    }
    Ok(out)
}
