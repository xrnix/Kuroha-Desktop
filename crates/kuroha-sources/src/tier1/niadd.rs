use std::collections::HashMap;

use scraper::{Html, Selector};

use crate::error::{Result, SourceError};
use crate::html::{clean_text, collect_page_images, resolve_url};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn base(cfg: &SourceConfig) -> String {
    cfg.base_url.trim_end_matches('/').to_string()
}

fn abs(cfg: &SourceConfig, href: &str) -> Option<String> {
    resolve_url(&format!("{}/", base(cfg)), href)
}

fn parse_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = Html::parse_document(html);
    let item = match Selector::parse("div.manga-item") {
        Ok(s) => s,
        Err(_) => return vec![],
    };
    let name = Selector::parse("div.manga-name").ok();
    let link = Selector::parse("a").ok();
    let img = Selector::parse("div.manga-img img").ok();
    let mut out = Vec::new();
    for el in doc.select(&item) {
        let title = name
            .as_ref()
            .and_then(|s| el.select(s).next())
            .map(|e| clean_text(&e.text().collect::<String>()))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let href = link
            .as_ref()
            .and_then(|s| el.select(s).next())
            .and_then(|e| e.value().attr("href"))
            .and_then(|h| abs(cfg, h));
        let Some(url) = href else { continue };
        let cover_url = img
            .as_ref()
            .and_then(|s| el.select(s).next())
            .and_then(|e| e.value().attr("src"))
            .and_then(|h| abs(cfg, h));
        out.push(Manga {
            id: url.trim_matches('/').to_string(),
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
    if page > 1 {
        return Ok(vec![]);
    }
    let url = format!("{}/list/Hot-Manga.html", base(cfg));
    let html = http.get_text(&url, &cfg.headers, Some(&base(cfg))).await?;
    let out = parse_list(&html, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("Niadd list empty at {url}")));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let url = format!(
        "{}/search/?name={}&page={}.html",
        base(cfg),
        urlencode(query),
        page
    );
    let html = http.get_text(&url, &cfg.headers, Some(&base(cfg))).await?;
    Ok(parse_list(&html, cfg))
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let full = if url.starts_with("http") { url.to_string() } else { format!("{}{}", base(cfg), url) };
    let html = http.get_text(&full, &cfg.headers, Some(&base(cfg))).await?;
    let doc = Html::parse_document(&html);
    let sel = |s: &str| Selector::parse(s).ok();
    let title = sel("h1.book-headline-name")
        .and_then(|s| doc.select(&s).next())
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|t| !t.is_empty())
        .ok_or_else(|| SourceError::ParseMismatch(format!("Niadd details empty at {url}")))?;
    let author = sel("div.bookside-bookinfo a[href*='author=']")
        .map(|s| {
            doc.select(&s)
                .map(|e| clean_text(&e.text().collect::<String>()))
                .filter(|x| !x.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|x| !x.is_empty());
    let genres = sel("div.bookside-general-cell [itemprop='genre']")
        .map(|s| {
            doc.select(&s)
                .map(|e| clean_text(&e.text().collect::<String>()))
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let status_raw = sel("span.book-status")
        .and_then(|s| doc.select(&s).next())
        .map(|e| clean_text(&e.text().collect::<String>()).to_lowercase())
        .unwrap_or_default();
    let status = if status_raw.contains("ongoing") || status_raw.contains("en cours") {
        Some("ongoing".to_string())
    } else if status_raw.contains("completed") || status_raw.contains("termin") || status_raw.contains("complet") {
        Some("completed".to_string())
    } else {
        None
    };
    let description = sel("section.detail-synopsis")
        .and_then(|s| doc.select(&s).next())
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|x| !x.is_empty());
    let cover_url = sel("div.bookside-img img")
        .and_then(|s| doc.select(&s).next())
        .and_then(|e| e.value().attr("src"))
        .and_then(|h| abs(cfg, h));
    Ok(Manga {
        id: url.trim_matches('/').to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author,
        description,
        genres,
        status,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let full = if url.starts_with("http") { url.to_string() } else { format!("{}{}", base(cfg), url) };
    let chapters_url = full.trim_end_matches(".html").to_string() + "/chapters.html";
    let html = http
        .get_text(&chapters_url, &cfg.headers, Some(&full))
        .await?;
    let doc = Html::parse_document(&html);
    let sel = Selector::parse("ul.chapter-list a.hover-underline[href*='/chapter/']").ok();
    let name = Selector::parse("span.chp-title").ok();
    let date = Selector::parse("span.chp-time").ok();
    let mut out = Vec::new();
    if let Some(s) = sel {
        for (i, a) in doc.select(&s).enumerate() {
            let href = a.value().attr("href").unwrap_or("");
            let Some(abs_url) = abs(cfg, href) else { continue };
            let title = name
                .as_ref()
                .and_then(|n| a.select(n).next())
                .map(|e| clean_text(&e.text().collect::<String>()))
                .filter(|x| !x.is_empty())
                .unwrap_or_else(|| format!("Chapter {}", i + 1));
            let date_upload = date
                .as_ref()
                .and_then(|d| a.select(d).next())
                .map(|e| clean_text(&e.text().collect::<String>()));
            out.push(Chapter {
                id: abs_url.trim_matches('/').to_string(),
                name: title,
                url: abs_url,
                number: None,
                date_upload,
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("Niadd chapters empty at {url}")));
    }
    out.reverse();
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let full = if url.starts_with("http") { url.to_string() } else { format!("{}{}", base(cfg), url) };
    let parsed = url::Url::parse(&full)
        .map_err(|e| SourceError::ParseMismatch(format!("Niadd chapter url: {e}")))?;
    let segs: Vec<&str> = parsed.path_segments().map(|s| s.filter(|x| !x.is_empty()).collect()).unwrap_or_default();
    if segs.len() < 3 {
        return Err(SourceError::ParseMismatch(format!("Niadd chapter url malformed: {url}")));
    }
    let slug = segs[1];
    let id = segs[2].trim_end_matches(".html");
    let view_url = |n: u32| format!("{}/chapter/{}/{}-10-{}.html", base(cfg), slug, id, n);
    let first = http
        .get_text(&view_url(1), &cfg.headers, Some(&full))
        .await?;
    let (img_sel, views) = {
        let doc = Html::parse_document(&first);
        let img_sel = Selector::parse("img.manga_pic").ok();
        let opt_sel = Selector::parse(&format!("option[value*='/{}-10-']", id)).ok();
        let views = opt_sel
            .as_ref()
            .map(|s| doc.select(s).count().max(1))
            .unwrap_or(1) as u32;
        (img_sel, views)
    };
    let mut out = Vec::new();
    push_view(&first, &img_sel, &base(cfg), &full, &mut out);
    for n in 2..=views {
        if let Ok(html) = http.get_text(&view_url(n), &cfg.headers, Some(&full)).await {
            push_view(&html, &img_sel, &base(cfg), &full, &mut out);
        }
    }
    if out.is_empty() {
        let d = Html::parse_document(&first);
        out = collect_page_images(&d, &first, &full, &cfg.image_attrs)
            .into_iter()
            .enumerate()
            .map(|(i, image_url)| Page {
                index: i,
                image_url,
                referer: Some(full.clone()),
                headers: HashMap::new(),
            })
            .collect();
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("Niadd pages empty at {url}")));
    }
    Ok(out)
}

fn push_view(html: &str, img_sel: &Option<Selector>, base: &str, referer: &str, out: &mut Vec<Page>) {
    let d = Html::parse_document(html);
    if let Some(s) = img_sel {
        for img in d.select(s) {
            let src = img.value().attr("src").unwrap_or("");
            if src.is_empty() {
                continue;
            }
            let abs_url = if src.starts_with("http") {
                src.to_string()
            } else {
                format!("{base}{src}")
            };
            out.push(Page {
                index: out.len(),
                image_url: abs_url,
                referer: Some(referer.to_string()),
                headers: HashMap::new(),
            });
        }
    }
}
