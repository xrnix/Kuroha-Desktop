use crate::error::{Result, SourceError};
use crate::html::{extract_image_attr, parse_html, select};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

const API: &str = "https://story-api.tapas.io";

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn tapas_headers(cfg: &SourceConfig) -> std::collections::HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("Referer".into(), "https://m.tapas.io".into());
    h
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let p = page.saturating_sub(1);
    let url = format!("{API}/cosmos/api/v1/landing/ranking?category_type=COMIC&subtab_id=17&size=25&page={p}");
    let json: Value = http
        .get_json(&url, &tapas_headers(cfg), Some("https://m.tapas.io"))
        .await?;
    let items = json
        .pointer("/data/items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Tapas missing data.items".into()))?;
    let mut out = Vec::new();
    for m in items {
        let Some(id) = m.get("seriesId").or_else(|| m.get("id")).and_then(|v| v.as_u64()) else {
            continue;
        };
        let Some(title) = m.get("title").and_then(|v| v.as_str()) else {
            continue;
        };
        let cover_url = m
            .get("bookCoverUrl")
            .or_else(|| m.get("thumbUrl"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let s_url = format!("{}/series/{id}", base(cfg));
        out.push(Manga {
            id: s_url.clone(),
            title: title.to_string(),
            url: s_url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Tapas popular returned 0 items".into(),
        ));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{b}/search?pageNumber={page}&q={enc}&t=COMICS");
    let html = http.get_text(&url, &tapas_headers(cfg), Some(b)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for el in select(&doc, ".search-item-wrap") {
        let sid = el
            .select(&scraper::Selector::parse(".item__thumb a, .title-section .title a").unwrap())
            .next()
            .and_then(|a| a.value().attr("data-series-id"));
        let Some(sid) = sid else { continue };
        let title = el
            .select(&scraper::Selector::parse(".title-section .title a").unwrap())
            .next()
            .map(|t| t.text().collect::<String>().trim().to_string())
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let cover_url = el
            .select(&scraper::Selector::parse("img").unwrap())
            .next()
            .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b));
        let s_url = format!("{b}/series/{sid}");
        out.push(Manga {
            id: s_url.clone(),
            title,
            url: s_url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let info_url = format!("{}/info", url.trim_end_matches('/'));
    let html = http
        .get_text(&info_url, &tapas_headers(cfg), Some(base(cfg)))
        .await?;
    let doc = parse_html(&html);
    let title = select(&doc, ".info__right .title, h1")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".to_string());
    let cover_url = select(&doc, ".thumb.js-thumbnail img")
        .into_iter()
        .next()
        .and_then(|img| extract_image_attr(img, &cfg.image_attrs, base(cfg)));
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
    let mut out = Vec::new();
    for page in 1u32..=50 {
        let ep_url = format!(
            "{}/episodes?page={page}&sort=OLDEST&large=true&last_access=0",
            url.trim_end_matches('/')
        );
        let json: Value = http.get_json(&ep_url, &tapas_headers(cfg), Some(b)).await?;
        let before = out.len();
        if let Some(body_html) = json.pointer("/data/body").and_then(|v| v.as_str()) {
            let doc = parse_html(body_html);
            for li in select(&doc, "li.episode-list__item, li[data-id], li") {
                let ep_id = li
                    .value()
                    .attr("data-id")
                    .map(|s| s.to_string())
                    .or_else(|| {
                        li.select(&scraper::Selector::parse("a[href*='/episode/']").unwrap())
                            .next()
                            .and_then(|a| a.value().attr("href"))
                            .and_then(|h| h.trim_end_matches('/').rsplit('/').next())
                            .map(|s| s.to_string())
                    });
                let Some(id) = ep_id else { continue };
                let locked = li
                    .select(&scraper::Selector::parse(".ico--lock, .sp-ico-episode-lock, [data-locked='true']").unwrap())
                    .next()
                    .is_some();
                if locked {
                    continue;
                }
                let title = li
                    .select(&scraper::Selector::parse(".title, .episode-title, a").unwrap())
                    .next()
                    .map(|t| t.text().collect::<String>().trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| format!("Episode {id}"));
                let ch_url = format!("{b}/episode/{id}");
                out.push(Chapter {
                    id: ch_url.clone(),
                    name: title,
                    number: None,
                    url: ch_url,
                    date_upload: None,
                });
            }
        } else if let Some(arr) = json.pointer("/data/episodes").and_then(|v| v.as_array()) {
            for e in arr {
                let free = e.get("free").and_then(|v| v.as_bool()).unwrap_or(false);
                let unlocked = e.get("unlocked").and_then(|v| v.as_bool()).unwrap_or(false);
                if !free && !unlocked {
                    continue;
                }
                let Some(id) = e.get("id").and_then(|v| v.as_u64()) else { continue };
                let Some(title) = e.get("title").and_then(|v| v.as_str()) else { continue };
                let ch_url = format!("{b}/episode/{id}");
                out.push(Chapter {
                    id: ch_url.clone(),
                    name: title.to_string(),
                    number: e.get("scene").and_then(|v| v.as_f64()).map(|n| n as f32),
                    url: ch_url,
                    date_upload: None,
                });
            }
        }
        let has_next = json
            .pointer("/data/pagination/has_next")
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if !has_next || out.len() == before {
            break;
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Tapas returned 0 free episodes for {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let html = http.get_text(url, &tapas_headers(cfg), Some(b)).await?;
    let doc = parse_html(&html);
    let out: Vec<Page> = select(&doc, "img.content__img")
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
            "Tapas returned 0 pages at {url}"
        )));
    }
    Ok(out)
}
