//! Keyoapp (v2) hosted sources.
//!
//! Keyoapp sites expose an Ajax search endpoint returning `{ html, has_more }`
//! and a chapters endpoint returning `{ rows_html }`. The listing markup uses
//! `a.group[href]` cards with an `h2` title and `img[data-src]` cover.

use std::collections::HashMap;

use serde_json::Value;

use crate::error::{Result, SourceError};
use crate::html::{
    collect_manga_cards, collect_page_images, doc_first_text, extract_chapter_number,
    extract_image_attr, first_text, parse_html, resolve_url, select, select_in,
};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn xhr_headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    h.insert("Accept".into(), "application/json, text/javascript, */*; q=0.01".into());
    h
}

fn api_url(cfg: &SourceConfig, page: u32, query: Option<&str>) -> String {
    let base = cfg.base_url.trim_end_matches('/');
    let offset = page.saturating_sub(1) * 20;
    let mut url = format!("{base}/?_ajax=search&offset={offset}");
    if let Some(q) = query {
        if !q.is_empty() {
            let enc: String = url::form_urlencoded::byte_serialize(q.as_bytes()).collect();
            url.push_str("&q=");
            url.push_str(&enc);
        }
    } else {
        url.push_str("&sort=popular");
    }
    url
}

fn parse_cards(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = parse_html(html);
    let mut out = Vec::new();
    for el in select(&doc, "a.group[href]") {
        let Some(href) = el.value().attr("href") else {
            continue;
        };
        let Some(url) = resolve_url(&cfg.base_url, href) else {
            continue;
        };
        let title = first_text(el, "h2").unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let cover_url = select_in(el, "img")
            .into_iter()
            .next()
            .and_then(|img| extract_image_attr(img, &cfg.image_attrs, &cfg.base_url));
        let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(&url).to_string();
        out.push(Manga {
            id,
            title,
            url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    out
}

async fn fetch_list(
    http: &HttpClient,
    cfg: &SourceConfig,
    page: u32,
    query: Option<&str>,
) -> Result<Vec<Manga>> {
    let url = api_url(cfg, page, query);
    let text = match http
        .get_text(&url, &xhr_headers(cfg), Some(&cfg.base_url))
        .await
    {
        Ok(t) => t,
        Err(SourceError::HttpStatus { status: 404, .. }) => {
            if page > 1 {
                return Ok(vec![]);
            }
            let fallback_url = format!("{}/", cfg.base_url.trim_end_matches('/'));
            http.get_text(&fallback_url, &cfg.headers, Some(&cfg.base_url))
                .await?
        }
        Err(e) => return Err(e),
    };
    if let Ok(json) = serde_json::from_str::<Value>(&text) {
        if let Some(html) = json.get("html").and_then(|v| v.as_str()) {
            let out = parse_cards(html, cfg);
            if !out.is_empty() {
                return Ok(out);
            }
        }
    }
    if page > 1 {
        return Ok(vec![]);
    }
    // Some deployments serve the full page instead of the Ajax fragment.
    let doc = parse_html(&text);
    let mut out = parse_cards(&text, cfg);
    if out.is_empty() {
        for (url, title, cover_url) in collect_manga_cards(&doc, &cfg.base_url, &cfg.base_url, &cfg.image_attrs) {
            let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(&url).to_string();
            out.push(Manga {
                id,
                title,
                url,
                cover_url,
                author: None,
                description: None,
                genres: vec![],
                status: None,
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Keyoapp list matched 0 items for {}",
            cfg.id
        )));
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    fetch_list(http, cfg, page, None).await
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    fetch_list(http, cfg, page, Some(query)).await
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url).to_string();
    let title = doc_first_text(&doc, "h1")
        .or_else(|| crate::html::meta_title(&doc))
        .unwrap_or_else(|| id.clone());
    let cover_url = select(&doc, "meta[property='og:image']")
        .into_iter()
        .next()
        .and_then(|el| el.value().attr("content"))
        .and_then(|src| resolve_url(&cfg.base_url, src));
    let description = doc_first_text(&doc, "#series-desc");
    let author = doc_first_text(&doc, "p.l2-by").map(|s| s.trim_start_matches("By ").to_string());
    let genres: Vec<String> = select(&doc, "a[href*='?browse&tag']")
        .into_iter()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .collect();
    Ok(Manga {
        id,
        title,
        url: url.to_string(),
        cover_url,
        author,
        description,
        genres,
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let slug = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(url)
        .to_string();
    let base = cfg.base_url.trim_end_matches('/');
    let api = format!("{base}/?_chapters_html=1&series_slug={slug}");
    let text = http
        .get_text(&api, &xhr_headers(cfg), Some(&cfg.base_url))
        .await?;
    let rows = serde_json::from_str::<Value>(&text)
        .ok()
        .and_then(|v| v.get("rows_html").and_then(|r| r.as_str()).map(str::to_string))
        .unwrap_or(text);
    let doc = parse_html(&rows);
    let mut unlocked = Vec::new();
    let mut locked = Vec::new();
    for el in select(&doc, "a.chapter-row[href]") {
        let Some(href) = el.value().attr("href") else {
            continue;
        };
        let Some(ch_url) = resolve_url(&cfg.base_url, href) else {
            continue;
        };
        let is_locked = el.value().attr("data-ch-locked") == Some("1");
        let mut name = el
            .value()
            .attr("data-ch-label")
            .map(str::to_string)
            .or_else(|| first_text(el, ".ch-label, .chapter-label, span"))
            .unwrap_or_else(|| el.text().collect::<String>().trim().to_string());
        if name.is_empty() {
            name = ch_url.clone();
        }
        if is_locked {
            name = format!("🔒 {name}");
        }
        let chapter = Chapter {
            id: ch_url.clone(),
            number: extract_chapter_number(&name),
            name,
            url: ch_url,
            date_upload: None,
        };
        if is_locked {
            locked.push(chapter);
        } else {
            unlocked.push(chapter);
        }
    }
    // Prefer readable chapters: locked rows have no page images.
    let mut out = if unlocked.is_empty() { locked } else { unlocked };
    if out.is_empty() {
        for (ch_url, name) in crate::html::collect_chapter_links(&doc, &cfg.base_url, url) {
            out.push(Chapter {
                id: ch_url.clone(),
                number: extract_chapter_number(&name),
                name,
                url: ch_url,
                date_upload: None,
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Keyoapp chapters empty at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let mut urls: Vec<String> = select(&doc, "#strip-reader img.reader-page, img.reader-page")
        .into_iter()
        .filter_map(|img| {
            img.value()
                .attr("src")
                .and_then(|src| resolve_url(&cfg.base_url, src))
        })
        .collect();
    if urls.is_empty() {
        urls = collect_page_images(&doc, &html, &cfg.base_url, &cfg.image_attrs);
    }
    if urls.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Keyoapp pages empty at {url}"
        )));
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(index, image_url)| Page {
            index,
            image_url,
            referer: Some(url.to_string()),
            headers: Default::default(),
        })
        .collect())
}
