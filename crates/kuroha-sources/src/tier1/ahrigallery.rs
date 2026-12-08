use crate::error::{Result, SourceError};
use crate::html::{clean_text, parse_html, select, select_in};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;
use std::collections::HashMap;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn site_language(lang: &str) -> &'static str {
    match lang {
        "ja" => "Japanese",
        "en" => "English",
        "zh" => "Chinese",
        "ko" => "Korean",
        "es" => "Spanish",
        "ru" => "Russian",
        "pt-BR" => "Portuguese",
        "fr" => "French",
        "it" => "Italian",
        "th" => "Thai",
        "vi" => "Vietnamese",
        "de" => "German",
        "pl" => "Polish",
        "hu" => "Hungarian",
        "nl" => "Dutch",
        _ => "All",
    }
}

fn headers(cfg: &SourceConfig) -> HashMap<String, String> {
    cfg.headers.clone()
}

fn list_headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert(
        "Cookie".into(),
        format!("lang_filter={}", site_language(&cfg.lang)),
    );
    h
}

fn abs(cfg: &SourceConfig, href: &str) -> String {
    if href.starts_with("http") {
        href.to_string()
    } else if href.starts_with("//") {
        format!("https:{href}")
    } else {
        format!("{}/{}", base(cfg), href.trim_start_matches('/'))
    }
}

fn list_url(cfg: &SourceConfig, page: u32, sort: &str, query: Option<&str>) -> String {
    let mut url = format!(
        "{}/index.php?route=comic/list&sort={sort}&order=DESC&page={page}",
        base(cfg)
    );
    if let Some(q) = query {
        if !q.trim().is_empty() {
            let enc: String = url::form_urlencoded::byte_serialize(q.trim().as_bytes()).collect();
            url.push_str(&format!("&search_key={enc}"));
        }
    }
    url
}

fn parse_list(cfg: &SourceConfig, html: &str) -> Vec<Manga> {
    let doc = parse_html(html);
    let mut out = Vec::new();
    for item in select(&doc, ".gallery-group") {
        let Some(link) = select_in(item, "h5.title a").into_iter().next() else {
            continue;
        };
        let href = link.value().attr("href").unwrap_or_default();
        if href.is_empty() {
            continue;
        }
        let title = link
            .value()
            .attr("title")
            .map(|s| clean_text(s))
            .filter(|s| !s.is_empty())
            .or_else(|| Some(clean_text(&link.text().collect::<String>())))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let url = abs(cfg, href);
        let cover_url = select_in(item, ".image-inner img")
            .first()
            .and_then(|e| e.value().attr("src").map(|s| abs(cfg, s)));
        out.push(Manga {
            id: url.clone(),
            title,
            url,
            cover_url,
            author: None,
            description: None,
            genres: Vec::new(),
            status: Some("completed".into()),
        });
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = list_url(cfg, page, "fav", None);
    let html = http
        .get_text(&url, &list_headers(cfg), Some(&cfg.base_url))
        .await?;
    let out = parse_list(cfg, &html);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "AhriGallery popular matched 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let url = list_url(cfg, page, "default", Some(query));
    let html = http
        .get_text(&url, &list_headers(cfg), Some(&cfg.base_url))
        .await?;
    Ok(parse_list(cfg, &html))
}

fn script_with<'a>(doc: &'a scraper::Html, needle: &str) -> Option<String> {
    for s in select(doc, "script") {
        let body = s.inner_html();
        if body.contains(needle) {
            return Some(body);
        }
    }
    None
}

fn script_json(script: &str, prefix: &str) -> Option<Value> {
    let start = script.find(prefix)? + prefix.len();
    let rest = &script[start..];
    let end = rest.find(";\n").or_else(|| rest.rfind(';')).unwrap_or(rest.len());
    serde_json::from_str(rest[..end].trim()).ok()
}

fn script_json_last(script: &str, prefix: &str) -> Option<Value> {
    let start = script.rfind(prefix)? + prefix.len();
    let rest = &script[start..];
    let end = rest.find(";\n").or_else(|| rest.rfind(';')).unwrap_or(rest.len());
    serde_json::from_str(rest[..end].trim()).ok()
}

fn script_string(script: &str, prefix: &str) -> Option<String> {
    let start = script.find(prefix)? + prefix.len();
    let rest = &script[start..];
    let end = rest.find(';').unwrap_or(rest.len());
    let raw = rest[..end].trim();
    let trimmed = raw.trim_matches('"').trim_matches('\'');
    Some(trimmed.to_string())
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http
        .get_text(url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let script = script_with(&doc, "var comic_data")
        .ok_or_else(|| SourceError::ParseMismatch(format!("AhriGallery comic_data missing at {url}")))?;
    let data = script_json(&script, "var comic_data = ")
        .ok_or_else(|| SourceError::ParseMismatch(format!("AhriGallery comic_data invalid at {url}")))?;
    let english = data.get("title").and_then(|v| v.as_str()).unwrap_or_default();
    let japanese = data.get("title_jp").and_then(|v| v.as_str());
    let title = clean_text(japanese.unwrap_or(english));
    if title.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "AhriGallery title missing at {url}"
        )));
    }
    let mut genres = Vec::new();
    if let Some(cats) = data.get("category").and_then(|v| v.as_array()) {
        for c in cats {
            if let Some(n) = c.get("name").and_then(|v| v.as_str()) {
                if !n.is_empty() && !genres.contains(&n.to_string()) {
                    genres.push(n.to_string());
                }
            }
        }
    }
    if let Some(tags) = data.get("tags").and_then(|v| v.as_array()) {
        for t in tags {
            let ty = t.get("type").and_then(|v| v.as_str()).unwrap_or("");
            if matches!(ty, "female" | "male" | "mixed" | "other") {
                if let Some(n) = t.get("name").and_then(|v| v.as_str()) {
                    if !n.is_empty() && !genres.contains(&n.to_string()) {
                        genres.push(n.to_string());
                    }
                }
            }
        }
    }
    let cover_url = select(&doc, ".gallery_card img")
        .first()
        .and_then(|e| e.value().attr("src").map(|s| abs(cfg, s)));
    let pages = data
        .get("imgs")
        .and_then(|v| v.as_array())
        .map(|a| a.len())
        .unwrap_or(0);
    let description = format!("{pages} pages");
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author: None,
        description: Some(description),
        genres,
        status: Some("completed".into()),
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let html = http
        .get_text(url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    if !html.contains("var comic_data") {
        return Err(SourceError::ParseMismatch(format!(
            "AhriGallery gallery page invalid at {url}"
        )));
    }
    Ok(vec![Chapter {
        id: url.to_string(),
        name: "Gallery".into(),
        url: url.to_string(),
        number: Some(1.0),
        date_upload: None,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http
        .get_text(url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    let reader = {
        let doc = parse_html(&html);
        select(&doc, "a[href*='route=comic/reader']")
            .first()
            .and_then(|a| a.value().attr("href").map(|s| abs(cfg, s)))
    }
    .ok_or_else(|| SourceError::ParseMismatch(format!("AhriGallery reader link missing at {url}")))?;
    let reader_html = http
        .get_text(&reader, &headers(cfg), Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&reader_html);
    let script = script_with(&doc, "Image_List")
        .ok_or_else(|| SourceError::ParseMismatch(format!("AhriGallery reader script missing at {reader}")))?;
    let images = script_json_last(&script, "Image_List = ")
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default();
    let servers = script_json(&script, "var IMAGE_SERVER = ").unwrap_or(Value::Null);
    let server_id = script_string(&script, "var image_server_id = ").unwrap_or_default();
    let folder = script_string(&script, "var IMAGE_FOLDER = ").unwrap_or_default();
    let list = servers
        .get(&server_id)
        .or_else(|| {
            servers
                .as_object()
                .and_then(|o| o.values().next())
        })
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    if images.is_empty() || list.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "AhriGallery pages empty at {reader}"
        )));
    }
    let servers: Vec<String> = list
        .iter()
        .filter_map(|v| v.as_str().map(|s| s.to_string()))
        .collect();
    let mut out = Vec::new();
    for (i, img) in images.iter().enumerate() {
        let sort = img.get("sort").and_then(|v| v.as_str()).unwrap_or_default();
        let ext = img
            .get("extension")
            .and_then(|v| v.as_str())
            .unwrap_or("jpg")
            .to_lowercase();
        let ext = if matches!(ext.as_str(), "gif" | "webp" | "avif") {
            ext
        } else {
            "jpg".into()
        };
        let server = &servers[i % servers.len()];
        let image_url = format!("{server}{folder}{sort}.{ext}");
        out.push(Page {
            index: i,
            image_url: abs(cfg, &image_url),
            referer: Some(reader.clone()),
            headers: HashMap::new(),
        });
    }
    Ok(out)
}
