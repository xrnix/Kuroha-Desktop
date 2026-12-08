use crate::error::{Result, SourceError};
use crate::html::{extract_chapter_number, extract_image_attr, parse_html, select};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn resolve_url(b: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else if href.starts_with("//") {
        format!("https:{href}")
    } else if href.starts_with('/') {
        format!("{b}{href}")
    } else {
        format!("{b}/{href}")
    }
}

fn parse_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let b = base(cfg);
    let doc = parse_html(html);
    let mut out = Vec::new();
    for el in select(&doc, "li:has(a.manga_cover)") {
        let Some(a) = el.select(&scraper::Selector::parse("p.title a").unwrap()).next() else {
            continue;
        };
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let title = a.text().collect::<String>().trim().to_string();
        if title.is_empty() {
            continue;
        }
        let cover_url = el
            .select(&scraper::Selector::parse("img").unwrap())
            .next()
            .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b));
        let url = resolve_url(b, href);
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
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let url = format!("{b}/directory/0-0-0-0-0-0/{page}.htm");
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    let items = parse_list(&html, cfg);
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Mangatown popular returned 0 items".into(),
        ));
    }
    Ok(items)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{b}/search?page={page}&name={enc}");
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    Ok(parse_list(&html, cfg))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let title = select(&doc, "div.article_content h1, h1")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".to_string());
    let cover_url = select(&doc, "div.detail_info img")
        .into_iter()
        .next()
        .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b));
    let description = select(&doc, "span#show")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string());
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
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let out: Vec<Chapter> = select(&doc, "ul.chapter_list li a")
        .into_iter()
        .filter_map(|a| {
            let href = a.value().attr("href")?;
            let name = a.text().collect::<String>().trim().to_string();
            let ch_url = resolve_url(b, href);
            Some(Chapter {
                id: ch_url.clone(),
                number: extract_chapter_number(&name),
                name,
                url: ch_url,
                date_upload: None,
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Mangatown returned 0 chapters at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let page_urls: Vec<String> = {
        let doc = parse_html(&html);
        let direct: Vec<Page> = select(&doc, "div#viewer img")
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
        let opts: Vec<String> = select(&doc, "div.page_select option")
            .into_iter()
            .filter_map(|opt| {
                let text = opt.text().collect::<String>().to_lowercase();
                if text.contains("featured") {
                    return None;
                }
                opt.value().attr("value").map(|v| resolve_url(b, v))
            })
            .collect();
        if opts.is_empty() && !direct.is_empty() {
            return Ok(direct);
        }
        opts
    };
    let mut out = Vec::new();
    for (idx, pu) in page_urls.into_iter().take(10).enumerate() {
        let Ok(phtml) = http.get_text(&pu, &cfg.headers, Some(url)).await else {
            continue;
        };
        let pdoc = parse_html(&phtml);
        if let Some(img) = select(&pdoc, "div#viewer img").into_iter().next() {
            if let Some(src) = extract_image_attr(img, &cfg.image_attrs, b) {
                out.push(Page {
                    index: idx,
                    image_url: src,
                    referer: Some(pu),
                    headers: Default::default(),
                });
            }
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Mangatown returned 0 pages at {url}"
        )));
    }
    Ok(out)
}
