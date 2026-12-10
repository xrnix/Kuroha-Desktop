use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn resolve_img(b: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        path.to_string()
    } else if path.starts_with('/') {
        format!("{b}{path}")
    } else {
        format!("{b}/{path}")
    }
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let b = base(cfg);
    let url = format!("{b}/api/series?limit=1000");
    let json: Value = http.get_json(&url, &cfg.headers, Some(b)).await?;
    let arr = json
        .get("data")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("DuckScans missing data".into()))?;
    let out: Vec<Manga> = arr
        .iter()
        .filter_map(|m| {
            let slug = m.get("slug")?.as_str()?;
            let title = m.get("title")?.as_str()?.to_string();
            let cover_url = m
                .get("coverImage")
                .or_else(|| m.get("cover"))
                .or_else(|| m.get("image"))
                .and_then(|v| v.as_str())
                .map(|p| resolve_img(b, p));
            let url = format!("{b}/seri/{slug}");
            Some(Manga {
                id: url.clone(),
                title,
                url,
                cover_url,
                author: None,
                description: None,
                genres: vec![],
                status: None,
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "DuckScans popular returned 0 items at {b}"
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
    let all = popular(http, cfg, page).await?;
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Ok(all);
    }
    Ok(all
        .into_iter()
        .filter(|m| m.title.to_lowercase().contains(&q))
        .collect())
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let b = base(cfg);
    let slug = url.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let api_url = format!("{b}/api/series/{slug}");
    let json: Value = http.get_json(&api_url, &cfg.headers, Some(url)).await?;
    let d = json
        .get("data")
        .ok_or_else(|| SourceError::ParseMismatch("DuckScans missing series data".into()))?;
    let title = d
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let cover_url = d
        .get("coverImage")
        .or_else(|| d.get("cover"))
        .or_else(|| d.get("image"))
        .and_then(|v| v.as_str())
        .map(|p| resolve_img(b, p));
    let description = d
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author: None,
        description,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let b = base(cfg);
    let slug = url.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let api_url = format!("{b}/api/chapters?series={slug}&limit=9999");
    let json: Value = http.get_json(&api_url, &cfg.headers, Some(url)).await?;
    let arr = json
        .get("data")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("DuckScans missing chapters data".into()))?;
    let out: Vec<Chapter> = arr
        .iter()
        .filter_map(|c| {
            let num_val = c.get("chapterNumber").or_else(|| c.get("number"))?;
            let num = num_val.as_f64().map(|n| n as f32);
            let num_str = num_val
                .as_str()
                .map(|s| s.to_string())
                .or_else(|| num_val.as_f64().map(|n| format!("{n}").trim_end_matches(".0").to_string()))?;
            let title = c
                .get("title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| format!("Bölüm {num_str} - {s}"))
                .unwrap_or_else(|| format!("Bölüm {num_str}"));
            let ch_url = format!("{b}/seri/{slug}/bolum/{num_str}");
            Some(Chapter {
                id: ch_url.clone(),
                name: title,
                number: num,
                url: ch_url,
                date_upload: None,
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "DuckScans returned 0 chapters".into(),
        ));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    // Hit chapter HTML first so visitor cookie (dsv) is set in jar
    let _ = http.get_text(url, &cfg.headers, Some(b)).await;
    let parts: Vec<&str> = url.trim_matches('/').split('/').collect();
    if parts.len() < 3 {
        return Err(SourceError::ParseMismatch(format!(
            "Invalid DuckScans chapter URL: {url}"
        )));
    }
    let series = parts[parts.len() - 3];
    let number = parts[parts.len() - 1];
    let api_url = format!("{b}/api/chapters?series={series}&chapter={number}&includepages=true&limit=1");
    let json: Value = http.get_json(&api_url, &cfg.headers, Some(url)).await?;
    let arr = json
        .pointer("/data/0/pages")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("DuckScans missing chapter pages".into()))?;
    let out: Vec<Page> = arr
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| {
            let path = p.as_str()?;
            Some(Page {
                index: idx,
                image_url: resolve_img(b, path),
                referer: Some(url.to_string()),
                headers: Default::default(),
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "DuckScans returned 0 pages".into(),
        ));
    }
    Ok(out)
}
