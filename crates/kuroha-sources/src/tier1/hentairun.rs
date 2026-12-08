use std::collections::HashMap;

use regex::Regex;
use scraper::{Html, Selector};

use crate::error::{Result, SourceError};
use crate::html::{clean_text, extract_image_attr, meta_title};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn site_lang(cfg: &SourceConfig) -> Option<&'static str> {
    match cfg.lang.as_str() {
        "en" => Some("english"),
        "ja" => Some("japanese"),
        "es" => Some("spanish"),
        "fr" => Some("french"),
        "ko" => Some("korean"),
        "de" => Some("german"),
        "ru" => Some("russian"),
        _ => None,
    }
}

fn list_url(cfg: &SourceConfig, query: &str, page: u32, sort: &str) -> String {
    let mut url = format!(
        "{}/search/?sort={}",
        cfg.base_url.trim_end_matches('/'),
        sort
    );
    let q = query.trim().to_lowercase();
    if !q.is_empty() {
        url.push_str("&q=");
        url.push_str(&urlencode(&q));
    }
    if let Some(lang) = site_lang(cfg) {
        url.push_str("&langs=");
        url.push_str(lang);
    }
    if page > 1 {
        url.push_str(&format!("&page={page}"));
    }
    url
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn parse_list(html: &str, base: &str, attrs: &[String]) -> Vec<Manga> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("a[aria-label][href^='/gallery/']").unwrap();
    let img_sel = Selector::parse("img").unwrap();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for a in doc.select(&sel) {
        let href = a.value().attr("href").unwrap_or("").to_string();
        if href.is_empty() || !seen.insert(href.clone()) {
            continue;
        }
        let raw_title = a.value().attr("aria-label").unwrap_or("").to_string();
        let title = clean_text(&raw_title.replace("&amp;", "&").replace("&#039;", "'"));
        if title.len() < 2 {
            continue;
        }
        let cover = a
            .select(&img_sel)
            .next()
            .and_then(|i| extract_image_attr(i, attrs, base))
            .and_then(|u| crate::html::resolve_url(base, &u))
            .or_else(|| {
                a.value()
                    .attr("data-src")
                    .and_then(|u| crate::html::resolve_url(base, u))
            });
        out.push(Manga {
            id: href.trim_matches('/').replace('/', "_"),
            title,
            url: href,
            cover_url: cover,
            author: None,
            description: None,
            genres: Vec::new(),
            status: Some("completed".into()),
        });
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = list_url(cfg, "", page, "popular");
    let html = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_list(&html, &cfg.base_url, &cfg.image_attrs);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "HentaiRun list matched 0 items at {url}"
        )));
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
    let url = list_url(cfg, query, page, "latest");
    let html = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_list(&html, &cfg.base_url, &cfg.image_attrs);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "HentaiRun search matched 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let abs = crate::html::resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let h1 = Selector::parse("h1").unwrap();
    let cover_sel = Selector::parse("a[href^='/view/'] img, meta[property='og:image']").unwrap();
    let title = doc
        .select(&h1)
        .next()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty())
        .or_else(|| meta_title(&doc))
        .ok_or_else(|| SourceError::ParseMismatch("HentaiRun details missing title".into()))?;
    let cover = doc
        .select(&cover_sel)
        .next()
        .and_then(|e| {
            if e.value().name() == "meta" {
                e.value().attr("content").map(|s| s.to_string())
            } else {
                extract_image_attr(e, &cfg.image_attrs, &cfg.base_url)
            }
        })
        .and_then(|u| crate::html::resolve_url(&cfg.base_url, &u));
    let id = url
        .split("/gallery/")
        .nth(1)
        .unwrap_or(url)
        .trim_matches('/')
        .to_string();
    Ok(Manga {
        id,
        title,
        url: url.to_string(),
        cover_url: cover,
        author: None,
        description: None,
        genres: Vec::new(),
        status: Some("completed".into()),
    })
}

pub async fn chapters(_http: &HttpClient, _cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let id = url
        .split("/gallery/")
        .nth(1)
        .unwrap_or(url)
        .trim_matches('/')
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();
    if id.is_empty() {
        return Err(SourceError::ParseMismatch(
            "HentaiRun chapter: bad gallery url".into(),
        ));
    }
    Ok(vec![Chapter {
        id: id.clone(),
        name: "Chapter".into(),
        url: format!("/view/{id}/1/"),
        number: Some(1.0),
        date_upload: None,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let abs = crate::html::resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let unescaped = html.replace("\\\"", "\"").replace("\\/", "/");

    let gid_re = Regex::new(r#""galleryId"\s*:\s*"([^"]+)""#).unwrap();
    let dir_re = Regex::new(r#""imgDir"\s*:\s*"([^"]+)""#).unwrap();
    let srv_re = Regex::new(r#""server"\s*:\s*(\d+)"#).unwrap();
    let page_re = Regex::new(r#""page"\s*:\s*(\d+)\s*,\s*"ext"\s*:\s*"([a-zA-Z0-9]+)""#).unwrap();

    let gid = gid_re
        .captures(&unescaped)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .ok_or_else(|| SourceError::ParseMismatch("HentaiRun reader missing galleryId".into()))?;
    let dir = dir_re
        .captures(&unescaped)
        .and_then(|c| c.get(1))
        .map(|m| m.as_str().to_string())
        .ok_or_else(|| SourceError::ParseMismatch("HentaiRun reader missing imgDir".into()))?;
    let server = srv_re
        .captures(&unescaped)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<u32>().ok())
        .ok_or_else(|| SourceError::ParseMismatch("HentaiRun reader missing server".into()))?;

    // Restrict to the pages array that follows the galleryId to avoid unrelated lists.
    let start = unescaped.find(&format!("\"galleryId\":\"{gid}\"")).unwrap_or(0);
    let end = unescaped[start..]
        .find("\"imgDir\"")
        .map(|i| start + i)
        .unwrap_or(unescaped.len());
    let slice = &unescaped[start..end];

    let host = url_host(&cfg.base_url);
    let mut out = Vec::new();
    for c in page_re.captures_iter(slice) {
        let n = c.get(1).map(|m| m.as_str()).unwrap_or("1");
        let ext = c.get(2).map(|m| m.as_str()).unwrap_or("jpg");
        out.push(Page {
            index: out.len(),
            image_url: format!("https://m{server}.{host}/{dir}/{gid}/{n}.{ext}"),
            referer: Some(abs.clone()),
            headers: HashMap::new(),
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "HentaiRun reader returned 0 pages".into(),
        ));
    }
    Ok(out)
}

fn url_host(base: &str) -> String {
    base.split("://")
        .nth(1)
        .unwrap_or(base)
        .split('/')
        .next()
        .unwrap_or(base)
        .to_string()
}
