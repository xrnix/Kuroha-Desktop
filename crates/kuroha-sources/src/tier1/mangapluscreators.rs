use crate::error::{Result, SourceError};
use crate::html::{extract_chapter_number, extract_image_attr, parse_html, select};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn lang_param(lang: &str) -> &str {
    if lang == "all" { "en" } else { lang }
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let b = base(cfg);
    let url = format!("{b}/titles/popular/?p=m&l={}", lang_param(&cfg.lang));
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for el in select(&doc, "div.item-recent, div.item-search") {
        let Some(img) = el.select(&scraper::Selector::parse(".image-area img").unwrap()).next() else {
            continue;
        };
        let Some(cover_url) = extract_image_attr(img, &cfg.image_attrs, b) else {
            continue;
        };
        let title = el
            .select(&scraper::Selector::parse(".title-area .title").unwrap())
            .next()
            .map(|t| t.text().collect::<String>().trim().to_string())
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        // Extract titleContentId from thumbnail path segments: .../titles/<id>/...
        let segs: Vec<&str> = cover_url.split('/').collect();
        let content_id = segs
            .iter()
            .position(|&s| s == "titles" || s == "title")
            .and_then(|i| segs.get(i + 1))
            .copied()
            .or_else(|| {
                el.select(&scraper::Selector::parse("a").unwrap())
                    .next()
                    .and_then(|a| a.value().attr("href"))
                    .and_then(|h| h.trim_end_matches('/').rsplit('/').next())
            });
        let Some(cid) = content_id else { continue };
        let m_url = format!("{b}/titles/{cid}");
        out.push(Manga {
            id: m_url.clone(),
            title,
            url: m_url,
            cover_url: Some(cover_url),
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "MangaPlusCreators popular returned 0 items".into(),
        ));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    _page: u32,
) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{b}/keywords?q={enc}&s=date&lang={}", lang_param(&cfg.lang));
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for el in select(&doc, "div.item-search, div.item-recent") {
        let Some(img) = el.select(&scraper::Selector::parse(".image-area img").unwrap()).next() else {
            continue;
        };
        let Some(cover_url) = extract_image_attr(img, &cfg.image_attrs, b) else {
            continue;
        };
        let title = el
            .select(&scraper::Selector::parse(".title-area .title").unwrap())
            .next()
            .map(|t| t.text().collect::<String>().trim().to_string())
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let segs: Vec<&str> = cover_url.split('/').collect();
        let Some(cid) = segs
            .iter()
            .position(|&s| s == "titles" || s == "title")
            .and_then(|i| segs.get(i + 1))
            .copied()
        else {
            continue;
        };
        let m_url = format!("{b}/titles/{cid}");
        out.push(Manga {
            id: m_url.clone(),
            title,
            url: m_url,
            cover_url: Some(cover_url),
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let title = select(&doc, ".book-box div.title, h1")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".to_string());
    let cover_url = select(&doc, ".book-box div.cover img")
        .into_iter()
        .next()
        .and_then(|img| extract_image_attr(img, &cfg.image_attrs, base(cfg)));
    let description = select(&doc, ".book-box div.summary p")
        .into_iter()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .collect::<Vec<_>>()
        .join("\n\n");
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author: None,
        description: if description.is_empty() { None } else { Some(description) },
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for el in select(&doc, ".mod-item-series") {
        let Some(href) = el.value().attr("href") else {
            continue;
        };
        let ep = href.trim_end_matches('/').rsplit('/').next().unwrap_or(href);
        let ch_url = format!("{b}/episodes/{ep}");
        let name = el
            .select(&scraper::Selector::parse(".number").unwrap())
            .next()
            .map(|n| n.text().collect::<String>().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| ep.to_string());
        out.push(Chapter {
            id: ch_url.clone(),
            number: extract_chapter_number(&name),
            name,
            url: ch_url,
            date_upload: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "MangaPlusCreators returned 0 chapters".into(),
        ));
    }
    out.reverse();
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let viewer = select(&doc, "div[react=viewer]")
        .into_iter()
        .next()
        .ok_or_else(|| SourceError::ParseMismatch("MangaPlusCreators missing viewer".into()))?;
    let raw = viewer
        .value()
        .attr("data-pages")
        .ok_or_else(|| SourceError::ParseMismatch("MangaPlusCreators missing data-pages".into()))?;
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| SourceError::ParseMismatch(format!("MangaPlusCreators JSON error: {e}")))?;
    let arr = val
        .get("pc")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("MangaPlusCreators missing pc array".into()))?;
    let out: Vec<Page> = arr
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| {
            let image_url = p
                .get("image_url")
                .or_else(|| p.get("imageUrl"))?
                .as_str()?
                .to_string();
            Some(Page {
                index: idx,
                image_url,
                referer: Some(url.to_string()),
                headers: Default::default(),
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "MangaPlusCreators returned 0 pages".into(),
        ));
    }
    Ok(out)
}
