use std::collections::HashSet;

use aes::cipher::{block_padding::Pkcs7, BlockEncryptMut, KeyIvInit};
use scraper::Html;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::error::{Result, SourceError};
use crate::html::{clean_text, meta_title, resolve_url};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

const PAYLOAD_SECRET: &str =
    "e3bca6f9a7e64e369ddc450bb7ff295b3d78e7d4fcb148c10d10ae9385476a5f";

fn site_langs(cfg: &SourceConfig) -> Vec<String> {
    match cfg.lang.as_str() {
        "es-419" => vec!["es-la".into()],
        "pt-BR" => vec!["pt-br".into()],
        "ko" => vec!["kr".into(), "ko".into()],
        other => vec![other.to_string()],
    }
}

fn cover_url(cfg: &SourceConfig, cover: Option<&str>) -> Option<String> {
    let c = cover?;
    if c.contains("cum.swarm.ws") {
        let path = c.split("cum.swarm.ws").nth(1).unwrap_or("");
        Some(format!("{}/covers{}", cfg.base_url.trim_end_matches('/'), path))
    } else {
        Some(format!(
            "{}/api/image-proxy?url={}",
            cfg.base_url.trim_end_matches('/'),
            urlencode(c)
        ))
    }
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn manga_from(v: &Value, cfg: &SourceConfig) -> Option<Manga> {
    let slug = v.get("url")?.as_str()?.to_string();
    let title = v.get("title")?.as_str()?.to_string();
    if title.is_empty() || slug.is_empty() {
        return None;
    }
    let covers = v.get("covers").and_then(|c| c.as_array());
    let cover = covers
        .and_then(|a| a.first())
        .and_then(|x| x.as_str())
        .or_else(|| v.get("cover").and_then(|x| x.as_str()));
    let mut genres: Vec<String> = Vec::new();
    for key in ["genres", "tags"] {
        if let Some(a) = v.get(key).and_then(|x| x.as_array()) {
            for g in a {
                if let Some(s) = g.as_str() {
                    if !genres.iter().any(|x| x.eq_ignore_ascii_case(s)) {
                        genres.push(s.to_string());
                    }
                }
            }
        }
    }
    let status = v
        .get("status")
        .and_then(|x| x.as_str())
        .map(|s| match s.to_lowercase().as_str() {
            "ongoing" => "ongoing",
            "completed" => "completed",
            "hiatus" => "hiatus",
            "cancelled" | "discontinued" => "cancelled",
            _ => "unknown",
        })
        .unwrap_or("unknown")
        .to_string();
    Some(Manga {
        id: slug.clone(),
        title,
        url: slug,
        cover_url: cover_url(cfg, cover),
        author: v
            .get("author")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        description: v
            .get("description")
            .and_then(|x| x.as_str())
            .map(|s| clean_text(s)),
        genres,
        status: Some(status),
    })
}

fn parse_list(body: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let v: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let arr = v
        .get("data")
        .and_then(|d| d.as_array())
        .or_else(|| v.as_array());
    let arr = match arr {
        Some(a) => a,
        None => return Vec::new(),
    };
    arr.iter()
        .filter(|x| cfg.nsfw || x.get("nsfw").and_then(|n| n.as_bool()) != Some(true))
        .filter_map(|x| manga_from(x, cfg))
        .collect()
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = format!(
        "{}/api/analytics/popular?window=7d&limit=100&offset={}",
        cfg.base_url.trim_end_matches('/'),
        (page.saturating_sub(1)) * 100
    );
    let body = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_list(&body, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Swarm popular returned 0 items at {url}"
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
    let q = query.trim();
    let (path, limit) = if q.is_empty() {
        ("manga/filtered".to_string(), 50)
    } else {
        (format!("comic/search?title={}", urlencode(q)), 20)
    };
    let url = format!(
        "{}/api/{}&limit={}&offset={}",
        cfg.base_url.trim_end_matches('/'),
        path,
        limit,
        (page.saturating_sub(1)) * limit
    );
    let url = url.replace("?&", "?").replace("&?", "?");
    let body = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_list(&body, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Swarm search returned 0 items for {query}"
        )));
    }
    Ok(out)
}

fn rsc_json(html: &str) -> Option<Value> {
    let start = html.find("{\"initialData\":")?;
    let bytes = html.as_bytes();
    let mut depth = 0i32;
    let mut in_str = false;
    let mut escape = false;
    let mut end = None;
    for (i, &b) in bytes.iter().enumerate().skip(start) {
        if in_str {
            if escape {
                escape = false;
            } else if b == b'\\' {
                escape = true;
            } else if b == b'"' {
                in_str = false;
            }
            continue;
        }
        match b {
            b'"' => in_str = true,
            b'{' | b'[' => depth += 1,
            b'}' | b']' => {
                depth -= 1;
                if depth == 0 {
                    end = Some(i + 1);
                    break;
                }
            }
            _ => {}
        }
    }
    let end = end?;
    serde_json::from_slice(&bytes[start..end]).ok()
}

async fn comic_page(http: &HttpClient, cfg: &SourceConfig, slug: &str) -> Result<Value> {
    let url = format!(
        "{}/comic/{}?_rsc=",
        cfg.base_url.trim_end_matches('/'),
        slug
    );
    let mut headers = cfg.headers.clone();
    headers.insert("rsc".into(), "1".into());
    let body = http.get_text(&url, &headers, None).await?;
    rsc_json(&body).ok_or_else(|| {
        SourceError::ParseMismatch(format!("Swarm comic page missing initialData for {slug}"))
    })
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let slug = url
        .trim_end_matches('/')
        .rsplit('/')
        .find(|s| !s.is_empty())
        .unwrap_or(url);
    if let Ok(v) = comic_page(http, cfg, slug).await {
        if let Some(m) = v.get("initialData").and_then(|d| d.get("manga")) {
            if let Some(manga) = manga_from(m, cfg) {
                return Ok(manga);
            }
        }
    }
    // Fallback to the HTML page.
    let page = format!("{}/comic/{}", cfg.base_url.trim_end_matches('/'), slug);
    let html = http.get_text(&page, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let title = meta_title(&doc).unwrap_or_else(|| slug.replace('-', " "));
    Ok(Manga {
        id: slug.to_string(),
        title,
        url: slug.to_string(),
        cover_url: None,
        author: None,
        description: None,
        genres: Vec::new(),
        status: Some("unknown".into()),
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let slug = url
        .trim_end_matches('/')
        .rsplit('/')
        .find(|s| !s.is_empty())
        .unwrap_or(url);
    let v = comic_page(http, cfg, slug).await?;
    let langs = site_langs(cfg);
    let all = v
        .get("initialData")
        .and_then(|d| d.get("chapters"))
        .and_then(|c| c.as_array())
        .cloned()
        .unwrap_or_default();
    let mut rows: Vec<(String, String, Option<String>, String)> = Vec::new();
    for c in all {
        let lang = c.get("lang").and_then(|x| x.as_str()).unwrap_or("");
        if !langs.iter().any(|l| l == lang) {
            continue;
        }
        let id = c.get("id").and_then(|x| x.as_str()).unwrap_or("");
        let number = c.get("number").and_then(|x| x.as_str()).unwrap_or("");
        let rank = c.get("rank").and_then(|x| x.as_str()).map(|s| s.to_string());
        if id.is_empty() || number.is_empty() {
            continue;
        }
        let date = c
            .get("published_date")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string());
        rows.push((number.to_string(), id.to_string(), rank, date.unwrap_or_default()));
    }
    rows.sort_by(|a, b| {
        b.0.parse::<f32>()
            .unwrap_or(0.0)
            .partial_cmp(&a.0.parse::<f32>().unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (number, id, rank, _date) in rows {
        if !seen.insert(number.clone()) {
            continue;
        }
        let mut chapter_url = format!(
            "{}/comic/{}/chapter/{}",
            cfg.base_url.trim_end_matches('/'),
            slug,
            number
        );
        if let Some(r) = rank {
            if r != "a" {
                chapter_url.push('?');
                chapter_url.push_str(&r);
            }
        }
        chapter_url.push('#');
        chapter_url.push_str(&id);
        out.push(Chapter {
            id,
            name: format!("Chapter {number}"),
            url: chapter_url,
            number: number.parse::<f32>().ok(),
            date_upload: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Swarm chapters empty for {slug}"
        )));
    }
    Ok(out)
}

fn encrypt_payload(json: &str) -> String {
    let key = Sha256::digest(PAYLOAD_SECRET.as_bytes());
    let iv: [u8; 16] = rand::random();
    let mut buf = vec![0u8; json.len() + 16];
    buf[..json.len()].copy_from_slice(json.as_bytes());
    let cipher = cbc::Encryptor::<aes::Aes256>::new_from_slices(&key, &iv).unwrap();
    let ct = cipher
        .encrypt_padded_mut::<Pkcs7>(&mut buf, json.len())
        .unwrap();
    format!("{}:{}", hex::encode(iv), hex::encode(ct))
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let (reader, id) = match url.split_once('#') {
        Some((r, i)) => (r, i),
        None => (url, ""),
    };
    if id.is_empty() {
        return Err(SourceError::ParseMismatch("Swarm chapter id missing".into()));
    }
    let payload = encrypt_payload(&json!({ "chapterId": id }).to_string());
    let body = json!({ "payload": payload }).to_string();
    let api = format!("{}/api/sp", cfg.base_url.trim_end_matches('/'));
    let resp = http
        .post_json_text(&api, &body, &cfg.headers, Some(reader))
        .await?;
    let v: Value = serde_json::from_str(&resp).map_err(|e| {
        SourceError::ParseMismatch(format!("Swarm pages invalid JSON: {e}"))
    })?;
    let images = v
        .get("chapter")
        .and_then(|c| c.get("data"))
        .and_then(|d| d.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for (i, img) in images.iter().enumerate() {
        if let Some(s) = img.as_str() {
            if s.ends_with("/noah/fall.png") {
                continue;
            }
            let u = resolve_url(&cfg.base_url, s).unwrap_or_else(|| s.to_string());
            out.push(Page {
                index: i,
                image_url: u,
                referer: Some(reader.to_string()),
                headers: Default::default(),
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Swarm pages empty for {id}"
        )));
    }
    Ok(out)
}
