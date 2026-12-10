use std::collections::HashSet;

use scraper::{Html, Selector};

use crate::error::{Result, SourceError};
use crate::html::{clean_text, extract_image_attr, resolve_url};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn parse_categories(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("#categories-7 ul li.cat-item a").unwrap();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for a in doc.select(&sel) {
        let href = a.value().attr("href").unwrap_or("").to_string();
        if href.is_empty() || !seen.insert(href.clone()) {
            continue;
        }
        let title = clean_text(&a.text().collect::<String>());
        if title.is_empty() {
            continue;
        }
        out.push(Manga {
            id: href.trim_matches('/').to_string(),
            title,
            url: href,
            cover_url: None,
            author: None,
            description: None,
            genres: Vec::new(),
            status: Some("ongoing".into()),
        });
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let html = http
        .get_text(&cfg.base_url, &cfg.headers, None)
        .await?;
    let out = parse_categories(&html, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "TheLibraryOfOhara homepage returned 0 categories".into(),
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
    out.retain(|m| m.title.to_lowercase().contains(&q));
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let abs = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let h1 = Selector::parse("h1.page-title").unwrap();
    let art_img = Selector::parse("article img").unwrap();
    let title = doc
        .select(&h1)
        .next()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .unwrap_or_default()
        .trim_start_matches("Category: ")
        .to_string();
    let cover = doc
        .select(&art_img)
        .next()
        .and_then(|i| extract_image_attr(i, &cfg.image_attrs, &cfg.base_url));
    Ok(Manga {
        id: url.trim_matches('/').to_string(),
        title: if title.is_empty() {
            "The Library of Ohara".into()
        } else {
            title
        },
        url: url.to_string(),
        cover_url: cover,
        author: None,
        description: None,
        genres: Vec::new(),
        status: Some("ongoing".into()),
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let mut next = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for _ in 0..25 {
        let html = http.get_text(&next, &cfg.headers, None).await?;
        let (rows, prev): (Vec<(String, String, Option<String>)>, Option<String>) = {
            let doc = Html::parse_document(&html);
            let art = Selector::parse("article").unwrap();
            let link = Selector::parse("a.entry-thumbnail").unwrap();
            let title = Selector::parse("h2.entry-title a").unwrap();
            let time = Selector::parse("span.posted-on time").unwrap();
            let nav = Selector::parse("div.nav-previous a").unwrap();
            let mut rows = Vec::new();
            for a in doc.select(&art) {
                let href = a
                    .select(&link)
                    .next()
                    .and_then(|l| l.value().attr("href"))
                    .unwrap_or("")
                    .to_string();
                let name = a
                    .select(&title)
                    .next()
                    .map(|t| clean_text(&t.text().collect::<String>()))
                    .unwrap_or_default();
                if href.is_empty() || name.is_empty() {
                    continue;
                }
                let date = a
                    .select(&time)
                    .next()
                    .and_then(|t| t.value().attr("datetime"))
                    .map(|s| s.to_string());
                rows.push((href, name, date));
            }
            let prev = doc
                .select(&nav)
                .next()
                .and_then(|a| a.value().attr("href"))
                .map(|s| s.to_string());
            (rows, prev)
        };
        if rows.is_empty() {
            break;
        }
        for (href, name, date) in rows {
            let abs = resolve_url(&cfg.base_url, &href).unwrap_or(href);
            if seen.insert(abs.clone()) {
                out.push(Chapter {
                    id: abs.clone(),
                    name,
                    url: abs,
                    number: None,
                    date_upload: date,
                });
            }
        }
        match prev {
            Some(p) => next = resolve_url(&cfg.base_url, &p).unwrap_or(p),
            None => break,
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "TheLibraryOfOhara category returned 0 chapters".into(),
        ));
    }
    for (i, c) in out.iter_mut().enumerate() {
        c.number = Some(i as f32);
    }
    out.reverse();
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let abs = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let sel = Selector::parse(
        "div.entry-content a img, div.entry-content img.size-full, div.entry-content img",
    )
    .unwrap();
    let mut urls = Vec::new();
    let mut seen = HashSet::new();
    for img in doc.select(&sel) {
        let raw = img
            .value()
            .attr("data-orig-file")
            .or_else(|| img.value().attr("data-src"))
            .or_else(|| img.value().attr("src"))
            .unwrap_or("")
            .trim()
            .to_string();
        if raw.is_empty() || raw.starts_with("data:") || !seen.insert(raw.clone()) {
            continue;
        }
        if let Some(u) = resolve_url(&cfg.base_url, &raw) {
            urls.push(u);
        }
    }
    if urls.is_empty() {
        return Err(SourceError::ParseMismatch(
            "TheLibraryOfOhara chapter returned 0 images".into(),
        ));
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(i, u)| Page {
            index: i,
            image_url: u,
            referer: Some(abs.clone()),
            headers: Default::default(),
        })
        .collect())
}
