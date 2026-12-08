use std::collections::HashMap;

use scraper::{Html, Selector};
use serde_json::Value;

use crate::error::{Result, SourceError};
use crate::html::clean_text;
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn base(cfg: &SourceConfig) -> String {
    cfg.base_url.trim_end_matches('/').to_string()
}

fn api_headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("Accept".into(), "application/json, text/plain, */*".into());
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    h
}

fn post_url(v: &Value) -> Option<String> {
    let link = v.get("link").and_then(Value::as_str)?;
    url::Url::parse(link)
        .ok()
        .map(|u| u.path().to_string())
        .filter(|p| p.len() > 1)
}

fn cover(v: &Value) -> Option<String> {
    v.get("_embedded")
        .and_then(|e| e.get("wp:featuredmedia"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(|m| m.get("source_url"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn title(v: &Value) -> Option<String> {
    let raw = v
        .get("title")
        .and_then(|t| t.get("rendered"))
        .and_then(Value::as_str)?;
    let doc = Html::parse_fragment(raw);
    let text = doc.root_element().text().collect::<String>();
    let t = clean_text(&text);
    if t.is_empty() {
        None
    } else {
        Some(t)
    }
}

fn manga_from(v: &Value) -> Option<Manga> {
    let url = post_url(v)?;
    let title = title(v)?;
    Some(Manga {
        id: url.trim_matches('/').to_string(),
        title,
        url,
        cover_url: cover(v),
        author: None,
        description: None,
        genres: vec![],
        status: None,
    })
}

async fn posts(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Manga>> {
    let text = http.get_text(url, &api_headers(cfg), Some(&base(cfg))).await?;
    let arr: Vec<Value> = serde_json::from_str(&text)
        .map_err(|e| SourceError::ParseMismatch(format!("FsiComics posts JSON: {e}")))?;
    let exclude = if cfg.lang == "en" { Some(320i64) } else { None };
    Ok(arr
        .iter()
        .filter(|v| {
            exclude.is_none_or(|x| {
                !v.get("categories")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().any(|c| c.as_i64() == Some(x)))
                    .unwrap_or(false)
            })
        })
        .filter_map(manga_from)
        .collect())
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let offset = (page.saturating_sub(1)) * 20;
    let url = format!(
        "{}/wp-json/wordpress-popular-posts/v1/popular-posts?limit=20&offset={offset}&range=last30days&order_by=views&embed=true&_embed=wp%3Afeaturedmedia&_fields=title,link,categories,_embedded",
        base(cfg)
    );
    posts(http, cfg, &url).await
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let mut url = format!(
        "{}/wp-json/wp/v2/posts?page={page}&per_page=20&_embed=wp%3Afeaturedmedia&_fields=link,title,categories,_embedded&orderby=date",
        base(cfg)
    );
    if !query.is_empty() {
        url.push_str(&format!("&search={}", urlencode(query)));
    }
    posts(http, cfg, &url).await
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let full = format!("{}{}", base(cfg), url);
    let html = http.get_text(&full, &cfg.headers, Some(&base(cfg))).await?;
    let doc = Html::parse_document(&html);
    let sel = |s: &str| Selector::parse(s).ok();
    let title = sel("h1.s-title")
        .and_then(|s| doc.select(&s).next())
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|t| !t.is_empty())
        .ok_or_else(|| SourceError::ParseMismatch(format!("FsiComics details empty at {url}")))?;
    let cover_url = sel("meta[property='og:image']")
        .and_then(|s| doc.select(&s).next())
        .and_then(|e| e.value().attr("content"))
        .map(str::to_string);
    let genres = sel("a[rel='tag']")
        .map(|s| {
            doc.select(&s)
                .map(|e| clean_text(&e.text().collect::<String>()))
                .filter(|x| !x.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let mut desc = String::new();
    if let Some(s) = sel("div.entry-content > p.wp-block-paragraph") {
        for p in doc.select(&s) {
            let t = clean_text(&p.text().collect::<String>());
            if t.is_empty() {
                continue;
            }
            let low = t.to_lowercase();
            let stop = match cfg.lang.as_str() {
                "es" => low.contains("es el editor de este episodio"),
                "fr" => low.contains("est l’auteur de cet épisode") || low.contains("publie cet épisode"),
                "de" => low.contains("ist der herausgeber dieser") || low.contains("ist die herausgeberin dieser"),
                "it" => low.contains("è l’editore di questo episodio"),
                _ => low.contains("publisher of this comic book episode")
                    || low.contains("watch comics feature genres"),
            };
            if stop {
                break;
            }
            if !desc.is_empty() {
                desc.push_str("\n\n");
            }
            desc.push_str(&t);
        }
    }
    Ok(Manga {
        id: url.trim_matches('/').to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author: None,
        description: if desc.is_empty() { None } else { Some(desc) },
        genres,
        status: Some("completed".into()),
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let full = format!("{}{}", base(cfg), url);
    let html = http.get_text(&full, &cfg.headers, Some(&base(cfg))).await?;
    let doc = Html::parse_document(&html);
    let date = Selector::parse("time.published").ok().and_then(|s| {
        doc.select(&s)
            .next()
            .and_then(|e| e.value().attr("datetime"))
            .map(str::to_string)
    });
    Ok(vec![Chapter {
        id: "chapter".into(),
        name: "Chapter".into(),
        url: url.to_string(),
        number: Some(1.0),
        date_upload: date,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let full = format!("{}{}", base(cfg), url);
    let html = http.get_text(&full, &cfg.headers, Some(&base(cfg))).await?;
    let doc = Html::parse_document(&html);
    let sel = Selector::parse(".entry-content .wp-block-gallery img").ok();
    let mut out = Vec::new();
    if let Some(s) = sel {
        for (i, img) in doc.select(&s).enumerate() {
            let src = img
                .value()
                .attr("src")
                .or_else(|| img.value().attr("data-src"))
                .unwrap_or("");
            if src.is_empty() || src.starts_with("data:image") {
                continue;
            }
            let abs = if src.starts_with("http") {
                src.to_string()
            } else {
                format!("{}{}", base(cfg), if src.starts_with('/') { "" } else { "/" }) + src
            };
            let clean = remove_scaled(&abs);
            if !out.iter().any(|p: &Page| p.image_url == clean) {
                out.push(Page {
                    index: i,
                    image_url: clean,
                    referer: Some(full.clone()),
                    headers: HashMap::new(),
                });
            }
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("FsiComics pages empty at {url}")));
    }
    Ok(out)
}

fn remove_scaled(u: &str) -> String {
    let (path, query) = match u.find('?') {
        Some(i) => (&u[..i], &u[i..]),
        None => (u, ""),
    };
    let mut p = path.to_string();
    if let Some(dot) = p.rfind('.') {
        let (stem, ext) = p.split_at(dot);
        if let Some(s) = stem.strip_suffix("-scaled") {
            p = format!("{s}{ext}");
        }
    }
    format!("{p}{query}")
}
