use crate::error::{Result, SourceError};
use crate::html::{clean_text, collect_page_images, parse_html, select, select_in};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use std::collections::HashMap;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn site_lang(cfg: &SourceConfig) -> String {
    match cfg.lang.as_str() {
        "zh-Hans" => "sc".into(),
        "zh-Hant" => "tc".into(),
        "es-419" => "mx".into(),
        "pt-BR" => "por".into(),
        other => other.to_string(),
    }
}

fn headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("Referer".into(), format!("{}/{}", base(cfg), site_lang(cfg)));
    h
}

fn abs(cfg: &SourceConfig, href: &str) -> String {
    if href.starts_with("http") {
        href.to_string()
    } else if href.starts_with("//") {
        format!("https:{href}")
    } else {
        format!("{}{}", base(cfg), href)
    }
}

fn parse_list(cfg: &SourceConfig, html: &str) -> Vec<Manga> {
    let doc = parse_html(html);
    let mut out = Vec::new();
    for a in select(&doc, "li > div.visual a") {
        if select_in(a, "img").is_empty() {
            continue;
        }
        let title = select_in(a, "h4[class$='title']")
            .first()
            .map(|e| clean_text(&e.text().collect::<String>()))
            .unwrap_or_default();
        let href = a.value().attr("href").unwrap_or_default();
        if title.is_empty() || href.is_empty() {
            continue;
        }
        let url = format!("{}/search/Y", abs(cfg, href).trim_end_matches('/'));
        let cover_url = select_in(a, "img").first().and_then(|img| {
            img.value()
                .attr("data-original")
                .or_else(|| img.value().attr("src"))
                .filter(|s| !s.is_empty())
                .map(|s| abs(cfg, s))
        });
        out.push(Manga {
            id: url.clone(),
            title,
            url,
            cover_url,
            author: None,
            description: None,
            genres: Vec::new(),
            status: None,
        });
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let url = format!("{}/{}/webtoon/ranking", base(cfg), site_lang(cfg));
    let html = http
        .get_text(&url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    let out = parse_list(cfg, &html);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Toomics popular matched 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    _page: u32,
) -> Result<Vec<Manga>> {
    let url = format!("{}/{}/webtoon/ajax_search", base(cfg), site_lang(cfg));
    let form = [("toonData", query)];
    let text = http
        .post_form_text(&url, &form, &headers(cfg), Some(&cfg.base_url))
        .await?;
    // Response is JSON with an HTML `content` field; unescape and strip tags enough to parse it.
    let html = serde_json::from_str::<serde_json::Value>(&text)
        .ok()
        .and_then(|v| {
            v.get("content")
                .and_then(|c| c.as_str())
                .map(|s| s.replace("\\/", "/").replace("\\n", "").replace("\\r", ""))
        })
        .unwrap_or(text);
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for li in select(&doc, "#search-list-items li") {
        let title = select_in(li, "strong")
            .first()
            .map(|e| clean_text(&e.text().collect::<String>()))
            .unwrap_or_default();
        let Some(anchor) = select_in(li, "a.relative").into_iter().next() else {
            continue;
        };
        let href = anchor.value().attr("href").unwrap_or_default();
        let toon = href
            .split("toon=")
            .nth(1)
            .map(|s| s.split(['&', '\'', '"']).next().unwrap_or("").to_string())
            .unwrap_or_default();
        if title.is_empty() || toon.is_empty() {
            continue;
        }
        let url = format!(
            "{}/{}/webtoon/episode/toon/{}/search/Y",
            base(cfg),
            site_lang(cfg),
            toon
        );
        let cover_url = select_in(li, "img")
            .first()
            .and_then(|e| e.value().attr("src").map(|s| abs(cfg, s)));
        out.push(Manga {
            id: url.clone(),
            title,
            url,
            cover_url,
            author: None,
            description: None,
            genres: Vec::new(),
            status: None,
        });
    }
    Ok(out)
}

fn header_section<'a>(doc: &'a scraper::Html) -> Option<scraper::ElementRef<'a>> {
    select(doc, "#glo_contents section.relative")
        .into_iter()
        .find(|s| {
            select_in(*s, "img")
                .iter()
                .any(|i| i.value().attr("src").unwrap_or("").contains("thumb"))
        })
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http
        .get_text(url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let header = header_section(&doc)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Toomics details header missing at {url}")))?;
    let title = select_in(header, "h2")
        .first()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SourceError::ParseMismatch(format!("Toomics title missing at {url}")))?;
    let creators: Vec<String> = select_in(header, "a[href*='searchtype=author']")
        .into_iter()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty())
        .collect();
    let author = creators.last().cloned();
    let mut genres: Vec<String> = select_in(header, "h2 + div li:nth-child(2)")
        .first()
        .map(|e| {
            e.text()
                .collect::<String>()
                .split('·')
                .map(|s| clean_text(s))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    for tag in select_in(header, "a[data-tag-name]") {
        if let Some(t) = tag.value().attr("data-tag-name") {
            let t = clean_text(t);
            if !t.is_empty() && !genres.contains(&t) {
                genres.push(t);
            }
        }
    }
    let description = select_in(header, ".break-noraml.text-xs")
        .first()
        .map(|e| clean_text(&e.text().collect::<String>()));
    let cover_url = select(&doc, "head meta[property='og:image']")
        .first()
        .and_then(|e| e.value().attr("content").map(|s| s.to_string()));
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author,
        description,
        genres,
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let html = http
        .get_text(url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for li in select(&doc, "li.normal_ep") {
        let free = !select_in(li, ".coin-type1").is_empty()
            || !select_in(li, ".coin-type6").is_empty();
        if !free {
            continue;
        }
        let num = select_in(li, "div.cell-num")
            .first()
            .map(|e| clean_text(&e.text().collect::<String>()))
            .unwrap_or_default();
        let title = select_in(li, "div.cell-title strong")
            .first()
            .map(|e| clean_text(&e.text().collect::<String>()))
            .unwrap_or_default();
        let onclick = select_in(li, "a")
            .first()
            .and_then(|a| a.value().attr("onclick").map(|s| s.to_string()))
            .unwrap_or_default();
        let link = onclick
            .split("href='")
            .nth(1)
            .and_then(|s| s.split('\'').next())
            .unwrap_or("");
        if link.is_empty() {
            continue;
        }
        let chapter_url = abs(cfg, link);
        let name = if num.is_empty() {
            title
        } else {
            format!("{num} - {title}")
        };
        let date = select_in(li, "div.cell-time time")
            .first()
            .map(|e| clean_text(&e.text().collect::<String>()));
        out.push(Chapter {
            id: chapter_url.clone(),
            name,
            url: chapter_url,
            number: num.parse::<f32>().ok(),
            date_upload: date,
        });
    }
    out.reverse();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Toomics chapters empty at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let mut html = http
        .get_text(url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    let needs_verify = {
        let d = parse_html(&html);
        !select(&d, "div.section_age_verif").is_empty()
    };
    if needs_verify {
        let verify = format!(
            "{}/{}/index/set_display/?display=A&return=%2F{}",
            base(cfg),
            site_lang(cfg),
            site_lang(cfg)
        );
        let _ = http
            .get_text(&verify, &headers(cfg), Some(&cfg.base_url))
            .await;
        html = http
            .get_text(url, &headers(cfg), Some(&cfg.base_url))
            .await?;
    }
    let doc = parse_html(&html);
    let referer = select(&doc, "head meta[property='og:url']")
        .first()
        .and_then(|e| e.value().attr("content").map(|s| s.to_string()))
        .unwrap_or_else(|| url.to_string());
    let mut urls: Vec<String> = Vec::new();
    for img in select(&doc, "div[id^='load_image_'] img") {
        if let Some(src) = img
            .value()
            .attr("data-src")
            .filter(|s| !s.is_empty())
            .map(|s| abs(cfg, s))
        {
            urls.push(src);
        }
    }
    if urls.is_empty() {
        urls = collect_page_images(&doc, &html, url, &cfg.image_attrs);
    }
    if urls.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Toomics pages empty at {url}"
        )));
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(index, image_url)| Page {
            index,
            image_url,
            referer: Some(referer.clone()),
            headers: HashMap::new(),
        })
        .collect())
}
