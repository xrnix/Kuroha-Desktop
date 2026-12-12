use crate::error::{Result, SourceError};
use crate::html::{extract_chapter_number, normalize_cover_url};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use serde_json::Value;
use std::collections::HashMap;
use url::Url;

const APP_HOST: &str = "appswat.com";
const API_BASE: &str = "https://appswat.com/v2/api/v2";

/// Rewrite any website-host URL (such as `meshmanga.com` or `swatmanhua.com`)
/// to `appswat.com` to avoid decoy-banner image redirects.
pub fn to_app_host(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Ok(mut parsed) = Url::parse(trimmed) {
        let _ = parsed.set_scheme("https");
        let _ = parsed.set_host(Some(APP_HOST));
        return parsed.to_string();
    }
    trimmed.to_string()
}

fn api_url(cfg: &SourceConfig, path_or_url: &str) -> String {
    let base = cfg
        .selectors
        .api_base
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(API_BASE)
        .trim_end_matches('/');
    if path_or_url.starts_with("http://") || path_or_url.starts_with("https://") {
        to_app_host(path_or_url)
    } else {
        let rel = if let Some(idx) = path_or_url.find("/v2/api/v2/") {
            &path_or_url[idx + "/v2/api/v2".len()..]
        } else {
            path_or_url
        };
        format!("{base}/{}", rel.trim_start_matches('/'))
    }
}

fn parse_manga(cfg: &SourceConfig, raw: &Value) -> Option<Manga> {
    let id = raw
        .get("id")
        .or_else(|| raw.get("serie_id"))
        .map(|v| v.to_string().trim_matches('"').to_string())
        .filter(|s| !s.is_empty() && s != "null")?;
    let title = raw
        .get("title")
        .or_else(|| raw.get("name"))
        .and_then(|v| v.as_str())
        .unwrap_or("Untitled")
        .trim()
        .to_string();
    let cover_url = raw
        .get("poster")
        .and_then(|p| {
            p.get("medium")
                .or_else(|| p.get("large"))
                .or_else(|| p.get("thumbnail"))
                .and_then(|v| v.as_str())
                .or_else(|| p.as_str())
        })
        .map(to_app_host)
        .map(|u| normalize_cover_url(&u));

    let base = cfg
        .selectors
        .api_base
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(API_BASE)
        .trim_end_matches('/');
    let full_url = format!("{base}/series/{id}/");
    Some(Manga {
        id,
        title,
        url: full_url,
        cover_url,
        author: None,
        description: None,
        genres: vec![],
        status: None,
    })
}

async fn get_json(http: &HttpClient, cfg: &SourceConfig, path_or_url: &str) -> Result<Value> {
    let target = api_url(cfg, path_or_url);
    let referer = format!("https://{APP_HOST}/");
    http.get_json(&target, &cfg.headers, Some(&referer)).await
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let root = get_json(
        http,
        cfg,
        &format!(
            "/series/?order_by=-followers_count&page_size=100&page={}",
            page.max(1)
        ),
    )
    .await?;
    let items: Vec<Manga> = root
        .get("results")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| parse_manga(cfg, v)).collect())
        .unwrap_or_default();
    if items.is_empty() && page <= 1 {
        return Err(SourceError::ParseMismatch("MangaSwat popular returned 0 items".into()));
    }
    Ok(items)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    if query.trim().is_empty() && filters.sort.as_deref() == Some("latest") {
        let root = get_json(
            http,
            cfg,
            &format!("/series/?page_size=100&page={}", page.max(1)),
        )
        .await?;
        return Ok(root
            .get("results")
            .and_then(|v| v.as_array())
            .map(|arr| arr.iter().filter_map(|v| parse_manga(cfg, v)).collect())
            .unwrap_or_default());
    }
    let encoded: String = url::form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
    let root = get_json(
        http,
        cfg,
        &format!("/series/?search={encoded}&page_size=100&page={}", page.max(1)),
    )
    .await?;
    Ok(root
        .get("results")
        .and_then(|v| v.as_array())
        .map(|arr| arr.iter().filter_map(|v| parse_manga(cfg, v)).collect())
        .unwrap_or_default())
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let root = get_json(http, cfg, url).await?;
    let mut manga = parse_manga(cfg, &root)
        .ok_or_else(|| SourceError::ParseMismatch("MangaSwat details missing id".into()))?;
    manga.url = to_app_host(url);
    manga.description = root
        .get("story")
        .or_else(|| root.get("description"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    manga.author = root
        .get("author")
        .and_then(|a| a.get("name"))
        .and_then(|n| n.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    if let Some(status_id) = root
        .get("status")
        .and_then(|s| s.get("id"))
        .and_then(|v| v.as_i64())
    {
        manga.status = match status_id {
            79 => Some("Ongoing".to_string()),
            80 => Some("Completed".to_string()),
            81 => Some("On Hiatus".to_string()),
            _ => None,
        };
    }
    let mut genres = Vec::new();
    if let Some(type_name) = root
        .get("type")
        .and_then(|t| t.get("name"))
        .and_then(|n| n.as_str())
    {
        genres.push(type_name.to_string());
    }
    if let Some(arr) = root.get("genres").and_then(|v| v.as_array()) {
        for item in arr {
            if let Some(name) = item.get("name").and_then(|n| n.as_str()) {
                genres.push(name.to_string());
            }
        }
    }
    manga.genres = genres;
    Ok(manga)
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let series_id = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(url);

    let mut list = Vec::new();
    for page in 1u32..=20 {
        let root = get_json(
            http,
            cfg,
            &format!("/chapters/?serie={series_id}&order_by=-order&page_size=200&page={page}"),
        )
        .await?;

        if let Some(arr) = root.get("results").and_then(|v| v.as_array()) {
            for raw in arr {
                let Some(ch_id) = raw
                    .get("id")
                    .map(|v| v.to_string().trim_matches('"').to_string())
                    .filter(|s| !s.is_empty() && s != "null")
                else {
                    continue;
                };
                let name = raw
                    .get("chapter")
                    .or_else(|| raw.get("title"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Chapter")
                    .trim()
                    .to_string();
                let ch_url = api_url(cfg, &format!("/chapters/{ch_id}/"));
                let number = extract_chapter_number(&name);
                let date_upload = raw
                    .get("created_at")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                list.push(Chapter {
                    id: ch_id,
                    name,
                    url: ch_url,
                    number,
                    date_upload,
                });
            }
        }
        if root.get("next").and_then(|n| n.as_str()).is_none() {
            break;
        }
    }
    Ok(list)
}

pub fn parse_pages_from_json(root: &Value, referer: &str) -> Vec<Page> {
    let Some(arr) = root
        .get("images")
        .or_else(|| root.get("pages"))
        .and_then(|v| v.as_array())
    else {
        return Vec::new();
    };
    let mut entries: Vec<(i64, usize, String)> = arr
        .iter()
        .enumerate()
        .filter_map(|(idx, item)| {
            let url = item
                .get("image")
                .or_else(|| item.get("url"))
                .and_then(|v| v.as_str())?;
            let order = item
                .get("order")
                .and_then(|v| v.as_i64())
                .unwrap_or(idx as i64);
            Some((order, idx, to_app_host(url)))
        })
        .collect();
    entries.sort_by_key(|(order, idx, _)| (*order, *idx));
    entries
        .into_iter()
        .enumerate()
        .map(|(index, (_, _, image_url))| Page {
            index,
            image_url,
            referer: Some(referer.to_string()),
            headers: HashMap::new(),
        })
        .collect()
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let root = get_json(http, cfg, url).await?;
    let referer = format!("https://{APP_HOST}/");
    let out = parse_pages_from_json(&root, &referer);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("MangaSwat chapter returned 0 pages".into()));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn rewrites_cached_website_host_to_appswat() {
        assert_eq!(
            to_app_host("https://meshmanga.com/v2/media/series/test/0001.webp"),
            "https://appswat.com/v2/media/series/test/0001.webp"
        );
        assert_eq!(
            to_app_host("http://swatmanhua.com/v2/api/v2/chapters/123/"),
            "https://appswat.com/v2/api/v2/chapters/123/"
        );
    }

    #[test]
    fn sorts_pages_by_order_and_rewrites_host() {
        let payload = json!({
            "images": [
                { "image": "https://meshmanga.com/v2/media/p3.webp", "order": 3 },
                { "image": "https://meshmanga.com/v2/media/p1.webp", "order": 1 },
                { "image": "https://appswat.com/v2/media/p2.webp", "order": 2 }
            ]
        });
        let pages = parse_pages_from_json(&payload, "https://appswat.com/");
        assert_eq!(pages.len(), 3);
        assert_eq!(pages[0].image_url, "https://appswat.com/v2/media/p1.webp");
        assert_eq!(pages[1].image_url, "https://appswat.com/v2/media/p2.webp");
        assert_eq!(pages[2].image_url, "https://appswat.com/v2/media/p3.webp");
    }
}
