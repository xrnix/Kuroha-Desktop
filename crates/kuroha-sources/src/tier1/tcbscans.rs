use crate::error::{Result, SourceError};
use crate::html::{extract_chapter_number, extract_image_attr, parse_html, select};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn resolve_url(b: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else if href.starts_with('/') {
        format!("{b}{href}")
    } else {
        format!("{b}/{href}")
    }
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let b = base(cfg);
    let url = format!("{b}/projects");
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for a in select(&doc, "a[href^='/mangas/']") {
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let full_url = resolve_url(b, href);
        if !seen.insert(full_url.clone()) {
            continue;
        }
        let title = a.text().collect::<String>().trim().to_string();
        let title = if title.is_empty() {
            href.rsplit('/').next().unwrap_or("Manga").replace('-', " ")
        } else {
            title
        };
        out.push(Manga {
            id: full_url.clone(),
            title,
            url: full_url,
            cover_url: None,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "TCBScans popular returned 0 items".into(),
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
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let title = select(&doc, "div.order-1 h1, h1")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".to_string());
    let cover_url = select(&doc, "div.order-1 img")
        .into_iter()
        .next()
        .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b));
    let description = select(&doc, "div.order-1 p")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string());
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
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let out: Vec<Chapter> = select(&doc, "div.grid a[href*='/chapters/']")
        .into_iter()
        .filter_map(|a| {
            let href = a.value().attr("href")?;
            let name = a.text().collect::<String>().trim().to_string();
            let ch_url = resolve_url(b, href);
            Some(Chapter {
                id: ch_url.clone(),
                number: extract_chapter_number(&name),
                name,
                url: ch_url,
                date_upload: None,
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "TCBScans returned 0 chapters at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let out: Vec<Page> = select(&doc, "picture img, .image-container img")
        .into_iter()
        .filter_map(|img| extract_image_attr(img, &cfg.image_attrs, b))
        .enumerate()
        .map(|(idx, image_url)| Page {
            index: idx,
            image_url,
            referer: Some(url.to_string()),
            headers: Default::default(),
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "TCBScans returned 0 pages at {url}"
        )));
    }
    Ok(out)
}
