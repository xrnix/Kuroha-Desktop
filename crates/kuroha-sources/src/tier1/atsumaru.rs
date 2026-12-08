use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn cdn_url(b: &str, path: &str) -> String {
    if path.starts_with("http://") || path.starts_with("https://") {
        path.to_string()
    } else {
        let host = b.split("://").nth(1).unwrap_or("atsu.moe").trim_end_matches('/');
        let clean = path.trim_start_matches('/').trim_start_matches("static/");
        format!("https://cdn.{host}/static/{clean}")
    }
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let offset = (page.saturating_sub(1)) * 24;
    let url = format!("{b}/api/home2/popular?offset={offset}&limit=24&mediums=Comic&timeframe=daily");
    let json: Value = http.get_json(&url, &cfg.headers, Some(b)).await?;
    let items = json
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Atsumaru missing items".into()))?;
    let out: Vec<Manga> = items
        .iter()
        .filter_map(|m| {
            let id = m.get("id")?.as_str()?.to_string();
            let title = m.get("title")?.as_str()?.to_string();
            let cover_url = m
                .get("image")
                .or_else(|| m.get("poster"))
                .and_then(|v| v.as_str())
                .map(|p| cdn_url(b, p));
            Some(Manga {
                id: id.clone(),
                title,
                url: id,
                cover_url,
                author: None,
                description: None,
                genres: vec![],
                status: None,
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Atsumaru popular returned 0 items".into(),
        ));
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
    let q = if query.trim().is_empty() { "*" } else { query.trim() };
    let enc: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
    let url = format!(
        "{b}/collections/manga/documents/search?q={enc}&query_by=title,englishTitle,otherNames,authors,acronyms&include_fields=id,title,posterMedium&page={page}&per_page=24"
    );
    let json: Value = http.get_json(&url, &cfg.headers, Some(b)).await?;
    let hits = json
        .get("hits")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Atsumaru search missing hits".into()))?;
    Ok(hits
        .iter()
        .filter_map(|h| {
            let m = h.get("document").unwrap_or(h);
            let id = m.get("id")?.as_str()?.to_string();
            let title = m.get("title")?.as_str()?.to_string();
            let cover_url = m
                .get("posterMedium")
                .or_else(|| m.get("image"))
                .or_else(|| m.get("poster"))
                .and_then(|v| v.as_str())
                .map(|p| cdn_url(b, p));
            Some(Manga {
                id: id.clone(),
                title,
                url: id,
                cover_url,
                author: None,
                description: None,
                genres: vec![],
                status: None,
            })
        })
        .collect())
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, id: &str) -> Result<Manga> {
    let b = base(cfg);
    let mid = id.trim_matches('/').rsplit('/').next().unwrap_or(id);
    let url = format!("{b}/api/manga/page?id={mid}");
    let json: Value = http.get_json(&url, &cfg.headers, Some(b)).await?;
    let mp = json
        .get("mangaPage")
        .ok_or_else(|| SourceError::ParseMismatch("Atsumaru missing mangaPage".into()))?;
    let title = mp
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let cover_url = mp
        .pointer("/poster/image")
        .or_else(|| mp.get("image"))
        .and_then(|v| v.as_str())
        .map(|p| cdn_url(b, p));
    let description = mp
        .get("synopsis")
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
    let url = format!("{b}/api/manga/allChapters?mangaId={mid}");
    let json: Value = http.get_json(&url, &cfg.headers, Some(b)).await?;
    let arr = json
        .get("chapters")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Atsumaru missing chapters".into()))?;
    let out: Vec<Chapter> = arr
        .iter()
        .filter_map(|c| {
            let cid = c.get("id")?.as_str()?;
            let num = c.get("number").and_then(|v| v.as_f64()).map(|n| n as f32);
            let name = c
                .get("title")
                .and_then(|v| v.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .unwrap_or_else(|| {
                    num.map(|n| format!("Chapter {n}"))
                        .unwrap_or_else(|| cid.to_string())
                });
            let ch_url = format!("{mid}/{cid}");
            Some(Chapter {
                id: ch_url.clone(),
                name,
                number: num,
                url: ch_url,
                date_upload: None,
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Atsumaru returned 0 chapters".into(),
        ));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let parts: Vec<&str> = url.trim_matches('/').split('/').collect();
    if parts.len() < 2 {
        return Err(SourceError::ParseMismatch(format!(
            "Invalid Atsumaru chapter URL: {url}"
        )));
    }
    let mid = parts[parts.len() - 2];
    let cid = parts[parts.len() - 1];
    let api_url = format!("{b}/api/read/chapter?mangaId={mid}&chapterId={cid}");
    let json: Value = http.get_json(&api_url, &cfg.headers, Some(b)).await?;
    let arr = json
        .pointer("/readChapter/pages")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Atsumaru missing pages".into()))?;
    let out: Vec<Page> = arr
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| {
            let img = p.get("image")?.as_str()?;
            Some(Page {
                index: idx,
                image_url: cdn_url(b, img),
                referer: Some(b.to_string()),
                headers: Default::default(),
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Atsumaru returned 0 pages".into(),
        ));
    }
    Ok(out)
}
