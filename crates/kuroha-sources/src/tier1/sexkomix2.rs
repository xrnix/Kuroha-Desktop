use scraper::{Html, Selector};

use crate::error::{Result, SourceError};
use crate::html::{clean_text, extract_image_attr, resolve_url};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn folder(cfg: &SourceConfig) -> String {
    if cfg.lang == "ru" {
        "comicsx".into()
    } else {
        format!("comicsx_{}", cfg.lang)
    }
}

fn base(cfg: &SourceConfig) -> String {
    cfg.base_url.trim_end_matches('/').to_string()
}

fn list_url(cfg: &SourceConfig, path: &str, page: u32, sort: &str, query: Option<&str>) -> String {
    let mut url = format!(
        "{}/{}/?lang={}&sort={}&page={}",
        base(cfg),
        path,
        urlencode(&cfg.lang),
        sort,
        page
    );
    if let Some(q) = query {
        if !q.is_empty() {
            url.push_str(&format!("&q={}", urlencode(q)));
        }
    }
    url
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

fn clean_title(s: &str) -> String {
    let lower = s.to_lowercase();
    for prefix in ["porn comic ", "comic porno ", "porno comic ", "порно комикс "] {
        if lower.starts_with(prefix) {
            return clean_text(&s[prefix.len()..]);
        }
    }
    clean_text(s)
}

fn parse_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = Html::parse_document(html);
    let sel = Selector::parse("#comix_directory > li.comix").unwrap();
    let link = Selector::parse("a").unwrap();
    let title_sel = Selector::parse(".comix_title").unwrap();
    let img_sel = Selector::parse("img.comix_img").unwrap();
    let tag_sel = Selector::parse("ul.tags_ul a").unwrap();
    let mut out = Vec::new();
    for li in doc.select(&sel) {
        let Some(a) = li.select(&link).next() else {
            continue;
        };
        let href = a.value().attr("href").unwrap_or("").to_string();
        let Some(url) = resolve_url(&cfg.base_url, &href) else {
            continue;
        };
        let title = li
            .select(&title_sel)
            .next()
            .map(|e| clean_title(&e.text().collect::<String>()))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let cover = li
            .select(&img_sel)
            .next()
            .and_then(|i| extract_image_attr(i, &cfg.image_attrs, &cfg.base_url));
        let genres: Vec<String> = li
            .select(&tag_sel)
            .map(|a| clean_text(&a.text().collect::<String>()))
            .filter(|s| !s.is_empty())
            .collect();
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
            genres,
            status: Some("unknown".into()),
        });
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = list_url(cfg, "home", page, "views", None);
    let html = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_list(&html, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "SexKomix2 popular returned 0 items at {url}"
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
    let q = query.trim();
    let url = if q.is_empty() {
        list_url(cfg, "home", page, "views", None)
    } else {
        list_url(cfg, "search", page, "views", Some(q))
    };
    let html = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_list(&html, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "SexKomix2 search returned 0 items for {query}"
        )));
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let abs = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let info = Selector::parse("#comix_description .right_box").unwrap();
    let info = doc
        .select(&info)
        .next()
        .ok_or_else(|| SourceError::ParseMismatch("SexKomix2 details missing info".into()))?;
    let h1 = Selector::parse("h1").unwrap();
    let title = info
        .select(&h1)
        .next()
        .map(|e| clean_title(&e.text().collect::<String>()))
        .unwrap_or_default();
    let og = Selector::parse("meta[property='og:image']").unwrap();
    let cover = doc
        .select(&og)
        .next()
        .and_then(|e| e.value().attr("content"))
        .map(|s| s.to_string());
    let author_sel = Selector::parse("a[href*='/studios/']").unwrap();
    let author = {
        let names: Vec<String> = info
            .select(&author_sel)
            .map(|a| clean_text(&a.text().collect::<String>()))
            .filter(|s| !s.is_empty())
            .collect();
        if names.is_empty() { None } else { Some(names.join(", ")) }
    };
    let cat = Selector::parse("a[href*='/categories/']").unwrap();
    let tag = Selector::parse("a[href*='/tag_pagex/']").unwrap();
    let mut genres = Vec::new();
    for a in info.select(&cat).chain(info.select(&tag)) {
        let t = clean_text(&a.text().collect::<String>());
        if !t.is_empty() && !genres.iter().any(|g: &String| g.eq_ignore_ascii_case(&t)) {
            genres.push(t);
        }
    }
    let desc_sel = Selector::parse(".info_box > p:not(#image-count)").unwrap();
    let description = doc
        .select(&desc_sel)
        .next()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty());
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
        author,
        description,
        genres,
        status: Some("unknown".into()),
    })
}

pub async fn chapters(_http: &HttpClient, _cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    Ok(vec![Chapter {
        id: url.to_string(),
        name: "Chapter".into(),
        url: url.to_string(),
        number: Some(1.0),
        date_upload: None,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let abs = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let sel = Selector::parse("ul#comix_pages_ul > li img[data-src]").unwrap();
    let mut out = Vec::new();
    for img in doc.select(&sel) {
        if let Some(u) = extract_image_attr(img, &cfg.image_attrs, &cfg.base_url) {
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
            "SexKomix2 pages empty for {abs}"
        )));
    }
    Ok(out)
}
