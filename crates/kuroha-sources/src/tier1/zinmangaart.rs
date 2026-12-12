use crate::error::{Result, SourceError};
use crate::html::{extract_chapter_number, extract_image_attr, parse_html, select};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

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

fn parse_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let b = base(cfg);
    let doc = parse_html(html);
    let mut out = Vec::new();
    for el in select(&doc, "div.page-item-detail, div.c-tabs-item__content") {
        let Some(a) = el
            .select(&scraper::Selector::parse(".post-title a, .widget-title a").unwrap())
            .next()
        else {
            continue;
        };
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let title = a.text().collect::<String>().trim().to_string();
        if title.is_empty() {
            continue;
        }
        let cover_url = el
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
    let prefix = if page > 1 { format!("{b}/page/{page}") } else { b.to_string() };
    let url = format!("{prefix}/?s=&post_type=wp-manga&orderby=views");
    let mut items = match http.get_text(&url, &cfg.headers, Some(b)).await {
        Ok(html) => parse_list(&html, cfg),
        Err(_) if page == 1 => Vec::new(),
        Err(e) => return Err(e),
    };
    if items.is_empty() && page == 1 {
        for fb in [format!("{b}/manga/"), format!("{b}/")] {
            if let Ok(html) = http.get_text(&fb, &cfg.headers, Some(b)).await {
                items = parse_list(&html, cfg);
                if !items.is_empty() {
                    break;
                }
            }
        }
    }
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ZinMangaArt popular returned 0 items at {b}"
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
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let prefix = if page > 1 { format!("{b}/page/{page}") } else { b.to_string() };
    let url = format!("{prefix}/?s={enc}&post_type=wp-manga");
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    let mut items = parse_list(&html, cfg);
    if items.is_empty() {
        let fb_url = format!("{prefix}/?s={enc}");
        if let Ok(fb_html) = http.get_text(&fb_url, &cfg.headers, Some(b)).await {
            items = parse_list(&fb_html, cfg);
            if items.is_empty() {
                let doc = parse_html(&fb_html);
                for (u, title, cover_url) in
                    crate::html::collect_manga_cards(&doc, b, &fb_url, &cfg.image_attrs)
                {
                    items.push(Manga {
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
        }
    }
    Ok(items)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let title = select(&doc, "div.post-title h1, h1")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".to_string());
    let cover_url = select(&doc, ".summary_image img")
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

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let b = base(cfg);
    let slug = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("");
    let mut api_out = Vec::new();
    for page in 1u32..=50 {
        let api_url = format!("{b}/api/comics/{slug}/chapters?per_page=100&order=desc&page={page}");
        match http.get_json::<Value>(&api_url, &cfg.headers, Some(url)).await {
            Ok(json) => {
                let Some(arr) = json.pointer("/data/chapters").and_then(|v| v.as_array()) else {
                    break;
                };
                let count = arr.len();
                for c in arr {
                    let Some(name) = c.get("chapter_name").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let Some(ch_slug) = c.get("chapter_slug").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let num = c.get("chapter_num").and_then(|v| v.as_f64()).map(|n| n as f32);
                    let ch_url = format!("{b}/manga/{slug}/{ch_slug}");
                    api_out.push(Chapter {
                        id: ch_url.clone(),
                        name: name.to_string(),
                        number: num,
                        url: ch_url,
                        date_upload: c.get("updated_at").and_then(|v| v.as_str()).map(str::to_string),
                    });
                }
                if count < 100 {
                    break;
                }
            }
            Err(err @ SourceError::HttpStatus { status, cloudflare, .. })
                if cloudflare || status == 403 || status == 503 =>
            {
                return Err(err);
            }
            Err(_) => break,
        }
    }
    if !api_out.is_empty() {
        return Ok(api_out);
    }
    // Fallback HTML chapters
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let out: Vec<Chapter> = select(&doc, "li.wp-manga-chapter a")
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
            "ZinMangaArt returned 0 chapters for {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let out: Vec<Page> = select(&doc, ".reading-content .page-break img, .reading-content img")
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
            "ZinMangaArt returned 0 pages at {url}"
        )));
    }
    Ok(out)
}
