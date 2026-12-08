use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn parse_list(json: &Value) -> Result<Vec<Manga>> {
    let arr = json
        .get("manga_list")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("RawSpa missing manga_list".into()))?;
    let out: Vec<Manga> = arr
        .iter()
        .filter_map(|m| {
            let id = m.get("manga_id")?.as_u64()?;
            let title = m.get("manga_name")?.as_str()?.to_string();
            let cover_url = m
                .get("manga_cover_img")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            Some(Manga {
                id: id.to_string(),
                title,
                url: id.to_string(),
                cover_url,
                author: None,
                description: None,
                genres: vec![],
                status: None,
            })
        })
        .collect();
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let url = format!("{b}/spa/latest-manga?page={page}");
    let json: Value = http.get_json(&url, &cfg.headers, Some(b)).await?;
    let items = parse_list(&json)?;
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "RawSpa popular returned 0 items at {b}"
        )));
    }
    Ok(items)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{b}/spa/search?query={enc}&page={page}");
    let json: Value = http.get_json(&url, &cfg.headers, Some(b)).await?;
    parse_list(&json)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, id: &str) -> Result<Manga> {
    let b = base(cfg);
    let mid = id.trim_matches('/').rsplit('/').next().unwrap_or(id);
    let url = format!("{b}/spa/manga/{mid}");
    let json: Value = http.get_json(&url, &cfg.headers, Some(b)).await?;
    let d = json
        .get("detail")
        .ok_or_else(|| SourceError::ParseMismatch("RawSpa missing detail".into()))?;
    let title = d
        .get("manga_name")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let cover_url = d
        .get("manga_cover_img_full")
        .or_else(|| d.get("manga_cover_img"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let description = d
        .get("manga_description")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Ok(Manga {
        id: mid.to_string(),
        title,
        url: mid.to_string(),
        cover_url,
        author: None,
        description,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, id: &str) -> Result<Vec<Chapter>> {
    let b = base(cfg);
    let mid = id.trim_matches('/').rsplit('/').next().unwrap_or(id);
    let url = format!("{b}/spa/manga/{mid}");
    let json: Value = http.get_json(&url, &cfg.headers, Some(b)).await?;
    let arr = json
        .get("chapters")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("RawSpa missing chapters".into()))?;
    let out: Vec<Chapter> = arr
        .iter()
        .filter_map(|c| {
            let num_f = c.get("chapter_number")?.as_f64()? as f32;
            let num_s = format!("{num_f}").trim_end_matches(".0").to_string();
            let title = c
                .get("chapter_title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| format!("Ch. {num_s} - {s}"))
                .unwrap_or_else(|| format!("Chapter {num_s}"));
            let ch_url = format!("{mid}/{num_s}");
            Some(Chapter {
                id: ch_url.clone(),
                name: title,
                number: Some(num_f),
                url: ch_url,
                date_upload: None,
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "RawSpa returned 0 chapters".into(),
        ));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let parts: Vec<&str> = url.trim_matches('/').split('/').collect();
    let (mid, num) = if parts.len() >= 2 {
        (parts[parts.len() - 2], parts[parts.len() - 1].trim_start_matches("chapter-"))
    } else {
        return Err(SourceError::ParseMismatch(format!(
            "Invalid RawSpa chapter URL: {url}"
        )));
    };
    let api_url = format!("{b}/spa/manga/{mid}/{num}");
    let json: Value = http.get_json(&api_url, &cfg.headers, Some(b)).await?;
    let cd = json
        .get("chapter_detail")
        .ok_or_else(|| SourceError::ParseMismatch("RawSpa missing chapter_detail".into()))?;
    let server = cd
        .get("server")
        .and_then(|v| v.as_str())
        .unwrap_or(b)
        .trim_end_matches('/');
    let mut out = Vec::new();
    if let Some(html_content) = cd.get("chapter_content").and_then(|v| v.as_str()) {
        let doc = crate::html::parse_html(html_content);
        for (idx, img) in crate::html::select(&doc, "img").into_iter().enumerate() {
            if let Some(src) = crate::html::extract_image_attr(img, &cfg.image_attrs, server) {
                out.push(Page {
                    index: idx,
                    image_url: src,
                    referer: Some(b.to_string()),
                    headers: Default::default(),
                });
            }
        }
    } else if let Some(arr) = cd
        .get("chapter_content")
        .or_else(|| cd.get("images"))
        .and_then(|v| v.as_array())
    {
        for (idx, v) in arr.iter().enumerate() {
            if let Some(image_url) = v
                .as_str()
                .or_else(|| v.get("url").and_then(|u| u.as_str()))
            {
                out.push(Page {
                    index: idx,
                    image_url: image_url.to_string(),
                    referer: Some(b.to_string()),
                    headers: Default::default(),
                });
            }
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("RawSpa returned 0 pages".into()));
    }
    Ok(out)
}
