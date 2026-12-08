use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use serde_json::Value;
use std::collections::HashMap;

const CLIENT_ID: &str = "gck_d0f170d5729446dcb3b55e6b3ebc7bf6";

fn api_base(cfg: &SourceConfig) -> String {
    let host = cfg
        .base_url
        .split("://")
        .nth(1)
        .unwrap_or(&cfg.base_url)
        .split('/')
        .next()
        .unwrap_or("globalcomix.com");
    format!("https://api.{host}/v1")
}

fn ext_lang(cfg: &SourceConfig) -> String {
    let lang = cfg.lang.replace('_', "-");
    match lang.as_str() {
        "sq" => "al",
        "pt-BR" => "br",
        "zh-Hans" => "cn",
        "cs" => "cz",
        "da" => "dk",
        "fil" => "fo",
        "he" => "iw",
        "ja" => "jp",
        "ko" => "kr",
        "ms" => "my",
        "sv" => "se",
        "uk" => "ua",
        _ => return lang,
    }
    .to_string()
}

fn headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("x-gc-client".into(), CLIENT_ID.into());
    h.insert("x-gc-identmode".into(), "cookie".into());
    h.insert("Accept".into(), "application/json, text/plain, */*".into());
    h
}

fn title_to_slug(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in title.trim().to_lowercase().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch);
            dash = false;
        } else if !dash && !out.is_empty() {
            out.push('-');
            dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn status_name(raw: &str) -> Option<String> {
    Some(
        match raw {
            "Ongoing" | "Preview" => "ongoing",
            "Finished" => "completed",
            "On hold" => "hiatus",
            "Cancelled" => "cancelled",
            _ => return None,
        }
        .to_string(),
    )
}

fn manga_from(v: &Value) -> Option<Manga> {
    let id = v.get("id").and_then(|x| x.as_i64()).unwrap_or(-1);
    let title = v.get("name").and_then(|x| x.as_str())?.to_string();
    let slug = v
        .get("slug")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| title_to_slug(&title));
    let author = v
        .get("artist")
        .and_then(|a| a.get("roman_name").or_else(|| a.get("name")))
        .and_then(|x| x.as_str())
        .map(|s| s.to_string());
    let genres = v
        .get("category_name")
        .and_then(|x| x.as_str())
        .map(|s| vec![s.to_string()])
        .unwrap_or_default();
    Some(Manga {
        id: id.to_string(),
        title,
        url: slug,
        cover_url: v.get("image_url").and_then(|x| x.as_str()).map(|s| s.to_string()),
        author,
        description: v
            .get("description")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        genres,
        status: v
            .get("status_name")
            .and_then(|x| x.as_str())
            .and_then(status_name),
    })
}

fn list_mangas(v: &Value) -> Vec<Manga> {
    v.pointer("/payload/results")
        .and_then(|r| r.as_array())
        .map(|arr| arr.iter().filter_map(manga_from).collect())
        .unwrap_or_default()
}

fn query(cfg: &SourceConfig, page: u32, sort: Option<&str>, q: Option<&str>) -> String {
    let mut url = format!(
        "{}/comics?lang_id%5B%5D={}&p={}",
        api_base(cfg),
        ext_lang(cfg),
        page
    );
    if let Some(s) = sort {
        url.push_str(&format!("&sort={s}"));
    }
    if let Some(q) = q {
        if !q.is_empty() {
            url.push_str(&format!("&q={}", urlencode(q)));
        }
    }
    url
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = query(cfg, page, None, None);
    let v: Value = http.get_json(&url, &headers(cfg), Some(&cfg.base_url)).await?;
    let out = list_mangas(&v);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "GlobalComix list matched 0 items at {url}"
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
    let url = query(cfg, page, Some("relevance"), Some(q));
    let v: Value = http.get_json(&url, &headers(cfg), Some(&cfg.base_url)).await?;
    let out = list_mangas(&v);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "GlobalComix search matched 0 items for {q}"
        )));
    }
    Ok(out)
}

async fn fetch_by_slug(http: &HttpClient, cfg: &SourceConfig, slug: &str) -> Result<Manga> {
    let url = format!("{}/read/{}", api_base(cfg), urlencode(slug));
    let v: Value = http.get_json(&url, &headers(cfg), Some(&cfg.base_url)).await?;
    v.pointer("/payload/results")
        .and_then(manga_from)
        .ok_or_else(|| SourceError::ParseMismatch(format!("GlobalComix details missing for {slug}")))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let slug = url
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(url);
    fetch_by_slug(http, cfg, slug).await
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let slug = url
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(url);
    let manga = fetch_by_slug(http, cfg, slug).await?;
    let api = format!(
        "{}/comics/{}/releases?lang_id={}&all=true",
        api_base(cfg),
        manga.id,
        ext_lang(cfg)
    );
    let v: Value = http.get_json(&api, &headers(cfg), Some(&cfg.base_url)).await?;
    let arr = v
        .pointer("/payload/results")
        .and_then(|r| r.as_array())
        .cloned()
        .unwrap_or_default();
    let mut unlocked = Vec::new();
    let mut locked = Vec::new();
    for item in &arr {
        let key = match item.get("key").and_then(|x| x.as_str()) {
            Some(k) => k.to_string(),
            None => continue,
        };
        let premium = item.get("premium_only").and_then(|x| x.as_i64()).unwrap_or(0) == 1;
        let num_raw = item
            .get("chapter")
            .and_then(|x| x.as_str())
            .unwrap_or_default()
            .to_string();
        let mut name_parts = Vec::new();
        if premium {
            name_parts.push("🔒".to_string());
        }
        if !num_raw.is_empty() {
            name_parts.push(format!("Ch.{num_raw}"));
        }
        if let Some(t) = item.get("title").and_then(|x| x.as_str()) {
            if !t.is_empty() {
                if !name_parts.is_empty() {
                    name_parts.push("-".to_string());
                }
                name_parts.push(t.to_string());
            }
        }
        let ch = Chapter {
            id: key.clone(),
            name: name_parts.join(" "),
            url: key,
            number: num_raw.parse::<f32>().ok(),
            date_upload: item
                .get("published_time")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string()),
        };
        if premium {
            locked.push(ch);
        } else {
            unlocked.push(ch);
        }
    }
    let out = if unlocked.is_empty() { locked } else { unlocked };
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "GlobalComix chapters empty for {slug}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let key = url
        .trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(url);
    let api = format!("{}/readV2/{}", api_base(cfg), urlencode(key));
    let v: Value = http.get_json(&api, &headers(cfg), Some(&cfg.base_url)).await?;
    let arr = v
        .pointer("/payload/results/page_objects")
        .and_then(|r| r.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for (i, item) in arr.iter().enumerate() {
        let img = item
            .get("desktop_image_url")
            .and_then(|x| x.as_str())
            .or_else(|| item.get("mobile_image_url").and_then(|x| x.as_str()));
        if let Some(img) = img {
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
            "GlobalComix reader returned 0 pages for {key}"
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
