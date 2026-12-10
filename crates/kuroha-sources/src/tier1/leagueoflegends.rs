use std::collections::HashMap;

use serde_json::Value;

use crate::error::{Result, SourceError};
use crate::html::clean_text;
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

const MEEPS: &str = "https://universe-meeps.leagueoflegends.com/v1";
const COMICS: &str = "https://universe-comics.leagueoflegends.com/comics";

fn site_lang(cfg: &SourceConfig) -> String {
    let base = cfg.base_url.trim_end_matches('/');
    let base = base.strip_suffix("/comic").unwrap_or(base);
    base.rsplit('/').next().unwrap_or("en_us").to_string()
}

fn headers() -> HashMap<String, String> {
    [
        (
            "Origin".into(),
            "https://universe.leagueoflegends.com".into(),
        ),
        (
            "Referer".into(),
            "https://universe.leagueoflegends.com/".into(),
        ),
        ("Accept".into(), "application/json".into()),
    ]
    .into_iter()
    .collect()
}

fn strip_html(s: &str) -> String {
    clean_text(&s.replace("</p> ", "</p>").replace("</p>", "\n").replace("<p>", ""))
}

fn comic_from(v: &Value) -> Option<Manga> {
    let title = v.get("title")?.as_str()?.to_string();
    let raw_url = v.get("url")?.as_str()?;
    let slug = raw_url
        .split("/comic/")
        .nth(1)
        .unwrap_or(raw_url)
        .trim_matches('/')
        .to_string();
    if slug.is_empty() {
        return None;
    }
    let cover = v
        .pointer("/background/uri")
        .and_then(|x| x.as_str())
        .map(|x| x.to_string());
    let description = v
        .get("description")
        .and_then(|x| x.as_str())
        .map(strip_html)
        .filter(|x| !x.is_empty());
    let mut genres = Vec::new();
    if let Some(s) = v.get("subtitle").and_then(|x| x.as_str()) {
        if !s.is_empty() {
            genres.push(s.to_string());
        }
    }
    if let Some(arr) = v.get("featured-champions").and_then(|x| x.as_array()) {
        for c in arr {
            if let Some(n) = c.get("name").and_then(|x| x.as_str()) {
                genres.push(n.to_string());
            }
        }
    }
    Some(Manga {
        id: slug.clone(),
        title,
        url: slug,
        cover_url: cover,
        author: None,
        description,
        genres,
        status: None,
    })
}

fn all_comics(hub: &Value) -> Vec<Manga> {
    let mut out = Vec::new();
    for section in ["series", "one-shots"] {
        if let Some(arr) = hub
            .pointer(&format!("/sections/{section}/data"))
            .and_then(|x| x.as_array())
        {
            for v in arr {
                if let Some(m) = comic_from(v) {
                    out.push(m);
                }
            }
        }
    }
    out
}

fn find_comic(hub: &Value, slug: &str) -> Option<Manga> {
    all_comics(hub).into_iter().find(|m| m.url == slug)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let url = format!("{}/{}/comics/index.json", MEEPS, site_lang(cfg));
    let body = http.get_text(&url, &headers(), None).await?;
    let hub: Value = serde_json::from_str(&body)
        .map_err(|e| SourceError::ParseMismatch(format!("LeagueOfLegends hub JSON: {e}")))?;
    let out = all_comics(&hub);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "LeagueOfLegends hub returned 0 comics".into(),
        ));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    _page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let q = query.to_lowercase();
    let mut out = popular(http, cfg, 1).await?;
    out.retain(|m| {
        m.title.to_lowercase().contains(&q)
            || m.genres.iter().any(|g| g.to_lowercase().contains(&q))
    });
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let slug = url.trim_matches('/');
    let series = format!("{}/{}/comics/{}/index.json", MEEPS, site_lang(cfg), slug);
    if let Ok(body) = http.get_text(&series, &headers(), None).await {
        if let Ok(v) = serde_json::from_str::<Value>(&body) {
            let title = v
                .get("name")
                .and_then(|x| x.as_str())
                .or_else(|| v.get("title").and_then(|x| x.as_str()))
                .map(|x| x.to_string());
            if let Some(title) = title {
                return Ok(Manga {
                    id: slug.to_string(),
                    title,
                    url: slug.to_string(),
                    cover_url: v
                        .pointer("/header-image/uri")
                        .and_then(|x| x.as_str())
                        .map(|x| x.to_string()),
                    author: None,
                    description: v
                        .get("description")
                        .and_then(|x| x.as_str())
                        .map(strip_html)
                        .filter(|x| !x.is_empty()),
                    genres: Vec::new(),
                    status: None,
                });
            }
        }
    }

    let hub_url = format!("{}/{}/comics/index.json", MEEPS, site_lang(cfg));
    if let Ok(body) = http.get_text(&hub_url, &headers(), None).await {
        if let Ok(hub) = serde_json::from_str::<Value>(&body) {
            if let Some(m) = find_comic(&hub, slug) {
                return Ok(m);
            }
        }
    }

    Ok(Manga {
        id: slug.to_string(),
        title: slug.rsplit('/').next().unwrap_or(slug).replace('-', " "),
        url: slug.to_string(),
        cover_url: None,
        author: None,
        description: None,
        genres: Vec::new(),
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let slug = url.trim_matches('/');
    if slug.contains('/') {
        return Ok(vec![Chapter {
            id: slug.to_string(),
            name: "One Shot".into(),
            url: slug.to_string(),
            number: Some(0.0),
            date_upload: None,
        }]);
    }

    let api = format!("{}/{}/comics/{}/index.json", MEEPS, site_lang(cfg), slug);
    let body = http.get_text(&api, &headers(), None).await?;
    let v: Value = serde_json::from_str(&body)
        .map_err(|e| SourceError::ParseMismatch(format!("LeagueOfLegends series JSON: {e}")))?;
    let mut out = Vec::new();
    if let Some(arr) = v.get("issues").and_then(|x| x.as_array()) {
        for issue in arr {
            let title = issue
                .get("title")
                .and_then(|x| x.as_str())
                .unwrap_or("Issue")
                .to_string();
            let raw = issue.get("url").and_then(|x| x.as_str()).unwrap_or("");
            let ch = raw
                .split("/comic/")
                .nth(1)
                .unwrap_or(raw)
                .trim_matches('/')
                .to_string();
            if ch.is_empty() {
                continue;
            }
            out.push(Chapter {
                id: ch.clone(),
                name: title,
                url: ch,
                number: issue.get("index").and_then(|x| x.as_f64()).map(|x| x as f32),
                date_upload: None,
            });
        }
    }
    out.reverse();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "LeagueOfLegends series returned 0 issues".into(),
        ));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let ch = url.trim_matches('/');
    let api = format!("{}/{}/{}/index.json", COMICS, site_lang(cfg), ch);
    let body = http.get_text(&api, &headers(), None).await?;
    let v: Value = serde_json::from_str(&body)
        .map_err(|e| SourceError::ParseMismatch(format!("LeagueOfLegends pages JSON: {e}")))?;
    let mut urls = Vec::new();
    for key in ["desktop-pages", "mobile-pages"] {
        if let Some(groups) = v.get(key).and_then(|x| x.as_array()) {
            for group in groups {
                if let Some(imgs) = group.as_array() {
                    for img in imgs {
                        if let Some(u) = img.get("uri").and_then(|x| x.as_str()) {
                            urls.push(u.to_string());
                        }
                    }
                }
            }
            if !urls.is_empty() {
                break;
            }
        }
    }
    if urls.is_empty() {
        return Err(SourceError::ParseMismatch(
            "LeagueOfLegends pages returned 0 images".into(),
        ));
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(i, u)| Page {
            index: i,
            image_url: u,
            referer: Some(api.clone()),
            headers: Default::default(),
        })
        .collect())
}
