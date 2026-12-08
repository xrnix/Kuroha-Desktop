use crate::error::{Result, SourceError};
use crate::html::{
    clean_text, collect_page_images, extract_image_attr, parse_html, resolve_url, select, select_in,
};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use std::collections::HashSet;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn language_name(lang: &str) -> Option<&'static str> {
    Some(match lang {
        "en" => "english",
        "ja" => "japanese",
        "ko" => "korean",
        "zh" => "chinese",
        "es" => "spanish",
        "pt" => "portuguese",
        "id" => "indonesian",
        "jv" => "javanese",
        "tl" => "tagalog",
        "vi" => "vietnamese",
        "th" => "thai",
        "my" => "burmese",
        "tr" => "turkish",
        "ru" => "russian",
        "uk" => "ukrainian",
        "pl" => "polish",
        "de" => "german",
        "it" => "italian",
        "fr" => "french",
        "nl" => "dutch",
        "cs" => "czech",
        "hu" => "hungarian",
        "bg" => "bulgarian",
        "is" => "icelandic",
        "la" => "latin",
        "ar" => "arabic",
        "ceb" => "cebuano",
        _ => return None,
    })
}

fn parse_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = parse_html(html);
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for el in select(&doc, "a[href*='/d/']") {
        let Some(href) = el.value().attr("href") else {
            continue;
        };
        let Some(url) = resolve_url(&cfg.base_url, href) else {
            continue;
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let title = select_in(el, ".title")
            .into_iter()
            .next()
            .map(|t| clean_text(&t.text().collect::<String>()))
            .filter(|t| !t.is_empty())
            .or_else(|| {
                el.value()
                    .attr("title")
                    .map(|t| clean_text(t))
                    .filter(|t| !t.is_empty())
            });
        let Some(title) = title else { continue };
        let cover_url = select_in(el, ".cover img")
            .into_iter()
            .next()
            .and_then(|img| extract_image_attr(img, &cfg.image_attrs, &cfg.base_url));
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
    let url = match language_name(&cfg.lang) {
        Some(lang) if page == 1 => {
            format!("{}/language/{lang}?sort=popular", base(cfg))
        }
        Some(lang) => format!("{}/language/{lang}/{page}?sort=popular", base(cfg)),
        None => format!("{}/search?q=pages%3A%3E0&sort=popular&page={page}", base(cfg)),
    };
    let html = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    let items = parse_list(&html, cfg);
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Hentai3 popular returned 0 items at {url}"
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
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!(
        "{}/search?q={encoded}&sort=popular&page={page}",
        base(cfg)
    );
    let html = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    Ok(parse_list(&html, cfg))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let title = select(&doc, "#main-info h1")
        .into_iter()
        .next()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|t| !t.is_empty())
        .ok_or_else(|| SourceError::ParseMismatch("Hentai3 details missing title".into()))?;
    let cover_url = select(&doc, "#main-info img")
        .into_iter()
        .next()
        .and_then(|img| extract_image_attr(img, &cfg.image_attrs, &cfg.base_url));
    let author = join_links(select(&doc, "#main-info a[href*='/groups/']"))
        .or_else(|| join_links(select(&doc, "#main-info a[href*='/artists/']")));
    let genres = select(&doc, "#main-info .tag-tags a.name")
        .into_iter()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty())
        .collect();
    let description = select(&doc, "meta[name=description]")
        .into_iter()
        .next()
        .and_then(|m| m.value().attr("content").map(|s| clean_text(s)))
        .filter(|s| !s.is_empty());
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author,
        description,
        genres,
        status: Some("completed".to_string()),
    })
}

fn join_links(els: Vec<scraper::ElementRef<'_>>) -> Option<String> {
    let names: Vec<String> = els
        .into_iter()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty())
        .collect();
    if names.is_empty() {
        None
    } else {
        Some(names.join(", "))
    }
}

pub async fn chapters(
    _http: &HttpClient,
    _cfg: &SourceConfig,
    url: &str,
) -> Result<Vec<Chapter>> {
    Ok(vec![Chapter {
        id: url.to_string(),
        name: "Gallery".to_string(),
        url: url.to_string(),
        number: Some(1.0),
        date_upload: None,
    }])
}

fn full_image(url: &str) -> String {
    // Thumbnails are named `1t.jpg`; the full-size image drops the `t`.
    let (path, query) = match url.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (url, None),
    };
    let Some((dir, file)) = path.rsplit_once('/') else {
        return url.to_string();
    };
    let stem = match file.rsplit_once('.') {
        Some((s, ext)) => {
            if let Some(base) = s.strip_suffix('t') {
                format!("{base}.{ext}")
            } else {
                file.to_string()
            }
        }
        None => file.to_string(),
    };
    match query {
        Some(q) => format!("{dir}/{stem}?{q}"),
        None => format!("{dir}/{stem}"),
    }
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let mut urls: Vec<String> = select(&doc, "#thumbnail-gallery .single-thumb a > img, #thumbnail-gallery img")
        .into_iter()
        .filter_map(|img| extract_image_attr(img, &cfg.image_attrs, &cfg.base_url))
        .map(|u| full_image(&u))
        .collect();
    if urls.is_empty() {
        urls = collect_page_images(&doc, &html, &cfg.base_url, &cfg.image_attrs)
            .into_iter()
            .map(|u| full_image(&u))
            .collect();
    }
    if urls.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Hentai3 pages returned 0 images at {url}"
        )));
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(i, image_url)| Page {
            index: i,
            image_url,
            referer: Some(url.to_string()),
            headers: Default::default(),
        })
        .collect())
}
