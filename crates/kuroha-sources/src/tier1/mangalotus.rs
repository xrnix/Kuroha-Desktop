use std::collections::HashSet;

use scraper::{Html, Selector};

use crate::error::{Result, SourceError};
use crate::html::{clean_text, extract_image_attr, meta_title, resolve_url};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn language_tag(cfg: &SourceConfig) -> Option<&'static str> {
    match cfg.lang.as_str() {
        "en" => Some("english"),
        "ja" => Some("japanese"),
        "zh" => Some("chinese"),
        "ko" => Some("korean"),
        _ => None,
    }
}

fn base(cfg: &SourceConfig) -> String {
    cfg.base_url.trim_end_matches('/').to_string()
}

fn list_url(cfg: &SourceConfig, page: u32) -> String {
    let mut url = base(cfg);
    if let Some(tag) = language_tag(cfg) {
        url.push_str(&format!("/tag/{tag}/"));
    }
    if page > 1 {
        url.push_str(&format!("/page/{page}/"));
    }
    url
}

fn strip_thumb(url: &str) -> String {
    // Remove WordPress-style "-300x400" before the extension.
    let Some(dot) = url.rfind('.') else {
        return url.to_string();
    };
    let (stem, ext) = url.split_at(dot);
    let Some(dash) = stem.rfind('-') else {
        return url.to_string();
    };
    let tail = &stem[dash + 1..];
    if tail.contains('x') && tail.chars().all(|c| c.is_ascii_digit() || c == 'x') {
        format!("{}{}", &stem[..dash], ext)
    } else {
        url.to_string()
    }
}

fn parse_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse(".post:not(.sticky):not(.category-yaoi-anime-online) > div > a").unwrap();
    let img = Selector::parse("img").unwrap();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for a in doc.select(&sel) {
        let href = a.value().attr("href").unwrap_or("").to_string();
        let url = match resolve_url(&cfg.base_url, &href) {
            Some(u) => u,
            None => continue,
        };
        if !seen.insert(url.clone()) {
            continue;
        }
        let title = a
            .value()
            .attr("title")
            .map(|s| clean_text(s))
            .filter(|s| !s.is_empty())
            .or_else(|| {
                a.select(&img)
                    .next()
                    .and_then(|i| i.value().attr("alt"))
                    .map(|s| clean_text(s))
            });
        let Some(title) = title else { continue };
        let cover = a
            .select(&img)
            .next()
            .and_then(|i| extract_image_attr(i, &cfg.image_attrs, &cfg.base_url))
            .map(|u| strip_thumb(&u));
        out.push(Manga {
            id: url
                .trim_end_matches('/')
                .rsplit('/')
                .next()
                .unwrap_or("")
                .to_string(),
            title,
            url,
            cover_url: cover,
            author: None,
            description: None,
            genres: Vec::new(),
            status: Some("unknown".into()),
        });
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = list_url(cfg, page);
    let html = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_list(&html, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaLotus popular returned 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let mut url = format!("{}/page/{}/?s={}", base(cfg), page, urlencode(query.trim()));
    if let Some(tag) = language_tag(cfg) {
        url.push_str(&format!("&tag={tag}"));
    }
    let html = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_list(&html, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaLotus search returned 0 items for {query}"
        )));
    }
    Ok(out)
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let abs = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let h1 = Selector::parse("h1.entry-title").unwrap();
    let title = doc
        .select(&h1)
        .next()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty())
        .or_else(|| meta_title(&doc))
        .ok_or_else(|| SourceError::ParseMismatch("MangaLotus details missing title".into()))?;
    let og = Selector::parse("meta[property='og:image']").unwrap();
    let cover = doc
        .select(&og)
        .next()
        .and_then(|e| e.value().attr("content"))
        .map(|s| s.to_string());
    let desc_sel = Selector::parse(".entry-content > p").unwrap();
    let img_sel = Selector::parse("img").unwrap();
    let mut desc = Vec::new();
    for p in doc.select(&desc_sel) {
        if p.select(&img_sel).next().is_none() {
            let t = clean_text(&p.text().collect::<String>());
            if !t.is_empty() {
                desc.push(t);
            }
        }
    }
    let cat = Selector::parse(".meta-category a").unwrap();
    let tags = Selector::parse(".meta-tags > a").unwrap();
    let mut genres = Vec::new();
    for a in doc.select(&cat).chain(doc.select(&tags)) {
        let t = clean_text(&a.text().collect::<String>());
        if !t.is_empty() && !genres.iter().any(|g: &String| g.eq_ignore_ascii_case(&t)) {
            genres.push(t);
        }
    }
    let completed = doc
        .select(&Selector::parse("article").unwrap())
        .next()
        .and_then(|e| e.value().attr("class"))
        .map(|c| c.contains("tag-completed-yaoi-manga"))
        .unwrap_or(false);
    Ok(Manga {
        id: url
            .trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string(),
        title,
        url: url.to_string(),
        cover_url: cover,
        author: None,
        description: if desc.is_empty() { None } else { Some(desc.join("\n\n")) },
        genres,
        status: Some(if completed { "completed" } else { "unknown" }.into()),
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let abs = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let sel = Selector::parse(".mpp-toc a").unwrap();
    let mut out = Vec::new();
    for a in doc.select(&sel) {
        let href = a.value().attr("href").unwrap_or("").to_string();
        let Some(u) = resolve_url(&cfg.base_url, &href) else {
            continue;
        };
        let name = clean_text(&a.text().collect::<String>());
        out.push(Chapter {
            id: u.clone(),
            name: if name.is_empty() { "Chapter".into() } else { name },
            url: u,
            number: None,
            date_upload: None,
        });
    }
    if out.is_empty() {
        out.push(Chapter {
            id: abs.clone(),
            name: "Chapter".into(),
            url: abs,
            number: Some(1.0),
            date_upload: None,
        });
    }
    out.reverse();
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let abs = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let sel = Selector::parse(".entry-content img").unwrap();
    let mut out = Vec::new();
    for img in doc.select(&sel) {
        if let Some(u) = extract_image_attr(img, &cfg.image_attrs, &cfg.base_url) {
            let u = u.replace("http://", "https://");
            let u = url::Url::parse(&u)
                .map(|x| x.to_string())
                .unwrap_or(u);
            out.push(Page {
                index: out.len(),
                image_url: u,
                referer: Some(abs.clone()),
                headers: Default::default(),
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaLotus pages empty for {abs}"
        )));
    }
    Ok(out)
}
