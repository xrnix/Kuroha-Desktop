use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

const API: &str = "https://api.simply-hentai.com/v3";

fn lang_name(lang: &str) -> &str {
    match lang {
        "en" => "english",
        "ja" => "japanese",
        "zh" => "chinese",
        "ko" => "korean",
        "es" => "spanish",
        "ru" => "russian",
        "fr" => "french",
        "de" => "german",
        "it" => "italian",
        "pl" => "polish",
        other => other,
    }
}

fn slug_from_url(url: &str) -> Option<String> {
    let trimmed = url.trim_end_matches('/');
    let parts: Vec<&str> = trimmed.split('/').filter(|s| !s.is_empty()).collect();
    // /<series_slug>/<album_slug> or https://.../<series_slug>/<album_slug>
    if trimmed.starts_with("http") && parts.len() >= 4 {
        Some(parts[parts.len() - 1].to_string())
    } else if parts.len() >= 2 {
        Some(parts[parts.len() - 1].to_string())
    } else {
        parts.last().map(|s| s.to_string())
    }
}

fn parse_album_item(obj: &Value) -> Option<Manga> {
    let title = obj.get("title")?.as_str()?.trim().to_string();
    let slug = obj.get("slug")?.as_str()?;
    let series_slug = obj
        .get("series")
        .and_then(|s| s.get("slug"))
        .and_then(|s| s.as_str())
        .unwrap_or("series");
    let cover_url = obj
        .get("preview")
        .and_then(|p| p.get("sizes"))
        .and_then(|s| s.get("thumb").or_else(|| s.get("full")))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let url = format!("/{series_slug}/{slug}");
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
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let ln = lang_name(&cfg.lang);
    let url = format!("{API}/tag/{ln}?type=language&page={page}");
    let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    let albums = json
        .get("data")
        .and_then(|d| d.get("albums"))
        .and_then(|a| a.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("SimplyHentai missing data.albums".into()))?;
    let items: Vec<Manga> = albums.iter().filter_map(parse_album_item).collect();
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(
            "SimplyHentai popular returned 0 items".into(),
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
    let ln = lang_name(&cfg.lang);
    let cap_lang = {
        let mut c = ln.chars();
        match c.next() {
            None => String::new(),
            Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        }
    };
    let enc_q: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let enc_l: String = url::form_urlencoded::byte_serialize(cap_lang.as_bytes()).collect();
    let url = format!(
        "{API}/search/complex?query={enc_q}&page={page}&filter[language][0]={enc_l}"
    );
    let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    let arr = json
        .get("data")
        .and_then(|d| d.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("SimplyHentai search missing data".into()))?;
    Ok(arr
        .iter()
        .filter_map(|w| w.get("object").and_then(parse_album_item))
        .collect())
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let slug = slug_from_url(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Invalid SimplyHentai URL: {url}")))?;
    let enc_slug: String = url::form_urlencoded::byte_serialize(slug.as_bytes()).collect();
    let api_url = format!("{API}/manga/{enc_slug}");
    let json: Value = http
        .get_json(&api_url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let data = json
        .get("data")
        .ok_or_else(|| SourceError::ParseMismatch("SimplyHentai missing data".into()))?;
    let mut manga = parse_album_item(data)
        .ok_or_else(|| SourceError::ParseMismatch("SimplyHentai invalid album".into()))?;
    manga.description = data
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    manga.genres = data
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("title").and_then(|s| s.as_str()).map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();
    Ok(manga)
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let slug = slug_from_url(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Invalid SimplyHentai URL: {url}")))?;
    let enc_slug: String = url::form_urlencoded::byte_serialize(slug.as_bytes()).collect();
    let api_url = format!("{API}/manga/{enc_slug}");
    let json: Value = http
        .get_json(&api_url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let data = json
        .get("data")
        .ok_or_else(|| SourceError::ParseMismatch("SimplyHentai missing data".into()))?;
    let series_slug = data
        .get("series")
        .and_then(|s| s.get("slug"))
        .and_then(|s| s.as_str())
        .unwrap_or("series");
    let album_slug = data
        .get("slug")
        .and_then(|s| s.as_str())
        .unwrap_or(&slug);
    let ch_url = format!("/{series_slug}/{album_slug}/all-pages");
    Ok(vec![Chapter {
        id: ch_url.clone(),
        name: "Chapter".to_string(),
        number: Some(1.0),
        url: ch_url,
        date_upload: None,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    // url is /<series>/<album>/all-pages
    let parts: Vec<&str> = url.trim_matches('/').split('/').collect();
    let slug = if parts.len() >= 2 && parts.last() == Some(&"all-pages") {
        parts[parts.len() - 2]
    } else if let Some(last) = parts.last() {
        last
    } else {
        return Err(SourceError::ParseMismatch(format!(
            "Invalid SimplyHentai chapter URL: {url}"
        )));
    };
    let enc_slug: String = url::form_urlencoded::byte_serialize(slug.as_bytes()).collect();
    let api_url = format!("{API}/manga/{enc_slug}/pages");
    let json: Value = http
        .get_json(&api_url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let arr = json
        .get("data")
        .and_then(|d| d.get("pages"))
        .and_then(|p| p.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("SimplyHentai missing data.pages".into()))?;
    let pages: Vec<Page> = arr
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| {
            let full = p
                .get("sizes")
                .and_then(|s| s.get("full").or_else(|| s.get("thumb")))
                .and_then(|v| v.as_str())?;
            Some(Page {
                index: idx,
                image_url: full.to_string(),
                referer: Some(cfg.base_url.clone()),
                headers: Default::default(),
            })
        })
        .collect();
    if pages.is_empty() {
        return Err(SourceError::ParseMismatch(
            "SimplyHentai returned 0 pages".into(),
        ));
    }
    Ok(pages)
}
