use crate::error::{Result, SourceError};
use crate::html::{
    collect_chapter_links, collect_page_images, extract_chapter_number, extract_image_attr,
    parse_html, select,
};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use regex::Regex;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn mobile_base(cfg: &SourceConfig) -> String {
    let b = base(cfg);
    if b.contains("://www.") {
        b.replacen("://www.", "://m.", 1)
    } else {
        b.to_string()
    }
}

fn resolve_url(base_url: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else if href.starts_with("//") {
        format!("https:{href}")
    } else if href.starts_with('/') {
        format!("{base_url}{href}")
    } else {
        format!("{base_url}/{href}")
    }
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let b = base(cfg);
    for path in [
        format!("{b}/list/click/?page={page}"),
        format!("{b}/list/?page={page}"),
    ] {
        if let Ok(html) = http.get_text(&path, &cfg.headers, Some(b)).await {
            let items = parse_list(&html, cfg);
            if !items.is_empty() {
                return Ok(items);
            }
        }
    }
    Err(SourceError::ParseMismatch(format!(
        "SinMH popular returned 0 items at {b}"
    )))
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{b}/search/?keywords={encoded}&page={page}");
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    Ok(parse_list(&html, cfg))
}

fn parse_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = parse_html(html);
    let b = base(cfg);
    let mut out = Vec::new();
    for el in select(&doc, "#contList > li, li.list-comic") {
        let Some(a) = el
            .select(&scraper::Selector::parse("p > a, h3 > a, a").unwrap())
            .next()
        else {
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

fn to_mobile_url(cfg: &SourceConfig, url: &str) -> String {
    let b = base(cfg);
    let m = mobile_base(cfg);
    if url.starts_with(b) && b != m {
        url.replacen(b, &m, 1)
    } else if url.starts_with('/') {
        format!("{m}{url}")
    } else {
        url.to_string()
    }
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let target = to_mobile_url(cfg, url);
    let html = http
        .get_text(&target, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let title = select(&doc, "#comicName, h1")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown".to_string());
    let description = select(&doc, "#full-des, #simple-des")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string());
    let cover_url = select(&doc, "#Cover img, .book-cover img")
        .into_iter()
        .next()
        .and_then(|img| extract_image_attr(img, &cfg.image_attrs, &mobile_base(cfg)));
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
    let target = to_mobile_url(cfg, url);
    let m = mobile_base(cfg);
    let html = http
        .get_text(&target, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for a in select(&doc, ".chapter-body li > a, #chapter-list-1 li > a, ul.chapter-list li a") {
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let ch_url = resolve_url(&m, href);
        let name = a.text().collect::<String>().trim().to_string();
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
        for (ch_url, name) in collect_chapter_links(&doc, &m, &target) {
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
            "SinMH chapters returned 0 items at {target}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let target = to_mobile_url(cfg, url);
    let html = http
        .get_text(&target, &cfg.headers, Some(&cfg.base_url))
        .await?;

    // Try extracting SinMH chapterImages + chapterPath from inline script
    let imgs_re = Regex::new(r#"chapterImages\s*=\s*(\[[^\]]*\])"#).unwrap();
    if let Some(caps) = imgs_re.captures(&html) {
        if let Ok(arr) = serde_json::from_str::<Vec<String>>(&caps[1]) {
            if !arr.is_empty() {
                let path_re = Regex::new(r#"chapterPath\s*=\s*"([^"]*)""#).unwrap();
                let ch_path = path_re
                    .captures(&html)
                    .map(|c| c[1].to_string())
                    .unwrap_or_default();

                let mut img_host = String::new();
                let cfg_url = format!("{}/js/config.js", base(cfg));
                if let Ok(js) = http.get_text(&cfg_url, &cfg.headers, Some(&cfg.base_url)).await {
                    let host_re = Regex::new(r#"resHost:.*?"?domain"?:\["([^"]+)""#).unwrap();
                    if let Some(hc) = host_re.captures(&js) {
                        img_host = hc[1].trim_end_matches('/').to_string();
                    }
                }
                if img_host.is_empty() {
                    img_host = base(cfg).to_string();
                }

                let pages: Vec<Page> = arr
                    .into_iter()
                    .enumerate()
                    .map(|(idx, img)| {
                        let image_url = if img.starts_with("http://") || img.starts_with("https://") {
                            img
                        } else if img.starts_with('/') {
                            format!("{img_host}{img}")
                        } else {
                            format!("{img_host}/{ch_path}{img}")
                        };
                        Page {
                            index: idx,
                            image_url,
                            referer: Some(target.clone()),
                            headers: Default::default(),
                        }
                    })
                    .collect();
                return Ok(pages);
            }
        }
    }

    let doc = parse_html(&html);
    let imgs = collect_page_images(&doc, &html, &mobile_base(cfg), &cfg.image_attrs);
    if imgs.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "SinMH pages returned 0 images at {target}"
        )));
    }
    Ok(imgs
        .into_iter()
        .enumerate()
        .map(|(idx, image_url)| Page {
            index: idx,
            image_url,
            referer: Some(target.clone()),
            headers: Default::default(),
        })
        .collect())
}
