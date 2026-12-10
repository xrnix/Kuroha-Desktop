use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use std::collections::HashMap;
use std::sync::OnceLock;
use tokio::sync::Mutex;

/// Process-wide access-token cache keyed by service language.
fn token_cache() -> &'static Mutex<HashMap<String, String>> {
    static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn api_base(cfg: &SourceConfig) -> String {
    let host = cfg
        .base_url
        .split("://")
        .nth(1)
        .unwrap_or(&cfg.base_url)
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();
    if host.starts_with("api.") {
        format!("https://{host}/api")
    } else {
        format!("https://api.{host}/api")
    }
}

fn service_lang(cfg: &SourceConfig) -> String {
    let lang = cfg.lang.replace('_', "-");
    const SUPPORTED: &[&str] = &[
        "de", "en", "es", "fr", "hi", "id", "it", "ja", "ko-KR", "pt-BR", "ru", "th", "vi", "zh-CN",
    ];
    if SUPPORTED.contains(&lang.as_str()) {
        lang
    } else {
        "en".to_string()
    }
}

fn headers(cfg: &SourceConfig, token: &str) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert(
        "Accept-Language".into(),
        "de-DE,de;q=0.9,en-US;q=0.8,en;q=0.7".into(),
    );
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    if !token.is_empty() {
        h.insert("Access-Token".into(), token.to_string());
    }
    h
}

async fn fetch_token(http: &HttpClient, cfg: &SourceConfig) -> Result<String> {
    let lang = service_lang(cfg);
    if let Some(t) = token_cache().lock().await.get(&lang) {
        return Ok(t.clone());
    }
    let url = format!("{}/register?service_language={}", api_base(cfg), lang);
    let h = headers(cfg, "");
    let body = http
        .post_form_bytes(&url, &[], &h, Some(&cfg.base_url))
        .await?;
    let bytes = body;
    let token = pb_bytes(&bytes, 170)
        .and_then(|outer| pb_str(outer, 1))
        .map(|s| s.to_string())
        .ok_or_else(|| SourceError::ParseMismatch("MangaMillion register returned no token".into()))?;
    token_cache().lock().await.insert(lang, token.clone());
    Ok(token)
}

async fn api_get(http: &HttpClient, cfg: &SourceConfig, path: &str) -> Result<Vec<u8>> {
    let lang = service_lang(cfg);
    let token = fetch_token(http, cfg).await?;
    let url = format!("{}{}", api_base(cfg), path);
    match http.get_bytes(&url, &headers(cfg, &token), Some(&cfg.base_url)).await {
        Ok(b) => Ok(b),
        Err(SourceError::HttpStatus { status: 403, .. }) => {
            token_cache().lock().await.remove(&lang);
            let fresh = fetch_token(http, cfg).await?;
            http.get_bytes(&url, &headers(cfg, &fresh), Some(&cfg.base_url)).await
        }
        Err(e) => Err(e),
    }
}

fn page_query(cfg: &SourceConfig) -> String {
    format!(
        "service_language={}&avif_enable=true",
        service_lang(cfg)
    )
}

// ---- Minimal protobuf wire decoder ----

enum PbVal<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed32,
    Fixed64,
}

struct Pb<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Pb<'a> {
    fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    fn varint(&mut self) -> Option<u64> {
        let mut out = 0u64;
        let mut shift = 0;
        loop {
            let b = *self.buf.get(self.pos)?;
            self.pos += 1;
            out |= ((b & 0x7f) as u64) << shift;
            if b & 0x80 == 0 {
                return Some(out);
            }
            shift += 7;
            if shift >= 64 {
                return None;
            }
        }
    }

    fn next(&mut self) -> Option<(u32, PbVal<'a>)> {
        if self.pos >= self.buf.len() {
            return None;
        }
        let key = self.varint()?;
        let field = (key >> 3) as u32;
        let wire = (key & 7) as u8;
        let val = match wire {
            0 => PbVal::Varint(self.varint()?),
            1 => {
                if self.pos + 8 > self.buf.len() {
                    return None;
                }
                self.pos += 8;
                PbVal::Fixed64
            }
            2 => {
                let len = self.varint()? as usize;
                if self.pos + len > self.buf.len() {
                    return None;
                }
                let s = &self.buf[self.pos..self.pos + len];
                self.pos += len;
                PbVal::Bytes(s)
            }
            5 => {
                if self.pos + 4 > self.buf.len() {
                    return None;
                }
                self.pos += 4;
                PbVal::Fixed32
            }
            _ => return None,
        };
        Some((field, val))
    }
}

fn pb_all<'a>(buf: &'a [u8], num: u32) -> Vec<PbVal<'a>> {
    let mut out = Vec::new();
    let mut p = Pb::new(buf);
    while let Some((f, v)) = p.next() {
        if f == num {
            out.push(v);
        }
    }
    out
}

fn pb_first<'a>(buf: &'a [u8], num: u32) -> Option<PbVal<'a>> {
    pb_all(buf, num).into_iter().next()
}

fn pb_bytes<'a>(buf: &'a [u8], num: u32) -> Option<&'a [u8]> {
    match pb_first(buf, num) {
        Some(PbVal::Bytes(b)) => Some(b),
        _ => None,
    }
}

fn pb_str(buf: &[u8], num: u32) -> Option<String> {
    pb_bytes(buf, num).map(|b| String::from_utf8_lossy(b).to_string())
}

fn pb_var(buf: &[u8], num: u32) -> Option<u64> {
    match pb_first(buf, num) {
        Some(PbVal::Varint(v)) => Some(v),
        _ => None,
    }
}

// ---- Domain mapping ----

struct Series {
    id: i64,
    title: String,
    cover: Option<String>,
    views: u64,
    upload: u64,
    langs: Vec<String>,
}

fn parse_series_list(buf: &[u8]) -> Vec<Series> {
    let mut out = Vec::new();
    for item in pb_all(buf, 1) {
        let PbVal::Bytes(list) = item else { continue };
        let Some(s) = pb_bytes(list, 1) else { continue };
        let langs = pb_all(list, 2)
            .into_iter()
            .filter_map(|v| match v {
                PbVal::Bytes(b) => Some(String::from_utf8_lossy(b).to_string()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let Some(id) = pb_var(s, 1) else { continue };
        let Some(title) = pb_str(s, 3) else { continue };
        out.push(Series {
            id: id as i64,
            title,
            cover: pb_str(s, 2),
            views: pb_var(s, 7).unwrap_or(0),
            upload: pb_var(s, 9).unwrap_or(0),
            langs,
        });
    }
    out
}

fn series_to_manga(s: Series) -> Manga {
    Manga {
        id: s.id.to_string(),
        title: s.title,
        url: s.id.to_string(),
        cover_url: s.cover,
        author: None,
        description: None,
        genres: Vec::new(),
        status: None,
    }
}

fn filter_lang(series: Vec<Series>, lang: &str) -> Vec<Series> {
    let filtered: Vec<Series> = series
        .iter()
        .filter(|s| s.langs.iter().any(|l| l == lang))
        .cloned()
        .collect();
    if filtered.is_empty() {
        series
    } else {
        filtered
    }
}

impl Clone for Series {
    fn clone(&self) -> Self {
        Self {
            id: self.id,
            title: self.title.clone(),
            cover: self.cover.clone(),
            views: self.views,
            upload: self.upload,
            langs: self.langs.clone(),
        }
    }
}

pub async fn popular(
    http: &HttpClient,
    cfg: &SourceConfig,
    page: u32,
) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let path = format!("/manga_list?{}", page_query(cfg));
    let bytes = api_get(http, cfg, &path).await?;
    let all = pb_bytes(&bytes, 22)
        .ok_or_else(|| SourceError::ParseMismatch("MangaMillion manga_list: no series field".into()))?;
    let mut series = filter_lang(parse_series_list(all), &cfg.lang.replace('_', "-"));
    series.sort_by(|a, b| b.views.cmp(&a.views));
    Ok(series.into_iter().map(series_to_manga).collect())
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let _ = page;
    let mut path = format!(
        "/search?{}&translated_language={}",
        page_query(cfg),
        urlencode(&cfg.lang.replace('_', "-"))
    );
    if !query.is_empty() {
        path.push_str(&format!("&text={}", urlencode(query)));
    }
    let bytes = api_get(http, cfg, &path).await?;
    let all = pb_bytes(&bytes, 20)
        .ok_or_else(|| SourceError::ParseMismatch("MangaMillion search: no series field".into()))?;
    let series = filter_lang(parse_series_list(all), &cfg.lang.replace('_', "-"));
    Ok(series.into_iter().map(series_to_manga).collect())
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let id = manga_id(url)?;
    let path = format!(
        "/title_detail?{}&original_title_id={}",
        page_query(cfg),
        id
    );
    let bytes = api_get(http, cfg, &path).await?;
    let entry = pb_bytes(&bytes, 50)
        .ok_or_else(|| SourceError::ParseMismatch("MangaMillion title_detail: no entry".into()))?;
    let d = pb_bytes(entry, 1)
        .ok_or_else(|| SourceError::ParseMismatch("MangaMillion title_detail: no details".into()))?;
    let genres = pb_all(d, 4)
        .into_iter()
        .filter_map(|v| match v {
            PbVal::Bytes(b) => pb_str(b, 2),
            _ => None,
        })
        .collect::<Vec<_>>();
    Ok(Manga {
        id: id.clone(),
        title: pb_str(d, 2).unwrap_or_else(|| format!("Manga {id}")),
        url: id,
        cover_url: pb_str(d, 1),
        author: pb_str(d, 3),
        description: pb_str(d, 7),
        genres,
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let id = manga_id(url)?;
    let path = format!(
        "/chapter_list?{}&original_title_id={}&translated_language={}",
        page_query(cfg),
        id,
        urlencode(&cfg.lang.replace('_', "-"))
    );
    let bytes = api_get(http, cfg, &path).await?;
    let entry = pb_bytes(&bytes, 60)
        .ok_or_else(|| SourceError::ParseMismatch("MangaMillion chapter_list: no entry".into()))?;
    let mut out: Vec<Chapter> = Vec::new();
    for group in pb_all(entry, 2) {
        let PbVal::Bytes(g) = group else { continue };
        for ch in pb_all(g, 2) {
            let PbVal::Bytes(c) = ch else { continue };
            let Some(ch_id) = pb_var(c, 3) else { continue };
            let name = pb_str(c, 2).unwrap_or_else(|| format!("Chapter {ch_id}"));
            let number = pb_str(c, 1).and_then(|n| chapter_number(&n));
            out.push(Chapter {
                id: ch_id.to_string(),
                name,
                url: ch_id.to_string(),
                number,
                date_upload: None,
            });
        }
    }
    for i in 0..out.len() {
        if out[i].number.is_none() {
            out[i].number = if i > 0 {
                out[i - 1].number.map(|n| n + 0.01)
            } else if out.len() > 1 {
                out[1].number.map(|n| n - 0.01)
            } else {
                Some(0.0)
            };
        }
    }
    out.reverse();
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let id = url
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(url);
    let path = format!(
        "/viewer?{}&translated_chapter_id={}&quality=middle",
        page_query(cfg),
        urlencode(id)
    );
    let bytes = api_get(http, cfg, &path).await?;
    let viewer = pb_bytes(&bytes, 70)
        .ok_or_else(|| SourceError::ParseMismatch("MangaMillion viewer: no viewer field".into()))?;
    let key = pb_str(viewer, 7).unwrap_or_default();
    let iv = pb_str(viewer, 8).unwrap_or_default();
    let mut out = Vec::new();
    for (i, item) in pb_all(viewer, 1).into_iter().enumerate() {
        let PbVal::Bytes(p) = item else { continue };
        if let Some(img) = pb_str(p, 1) {
            let image_url = if key.is_empty() || iv.is_empty() {
                img
            } else {
                format!("{img}#{key}:{iv}")
            };
            out.push(Page {
                index: i,
                image_url,
                referer: Some(url.to_string()),
                headers: HashMap::new(),
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "MangaMillion viewer returned 0 pages".into(),
        ));
    }
    Ok(out)
}

fn manga_id(url: &str) -> Result<String> {
    let id = url
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(url);
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_digit()) {
        return Err(SourceError::Config(format!(
            "MangaMillion expected numeric id in {url}"
        )));
    }
    Ok(id.to_string())
}

fn chapter_number(raw: &str) -> Option<f32> {
    if !raw.starts_with('#') {
        return None;
    }
    let n = raw.trim_start_matches('#');
    if let Some((a, _)) = n.split_once(',') {
        return a.parse::<f32>().ok();
    }
    if let Some((a, b)) = n.split_once('-') {
        if b.len() >= 3 {
            return a.parse::<f32>().ok();
        }
        return format!("{a}.{b}").parse::<f32>().ok();
    }
    n.parse::<f32>().ok()
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
