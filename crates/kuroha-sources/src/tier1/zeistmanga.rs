use crate::error::{Result, SourceError};
use crate::html::{
    collect_chapter_links, collect_page_images, extract_chapter_number, extract_image_attr,
    parse_html, select,
};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let start = (page.saturating_sub(1)) * 20 + 1;
    for label in ["Series", "Manga", "Komik", "Manhwa", "Project"] {
        let url = format!(
            "{}/feeds/posts/default/-/{label}?alt=json&start-index={start}&max-results=20",
            base(cfg)
        );
        if let Ok(json) = http.get_json::<Value>(&url, &cfg.headers, Some(&cfg.base_url)).await {
            if let Ok(items) = parse_blogger_feed(&json, cfg) {
                if !items.is_empty() {
                    return Ok(items);
                }
            }
        }
    }
    let url = format!(
        "{}/feeds/posts/default?alt=json&start-index={start}&max-results=20",
        base(cfg)
    );
    let json: Value = http
        .get_json(&url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    parse_blogger_feed(&json, cfg)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let start = (page.saturating_sub(1)) * 20 + 1;
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!(
        "{}/feeds/posts/default/-/Series?alt=json&q={encoded}&start-index={start}&max-results=20",
        base(cfg)
    );
    let json: Value = http
        .get_json(&url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    parse_blogger_feed(&json, cfg)
}

fn parse_blogger_feed(json: &Value, _cfg: &SourceConfig) -> Result<Vec<Manga>> {
    let entries = json
        .get("feed")
        .and_then(|f| f.get("entry"))
        .and_then(|e| e.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("ZeistManga feed missing entry array".into()))?;
    let mut out = Vec::new();
    for e in entries {
        let title = e
            .get("title")
            .and_then(|t| t.get("$t"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let url = e
            .get("link")
            .and_then(|l| l.as_array())
            .and_then(|arr| {
                arr.iter()
                    .find(|x| x.get("rel").and_then(|r| r.as_str()) == Some("alternate"))
            })
            .and_then(|x| x.get("href"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let Some(url) = url else { continue };
        let cover_url = e
            .get("media$thumbnail")
            .and_then(|m| m.get("url"))
            .and_then(|v| v.as_str())
            .map(|s| s.replace("/s72-c/", "/s600/"));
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
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "ZeistManga returned 0 series".into(),
        ));
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let title = select(&doc, "h1, .entry-title")
        .into_iter()
        .next()
        .map(|e| e.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| url.to_string());
    let cover_url = crate::html::meta_image(&doc, &cfg.base_url)
        .or_else(|| crate::html::first_content_image(&doc, &cfg.base_url, &cfg.image_attrs));
    let description = crate::html::meta_description(&doc);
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
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let mut labels: Vec<String> = Vec::new();
    {
        let doc = parse_html(&html);
        if let Some(h) = select(&doc, "header h1, h1")
            .into_iter()
            .next()
            .map(|e| e.text().collect::<String>().trim().to_string())
            .filter(|s| !s.is_empty())
        {
            labels.push(h);
        }
        for el in select(&doc, "a[rel=tag], .post-labels a, span.label a") {
            let t = el.text().collect::<String>().trim().to_string();
            if !t.is_empty() && !labels.contains(&t) {
                labels.push(t);
            }
        }
    }
    for pat in [
        r#"/feeds/posts/default/-/([^?'"/]+)"#,
        r#"(?:var\s+label|getChapter|clwd\.run)\s*[=(]\s*["']([^"']+)["']"#,
    ] {
        if let Ok(re) = regex::Regex::new(pat) {
            if let Some(cap) = re.captures(&html) {
                let decoded = url::form_urlencoded::parse(format!("x={}", &cap[1]).as_bytes())
                    .next()
                    .map(|(_, v)| v.into_owned())
                    .unwrap_or_else(|| cap[1].to_string());
                if !decoded.is_empty() && !labels.contains(&decoded) {
                    labels.insert(0, decoded);
                }
            }
        }
    }
    for label in labels.into_iter().take(4) {
        let enc: String = url::form_urlencoded::byte_serialize(label.as_bytes()).collect();
        let feed_url = format!(
            "{}/feeds/posts/default/-/{enc}?alt=json&max-results=500",
            base(cfg)
        );
        if let Ok(json) = http
            .get_json::<Value>(&feed_url, &cfg.headers, Some(url))
            .await
        {
            if let Some(entries) = json
                .get("feed")
                .and_then(|f| f.get("entry"))
                .and_then(|e| e.as_array())
            {
                let mut out = Vec::new();
                for e in entries {
                    let ch_title = e
                        .get("title")
                        .and_then(|t| t.get("$t"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("Chapter")
                        .to_string();
                    let ch_url = e
                        .get("link")
                        .and_then(|l| l.as_array())
                        .and_then(|arr| {
                            arr.iter().find(|x| {
                                x.get("rel").and_then(|r| r.as_str()) == Some("alternate")
                            })
                        })
                        .and_then(|x| x.get("href"))
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string());
                    if let Some(ch_url) = ch_url {
                        if ch_url != url {
                            out.push(Chapter {
                                id: ch_url.clone(),
                                number: extract_chapter_number(&ch_title),
                                name: ch_title,
                                url: ch_url,
                                date_upload: None,
                            });
                        }
                    }
                }
                if !out.is_empty() {
                    return Ok(out);
                }
            }
        }
    }

    // Fallback DOM chapter links
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for (ch_url, name) in collect_chapter_links(&doc, &cfg.base_url, url) {
        let name = if name.is_empty() { ch_url.clone() } else { name };
        out.push(Chapter {
            id: ch_url.clone(),
            number: extract_chapter_number(&name),
            name,
            url: ch_url,
            date_upload: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ZeistManga chapters returned 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let mut pages: Vec<Page> = select(&doc, "#reader img, .check-box img, article img")
        .into_iter()
        .filter_map(|img| extract_image_attr(img, &cfg.image_attrs, &cfg.base_url))
        .enumerate()
        .map(|(idx, image_url)| Page {
            index: idx,
            image_url,
            referer: Some(url.to_string()),
            headers: Default::default(),
        })
        .collect();
    if pages.is_empty() {
        pages = collect_page_images(&doc, &html, &cfg.base_url, &cfg.image_attrs)
            .into_iter()
            .enumerate()
            .map(|(idx, image_url)| Page {
                index: idx,
                image_url,
                referer: Some(url.to_string()),
                headers: Default::default(),
            })
            .collect();
    }
    if pages.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ZeistManga pages returned 0 images at {url}"
        )));
    }
    Ok(pages)
}
