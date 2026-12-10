use crate::error::{Result, SourceError};
use crate::html::{
    collect_chapter_links, collect_manga_cards, collect_page_images, extract_chapter_number,
    extract_image_attr, meta_title, parse_html, select,
};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn resolve_url(b: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else if href.starts_with('/') {
        format!("{b}{href}")
    } else {
        format!("{b}/{href}")
    }
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let b = base(cfg);
    for path in ["", "/series", "/series/oneshot", "/ranking", "/magazine"] {
        let url = format!("{b}{path}");
        if let Ok(html) = http.get_text(&url, &cfg.headers, Some(b)).await {
            let doc = parse_html(&html);
            let mut out = Vec::new();
            for el in select(
                &doc,
                "ul.series-list li, div.series-list-item, li.series-item, a[href*='/episode/']",
            ) {
                let href = el
                    .value()
                    .attr("href")
                    .or_else(|| {
                        el.select(&scraper::Selector::parse("a").unwrap())
                            .next()
                            .and_then(|a| a.value().attr("href"))
                    });
                let Some(href) = href else { continue };
                let title = el
                    .select(&scraper::Selector::parse("h2, h3, h4, .series-title, .title").unwrap())
                    .next()
                    .map(|t| t.text().collect::<String>().trim().to_string())
                    .filter(|s| !s.is_empty())
                    .unwrap_or_else(|| el.text().collect::<String>().trim().to_string());
                if title.is_empty() {
                    continue;
                }
                let cover_url = el
                    .select(&scraper::Selector::parse("img").unwrap())
                    .next()
                    .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b));
                let full_url = resolve_url(b, href);
                out.push(Manga {
                    id: full_url.clone(),
                    title,
                    url: full_url,
                    cover_url,
                    author: None,
                    description: None,
                    genres: vec![],
                    status: None,
                });
            }
            if out.is_empty() {
                for (m_url, title, cover_url) in collect_manga_cards(&doc, b, &url, &cfg.image_attrs) {
                    out.push(Manga {
                        id: m_url.clone(),
                        title,
                        url: m_url,
                        cover_url,
                        author: None,
                        description: None,
                        genres: vec![],
                        status: None,
                    });
                }
            }
            if !out.is_empty() {
                return Ok(out);
            }
        }
    }
    Err(SourceError::ParseMismatch(format!(
        "GigaViewer popular returned 0 items at {b}"
    )))
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    _page: u32,
) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let gql_url = format!("{b}/graphql");
    let body = serde_json::json!({
        "query": "query($q: String!) { searchSeries(keyword: $q) { edges { node { databaseId title firstEpisode { permalink } thumbnailUri } } } }",
        "variables": { "q": query }
    })
    .to_string();
    if let Ok(resp) = http.post_json_text(&gql_url, &body, &cfg.headers, Some(b)).await {
        if let Ok(val) = serde_json::from_str::<Value>(&resp) {
            if let Some(edges) = val
                .pointer("/data/searchSeries/edges")
                .and_then(|v| v.as_array())
            {
                let out: Vec<Manga> = edges
                    .iter()
                    .filter_map(|e| {
                        let node = e.get("node")?;
                        let title = node.get("title")?.as_str()?.to_string();
                        let ep = node.pointer("/firstEpisode/permalink").and_then(|v| v.as_str())?;
                        let url = resolve_url(b, ep);
                        let cover_url = node
                            .get("thumbnailUri")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string());
                        Some(Manga {
                            id: url.clone(),
                            title,
                            url,
                            cover_url,
                            author: None,
                            description: None,
                            genres: vec![],
                            status: None,
                        })
                    })
                    .collect();
                if !out.is_empty() {
                    return Ok(out);
                }
            }
        }
    }
    Ok(vec![])
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let title = select(&doc, "h1.series-header-title, h1, h2.series-title")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| meta_title(&doc))
        .unwrap_or_else(|| "Unknown".to_string());
    let cover_url = select(&doc, "div.series-header-image-wrapper img, meta[property='og:image']")
        .into_iter()
        .next()
        .and_then(|el| {
            el.value()
                .attr("content")
                .map(|s| s.to_string())
                .or_else(|| extract_image_attr(el, &cfg.image_attrs, b))
        });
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
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for el in select(&doc, "a.series-episode-list-item, a[href*='/episode/']") {
        let Some(href) = el.value().attr("href") else {
            continue;
        };
        let ch_url = resolve_url(b, href);
        let name = el
            .select(&scraper::Selector::parse(".series-episode-list-title, .episode-title").unwrap())
            .next()
            .map(|t| t.text().collect::<String>().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| el.text().collect::<String>().trim().to_string());
        if name.is_empty() {
            continue;
        }
        out.push(Chapter {
            id: ch_url.clone(),
            number: extract_chapter_number(&name),
            name,
            url: ch_url,
            date_upload: None,
        });
    }
    if out.is_empty() {
        for (ch_url, name) in collect_chapter_links(&doc, b, url) {
            out.push(Chapter {
                id: ch_url.clone(),
                number: extract_chapter_number(&name),
                name,
                url: ch_url,
                date_upload: None,
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "GigaViewer chapters returned 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    // Try GigaViewer's episode-json script or img.page-image[data-src]
    let mut out = Vec::new();
    if let Some(script) = select(&doc, "script#episode-json").into_iter().next() {
        if let Some(raw) = script.value().attr("data-value") {
            if let Ok(val) = serde_json::from_str::<Value>(raw) {
                if let Some(arr) = val
                    .pointer("/readableProduct/pageStructure/pages")
                    .and_then(|v| v.as_array())
                {
                    for (idx, p) in arr.iter().enumerate() {
                        if let Some(src) = p.get("src").and_then(|v| v.as_str()) {
                            out.push(Page {
                                index: idx,
                                image_url: src.to_string(),
                                referer: Some(url.to_string()),
                                headers: Default::default(),
                            });
                        }
                    }
                }
            }
        }
    }
    if out.is_empty() {
        for (idx, img) in select(&doc, "img.page-image, div.page-area img")
            .into_iter()
            .filter_map(|el| extract_image_attr(el, &cfg.image_attrs, b))
            .enumerate()
        {
            out.push(Page {
                index: idx,
                image_url: img,
                referer: Some(url.to_string()),
                headers: Default::default(),
            });
        }
    }
    if out.is_empty() {
        for (idx, img) in collect_page_images(&doc, &html, b, &cfg.image_attrs)
            .into_iter()
            .enumerate()
        {
            out.push(Page {
                index: idx,
                image_url: img,
                referer: Some(url.to_string()),
                headers: Default::default(),
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "GigaViewer pages returned 0 images at {url}"
        )));
    }
    Ok(out)
}
