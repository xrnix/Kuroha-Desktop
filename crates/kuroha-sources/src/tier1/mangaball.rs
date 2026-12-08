//! MangaBall — JSON API engine (mangaball.net and language variants).
//!
//! The site is a Next.js front-end over a public JSON API. All language variants share the same
//! endpoints; only the translation-language filter differs.

use std::collections::HashMap;

use serde_json::Value;

use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

const COVER_BASE: &str = "https://bulbasaur.poke-black-and-white.net/covers/";

fn api(cfg: &SourceConfig) -> String {
    format!("{}/api/v1", cfg.base_url.trim_end_matches('/'))
}

fn enc(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

fn lang(cfg: &SourceConfig) -> String {
    let l = cfg.lang.trim();
    if l.is_empty() || l.eq_ignore_ascii_case("all") {
        "en".to_string()
    } else {
        l.to_string()
    }
}

fn cover_from(v: &Value) -> Option<String> {
    let img = v.get("image")?;
    if let Some(url) = img.get("url").and_then(Value::as_str) {
        if url.starts_with("http") {
            return Some(url.to_string());
        }
    }
    if let Some(path) = img
        .get("cover")
        .and_then(|c| c.get("path"))
        .and_then(Value::as_str)
    {
        let p = path.trim().replace('\\', "/");
        if p.starts_with("http") {
            return Some(p);
        }
        if !p.is_empty() {
            return Some(format!("{COVER_BASE}{p}"));
        }
    }
    for key in ["file", "cdn_mangadex", "cdn_mangaupdate", "cdn_mangaupdates"] {
        if let Some(u) = img.get(key).and_then(Value::as_str) {
            if u.starts_with("http") {
                return Some(u.to_string());
            }
        }
    }
    None
}

fn manga_from(v: &Value) -> Option<Manga> {
    let id = v.get("id").and_then(Value::as_str).unwrap_or("");
    let slug = v.get("slug").and_then(Value::as_str).unwrap_or(id);
    let title = v.get("name").and_then(Value::as_str).unwrap_or(slug);
    if title.is_empty() {
        return None;
    }
    Some(Manga {
        id: if id.is_empty() { slug.to_string() } else { id.to_string() },
        title: title.to_string(),
        url: if slug.is_empty() { id.to_string() } else { slug.to_string() },
        cover_url: cover_from(v),
        author: None,
        description: None,
        genres: vec![],
        status: None,
    })
}

async fn list(
    http: &HttpClient,
    cfg: &SourceConfig,
    page: u32,
    query: &str,
) -> Result<Vec<Manga>> {
    let mut url = format!(
        "{}/title/search-advanced?page={}&limit=24&sort_order=desc&tag_mode=AND&adult_mode=all&chapterLanguage={}",
        api(cfg),
        page.max(1),
        enc(&lang(cfg))
    );
    if query.trim().is_empty() {
        url.push_str("&sort_by=views");
    } else {
        url.push_str("&keyword=");
        url.push_str(&enc(query.trim()));
    }
    let v: Value = http
        .get_json(&url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let arr = v
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaBall list: no data array at {url}")))?;
    let out: Vec<Manga> = arr.iter().filter_map(manga_from).collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaBall list matched 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    list(http, cfg, page, "").await
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    list(http, cfg, page, query).await
}

async fn title_id(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<(String, Value)> {
    let slug = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let api_url = format!("{}/title/detail/{}", api(cfg), enc(slug));
    let v: Value = http
        .get_json(&api_url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let data = v
        .get("data")
        .cloned()
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaBall details: no data at {api_url}")))?;
    let id = data
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or(slug)
        .to_string();
    Ok((id, data))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let (id, d) = title_id(http, cfg, url).await?;
    let slug = d
        .get("slug")
        .and_then(Value::as_str)
        .unwrap_or_else(|| url.rsplit('/').next().unwrap_or(url));
    let title = d.get("name").and_then(Value::as_str).unwrap_or(slug);
    let description = d
        .get("description")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join("\n\n")
        })
        .filter(|s| !s.is_empty());
    let author = d
        .get("author")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.get("name").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty());
    let genres = d
        .get("tags")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.get("name").and_then(Value::as_str).map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    let status = d
        .get("status")
        .and_then(Value::as_str)
        .map(|s| s.to_string());
    Ok(Manga {
        id,
        title: title.to_string(),
        url: slug.to_string(),
        cover_url: cover_from(&d),
        author,
        description,
        genres,
        status,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let (id, _) = title_id(http, cfg, url).await?;
    let api_url = format!("{}/chapter/chapter-listing-by-title-id", api(cfg));
    let body = format!("{{\"title_id\":\"{}\"}}", id.replace('"', "\\\""));
    let text = http
        .post_json_text(&api_url, &body, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let v: Value = serde_json::from_str(&text).map_err(|e| {
        SourceError::ParseMismatch(format!("MangaBall chapters JSON error: {e}"))
    })?;
    let arr = v
        .get("data")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::ParseMismatch("MangaBall chapters: no data array".into()))?;
    let target_lang = lang(cfg).to_ascii_lowercase();
    let mut out = Vec::new();
    let mut seen_nums = std::collections::HashSet::new();
    for c in arr {
        // Filter by language if the chapter carries a language field
        if let Some(ch_lang) = c
            .get("language")
            .or_else(|| c.get("lang"))
            .or_else(|| c.get("language_code"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        {
            if !ch_lang.eq_ignore_ascii_case(&target_lang)
                && !ch_lang.to_ascii_lowercase().starts_with(&format!("{target_lang}-"))
            {
                continue;
            }
        }
        let cid = c.get("id").and_then(Value::as_str).unwrap_or("");
        if cid.is_empty() {
            continue;
        }
        let name = c.get("name").and_then(Value::as_str).unwrap_or("").trim();
        let number = c
            .get("number")
            .and_then(Value::as_f64)
            .or_else(|| c.get("chapter").and_then(Value::as_f64))
            .or_else(|| {
                c.get("number")
                    .or_else(|| c.get("chapter"))
                    .and_then(Value::as_str)
                    .and_then(|s| s.parse::<f64>().ok())
            })
            .map(|n| n as f32);
        if let Some(n) = number {
            let key = (n * 100.0).round() as i64;
            if !seen_nums.insert(key) {
                continue;
            }
        }
        let volume = c.get("volume").and_then(Value::as_f64).unwrap_or(0.0);
        let mut label = String::new();
        if volume > 0.0 {
            label.push_str(&format!("Vol. {} ", volume));
        }
        if let Some(n) = number {
            let ns = if n.fract() == 0.0 {
                format!("{}", n as i64)
            } else {
                format!("{n}")
            };
            if !name.is_empty() && name.contains(&ns) {
                label.push_str(name);
            } else {
                label.push_str(&format!("Chapter {ns}"));
                if !name.is_empty() {
                    label.push_str(" - ");
                    label.push_str(name);
                }
            }
        } else if !name.is_empty() {
            label.push_str(name);
        } else {
            label.push_str(&format!("Chapter {}", out.len() + 1));
        }
        out.push(Chapter {
            id: cid.to_string(),
            name: label,
            url: cid.to_string(),
            number,
            date_upload: c
                .get("created_at")
                .or_else(|| c.get("published_at"))
                .and_then(Value::as_str)
                .map(|s| s.to_string()),
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaBall chapters empty for {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let cid = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let api_url = format!("{}/chapter-detail?chapter_id={}", api(cfg), enc(cid));
    let v: Value = http
        .get_json(&api_url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let imgs = v
        .get("data")
        .and_then(|d| d.get("chapter"))
        .and_then(|c| c.get("pages"))
        .and_then(Value::as_array)
        .ok_or_else(|| {
            SourceError::ParseMismatch(format!("MangaBall pages: no data.chapter.pages at {api_url}"))
        })?;
    let mut out = Vec::new();
    for (i, u) in imgs.iter().filter_map(Value::as_str).enumerate() {
        if u.is_empty() {
            continue;
        }
        out.push(Page {
            index: i,
            image_url: u.to_string(),
            referer: Some(cfg.base_url.clone()),
            headers: HashMap::new(),
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaBall pages empty for {url}"
        )));
    }
    Ok(out)
}
