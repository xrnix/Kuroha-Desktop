use crate::error::{Result, SourceError};
use crate::html::resolve_url;
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use serde_json::Value;
use std::collections::HashMap;

fn lang_ids(cfg: &SourceConfig) -> Vec<u32> {
    if cfg.base_url.contains("nhentai.com") {
        return match cfg.lang.as_str() {
            "zh" => vec![1],
            "en" => vec![2],
            "ja" => vec![3],
            "other" => vec![4],
            "ar" => vec![5],
            "jv" => vec![6],
            "bg" => vec![7],
            "cs" => vec![8],
            "uk" => vec![9],
            "sk" => vec![10],
            "eo" => vec![11],
            "mn" => vec![12],
            "la" => vec![13],
            "ceb" => vec![14],
            "tl" => vec![15],
            "tr" => vec![17],
            "sr" => vec![18],
            "el" => vec![19],
            _ => Vec::new(),
        };
    }
    match cfg.lang.as_str() {
        "ja" => vec![3, 29],
        "en" => vec![2, 27],
        "zh" => vec![1, 50],
        "bg" => vec![4],
        "ceb" => vec![5, 44],
        "other" => vec![6],
        "tl" => vec![7, 55],
        "ar" => vec![8, 49],
        "el" => vec![9],
        "sr" => vec![10],
        "jv" => vec![11, 51],
        "uk" => vec![12, 46],
        "tr" => vec![13, 41],
        "fi" => vec![14, 54],
        "la" => vec![15],
        "mn" => vec![16],
        "eo" => vec![17, 47],
        "sk" => vec![18],
        "cs" => vec![19, 52],
        "ko" => vec![30, 39],
        "ru" => vec![31],
        "it" => vec![32],
        "es" => vec![33, 37],
        "pt-BR" => vec![34],
        "th" => vec![35, 40],
        "fr" => vec![36],
        "id" => vec![38],
        "vi" => vec![42],
        "de" => vec![43],
        "pl" => vec![45],
        "hu" => vec![48],
        "nl" => vec![53],
        "hi" => vec![56],
        _ => Vec::new(),
    }
}

fn headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("Accept".into(), "application/json, text/plain, */*".into());
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    h
}

fn list_url(cfg: &SourceConfig, page: u32, query: Option<&str>) -> String {
    let mut url = format!(
        "{}/api/comics?page={}&sort=popularity&order=desc&duration=all",
        cfg.base_url.trim_end_matches('/'),
        page
    );
    if let Some(q) = query {
        url.push_str(&format!("&q={}", urlencode(q)));
    }
    for (i, id) in lang_ids(cfg).iter().enumerate() {
        url.push_str(&format!("&languages[{}]={}", -(i as i32) - 1, id));
    }
    url
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn names(v: Option<&Value>) -> Vec<String> {
    v.and_then(|x| x.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|x| x.get("name").and_then(|n| n.as_str()).map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn manga_from(v: &Value, cfg: &SourceConfig) -> Option<Manga> {
    let slug = v.get("slug")?.as_str()?.to_string();
    let title = v.get("title")?.as_str()?.to_string();
    let cover = v.get("image_url").and_then(|x| x.as_str()).map(|s| {
        if s.starts_with("http") {
            s.to_string()
        } else {
            resolve_url(&cfg.base_url, s).unwrap_or_else(|| s.to_string())
        }
    });
    Some(Manga {
        id: slug.clone(),
        title,
        url: slug,
        cover_url: cover,
        author: None,
        description: None,
        genres: Vec::new(),
        status: None,
    })
}

async fn fetch_list(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Manga>> {
    let body = http
        .get_text(url, &headers(cfg), Some(&format!("{}/", cfg.base_url.trim_end_matches('/'))))
        .await?;
    let root: Value = serde_json::from_str(&body)
        .map_err(|e| SourceError::ParseMismatch(format!("HentaiHand list json: {e}")))?;
    let items = root
        .get("data")
        .and_then(|x| x.as_array())
        .ok_or_else(|| SourceError::ParseMismatch(format!("HentaiHand list matched 0 items at {url}")))?;
    let out: Vec<Manga> = items.iter().filter_map(|x| manga_from(x, cfg)).collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("HentaiHand list matched 0 items at {url}")));
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = list_url(cfg, page, None);
    fetch_list(http, cfg, &url).await
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let url = list_url(cfg, page, Some(query.trim()));
    fetch_list(http, cfg, &url).await
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let slug = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let api = format!("{}/api/comics/{}", cfg.base_url.trim_end_matches('/'), slug);
    let body = http
        .get_text(&api, &headers(cfg), Some(&format!("{}/", cfg.base_url.trim_end_matches('/'))))
        .await?;
    let v: Value = serde_json::from_str(&body)
        .map_err(|e| SourceError::ParseMismatch(format!("HentaiHand details json: {e}")))?;
    let title = v
        .get("title")
        .and_then(|x| x.as_str())
        .unwrap_or(slug)
        .to_string();
    let mut genres = names(v.get("tags"));
    genres.extend(names(v.get("relationships")));
    let status = v.get("status").and_then(|x| x.as_str()).map(|s| match s {
        "complete" | "canceled" => "completed".to_string(),
        "ongoing" | "onhold" => "ongoing".to_string(),
        other => other.to_string(),
    });
    let author = {
        let a = names(v.get("authors"));
        if a.is_empty() {
            names(v.get("artists")).join(", ")
        } else {
            a.join(", ")
        }
    };
    let description = v
        .get("description")
        .and_then(|x| x.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let cover = v.get("image_url").and_then(|x| x.as_str()).map(|s| {
        if s.starts_with("http") {
            s.to_string()
        } else {
            resolve_url(&cfg.base_url, s).unwrap_or_else(|| s.to_string())
        }
    });
    Ok(Manga {
        id: slug.to_string(),
        title,
        url: slug.to_string(),
        cover_url: cover,
        author: if author.is_empty() { None } else { Some(author) },
        description,
        genres,
        status,
    })
}

pub async fn chapters(_http: &HttpClient, _cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let slug = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    Ok(vec![Chapter {
        id: slug.to_string(),
        name: "Chapter".to_string(),
        url: slug.to_string(),
        number: Some(1.0),
        date_upload: None,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let slug = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let api = format!("{}/api/comics/{}/images", cfg.base_url.trim_end_matches('/'), slug);
    let body = http
        .get_text(&api, &headers(cfg), Some(&format!("{}/", cfg.base_url.trim_end_matches('/'))))
        .await?;
    let root: Value = serde_json::from_str(&body)
        .map_err(|e| SourceError::ParseMismatch(format!("HentaiHand images json: {e}")))?;
    let images = root
        .get("images")
        .and_then(|x| x.as_array())
        .ok_or_else(|| SourceError::ParseMismatch(format!("HentaiHand images empty at {url}")))?;
    let mut out = Vec::new();
    for img in images {
        let Some(raw) = img.get("source_url").and_then(|x| x.as_str()) else { continue };
        let Some(image_url) = (if raw.starts_with("http") {
            Some(raw.to_string())
        } else {
            resolve_url(&cfg.base_url, raw)
        }) else {
            continue;
        };
        out.push(Page {
            index: out.len(),
            image_url,
            referer: Some(format!("{}/", cfg.base_url.trim_end_matches('/'))),
            headers: Default::default(),
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("HentaiHand pages empty at {url}")));
    }
    Ok(out)
}
