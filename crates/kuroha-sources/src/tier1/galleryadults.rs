use crate::error::{Result, SourceError};
use crate::html::{clean_text, collect_page_images, parse_html, select, select_in};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;
use std::collections::HashMap;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn mangaLang(lang: &str) -> &'static str {
    match lang {
        "en" => "english",
        "ja" => "japanese",
        "zh" => "chinese",
        "ko" => "korean",
        "es" => "spanish",
        "fr" => "french",
        "de" => "german",
        "ru" => "russian",
        _ => "",
    }
}

fn abs(cfg: &SourceConfig, href: &str) -> String {
    if href.starts_with("http") {
        href.to_string()
    } else if href.starts_with("//") {
        format!("https:{href}")
    } else if href.starts_with('/') {
        format!("{}{}", base(cfg), href)
    } else {
        format!("{}/{}", base(cfg), href)
    }
}

fn image_attr(cfg: &SourceConfig, img: scraper::ElementRef<'_>) -> Option<String> {
    let v = img.value();
    for a in ["data-cfsrc", "data-src", "data-lazy-src", "srcset", "src"] {
        if let Some(s) = v.attr(a).filter(|s| !s.is_empty()) {
            let s = if a == "srcset" {
                s.split(' ').next().unwrap_or(s)
            } else {
                s
            };
            return Some(abs(cfg, s));
        }
    }
    None
}

fn page_url(cfg: &SourceConfig, page: u32, popular: bool) -> String {
    let lang = mangaLang(&cfg.lang);
    let mut url = format!("{}/", base(cfg));
    if !lang.is_empty() {
        url.push_str(&format!("language/{lang}/"));
    }
    if popular && !lang.is_empty() {
        url.push_str("popular");
    }
    if url.ends_with('/') {
        url.push_str(&format!("?page={page}"));
    } else {
        url.push_str(&format!("/?page={page}"));
    }
    url
}

struct Profile {
    item: &'static str,
    title: &'static str,
    link: &'static str,
    cover: &'static str,
    detail: &'static str,
}

fn profile(cfg: &SourceConfig) -> Profile {
    let host = url::Url::parse(&cfg.base_url)
        .ok()
        .and_then(|u| u.host_str().map(|s| s.trim_start_matches("www.").to_string()))
        .unwrap_or_default();
    match host.as_str() {
        "hentaienvy.com" => Profile {
            item: ".hnv-gallery-card",
            title: ".hnv-gallery-card__title",
            link: "a",
            cover: ".hnv-gallery-cover img",
            detail: ".hnv-gallery-details",
        },
        "hentaizap.com" => Profile {
            item: ".hz-gallery-card",
            title: ".hz-gallery-card__title",
            link: ".hz-gallery-card__cover",
            cover: ".hz-gallery-card__cover img, .hz-gallery-card__media img",
            detail: ".hz-gallery-details",
        },
        "hentairox.com" => Profile {
            item: "article.hr-gallery-card",
            title: ".hr-gallery-card__title",
            link: ".hr-gallery-card__cover",
            cover: ".hr-gallery-card__cover img, .hr-gallery-card__media img",
            detail: ".hr-gallery-overview",
        },
        "asmhentai.com" => Profile {
            item: ".preview_item",
            title: ".caption",
            link: ".image a",
            cover: ".image img",
            detail: ".book_page",
        },
        "nhentai.xxx" => Profile {
            item: ".galleries_box .gallery_item, .fav_item",
            title: ".caption",
            link: "a",
            cover: "img",
            detail: ".gallery_top",
        },
        "hentaiera.com" | "imhentai.xxx" => Profile {
            item: "div.thumb",
            title: ".gallery_title",
            link: ".inner_thumb a, a",
            cover: ".left_cover img",
            detail: ".gallery_first",
        },
        _ => Profile {
            item: "div.thumb",
            title: "h2, .caption",
            link: ".inner_thumb a, a",
            cover: ".inner_thumb img, img",
            detail: ".gallery_top",
        },
    }
}

fn is_gallery_url(url: &str) -> bool {
    let lower = url.to_lowercase();
    if lower.contains("/category/")
        || lower.contains("/language/")
        || lower.contains("/tag/")
        || lower.contains("/search")
        || lower.contains("/favorites")
        || lower.contains("/user/")
    {
        return false;
    }
    lower.contains("/g/")
        || lower.contains("/gallery/")
        || lower.contains("/view/")
        || lower.contains("/read/")
        || lower.contains("/comic/")
}

fn pick<'a>(item: scraper::ElementRef<'a>, sels: &str) -> Option<scraper::ElementRef<'a>> {
    for sel in sels.split(',') {
        if let Some(e) = select_in(item, sel.trim()).into_iter().next() {
            return Some(e);
        }
    }
    None
}

fn parse_list(cfg: &SourceConfig, html: &str) -> Vec<Manga> {
    let doc = parse_html(html);
    let prof = profile(cfg);
    let mut out = Vec::new();
    for item in select(&doc, prof.item) {
        let title = pick(item, prof.title)
            .map(|e| clean_text(&e.text().collect::<String>()))
            .unwrap_or_default();
        let href = pick(item, prof.link)
            .and_then(|a| a.value().attr("href").map(|s| abs(cfg, s)))
            .or_else(|| item.value().attr("href").map(|s| abs(cfg, s)));
        let Some(url) = href else {
            continue;
        };
        if title.is_empty() || !is_gallery_url(&url) {
            continue;
        }
        let cover_url = pick(item, prof.cover)
            .and_then(|i| image_attr(cfg, i))
            .or_else(|| {
                select_in(item, "img")
                    .into_iter()
                    .find_map(|i| image_attr(cfg, i))
            });
        out.push(Manga {
            id: url.clone(),
            title,
            url,
            cover_url,
            author: None,
            description: None,
            genres: Vec::new(),
            status: Some("completed".into()),
        });
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let host = url::Url::parse(&cfg.base_url)
        .ok()
        .and_then(|u| u.host_str().map(|s| s.trim_start_matches("www.").to_string()))
        .unwrap_or_default();
    if mangaLang(&cfg.lang).is_empty() && host == "hentairox.com" {
        let url = format!("{}/search/?sort=popular&page={page}", base(cfg));
        let html = http
            .get_text(&url, &cfg.headers, Some(&cfg.base_url))
            .await?;
        let out = parse_list(cfg, &html);
        if !out.is_empty() {
            return Ok(out);
        }
    }
    let mut urls = vec![page_url(cfg, page, true)];
    if mangaLang(&cfg.lang).is_empty() {
        urls.push(page_url(cfg, page, false));
    }
    urls.push(format!("{}/?page={page}", base(cfg)));
    let mut last_err = None;
    for url in urls {
        match http
            .get_text(&url, &cfg.headers, Some(&cfg.base_url))
            .await
        {
            Ok(html) => {
                let out = parse_list(cfg, &html);
                if !out.is_empty() {
                    return Ok(out);
                }
            }
            Err(e) => last_err = Some(e),
        }
    }
    Err(last_err.unwrap_or_else(|| {
        SourceError::ParseMismatch(format!(
            "GalleryAdults popular matched 0 items at {}",
            base(cfg)
        ))
    }))
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let lang = mangaLang(&cfg.lang);
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let candidates = if lang.is_empty() {
        vec![
            format!("{}/search/?q={encoded}&page={page}", base(cfg)),
            format!("{}/?s={encoded}&page={page}", base(cfg)),
        ]
    } else {
        vec![
            format!("{}/language/{lang}/search/?q={encoded}&page={page}", base(cfg)),
            format!("{}/search/?q={encoded}&page={page}", base(cfg)),
        ]
    };
    for url in candidates {
        if let Ok(html) = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await {
            let out = parse_list(cfg, &html);
            if !out.is_empty() {
                return Ok(out);
            }
        }
    }
    Ok(Vec::new())
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http
        .get_text(url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let prof = profile(cfg);
    let info = select(&doc, prof.detail)
        .into_iter()
        .next()
        .ok_or_else(|| SourceError::ParseMismatch(format!("GalleryAdults details missing at {url}")))?;
    let title = select_in(info, "h1")
        .first()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Gallery".into());
    let cover_url = select_in(info, ".cover img, .gt_cover img")
        .first()
        .and_then(|i| image_attr(cfg, *i))
        .or_else(|| {
            select(&doc, "head meta[property='og:image']")
                .first()
                .and_then(|e| e.value().attr("content").map(|s| s.to_string()))
        });
    let mut genres = Vec::new();
    for a in select_in(info, "a[href*='/tag/']") {
        let t = clean_text(&a.text().collect::<String>());
        if !t.is_empty() && !genres.contains(&t) {
            genres.push(t);
        }
    }
    let mut author = None;
    for a in select_in(info, "a[href*='/artist'], a[href*='/group']") {
        let t = clean_text(&a.text().collect::<String>());
        if !t.is_empty() {
            author = Some(t);
            break;
        }
    }
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author,
        description: None,
        genres,
        status: Some("completed".into()),
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    // Gallery sites have a single synthetic chapter pointing at the gallery page.
    let html = http
        .get_text(url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    if !html.contains("gallery_top")
        && !html.contains("gallery_thumb")
        && !html.contains("gallery_first")
        && !html.contains("gallery-details")
        && !html.contains("book_page")
        && !html.contains("gallery_item")
    {
        return Err(SourceError::ParseMismatch(format!(
            "GalleryAdults gallery page invalid at {url}"
        )));
    }
    Ok(vec![Chapter {
        id: url.to_string(),
        name: "Chapter".into(),
        url: url.to_string(),
        number: Some(1.0),
        date_upload: None,
    }])
}

fn input_value(doc: &scraper::Html, id: &str) -> String {
    select(doc, &format!("input[id='{id}']"))
        .first()
        .and_then(|e| e.value().attr("value").map(|s| s.to_string()))
        .unwrap_or_default()
}

fn parse_json_map(html: &str) -> Option<Value> {
    let start = html.find("$.parseJSON('")? + "$.parseJSON('".len();
    let rest = &html[start..];
    let end = rest.find("');")?;
    let raw = rest[..end].trim().replace("\\/", "/");
    serde_json::from_str(&raw).ok()
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http
        .get_text(url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    if let Some(images) = parse_json_map(&html) {
        let load_dir = input_value(&doc, "load_dir");
        let load_id = input_value(&doc, "load_id");
        let gallery_id = input_value(&doc, "gallery_id");
        let server_num = input_value(&doc, "load_server");
        let host = url::Url::parse(&cfg.base_url)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_string()))
            .unwrap_or_default();
        let server = if server_num.is_empty() {
            select(&doc, ".cover img, .gt_cover img")
                .first()
                .and_then(|i| image_attr(cfg, *i))
                .and_then(|s| url::Url::parse(&s).ok())
                .and_then(|u| u.host_str().map(|s| s.to_string()))
                .unwrap_or(host)
        } else {
            format!("m{server_num}.{host}")
        };
        let images_uri = format!("https://{server}/{load_dir}/{load_id}");
        let _ = gallery_id;
        if let Some(map) = images.as_object() {
            let mut keys: Vec<i64> = map.keys().filter_map(|k| k.parse().ok()).collect();
            keys.sort();
            for (index, k) in keys.iter().enumerate() {
                let v = map.get(&k.to_string()).and_then(|v| v.as_str()).unwrap_or("");
                let ext = match v.split(',').next().unwrap_or("") {
                    "p" => "png",
                    "b" => "bmp",
                    "g" => "gif",
                    "w" => "webp",
                    _ => "jpg",
                };
                out.push(Page {
                    index,
                    image_url: format!("{images_uri}/{k}.{ext}"),
                    referer: Some(url.to_string()),
                    headers: HashMap::new(),
                });
            }
        }
    }
    if out.is_empty() {
        let mut urls = Vec::new();
        for a in select(&doc, ".gallery_thumb a, .gallery_thumb img") {
            let img = if a.value().name() == "img" {
                Some(a)
            } else {
                select_in(a, "img").into_iter().next()
            };
            if let Some(img) = img {
                if let Some(u) = image_attr(cfg, img) {
                    let ext = u.rsplit('.').next().unwrap_or("");
                    let full = u.replace(&format!("t.{ext}"), &format!(".{ext}"));
                    urls.push(full);
                }
            }
        }
        if urls.is_empty() {
            urls = collect_page_images(&doc, &html, url, &cfg.image_attrs);
        }
        out = urls
            .into_iter()
            .enumerate()
            .map(|(index, image_url)| Page {
                index,
                image_url,
                referer: Some(url.to_string()),
                headers: HashMap::new(),
            })
            .collect();
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "GalleryAdults pages empty at {url}"
        )));
    }
    Ok(out)
}
