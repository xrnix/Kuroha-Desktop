use crate::error::{Result, SourceError};
use crate::html::resolve_url;
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let url = format!("{}/api/comics", base(cfg));
    let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    parse_comics(&json, cfg)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    _page: u32,
) -> Result<Vec<Manga>> {
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{}/api/search/{enc}", base(cfg));
    let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    parse_comics(&json, cfg)
}

fn parse_comics(json: &Value, cfg: &SourceConfig) -> Result<Vec<Manga>> {
    let arr = json
        .get("comics")
        .or_else(|| json.as_array().map(|_| json))
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("PizzaReader missing comics array".into()))?;
    let mut out = Vec::new();
    for item in arr {
        let Some(slug) = item.get("slug").and_then(|v| v.as_str()) else {
            continue;
        };
        let title = item
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or(slug)
            .to_string();
        let cover_url = item
            .get("thumbnail")
            .and_then(|v| v.as_str())
            .and_then(|s| resolve_url(&cfg.base_url, s));
        out.push(Manga {
            id: slug.to_string(),
            title,
            url: format!("{}/api/comics/{slug}", base(cfg)),
            cover_url,
            author: item.get("author").and_then(|v| v.as_str()).map(|s| s.to_string()),
            description: item.get("description").and_then(|v| v.as_str()).map(|s| s.to_string()),
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("PizzaReader returned 0 comics".into()));
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let json: Value = http.get_json(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let comic = json.get("comic").unwrap_or(&json);
    let slug = comic.get("slug").and_then(|v| v.as_str()).unwrap_or(url);
    Ok(Manga {
        id: slug.to_string(),
        title: comic.get("title").and_then(|v| v.as_str()).unwrap_or(slug).to_string(),
        url: url.to_string(),
        cover_url: comic
            .get("thumbnail")
            .and_then(|v| v.as_str())
            .and_then(|s| resolve_url(&cfg.base_url, s)),
        author: comic.get("author").and_then(|v| v.as_str()).map(|s| s.to_string()),
        description: comic.get("description").and_then(|v| v.as_str()).map(|s| s.to_string()),
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let json: Value = http.get_json(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let comic = json.get("comic").unwrap_or(&json);
    let arr = comic
        .get("chapters")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("PizzaReader missing chapters".into()))?;
    let mut out = Vec::new();
    for ch in arr {
        let ch_url_part = ch.get("url").and_then(|v| v.as_str());
        let id = ch.get("id").map(|v| v.to_string()).unwrap_or_default();
        let ch_api = if let Some(u) = ch_url_part {
            format!("{}/api{u}", base(cfg))
        } else {
            format!("{}/api/chapters/{id}", base(cfg))
        };
        let num = ch.get("chapter").and_then(|v| v.as_f64()).map(|n| n as f32);
        let name = ch
            .get("full_title")
            .or_else(|| ch.get("title"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("Chapter {}", num.unwrap_or(0.0)));
        out.push(Chapter {
            id,
            name,
            url: ch_api,
            number: num,
            date_upload: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("PizzaReader returned 0 chapters".into()));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let json: Value = http.get_json(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let chapter = json.get("chapter").unwrap_or(&json);
    let arr = chapter
        .get("pages")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("PizzaReader missing pages".into()))?;
    let mut out = Vec::new();
    for (idx, p) in arr.iter().enumerate() {
        if let Some(s) = p.as_str() {
            if let Some(resolved) = resolve_url(&cfg.base_url, s) {
                out.push(Page {
                    index: idx,
                    image_url: resolved,
                    referer: Some(cfg.base_url.clone()),
                    headers: Default::default(),
                });
            }
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("PizzaReader returned 0 pages".into()));
    }
    Ok(out)
}
