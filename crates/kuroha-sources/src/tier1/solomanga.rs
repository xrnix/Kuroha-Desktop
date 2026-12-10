use crate::error::{Result, SourceError};
use crate::html::{
    collect_chapter_links, collect_page_images, extract_chapter_number, extract_image_attr,
    parse_html, select,
};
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
    let mut cover_url = None;
    let mut description = None;
    if let Ok(html) = http.get_text(b, &cfg.headers, Some(b)).await {
        let doc = parse_html(&html);
        cover_url = select(&doc, "meta[property='og:image']")
            .into_iter()
            .next()
            .and_then(|el| el.value().attr("content").map(|s| resolve_url(b, s)));
        description = select(&doc, "meta[property='og:description']")
            .into_iter()
            .next()
            .and_then(|el| el.value().attr("content").map(|s| s.to_string()));
    }
    Ok(vec![Manga {
        id: format!("{b}/"),
        title: cfg.name.clone(),
        url: format!("{b}/"),
        cover_url,
        author: None,
        description,
        genres: vec![],
        status: None,
    }])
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
    let html = http.get_text(b, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let cover_url = select(&doc, "meta[property='og:image']")
        .into_iter()
        .next()
        .and_then(|el| el.value().attr("content").map(|s| s.to_string()));
    let description = select(&doc, "meta[property='og:description']")
        .into_iter()
        .next()
        .and_then(|el| el.value().attr("content").map(|s| s.to_string()));
    Ok(Manga {
        id: url.to_string(),
        title: cfg.name.clone(),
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
    let html = http.get_text(b, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for a in select(
        &doc,
        "#ceo_latest_comics_widget-3 a, .ceo_latest_comics_widget a, ul.chapters li a, select[name='chapter'] option",
    ) {
        let href = a.value().attr("href").or_else(|| a.value().attr("value"));
        let Some(href) = href else { continue };
        if href.is_empty() || href == "#" {
            continue;
        }
        let ch_url = resolve_url(b, href);
        let name = a.text().collect::<String>().trim().to_string();
        if name.is_empty() {
            continue;
        }
        out.push(Chapter {
            id: ch_url.clone(),
            number: extract_chapter_number(&name),
            name,
            url: ch_url,
            date_upload: None,
        });
    }
    if out.is_empty() {
        for (ch_url, name) in collect_chapter_links(&doc, b, url) {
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
            "SoloManga returned 0 chapters at {b}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let mut imgs: Vec<String> = select(&doc, ".entry-content img, .post-single-content img")
        .into_iter()
        .filter_map(|img| extract_image_attr(img, &cfg.image_attrs, b))
        .filter(|u| !u.contains("cropped-"))
        .collect();
    if imgs.is_empty() {
        imgs = collect_page_images(&doc, &html, b, &cfg.image_attrs);
    }
    if imgs.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "SoloManga returned 0 pages at {url}"
        )));
    }
    Ok(imgs
        .into_iter()
        .enumerate()
        .map(|(idx, image_url)| Page {
            index: idx,
            image_url,
            referer: Some(url.to_string()),
            headers: Default::default(),
        })
        .collect())
}
