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
    for path in ["/chapters", "/"] {
        let url = format!("{b}{path}");
        if let Ok(html) = http.get_text(&url, &cfg.headers, Some(b)).await {
            let doc = parse_html(&html);
            let mut out = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for a in select(&doc, "a[href^='/manga/']") {
                let Some(href) = a.value().attr("href") else {
                    continue;
                };
                let full_url = resolve_url(b, href);
                if !seen.insert(full_url.clone()) {
                    continue;
                }
                let title = a
                    .select(&scraper::Selector::parse("div.line-clamp-2, div").unwrap())
                    .next()
                    .map(|t| t.text().collect::<String>().trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| a.text().collect::<String>().trim().to_string());
                if title.is_empty() {
                    continue;
                }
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
            if !out.is_empty() {
                return Ok(out);
            }
        }
    }
    Err(SourceError::ParseMismatch(
        "MangaPill popular returned 0 items".into(),
    ))
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{b}/search?page={page}&q={enc}");
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for el in select(&doc, ".grid > div") {
        let Some(a) = el
            .select(&scraper::Selector::parse("a[href^='/manga/']").unwrap())
            .next()
        else {
            continue;
        };
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let title = el
            .select(&scraper::Selector::parse("div.line-clamp-2, div.font-black, a").unwrap())
            .next()
            .map(|t| t.text().collect::<String>().trim().to_string())
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let cover_url = el
            .select(&scraper::Selector::parse("img").unwrap())
            .next()
            .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b));
        let full_url = resolve_url(b, href);
        out.push(Manga {
            id: full_url.clone(),
            title,
            url: full_url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        for (u, title, cover_url) in
            crate::html::collect_manga_cards(&doc, b, &url, &cfg.image_attrs)
        {
            out.push(Manga {
                id: u.clone(),
                title,
                url: u,
                cover_url,
                author: None,
                description: None,
                genres: vec![],
                status: None,
            });
        }
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let title = select(&doc, "h1")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".to_string());
    let cover_url = select(&doc, "div.container img")
        .into_iter()
        .next()
        .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b));
    let description = select(&doc, "div.container p")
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
    let out: Vec<Chapter> = select(&doc, "#chapters > div > a")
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
            "MangaPill returned 0 chapters at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let out: Vec<Page> = select(&doc, "picture img")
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
            "MangaPill returned 0 pages at {url}"
        )));
    }
    Ok(out)
}
