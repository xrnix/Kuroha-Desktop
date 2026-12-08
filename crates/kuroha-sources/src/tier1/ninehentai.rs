use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn img_base(cfg: &SourceConfig) -> String {
    let host = base(cfg).split("://").nth(1).unwrap_or("9hentai.so");
    format!("https://i.{host}/images")
}

async fn search_api(
    http: &HttpClient,
    cfg: &SourceConfig,
    text: &str,
    page: u32,
    sort: u32,
) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let ib = img_base(cfg);
    let url = format!("{b}/api/getBook");
    let body = serde_json::json!({
        "search": {
            "text": text,
            "page": page.saturating_sub(1),
            "sort": sort,
            "pages": { "range": [0, 2000] },
            "tag": { "items": { "included": [], "excluded": [] } }
        }
    })
    .to_string();
    let resp = http.post_json_text(&url, &body, &cfg.headers, Some(b)).await?;
    let val: Value = serde_json::from_str(&resp)
        .map_err(|e| SourceError::ParseMismatch(format!("NineHentai JSON error: {e}")))?;
    let arr = val
        .get("results")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("NineHentai missing results".into()))?;
    let out: Vec<Manga> = arr
        .iter()
        .filter_map(|m| {
            let id = m.get("id")?.as_u64()?;
            let title = m.get("title")?.as_str()?.to_string();
            let total_page = m.get("total_page").and_then(|v| v.as_u64()).unwrap_or(1);
            let m_url = format!("{b}/g/{id}/#{total_page}");
            Some(Manga {
                id: m_url.clone(),
                title,
                url: m_url,
                cover_url: Some(format!("{ib}/{id}/cover.jpg")),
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
    let items = search_api(http, cfg, "", page, 1).await?;
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(
            "NineHentai popular returned 0 items".into(),
        ));
    }
    Ok(items)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    search_api(http, cfg, query, page, 0).await
}

fn id_from_url(url: &str) -> Result<u64> {
    let clean = url.split('#').next().unwrap_or(url);
    clean
        .trim_matches('/')
        .rsplit('/')
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| SourceError::ParseMismatch(format!("Invalid NineHentai URL: {url}")))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let b = base(cfg);
    let ib = img_base(cfg);
    let id = id_from_url(url)?;
    let api_url = format!("{b}/api/getBookByID");
    let body = serde_json::json!({ "id": id }).to_string();
    let resp = http
        .post_json_text(&api_url, &body, &cfg.headers, Some(b))
        .await?;
    let val: Value = serde_json::from_str(&resp)
        .map_err(|e| SourceError::ParseMismatch(format!("NineHentai details JSON: {e}")))?;
    let r = val
        .get("results")
        .ok_or_else(|| SourceError::ParseMismatch("NineHentai missing results".into()))?;
    let title = r
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url: Some(format!("{ib}/{id}/cover.jpg")),
        author: None,
        description: None,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(_http: &HttpClient, _cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    Ok(vec![Chapter {
        id: url.to_string(),
        name: "Chapter".to_string(),
        number: Some(1.0),
        url: url.to_string(),
        date_upload: None,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let ib = img_base(cfg);
    let id = id_from_url(url)?;
    let api_url = format!("{b}/api/getBookByID");
    let body = serde_json::json!({ "id": id }).to_string();
    let resp = http
        .post_json_text(&api_url, &body, &cfg.headers, Some(b))
        .await?;
    let val: Value = serde_json::from_str(&resp)
        .map_err(|e| SourceError::ParseMismatch(format!("NineHentai book JSON: {e}")))?;
    let total = val
        .pointer("/results/total_page")
        .and_then(|v| v.as_u64())
        .unwrap_or(1);
    let srv = val
        .pointer("/results/image_server")
        .and_then(|v| v.as_str())
        .filter(|s| s.starts_with("http"))
        .map(|s| s.trim_end_matches('/').to_string())
        .unwrap_or_else(|| format!("{ib}/{id}"));
    Ok((1..=total)
        .map(|i| Page {
            index: (i - 1) as usize,
            image_url: format!("{srv}/{i}.jpg"),
            referer: Some(b.to_string()),
            headers: Default::default(),
        })
        .collect())
}
