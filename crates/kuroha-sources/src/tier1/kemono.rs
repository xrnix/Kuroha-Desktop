use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn img_base(cfg: &SourceConfig) -> String {
    let b = base(cfg);
    if let Some(rest) = b.strip_prefix("https://") {
        format!("https://img.{rest}")
    } else {
        b.to_string()
    }
}

fn is_image(path: &str) -> bool {
    let lower = path.to_lowercase();
    lower.ends_with(".jpg")
        || lower.ends_with(".jpeg")
        || lower.ends_with(".png")
        || lower.ends_with(".webp")
        || lower.ends_with(".gif")
}

fn api_headers(cfg: &SourceConfig) -> std::collections::HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("Accept".into(), "text/css".into());
    h
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let ib = img_base(cfg);
    let offset = (page.saturating_sub(1)) * 50;
    let url = format!("{b}/api/v1/posts?o={offset}");
    let hdrs = api_headers(cfg);
    let json: Value = http.get_json(&url, &hdrs, Some(b)).await?;
    let arr = json
        .get("posts")
        .or_else(|| if json.is_array() { Some(&json) } else { None })
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Kemono missing posts array".into()))?;
    let mut out = Vec::new();
    for p in arr {
        let Some(id) = p.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(service) = p.get("service").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(user) = p.get("user").and_then(|v| v.as_str()) else {
            continue;
        };
        let mut first_img: Option<String> = p
            .get("file")
            .and_then(|f| f.get("path"))
            .and_then(|v| v.as_str())
            .filter(|s| is_image(s))
            .map(|s| format!("{ib}/thumbnail/data{s}"));
        if first_img.is_none() {
            if let Some(atts) = p.get("attachments").and_then(|v| v.as_array()) {
                first_img = atts
                    .iter()
                    .filter_map(|a| a.get("path").and_then(|v| v.as_str()))
                    .find(|s| is_image(s))
                    .map(|s| format!("{ib}/thumbnail/data{s}"));
            }
        }
        if first_img.is_none() {
            continue;
        }
        let title = p
            .get("title")
            .and_then(|v| v.as_str())
            .filter(|s| !s.trim().is_empty())
            .unwrap_or("Post")
            .trim()
            .to_string();
        let post_url = format!("/{service}/user/{user}/post/{id}");
        out.push(Manga {
            id: post_url.clone(),
            title,
            url: post_url,
            cover_url: first_img,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Kemono popular returned 0 image posts at {b}"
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
    let b = base(cfg);
    let ib = img_base(cfg);
    let offset = (page.saturating_sub(1)) * 50;
    let enc: String = url::form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
    let url = format!("{b}/api/v1/posts?o={offset}&q={enc}");
    let hdrs = api_headers(cfg);
    let json: Value = http.get_json(&url, &hdrs, Some(b)).await?;
    let arr = json
        .get("posts")
        .or_else(|| if json.is_array() { Some(&json) } else { None })
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Kemono search missing posts".into()))?;
    let mut out = Vec::new();
    for p in arr {
        let Some(id) = p.get("id").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(service) = p.get("service").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(user) = p.get("user").and_then(|v| v.as_str()) else {
            continue;
        };
        let title = p
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Post")
            .trim()
            .to_string();
        let cover_url = p
            .get("file")
            .and_then(|f| f.get("path"))
            .and_then(|v| v.as_str())
            .filter(|s| is_image(s))
            .map(|s| format!("{ib}/thumbnail/data{s}"));
        let post_url = format!("/{service}/user/{user}/post/{id}");
        out.push(Manga {
            id: post_url.clone(),
            title,
            url: post_url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let b = base(cfg);
    let api_url = format!("{b}/api/v1{url}");
    let hdrs = api_headers(cfg);
    let json: Value = http.get_json(&api_url, &hdrs, Some(b)).await?;
    let post = json.get("post").unwrap_or(&json);
    let title = post
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Post")
        .to_string();
    let description = post
        .get("content")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url: None,
        author: None,
        description,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(_http: &HttpClient, _cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    Ok(vec![Chapter {
        id: url.to_string(),
        name: "Post".to_string(),
        number: Some(1.0),
        url: url.to_string(),
        date_upload: None,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let ib = img_base(cfg);
    let api_url = format!("{b}/api/v1{url}");
    let hdrs = api_headers(cfg);
    let json: Value = http.get_json(&api_url, &hdrs, Some(b)).await?;
    let post = json.get("post").unwrap_or(&json);
    let mut paths = Vec::new();
    if let Some(p) = post
        .get("file")
        .and_then(|f| f.get("path"))
        .and_then(|v| v.as_str())
    {
        if is_image(p) {
            paths.push(p.to_string());
        }
    }
    if let Some(atts) = post.get("attachments").and_then(|v| v.as_array()) {
        for a in atts {
            if let Some(p) = a.get("path").and_then(|v| v.as_str()) {
                if is_image(p) && !paths.contains(&p.to_string()) {
                    paths.push(p.to_string());
                }
            }
        }
    }
    if paths.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Kemono post has 0 images: {url}"
        )));
    }
    Ok(paths
        .into_iter()
        .enumerate()
        .map(|(idx, p)| Page {
            index: idx,
            image_url: format!("{ib}/thumbnail/data{p}"),
            referer: Some(b.to_string()),
            headers: Default::default(),
        })
        .collect())
}
