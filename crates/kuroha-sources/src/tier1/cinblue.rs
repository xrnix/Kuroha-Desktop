use std::collections::HashMap;

use serde_json::Value;

use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

const API: &str = "https://same.yui.pw/api/v6";

fn language(lang: &str) -> Option<&'static str> {
    match lang {
        "en" => Some("english"),
        "ja" => Some("japanese"),
        "zh" => Some("chinese"),
        _ => None,
    }
}

fn json_get<'a>(http: &'a HttpClient, url: &'a str, referer: &'a str) -> impl std::future::Future<Output = Result<Value>> + 'a {
    let mut h = HashMap::new();
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    h.insert("Accept".into(), "application/json, text/plain, */*".into());
    h.insert("Origin".into(), "https://cin.blue".into());
    async move { http.get_json(url, &h, Some(referer)).await }
}

fn title_from(v: &Value) -> String {
    for k in ["english", "japanese", "pretty"] {
        if let Some(s) = v.get(k).and_then(Value::as_str) {
            if !s.trim().is_empty() {
                return s.trim().to_string();
            }
        }
    }
    "Untitled".into()
}

fn manga_from(v: &Value, _cfg: &SourceConfig) -> Manga {
    let id = v.get("id").and_then(Value::as_u64).unwrap_or(0).to_string();
    let title_obj = v.get("title").unwrap_or(&Value::Null);
    let cover = v
        .get("cover")
        .or_else(|| v.get("images").and_then(|i| i.get("cover")))
        .and_then(|c| c.get("t"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    Manga {
        id: id.clone(),
        title: title_from(title_obj),
        url: id,
        cover_url: cover,
        author: None,
        description: None,
        genres: vec![],
        status: None,
    }
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    fetch_list(http, cfg, "", "popular-today", page).await
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    fetch_list(http, cfg, query, "date", page).await
}

async fn fetch_list(http: &HttpClient, cfg: &SourceConfig, query: &str, sort: &str, page: u32) -> Result<Vec<Manga>> {
    let term = match (query.trim().is_empty(), language(&cfg.lang)) {
        (false, Some(l)) => format!("{} language:\"{}\"", query.trim(), l),
        (false, None) => query.trim().to_string(),
        (true, Some(l)) => format!("language:\"{}\"", l),
        (true, None) => "-".to_string(),
    };
    let url = format!(
        "{}/search/{}/{}/{}",
        API,
        urlencoding(&term),
        page,
        sort
    );
    let v = json_get(http, &url, &cfg.base_url).await?;
    let items = v
        .get("result")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::ParseMismatch("CinBlue list has no result".into()))?;
    let mut out = Vec::new();
    for i in items {
        out.push(manga_from(i, cfg));
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "CinBlue list matched 0 items at {url}"
        )));
    }
    Ok(out)
}

fn urlencoding(s: &str) -> String {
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

async fn get_book(http: &HttpClient, id: &str, referer: &str) -> Result<Value> {
    json_get(http, &format!("{API}/book/{id}"), referer).await
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let v = get_book(http, id, &cfg.base_url).await?;
    let mut m = manga_from(&v, cfg);
    m.title = title_from(v.get("title").unwrap_or(&Value::Null));
    m.cover_url = v
        .get("images")
        .and_then(|i| i.get("cover"))
        .and_then(|c| c.get("t"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .or(m.cover_url);
    m.author = tags(&v, "artist").first().cloned().or_else(|| tags(&v, "group").first().cloned());
    m.genres = tags(&v, "tag");
    let mut desc = String::new();
    for (label, key) in [
        ("Parodies", "parody"),
        ("Characters", "character"),
        ("Groups", "group"),
        ("Languages", "language"),
        ("Categories", "category"),
    ] {
        let vals = tags(&v, key);
        if !vals.is_empty() {
            desc.push_str(&format!("{label}: {}\n", vals.join(", ")));
        }
    }
    if let Some(n) = v.get("num_pages") {
        desc.push_str(&format!("Pages: {n}\n"));
    }
    if !desc.is_empty() {
        m.description = Some(desc.trim().to_string());
    }
    m.status = Some("completed".into());
    Ok(m)
}

fn tags(v: &Value, kind: &str) -> Vec<String> {
    v.get("tags")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter(|t| t.get("type").and_then(Value::as_str) == Some(kind))
                .filter_map(|t| t.get("name").and_then(Value::as_str).map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let v = get_book(http, id, &cfg.base_url).await?;
    if let Some(l) = language(&cfg.lang) {
        if !tags(&v, "language").iter().any(|x| x == l) {
            return Ok(vec![]);
        }
    }
    let date = v
        .get("upload_date")
        .and_then(|d| d.as_str().map(str::to_owned).or_else(|| d.as_i64().map(|n| n.to_string())));
    Ok(vec![Chapter {
        id: id.to_string(),
        name: "Chapter".into(),
        url: id.to_string(),
        number: Some(1.0),
        date_upload: date,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let v = get_book(http, id, &cfg.base_url).await?;
    let referer = format!("{}/v/{}", cfg.base_url.trim_end_matches('/'), id);
    let mut out = Vec::new();
    if let Some(imgs) = v.get("images").and_then(|i| i.get("pages")).and_then(Value::as_array) {
        for (i, im) in imgs.iter().enumerate() {
            if let Some(u) = im.get("t").and_then(Value::as_str) {
                out.push(Page {
                    index: i,
                    image_url: u.to_string(),
                    referer: Some(referer.clone()),
                    headers: {
                        let mut h = HashMap::new();
                        h.insert("Origin".into(), "https://cin.blue".into());
                        h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
                        h
                    },
                });
            }
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("CinBlue pages empty at {url}")));
    }
    Ok(out)
}
