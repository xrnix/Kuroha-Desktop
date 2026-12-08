use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use serde_json::Value;
use std::collections::HashMap;

const API: &str = "https://master.toonspace.io/api";
const PAGE_SIZE: u32 = 24;

fn headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    h.insert("Accept".into(), "application/json, text/plain, */*".into());
    h
}

fn manga_from(v: &Value) -> Option<Manga> {
    let slug = v.get("urlSlug")?.as_str()?.to_string();
    let title = v.get("title")?.as_str()?.to_string();
    let genres = v
        .get("genres")
        .and_then(|g| g.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|g| g.get("type").and_then(|t| t.as_str()).map(|s| s.to_string()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    Some(Manga {
        id: slug.clone(),
        title,
        url: slug,
        cover_url: v
            .pointer("/image/url")
            .and_then(|u| u.as_str())
            .map(|s| s.to_string()),
        author: v.get("author").and_then(|a| a.as_str()).map(|s| s.to_string()),
        description: v
            .get("description")
            .and_then(|d| d.as_str())
            .map(|s| s.to_string()),
        genres,
        status: match v.get("isComplete").and_then(|c| c.as_bool()) {
            Some(true) => Some("completed".into()),
            Some(false) => Some("ongoing".into()),
            None => None,
        },
    })
}

fn toons_url(cfg: &SourceConfig, page: u32, sort: &str, q: Option<&str>) -> String {
    let mut url = format!(
        "{API}/toons?fields%5B0%5D=title&fields%5B1%5D=urlSlug&populate%5Bimage%5D%5Bfields%5D%5B0%5D=url&pagination%5Bpage%5D={page}&pagination%5BpageSize%5D={PAGE_SIZE}&sort%5B0%5D={sort}&locale={}",
        cfg.lang.replace('_', "-")
    );
    if let Some(q) = q {
        if !q.trim().is_empty() {
            url.push_str(&format!("&filters%5Btitle%5D%5B%24containsi%5D={}", urlencode(q.trim())));
        }
    }
    url
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = toons_url(cfg, page, "viewsCount%3Adesc", None);
    let v: Value = http.get_json(&url, &headers(cfg), Some(&cfg.base_url)).await?;
    let out: Vec<Manga> = v
        .get("data")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|x| x.get("episodesCount").and_then(|c| c.as_i64()).unwrap_or(1) != 0)
                .filter_map(manga_from)
                .collect()
        })
        .unwrap_or_default();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ToonSpace list matched 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    q: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let url = toons_url(cfg, page, "viewsCount%3Adesc", Some(q));
    let v: Value = http.get_json(&url, &headers(cfg), Some(&cfg.base_url)).await?;
    let out: Vec<Manga> = v
        .get("data")
        .and_then(|d| d.as_array())
        .map(|arr| {
            arr.iter()
                .filter(|x| x.get("episodesCount").and_then(|c| c.as_i64()).unwrap_or(1) != 0)
                .filter_map(manga_from)
                .collect()
        })
        .unwrap_or_default();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ToonSpace search matched 0 items for {q}"
        )));
    }
    Ok(out)
}

async fn fetch_toon(http: &HttpClient, cfg: &SourceConfig, slug: &str) -> Result<Manga> {
    let url = format!(
        "{API}/toons?filters%5BurlSlug%5D%5B%24eq%5D={}&populate%5Bimage%5D%5Bfields%5D%5B0%5D=url&populate%5Bgenres%5D%5Bfields%5D%5B0%5D=type&locale={}",
        urlencode(slug),
        cfg.lang.replace('_', "-")
    );
    let v: Value = http.get_json(&url, &headers(cfg), Some(&cfg.base_url)).await?;
    v.get("data")
        .and_then(|d| d.as_array())
        .and_then(|arr| arr.first())
        .and_then(manga_from)
        .ok_or_else(|| SourceError::ParseMismatch(format!("ToonSpace details missing for {slug}")))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let slug = url.trim().trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    fetch_toon(http, cfg, slug).await
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let slug = url.trim().trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let mut page = 1u32;
    let mut unlocked = Vec::new();
    let mut locked = Vec::new();
    loop {
        let api = format!(
            "{API}/episodes?filters%5Btoon%5D%5BurlSlug%5D%5B%24eq%5D={}&filters%5Bindex%5D%5B%24gte%5D=0&fields%5B0%5D=index&fields%5B1%5D=title&fields%5B2%5D=releasedAt&populate%5Bpages%5D%5Bfields%5D%5B0%5D=url&sort%5B0%5D=index%3Adesc&pagination%5Bpage%5D={page}&pagination%5BpageSize%5D=100&locale={}",
            urlencode(slug),
            cfg.lang.replace('_', "-")
        );
        let v: Value = http.get_json(&api, &headers(cfg), Some(&cfg.base_url)).await?;
        let data = v.get("data").and_then(|d| d.as_array()).cloned().unwrap_or_default();
        for item in &data {
            let Some(doc) = item.get("documentId").and_then(|x| x.as_str()) else {
                continue;
            };
            let idx = item.get("index").and_then(|x| x.as_i64()).unwrap_or(0);
            let raw_title = item.get("title").and_then(|x| x.as_str()).unwrap_or("");
            let short = raw_title
                .split_once(" - ")
                .map(|(_, rest)| rest)
                .unwrap_or(raw_title)
                .to_string();
            let has_pages = item
                .get("pages")
                .and_then(|p| p.as_array())
                .map(|a| !a.is_empty())
                .unwrap_or(false);
            let name = if has_pages {
                short
            } else {
                format!("🔒 {short}")
            };
            let ch = Chapter {
                id: doc.to_string(),
                name,
                url: doc.to_string(),
                number: Some(idx as f32),
                date_upload: item
                    .get("releasedAt")
                    .and_then(|x| x.as_str())
                    .map(|s| s.to_string()),
            };
            if has_pages {
                unlocked.push(ch);
            } else {
                locked.push(ch);
            }
        }
        let page_count = v
            .pointer("/meta/pagination/pageCount")
            .and_then(|x| x.as_u64())
            .unwrap_or(1);
        if page as u64 >= page_count {
            break;
        }
        page += 1;
        if page > 50 {
            break;
        }
    }
    let out = if unlocked.is_empty() { locked } else { unlocked };
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ToonSpace chapters empty for {slug}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let doc = url.trim().trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let api = format!(
        "{API}/episodes/{}?populate%5Bpages%5D%5Bfields%5D%5B0%5D=url&locale={}",
        urlencode(doc),
        cfg.lang.replace('_', "-")
    );
    let v: Value = http.get_json(&api, &headers(cfg), Some(&cfg.base_url)).await?;
    let arr = v
        .pointer("/data/pages")
        .and_then(|p| p.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for (i, item) in arr.iter().enumerate() {
        if let Some(img) = item.get("url").and_then(|u| u.as_str()) {
            out.push(Page {
                index: i,
                image_url: img.to_string(),
                referer: Some(cfg.base_url.clone()),
                headers: HashMap::new(),
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ToonSpace episode {doc} returned 0 pages (locked?)"
        )));
    }
    Ok(out)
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
