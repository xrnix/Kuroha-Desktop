use std::collections::HashSet;

use scraper::{Html, Selector};
use serde_json::Value;

use crate::error::{Result, SourceError};
use crate::html::{clean_text, extract_image_attr, resolve_url};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn language(cfg: &SourceConfig) -> String {
    match cfg.lang.as_str() {
        "ja" => "jp".into(),
        l => l.to_string(),
    }
}

fn title_from(v: &Value) -> String {
    let desc = v.get("desc").and_then(|x| x.as_str()).unwrap_or("").trim();
    let url = v.get("g_url").and_then(|x| x.as_str()).unwrap_or("");
    let id = url
        .trim_end_matches('/')
        .rsplit('-')
        .next()
        .filter(|s| s.chars().all(|c| c.is_ascii_digit()))
        .unwrap_or("");
    let desc = desc.strip_suffix(id).unwrap_or(desc).trim();
    if !desc.is_empty() {
        return desc.to_string();
    }
    let slug = url.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    let mut words = Vec::new();
    for part in slug.split('-') {
        if !part.is_empty() && !part.chars().all(|c| c.is_ascii_digit()) {
            words.push(part);
        }
    }
    let mut s = words.join(" ");
    if let Some(c) = s.get_mut(0..1) {
        let upper = c.to_uppercase();
        s.replace_range(0..1, &upper);
    }
    s
}

fn manga_from(v: &Value) -> Option<Manga> {
    let url = v.get("g_url")?.as_str()?.to_string();
    let title = title_from(v);
    if title.is_empty() {
        return None;
    }
    Some(Manga {
        id: url.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string(),
        title,
        url,
        cover_url: v
            .get("t_url")
            .and_then(|x| x.as_str())
            .map(|s| s.to_string()),
        author: None,
        description: None,
        genres: Vec::new(),
        status: Some("completed".into()),
    })
}

fn parse_json_list(body: &str) -> Vec<Manga> {
    let v: Value = match serde_json::from_str(body) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let arr = match v.as_array() {
        Some(a) => a,
        None => return Vec::new(),
    };
    arr.iter().filter_map(manga_from).collect()
}

fn parse_html_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("#main li.thumbwook > a.rel-link").unwrap();
    let img = Selector::parse("img").unwrap();
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for a in doc.select(&sel) {
        let href = a.value().attr("href").unwrap_or("").to_string();
        if href.is_empty() || !seen.insert(href.clone()) {
            continue;
        }
        let i = match a.select(&img).next() {
            Some(i) => i,
            None => continue,
        };
        let title = i
            .value()
            .attr("alt")
            .map(|s| clean_text(s))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let cover = extract_image_attr(i, &cfg.image_attrs, &cfg.base_url)
            .or_else(|| i.value().attr("data-src").map(|s| s.to_string()));
        out.push(Manga {
            id: href.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string(),
            title,
            url: href,
            cover_url: cover,
            author: None,
            description: None,
            genres: Vec::new(),
            status: Some("completed".into()),
        });
    }
    out
}

fn is_yes(cfg: &SourceConfig) -> bool {
    cfg.base_url.contains("yespornpics")
}

fn yes_list_url(cfg: &SourceConfig, slug: Option<&str>, page: u32) -> String {
    let base = cfg.base_url.trim_end_matches('/');
    let mut url = base.to_string();
    if slug.is_some() || page > 1 {
        url.push_str("/sex");
    }
    if let Some(s) = slug {
        url.push('/');
        url.push_str(s);
    }
    if page > 1 {
        url.push('/');
        url.push_str(&page.to_string());
    }
    url
}

fn parse_yes_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("div.gallery > a").unwrap();
    let img = Selector::parse("img").unwrap();
    let mut out = Vec::new();
    for a in doc.select(&sel) {
        let href = a.value().attr("href").unwrap_or("").to_string();
        if href.is_empty() {
            continue;
        }
        let i = match a.select(&img).next() {
            Some(i) => i,
            None => continue,
        };
        let title = i
            .value()
            .attr("alt")
            .map(|s| clean_text(s))
            .unwrap_or_default();
        let title = title
            .strip_prefix("yes! ")
            .unwrap_or(&title)
            .strip_suffix(" porn pics")
            .unwrap_or(title.strip_prefix("yes! ").unwrap_or(&title))
            .to_string();
        if title.is_empty() {
            continue;
        }
        let cover = extract_image_attr(i, &cfg.image_attrs, &cfg.base_url)
            .or_else(|| i.value().attr("src").map(|s| s.to_string()));
        out.push(Manga {
            id: href.trim_end_matches('/').rsplit('/').next().unwrap_or("").to_string(),
            title,
            url: href,
            cover_url: cover,
            author: None,
            description: None,
            genres: Vec::new(),
            status: Some("completed".into()),
        });
    }
    out
}

fn yes_slug(query: &str) -> String {
    let mut s = String::new();
    let mut prev_dash = false;
    for c in query.to_lowercase().chars() {
        if c.is_ascii_alphanumeric() {
            s.push(c);
            prev_dash = false;
        } else if !prev_dash {
            s.push('-');
            prev_dash = true;
        }
    }
    s.trim_matches('-').to_string()
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if is_yes(cfg) {
        let url = yes_list_url(cfg, None, page);
        let body = http.get_text(&url, &cfg.headers, None).await?;
        let out = parse_yes_list(&body, cfg);
        if out.is_empty() {
            return Err(SourceError::ParseMismatch(format!(
                "YesPornPics popular returned 0 items at {url}"
            )));
        }
        return Ok(out);
    }
    let url = format!(
        "{}/popular/api/galleries/list/?limit=20&offset={}&lang={}&period=1&category_id=2586",
        cfg.base_url.trim_end_matches('/'),
        (page.saturating_sub(1)) * 20,
        language(cfg)
    );
    let body = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_json_list(&body);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "PornPics popular returned 0 items at {url}"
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
    if is_yes(cfg) {
        let slug = yes_slug(query.trim());
        let url = yes_list_url(cfg, if slug.is_empty() { None } else { Some(&slug) }, page);
        let body = http.get_text(&url, &cfg.headers, None).await?;
        let out = parse_yes_list(&body, cfg);
        if out.is_empty() {
            return Err(SourceError::ParseMismatch(format!(
                "YesPornPics search returned 0 items for {query}"
            )));
        }
        return Ok(out);
    }
    let url = format!(
        "{}/search/srch.php?limit=20&offset={}&lang={}&q={}",
        cfg.base_url.trim_end_matches('/'),
        (page.saturating_sub(1)) * 20,
        language(cfg),
        urlencode(query.trim())
    );
    let body = http.get_text(&url, &cfg.headers, None).await?;
    let mut out = parse_json_list(&body);
    if out.is_empty() {
        // Search falls back to the HTML search page on some hosts.
        let html_url = format!(
            "{}/search/?q={}",
            cfg.base_url.trim_end_matches('/'),
            urlencode(query.trim())
        );
        if let Ok(html) = http.get_text(&html_url, &cfg.headers, None).await {
            out = parse_html_list(&html, cfg);
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "PornPics search returned 0 items for {query}"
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
    if is_yes(cfg) {
        let doc = Html::parse_document(&html);
        let t = Selector::parse("title").unwrap();
        let photo = Selector::parse("div.azmobile > a[href*='/pics/'] img, img[src*='/pics/']").unwrap();
        let title = doc
            .select(&t)
            .next()
            .map(|e| clean_text(&e.text().collect::<String>()))
            .map(|s| {
                s.strip_suffix(" yes porn pics xxx")
                    .unwrap_or(&s)
                    .to_string()
            })
            .filter(|s| !s.is_empty())
            .ok_or_else(|| SourceError::ParseMismatch("YesPornPics details missing title".into()))?;
        let cover = doc
            .select(&photo)
            .next()
            .and_then(|i| extract_image_attr(i, &cfg.image_attrs, &cfg.base_url));
        return Ok(Manga {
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
            description: None,
            genres: Vec::new(),
            status: Some("completed".into()),
        });
    }
    let doc = Html::parse_document(&html);
    let h1 = Selector::parse(".gallery-title h1").unwrap();
    let link = Selector::parse("#main li.thumbwook > a.rel-link").unwrap();
    let img = Selector::parse("img").unwrap();
    let title = doc
        .select(&h1)
        .next()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SourceError::ParseMismatch("PornPics details missing title".into()))?;
    let cover = doc
        .select(&link)
        .next()
        .and_then(|a| a.select(&img).next())
        .and_then(|i| extract_image_attr(i, &cfg.image_attrs, &cfg.base_url));
    let id = url
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_string();
    Ok(Manga {
        id,
        title,
        url: url.to_string(),
        cover_url: cover,
        author: None,
        description: None,
        genres: Vec::new(),
        status: Some("completed".into()),
    })
}

pub async fn chapters(_http: &HttpClient, _cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    Ok(vec![Chapter {
        id: url.to_string(),
        name: "Gallery".into(),
        url: url.to_string(),
        number: Some(0.0),
        date_upload: None,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let abs = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let mut urls = Vec::new();
    let mut seen = HashSet::new();
    if is_yes(cfg) {
        let photo = Selector::parse("div.azmobile > a[href*='/pics/'], a[href*='/pics/']").unwrap();
        for a in doc.select(&photo) {
            let href = a.value().attr("href").unwrap_or("").trim().to_string();
            if href.is_empty() || !seen.insert(href.clone()) {
                continue;
            }
            if let Some(u) = resolve_url(&cfg.base_url, &href) {
                urls.push(u);
            }
        }
        if urls.is_empty() {
            let img = Selector::parse("img[src*='/pics/']").unwrap();
            for i in doc.select(&img) {
                if let Some(u) = extract_image_attr(i, &cfg.image_attrs, &cfg.base_url) {
                    if seen.insert(u.clone()) {
                        urls.push(u);
                    }
                }
            }
        }
    } else {
        let sel = Selector::parse("#main li.thumbwook > a.rel-link").unwrap();
        for a in doc.select(&sel) {
            let href = a.value().attr("href").unwrap_or("").trim().to_string();
            if href.is_empty() || !seen.insert(href.clone()) {
                continue;
            }
            if let Some(u) = resolve_url(&cfg.base_url, &href) {
                urls.push(u);
            }
        }
    }
    if urls.is_empty() {
        return Err(SourceError::ParseMismatch(
            "PornPics gallery returned 0 images".into(),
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
