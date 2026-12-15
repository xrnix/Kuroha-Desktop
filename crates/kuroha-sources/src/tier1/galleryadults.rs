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

fn is_nhentai_net(cfg: &SourceConfig) -> bool {
    url::Url::parse(&cfg.base_url)
        .ok()
        .and_then(|u| u.host_str().map(|s| s.trim_start_matches("www.").eq_ignore_ascii_case("nhentai.net")))
        .unwrap_or(false)
}

fn nh_extract_gid(url: &str) -> String {
    let trimmed = url.trim_end_matches('/');
    if let Some(pos) = trimmed.rfind("/g/") {
        trimmed[pos + 3..].split('/').next().unwrap_or("").to_string()
    } else {
        trimmed.rsplit('/').next().unwrap_or(trimmed).to_string()
    }
}

async fn nh_search_api(http: &HttpClient, cfg: &SourceConfig, query: &str, sort: &str, page: u32) -> Result<Vec<Manga>> {
    let q_enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!(
        "{}/api/v2/search?query={}&sort={}&page={}",
        base(cfg),
        q_enc,
        sort,
        page.max(1)
    );
    let text = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    let json: Value = serde_json::from_str(&text)
        .map_err(|e| SourceError::ParseMismatch(format!("nhentai v2 JSON error: {e}")))?;
    let items = json
        .get("result")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("nhentai v2 missing result array".into()))?;
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        let Some(id) = item.get("id").and_then(|v| v.as_u64()) else {
            continue;
        };
        let title = item
            .get("english_title")
            .or_else(|| item.get("japanese_title"))
            .and_then(|v| v.as_str())
            .map(clean_text)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Gallery {id}"));
        let cover_url = item
            .get("thumbnail")
            .and_then(|v| v.as_str())
            .map(|p| format!("https://t3.nhentai.net/{}", p.trim_start_matches('/')));
        let g_url = format!("{}/g/{id}/", base(cfg));
        out.push(Manga {
            id: id.to_string(),
            title,
            url: g_url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: Some("completed".into()),
        });
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if is_nhentai_net(cfg) {
        let lang = mangaLang(&cfg.lang);
        let q = if lang.is_empty() {
            "pages:>0".to_string()
        } else {
            format!("language:{lang}")
        };
        return nh_search_api(http, cfg, &q, "popular", page).await;
    }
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
    if is_nhentai_net(cfg) {
        let lang = mangaLang(&cfg.lang);
        let q = match (query.trim().is_empty(), lang.is_empty()) {
            (true, true) => "pages:>0".to_string(),
            (true, false) => format!("language:{lang}"),
            (false, true) => query.trim().to_string(),
            (false, false) => format!("{} language:{lang}", query.trim()),
        };
        return nh_search_api(http, cfg, &q, "popular", page).await;
    }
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
    if is_nhentai_net(cfg) {
        let gid = nh_extract_gid(url);
        let api_url = format!("{}/api/v2/galleries/{gid}", base(cfg));
        let text = http.get_text(&api_url, &cfg.headers, Some(&cfg.base_url)).await?;
        let json: Value = serde_json::from_str(&text)
            .map_err(|e| SourceError::ParseMismatch(format!("nhentai v2 details JSON error: {e}")))?;
        let title = json
            .get("title")
            .and_then(|t| t.get("english").or_else(|| t.get("pretty")).or_else(|| t.get("japanese")))
            .and_then(|v| v.as_str())
            .map(clean_text)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("Gallery {gid}"));
        let cover_url = json
            .get("cover")
            .and_then(|c| c.get("path"))
            .and_then(|v| v.as_str())
            .map(|p| format!("https://t3.nhentai.net/{}", p.trim_start_matches('/')));
        let genres = json
            .get("tags")
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default();
        return Ok(Manga {
            id: gid.clone(),
            title,
            url: url.to_string(),
            cover_url,
            author: None,
            description: None,
            genres,
            status: Some("completed".into()),
        });
    }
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
    if is_nhentai_net(cfg) {
        return Ok(vec![Chapter {
            id: url.to_string(),
            name: "Chapter".into(),
            url: url.to_string(),
            number: Some(1.0),
            date_upload: None,
        }]);
    }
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
    if is_nhentai_net(cfg) {
        let gid = nh_extract_gid(url);
        let api_url = format!("{}/api/v2/galleries/{gid}", base(cfg));
        let text = http.get_text(&api_url, &cfg.headers, Some(&cfg.base_url)).await?;
        let json: Value = serde_json::from_str(&text)
            .map_err(|e| SourceError::ParseMismatch(format!("nhentai v2 pages JSON error: {e}")))?;
        let arr = json
            .get("pages")
            .and_then(|v| v.as_array())
            .ok_or_else(|| SourceError::ParseMismatch("nhentai v2 missing pages array".into()))?;
        let out: Vec<Page> = arr
            .iter()
            .enumerate()
            .filter_map(|(i, p)| {
                let path = p.get("path").and_then(|v| v.as_str())?;
                Some(Page {
                    index: i,
                    image_url: format!("https://i3.nhentai.net/{}", path.trim_start_matches('/')),
                    referer: Some(url.to_string()),
                    headers: HashMap::new(),
                })
            })
            .collect();
        if out.is_empty() {
            return Err(SourceError::ParseMismatch("nhentai v2 returned 0 pages".into()));
        }
        return Ok(out);
    }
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
