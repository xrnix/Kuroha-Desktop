use crate::error::{Result, SourceError};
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
    let url = format!("{}/api/get_all_series/", base(cfg));
    let json: Value = http
        .get_json(&url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let obj = json
        .as_object()
        .ok_or_else(|| SourceError::ParseMismatch("Guya get_all_series not an object".into()))?;
    let mut out = Vec::new();
    for (title, info) in obj {
        let Some(slug) = info.get("slug").and_then(|v| v.as_str()) else {
            continue;
        };
        let cover_url = info
            .get("cover")
            .and_then(|v| v.as_str())
            .map(|c| {
                if c.starts_with("http://") || c.starts_with("https://") {
                    c.to_string()
                } else {
                    format!("{}/{}", base(cfg), c.trim_start_matches('/'))
                }
            });
        out.push(Manga {
            id: slug.to_string(),
            title: title.clone(),
            url: format!("{}/read/manga/{slug}/", base(cfg)),
            cover_url,
            author: info
                .get("author")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            description: info
                .get("description")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("Guya returned 0 series".into()));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let all = popular(http, cfg, page).await?;
    let q = query.to_ascii_lowercase();
    Ok(all
        .into_iter()
        .filter(|m| m.title.to_ascii_lowercase().contains(&q))
        .collect())
}

fn slug_from_url(url: &str) -> &str {
    url.trim_end_matches('/').rsplit('/').next().unwrap_or(url)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let slug = slug_from_url(url);
    let api = format!("{}/api/series/{slug}/", base(cfg));
    let json: Value = http
        .get_json(&api, &cfg.headers, Some(&cfg.base_url))
        .await?;
    Ok(Manga {
        id: slug.to_string(),
        title: json
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or(slug)
            .to_string(),
        url: url.to_string(),
        cover_url: json
            .get("cover")
            .and_then(|v| v.as_str())
            .map(|c| {
                if c.starts_with("http://") || c.starts_with("https://") {
                    c.to_string()
                } else {
                    format!("{}/{}", base(cfg), c.trim_start_matches('/'))
                }
            }),
        author: json
            .get("author")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        description: json
            .get("description")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let slug = slug_from_url(url);
    let api = format!("{}/api/series/{slug}/", base(cfg));
    let json: Value = http
        .get_json(&api, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let chs = json
        .get("chapters")
        .and_then(|v| v.as_object())
        .ok_or_else(|| SourceError::ParseMismatch("Guya missing chapters object".into()))?;
    let mut out = Vec::new();
    for (num_str, info) in chs {
        let title = info.get("title").and_then(|v| v.as_str()).unwrap_or("");
        let name = if title.is_empty() {
            format!("Chapter {num_str}")
        } else {
            format!("Ch. {num_str} - {title}")
        };
        let number = num_str.parse::<f32>().ok();
        out.push(Chapter {
            id: num_str.clone(),
            name,
            url: format!("{}/api/series/{slug}/#{num_str}", base(cfg)),
            number,
            date_upload: None,
        });
    }
    out.sort_by(|a, b| {
        b.number
            .unwrap_or(0.0)
            .partial_cmp(&a.number.unwrap_or(0.0))
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("Guya returned 0 chapters".into()));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let (api_part, ch_num) = url
        .split_once('#')
        .ok_or_else(|| SourceError::ParseMismatch(format!("Guya chapter URL missing #num: {url}")))?;
    let json: Value = http
        .get_json(api_part, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let ch = json
        .get("chapters")
        .and_then(|c| c.get(ch_num))
        .ok_or_else(|| SourceError::ParseMismatch("Guya chapter not found".into()))?;
    let folder = ch
        .get("folder")
        .and_then(|v| v.as_str())
        .unwrap_or("");
    let groups = ch
        .get("groups")
        .and_then(|v| v.as_object())
        .ok_or_else(|| SourceError::ParseMismatch("Guya chapter missing groups".into()))?;
    let (group_id, pages_val) = groups
        .iter()
        .next()
        .ok_or_else(|| SourceError::ParseMismatch("Guya chapter has no scanlation group".into()))?;
    let arr = pages_val
        .as_array()
        .ok_or_else(|| SourceError::ParseMismatch("Guya group pages not array".into()))?;
    let slug = api_part
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let mut out = Vec::new();
    for (idx, p) in arr.iter().enumerate() {
        if let Some(fname) = p.as_str() {
            out.push(Page {
                index: idx,
                image_url: format!("{}/media/manga/{slug}/chapters/{folder}/{group_id}/{fname}", base(cfg)),
                referer: Some(cfg.base_url.clone()),
                headers: Default::default(),
            });
        }
    }
    Ok(out)
}
