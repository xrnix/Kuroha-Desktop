use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::OnceLock;
use tokio::sync::Mutex;

#[derive(Clone)]
struct Session {
    access_token: String,
    old_api_token: String,
}

static SESSION: OnceLock<Mutex<Option<Session>>> = OnceLock::new();

fn api_base(cfg: &SourceConfig) -> String {
    let b = cfg.base_url.trim_end_matches('/');
    let host = b
        .split("://")
        .nth(1)
        .unwrap_or("toonsutra.com")
        .trim_start_matches("www.");
    format!("https://api.{host}/api")
}

fn lang_id(lang: &str) -> u32 {
    match lang {
        "en" => 1,
        "hi" => 2,
        "ta" => 3,
        "te" => 4,
        "id" => 5,
        "kn" => 7,
        "gu" => 8,
        "mr" => 9,
        "ml" => 10,
        "bn" => 11,
        "es" => 12,
        "pt" => 13,
        _ => 1,
    }
}

async fn get_session(http: &HttpClient, cfg: &SourceConfig) -> Result<Session> {
    let lock = SESSION.get_or_init(|| Mutex::new(None));
    let mut guard = lock.lock().await;
    if let Some(s) = guard.as_ref() {
        return Ok(s.clone());
    }
    let url = format!("{}/v4.0/user/sign-up-guest-user", api_base(cfg));
    let body = serde_json::json!({ "device_id": "kuroha-0000-4000-8000-000000000001" }).to_string();
    let resp = http
        .post_json_text(&url, &body, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let val: Value = serde_json::from_str(&resp)
        .map_err(|e| SourceError::ParseMismatch(format!("Toonsutra guest signup JSON error: {e}")))?;
    let tokens = val
        .get("data")
        .and_then(|d| d.get("tokens"))
        .ok_or_else(|| SourceError::ParseMismatch("Toonsutra missing guest tokens".into()))?;
    let session = Session {
        access_token: tokens
            .get("accessToken")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        old_api_token: tokens
            .get("oldApiAccessToken")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    };
    *guard = Some(session.clone());
    Ok(session)
}

async fn api_get(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Value> {
    let s = get_session(http, cfg).await?;
    let mut hdrs: HashMap<String, String> = cfg.headers.clone();
    hdrs.insert("authorization".into(), s.access_token);
    hdrs.insert("auth".into(), s.old_api_token);
    hdrs.insert("os".into(), "web".into());
    http.get_json(url, &hdrs, Some(&cfg.base_url)).await
}

fn strip_expiry(url: &str) -> String {
    url.split('?')
        .next()
        .unwrap_or(url)
        .to_string()
}

fn parse_comic(c: &Value) -> Option<Manga> {
    let id = c.get("comic_id")?.as_u64()?;
    let title = c
        .get("name")
        .or_else(|| c.get("comic_name"))
        .and_then(|v| v.as_str())?
        .trim()
        .to_string();
    let cover_url = c
        .get("comic_thumbnail")
        .and_then(|v| v.as_str())
        .map(strip_expiry);
    let url = format!("/comic/{id}");
    Some(Manga {
        id: url.clone(),
        title,
        url,
        cover_url,
        author: c
            .get("author_name")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string()),
        description: None,
        genres: vec![],
        status: None,
    })
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let lid = lang_id(&cfg.lang);
    let offset = (page.saturating_sub(1)) * 30;
    let url = format!(
        "{}/v3.0/mobile-app/comic?filter[language_id]={lid}&offset={offset}&limit=30",
        api_base(cfg)
    );
    let json = api_get(http, cfg, &url).await?;
    let list = json
        .get("result")
        .and_then(|r| r.get("list"))
        .and_then(|l| l.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Toonsutra missing result.list".into()))?;
    let out: Vec<Manga> = list.iter().filter_map(parse_comic).collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Toonsutra popular returned 0 items".into(),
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
    let lid = lang_id(&cfg.lang);
    let offset = (page.saturating_sub(1)) * 30;
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!(
        "{}/v3.0/mobile-app/comic?search[text]={enc}&filter[language_id]={lid}&offset={offset}&limit=30",
        api_base(cfg)
    );
    let json = api_get(http, cfg, &url).await?;
    let list = json
        .get("result")
        .and_then(|r| r.get("list"))
        .and_then(|l| l.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Toonsutra search missing result.list".into()))?;
    Ok(list.iter().filter_map(parse_comic).collect())
}

fn comic_id_from_url(url: &str) -> Result<String> {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .map(|s| s.to_string())
        .ok_or_else(|| SourceError::ParseMismatch(format!("Invalid Toonsutra comic URL: {url}")))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let cid = comic_id_from_url(url)?;
    let api_url = format!(
        "{}/v3.0/mobile-app/comic?filter[comic_id]={cid}",
        api_base(cfg)
    );
    let json = api_get(http, cfg, &api_url).await?;
    let item = json
        .get("result")
        .and_then(|r| r.get("list"))
        .and_then(|l| l.as_array())
        .and_then(|a| a.first())
        .ok_or_else(|| SourceError::ParseMismatch("Toonsutra comic not found".into()))?;
    parse_comic(item).ok_or_else(|| SourceError::ParseMismatch("Toonsutra invalid comic".into()))
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let cid = comic_id_from_url(url)?;
    let mut all_items = Vec::new();
    let mut page = 1u64;
    let mut page_count = 1u64;
    loop {
        let api_url = format!(
            "{}/v3.0/mobile-app/chapter?filter[comic_id]={cid}&offset={page}&limit=100&order_by=asc&sort_by=sequence_number",
            api_base(cfg)
        );
        let json = api_get(http, cfg, &api_url).await?;
        let res = json
            .get("result")
            .ok_or_else(|| SourceError::ParseMismatch("Toonsutra missing result".into()))?;
        if page == 1 {
            page_count = res
                .get("page_count")
                .or_else(|| res.get("pageCount"))
                .and_then(|v| v.as_u64())
                .unwrap_or(1)
                .min(100);
        }
        let list = res
            .get("list")
            .and_then(|l| l.as_array())
            .ok_or_else(|| SourceError::ParseMismatch("Toonsutra missing chapters list".into()))?;
        all_items.extend(list.iter().cloned());
        if page >= page_count || list.is_empty() {
            break;
        }
        page += 1;
    }
    let out: Vec<Chapter> = all_items
        .iter()
        .filter_map(|c| {
            let price = c.get("price").and_then(|v| v.as_u64()).unwrap_or(0);
            let purchased = c
                .get("is_chapter_purchased")
                .and_then(|v| v.as_u64())
                .unwrap_or(0);
            if price > 0 && purchased == 0 {
                return None;
            }
            let ch_id = c.get("chapter_id")?.as_u64()?;
            let name = c.get("name")?.as_str()?.to_string();
            let seq = c
                .get("sequence_number")
                .and_then(|v| v.as_f64())
                .map(|n| n as f32);
            let ch_url = format!("/comic/{cid}/episode/{ch_id}");
            Some(Chapter {
                id: ch_url.clone(),
                name,
                number: seq,
                url: ch_url,
                date_upload: None,
            })
        })
        .rev()
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Toonsutra returned 0 free chapters".into(),
        ));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let ch_id = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .ok_or_else(|| SourceError::ParseMismatch(format!("Invalid Toonsutra chapter URL: {url}")))?;
    let api_url = format!(
        "{}/v4.0/chapter/get-split-images/{ch_id}?offset=0&limit=200&first_offset_started_from=0",
        api_base(cfg)
    );
    let json = api_get(http, cfg, &api_url).await?;
    let list = json
        .get("data")
        .and_then(|d| d.get("list"))
        .and_then(|l| l.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Toonsutra missing split images".into()))?;
    let out: Vec<Page> = list
        .iter()
        .enumerate()
        .filter_map(|(idx, img)| {
            let image_url = img.get("split_img_url")?.as_str()?.to_string();
            Some(Page {
                index: idx,
                image_url,
                referer: Some(cfg.base_url.clone()),
                headers: Default::default(),
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Toonsutra returned 0 pages".into(),
        ));
    }
    Ok(out)
}
