use crate::error::{Result, SourceError};
use crate::html::{extract_image_attr, parse_html, select};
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

fn parse_figures(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let b = base(cfg);
    let doc = parse_html(html);
    let mut out = Vec::new();
    for fig in select(&doc, "figure") {
        if fig.select(&scraper::Selector::parse(".icon-play").unwrap()).next().is_some() {
            continue;
        }
        let Some(a) = fig.select(&scraper::Selector::parse("a").unwrap()).next() else {
            continue;
        };
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let title = a
            .value()
            .attr("title")
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                fig.select(&scraper::Selector::parse("a[href*='/model/']").unwrap())
                    .map(|m| m.text().collect::<String>().trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect::<Vec<_>>()
                    .join(", ")
            });
        if title.is_empty() {
            continue;
        }
        let cover_url = fig
            .select(&scraper::Selector::parse("img").unwrap())
            .next()
            .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b));
        let url = resolve_url(b, href);
        out.push(Manga {
            id: url.clone(),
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

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let url = format!("{b}/gridapi/?content=updates&sort=trending&mpage={page}");
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    let items = parse_figures(&html, cfg);
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Masonry popular returned 0 items at {b}"
        )));
    }
    Ok(items)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let enc: String = url::form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
    let url = format!("{b}/search/post/{enc}/mpage/{page}/");
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    Ok(parse_figures(&html, cfg))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let title = select(&doc, "header h1, h1")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Gallery".to_string());
    let cover_url = select(&doc, ".list-gallery a img")
        .into_iter()
        .next()
        .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b));
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author: None,
        description: None,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(_http: &HttpClient, _cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    Ok(vec![Chapter {
        id: url.to_string(),
        name: "Gallery".to_string(),
        number: Some(1.0),
        url: url.to_string(),
        date_upload: None,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let out: Vec<Page> = select(&doc, ".list-gallery a[href^='https://cdn.']")
        .into_iter()
        .filter_map(|a| a.value().attr("href").map(|s| s.to_string()))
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
            "Masonry returned 0 pages at {url}"
        )));
    }
    Ok(out)
}
