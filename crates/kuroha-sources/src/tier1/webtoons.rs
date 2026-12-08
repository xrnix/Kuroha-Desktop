use crate::error::{Result, SourceError};
use crate::html::{clean_text, collect_page_images, parse_html, select, select_in};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;
use std::collections::HashMap;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn lang_code(cfg: &SourceConfig) -> String {
    if cfg.lang == "zh-Hant" {
        "zh-hant".to_string()
    } else {
        cfg.lang.clone()
    }
}

fn locale(cfg: &SourceConfig) -> String {
    if cfg.lang == "zh-Hant" {
        "zh_TW".to_string()
    } else {
        cfg.lang.clone()
    }
}

fn headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert(
        "Cookie".into(),
        format!("ageGatePass=true; locale={}; needGDPR=false", locale(cfg)),
    );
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
    for a in select(&doc, ".webtoon_list li a, .challenge_lst li a") {
        let href = match a.value().attr("href") {
            Some(h) if !h.is_empty() => abs(cfg, h),
            _ => continue,
        };
        let title = select_in(a, ".title, .subj")
            .first()
            .map(|e| clean_text(&e.text().collect::<String>()))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let cover_url = select_in(a, "img")
            .first()
            .and_then(|e| e.value().attr("src").map(|s| abs(cfg, s)));
        out.push(Manga {
            id: href.clone(),
            title,
            url: href,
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
    let ranking = match page {
        1 => "trending",
        2 => "popular",
        3 => "originals",
        _ => "canvas",
    };
    let url = format!("{}/{}/ranking/{ranking}", base(cfg), lang_code(cfg));
    let html = http
        .get_text(&url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    let out = parse_list(cfg, &html);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Webtoons popular matched 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!(
        "{}/{}/search?keyword={encoded}&page={page}",
        base(cfg),
        lang_code(cfg)
    );
    let html = http
        .get_text(&url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    Ok(parse_list(cfg, &html))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http
        .get_text(url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let title = select(&doc, "h1.subj, h3.subj")
        .first()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty())
        .ok_or_else(|| SourceError::ParseMismatch(format!("Webtoons title missing at {url}")))?;
    let info = select(&doc, ".detail_header .info").into_iter().next();
    let author = info
        .as_ref()
        .and_then(|i| select_in(*i, ".author").into_iter().next())
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty());
    let genres: Vec<String> = info
        .as_ref()
        .map(|i| {
            select_in(*i, ".genre")
                .into_iter()
                .map(|e| clean_text(&e.text().collect::<String>()))
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let description = select(&doc, "#_asideDetail p.summary")
        .first()
        .map(|e| clean_text(&e.text().collect::<String>()));
    let day = select(&doc, "#_asideDetail p.day_info")
        .first()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .unwrap_or_default();
    let upper = day.to_uppercase();
    let status = if upper.contains("UP")
        || upper.contains("EVERY")
        || upper.contains("NOUVEAU")
        || upper.contains("EN COURS")
    {
        Some("ongoing".to_string())
    } else if upper.contains("END") || upper.contains("COMPLET") || upper.contains("TERMIN") {
        Some("completed".to_string())
    } else {
        None
    };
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
        status,
    })
}

fn title_no_and_type(url: &str) -> Option<(String, &'static str)> {
    let parsed = url::Url::parse(url).ok()?;
    let mut title_no = None;
    for (k, v) in parsed.query_pairs() {
        if k == "title_no" || k == "titleNo" {
            title_no = Some(v.to_string());
        }
    }
    let is_canvas = parsed
        .path_segments()
        .map(|mut s| s.any(|p| p == "canvas" || p == "challenge"))
        .unwrap_or(false);
    title_no.map(|t| (t, if is_canvas { "canvas" } else { "webtoon" }))
}

fn number_from_title(title: &str) -> Option<f32> {
    let re = regex::Regex::new(r"(?i)(?:e(?:p(?:isode)?)?|ch(?:apter)?)\s*\.?\s*(\d+(?:\.\d+)?)")
        .ok()?;
    re.captures(title)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<f32>().ok())
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let (title_no, kind) = title_no_and_type(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Webtoons bad title url {url}")))?;
    let mut api = format!(
        "https://m.webtoons.com/api/v1/{kind}/{title_no}/episodes?pageSize=99999"
    );
    if kind == "canvas" {
        api.push_str(&format!("&readingLanguageCode={}", lang_code(cfg)));
    }
    let mut h = headers(cfg);
    h.insert("Referer".into(), "https://m.webtoons.com/".into());
    let json: Value = http.get_json(&api, &h, Some(&cfg.base_url)).await?;
    let arr = json
        .pointer("/result/episodeList")
        .and_then(|v| v.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for (i, ep) in arr.iter().enumerate() {
        let title = ep
            .get("episodeTitle")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        let link = ep
            .get("viewerLink")
            .and_then(|v| v.as_str())
            .unwrap_or_default();
        if link.is_empty() {
            continue;
        }
        let link = abs(cfg, link);
        let number = number_from_title(title).unwrap_or((i + 1) as f32);
        let mut name = format!("{title} (ch. {number})");
        if ep.get("hasBgm").and_then(|v| v.as_bool()).unwrap_or(false) {
            name.push_str(" ♫");
        }
        let date = ep
            .get("exposureDateMillis")
            .and_then(|v| v.as_i64())
            .map(|ms| ms.to_string());
        out.push(Chapter {
            id: link.clone(),
            name,
            url: link,
            number: Some(number),
            date_upload: date,
        });
    }
    out.reverse();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Webtoons chapters empty at {api}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http
        .get_text(url, &headers(cfg), Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let mut urls = Vec::new();
    for img in select(&doc, "div#_imageList > img, div#_imageList img") {
        if let Some(u) = img.value().attr("data-url").filter(|s| !s.is_empty()) {
            urls.push(u.to_string());
        }
    }
    if urls.is_empty() {
        urls = collect_page_images(&doc, &html, url, &cfg.image_attrs);
    }
    if urls.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Webtoons pages empty at {url}"
        )));
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(index, image_url)| Page {
            index,
            image_url,
            referer: Some(url.to_string()),
            headers: HashMap::new(),
        })
        .collect())
}
