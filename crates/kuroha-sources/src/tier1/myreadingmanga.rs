use crate::error::{Result, SourceError};
use crate::html::{
    clean_text, extract_image_attr, parse_html, resolve_url, select, select_in,
};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use std::collections::HashMap;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn site_lang(lang: &str) -> &str {
    match lang {
        "ar" => "Arabic",
        "id" => "Indonesia",
        "zh" => "Chinese",
        "en" => "English",
        "de" => "German",
        "it" => "Italian",
        "ja" => "Japanese",
        "ko" => "Korean",
        "pt-BR" => "Portuguese",
        "ru" => "Russian",
        "es" => "Spanish",
        "tr" => "Turkish",
        "vi" => "Vietnamese",
        other => other,
    }
}

fn clean_title(raw: &str) -> String {
    let mut t = String::new();
    let mut depth = 0usize;
    for ch in raw.chars() {
        match ch {
            '[' => depth += 1,
            ']' => depth = depth.saturating_sub(1),
            _ if depth == 0 => t.push(ch),
            _ => {}
        }
    }
    let t = t.trim();
    match t.rfind('(') {
        Some(i) => clean_text(&t[..i]),
        None => clean_text(t),
    }
}

fn thumb(url: &str) -> String {
    let (head, tail) = match url.rsplit_once('-') {
        Some((h, t)) => (h, t),
        None => return url.to_string(),
    };
    match tail.rsplit_once('.') {
        Some((_, ext)) => format!("{head}.{ext}"),
        None => url.to_string(),
    }
}

fn image_from(el: scraper::ElementRef<'_>, base_url: &str) -> Option<String> {
    for attr in ["data-src", "data-cfsrc", "src", "data-lazy-src"] {
        if let Some(v) = el.value().attr(attr) {
            if v.contains(".jpg") || v.contains(".png") || v.contains(".jpeg") || v.contains(".webp") {
                return resolve_url(base_url, v);
            }
        }
    }
    None
}

fn parse_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = parse_html(html);
    let mut out = Vec::new();
    for art in select(&doc, "article:not(.category-video)") {
        let link = select_in(art, "a[rel]").into_iter().next();
        let Some(link) = link else { continue };
        let href = link.value().attr("href").unwrap_or_default();
        let Some(url) = resolve_url(base(cfg), href) else { continue };
        let title = clean_title(&clean_text(&link.text().collect::<String>()));
        if title.is_empty() {
            continue;
        }
        let cover = select_in(art, "a.entry-image-link img")
            .into_iter()
            .next()
            .and_then(|img| image_from(img, base(cfg)))
            .map(|u| thumb(&u));
        out.push(Manga {
            id: url.rsplit('/').find(|s| !s.is_empty()).unwrap_or_default().to_string(),
            title,
            url,
            cover_url: cover,
            author: None,
            description: None,
            genres: Vec::new(),
            status: None,
        });
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = format!(
        "{}/page/{page}/?s=&ep_sort=rand&ep_filter_lang={}",
        base(cfg),
        site_lang(&cfg.lang)
    );
    let html = http.get_text(&url, &cfg.headers, Some(base(cfg))).await?;
    let items = parse_list(&html, cfg);
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(format!("{} for {}", "MyReadingManga list matched 0 items", url)));
    }
    Ok(items)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let url = format!(
        "{}/page/{page}/?s={}&ep_sort=rand&ep_filter_lang={}",
        base(cfg),
        urlencoding(query),
        site_lang(&cfg.lang)
    );
    let html = http.get_text(&url, &cfg.headers, Some(base(cfg))).await?;
    let items = parse_list(&html, cfg);
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(format!("{} for {}", "MyReadingManga search matched 0 items", url)));
    }
    Ok(items)
}

fn urlencoding(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http.get_text(url, &cfg.headers, Some(base(cfg))).await?;
    let doc = parse_html(&html);
    let raw_title = select(&doc, "h1")
        .into_iter()
        .next()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .unwrap_or_default();
    if raw_title.is_empty() {
        return Err(SourceError::ParseMismatch(format!("{} for {}", "MyReadingManga details missing h1", url)));
    }
    let title = clean_title(&raw_title);
    let author = raw_title
        .split_once('[')
        .and_then(|(_, rest)| rest.split_once(']'))
        .map(|(a, _)| a.trim().to_string())
        .filter(|a| !a.is_empty());
    let mut genres = Vec::new();
    for e in select(
        &doc,
        ".entry-header p a[href*=genre], [href*=tag], span.entry-categories a",
    ) {
        let t = clean_text(&e.text().collect::<String>());
        if !t.is_empty() && !genres.contains(&t) {
            genres.push(t);
        }
    }
    let cover = select(&doc, "div.ep-search-content div.entry-content img")
        .into_iter()
        .next()
        .and_then(|img| image_from(img, base(cfg)))
        .map(|u| thumb(&u))
        .or_else(|| {
            select(&doc, "meta[property='og:image']")
                .into_iter()
                .next()
                .and_then(|m| m.value().attr("content"))
                .and_then(|v| resolve_url(base(cfg), v))
        });
    let status = select(&doc, "a[href*=status]")
        .into_iter()
        .next()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .and_then(|s| match s.as_str() {
            "Ongoing" => Some("ongoing".to_string()),
            "Completed" => Some("completed".to_string()),
            _ => None,
        });
    let mut desc = Vec::new();
    for p in select(&doc, ".entry-content p") {
        let t = clean_text(&p.text().collect::<String>());
        if !t.is_empty() && !t.contains('|') {
            desc.push(t);
        }
    }
    Ok(Manga {
        id: url.rsplit('/').find(|s| !s.is_empty()).unwrap_or_default().to_string(),
        title,
        url: url.to_string(),
        cover_url: cover,
        author,
        description: if desc.is_empty() { None } else { Some(desc.join("\n")) },
        genres,
        status,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let html = http.get_text(url, &cfg.headers, Some(base(cfg))).await?;
    let doc = parse_html(&html);
    let last = select(&doc, "a.page-numbers")
        .into_iter()
        .filter_map(|e| clean_text(&e.text().collect::<String>()).parse::<u32>().ok())
        .max()
        .unwrap_or(1)
        .max(1);
    let mut out = Vec::new();
    for i in 1..=last {
        out.push(Chapter {
            id: format!("{url}/{i}"),
            name: format!("Part {i}"),
            url: format!("{url}/{i}"),
            number: Some(i as f32),
            date_upload: None,
        });
    }
    out.reverse();
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http.get_text(url, &cfg.headers, Some(base(cfg))).await?;
    let doc = parse_html(&html);
    let mut urls: Vec<String> = Vec::new();
    for e in select(&doc, "div.entry-content img") {
        if let Some(u) = image_from(e, base(cfg)) {
            if !urls.contains(&u) {
                urls.push(u);
            }
        }
    }
    for e in select(&doc, "div.separator img[data-src]") {
        if let Some(u) = image_from(e, base(cfg)) {
            if !urls.contains(&u) {
                urls.push(u);
            }
        }
    }
    if urls.is_empty() {
        return Err(SourceError::ParseMismatch(format!("{} for {}", "MyReadingManga pages empty", url)));
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(i, image_url)| Page {
            index: i,
            image_url,
            referer: Some(url.to_string()),
            headers: HashMap::new(),
        })
        .collect())
}
