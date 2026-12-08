//! Madtheme (Next.js) hosted sources.
//!
//! ToonTop / Comizy and similar deployments render their catalogue into a
//! `__NEXT_DATA__` JSON blob. Listings expose `items` (popular) or `ssrItems`
//! (search), series pages carry `initialManga` (with the full `chapters`
//! array), and chapter pages carry `initialChapter.images`.

use serde_json::Value;

use crate::error::{Result, SourceError};
use crate::html::{
    collect_chapter_links, collect_page_images, extract_chapter_number, parse_html, resolve_url,
};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn next_data(html: &str) -> Option<Value> {
    let marker = "<script id=\"__NEXT_DATA__\"";
    let start = html.find(marker)?;
    let open = html[start..].find('>')? + start + 1;
    let end = html[open..].find("</script>")? + open;
    serde_json::from_str(html[open..end].trim()).ok()
}

fn page_props(data: &Value) -> Option<&Value> {
    data.pointer("/props/pageProps")
}

fn str_field<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str).filter(|s| !s.is_empty())
}

fn id_from_url(url: &str) -> String {
    url.trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(url)
        .to_string()
}

fn names(values: Option<&Value>) -> Vec<String> {
    values
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| match v {
                    Value::String(s) => Some(s.clone()),
                    Value::Object(_) => str_field(v, "name").map(str::to_string),
                    _ => None,
                })
                .filter(|s| !s.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn series_from(v: &Value, cfg: &SourceConfig) -> Option<Manga> {
    let url = resolve_url(&cfg.base_url, str_field(v, "url")?)?;
    let title = str_field(v, "name")?.to_string();
    let cover_url = str_field(v, "cover").and_then(|src| resolve_url(&cfg.base_url, src));
    let description = str_field(v, "summary").map(str::to_string);
    let status = str_field(v, "status").map(str::to_string);
    let author = {
        let joined = names(v.get("authors")).join(", ");
        if joined.is_empty() {
            None
        } else {
            Some(joined)
        }
    };
    Some(Manga {
        id: id_from_url(&url),
        title,
        url,
        cover_url,
        author,
        description,
        genres: names(v.get("genres")),
        status,
    })
}

fn list_items(pp: &Value) -> Option<&Vec<Value>> {
    pp.get("items")
        .and_then(Value::as_array)
        .or_else(|| pp.get("ssrItems").and_then(Value::as_array))
}

async fn fetch_list(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Manga>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let data = next_data(&html)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Madtheme __NEXT_DATA__ missing at {url}")))?;
    let pp = page_props(&data)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Madtheme pageProps missing at {url}")))?;
    let out: Vec<Manga> = list_items(pp)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| series_from(item, cfg))
                .collect()
        })
        .unwrap_or_default();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Madtheme list matched 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let base = cfg.base_url.trim_end_matches('/');
    let url = format!("{base}/popular?page={page}");
    fetch_list(http, cfg, &url).await
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let base = cfg.base_url.trim_end_matches('/');
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{base}/search?q={enc}&page={page}");
    fetch_list(http, cfg, &url).await
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let data = next_data(&html)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Madtheme __NEXT_DATA__ missing at {url}")))?;
    let manga = page_props(&data)
        .and_then(|pp| pp.get("initialManga"))
        .and_then(|m| series_from(m, cfg))
        .ok_or_else(|| SourceError::ParseMismatch(format!("Madtheme initialManga missing at {url}")))?;
    Ok(manga)
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let data = next_data(&html)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Madtheme __NEXT_DATA__ missing at {url}")))?;
    let mut out = Vec::new();
    if let Some(list) = page_props(&data)
        .and_then(|pp| pp.get("initialManga"))
        .and_then(|m| m.get("chapters"))
        .and_then(Value::as_array)
    {
        for ch in list {
            let Some(href) = str_field(ch, "url") else {
                continue;
            };
            let Some(ch_url) = resolve_url(&cfg.base_url, href) else {
                continue;
            };
            let name = str_field(ch, "name")
                .map(str::to_string)
                .unwrap_or_else(|| id_from_url(&ch_url));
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
        let doc = parse_html(&html);
        for (ch_url, name) in collect_chapter_links(&doc, &cfg.base_url, url) {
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
            "Madtheme chapters empty at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let data = next_data(&html)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Madtheme __NEXT_DATA__ missing at {url}")))?;
    let chapter = page_props(&data)
        .and_then(|pp| pp.get("initialChapter"))
        .ok_or_else(|| SourceError::ParseMismatch(format!("Madtheme initialChapter missing at {url}")))?;
    let mut urls: Vec<String> = chapter
        .get("images")
        .and_then(Value::as_array)
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str())
                .filter_map(|src| resolve_url(&cfg.base_url, src))
                .collect()
        })
        .unwrap_or_default();
    if urls.is_empty() {
        if let Some(arr) = chapter.get("pages").and_then(Value::as_array) {
            urls = arr
                .iter()
                .filter_map(|p| p.get("url").and_then(Value::as_str))
                .filter_map(|src| resolve_url(&cfg.base_url, src))
                .collect();
        }
    }
    if urls.is_empty() {
        let doc = parse_html(&html);
        urls = collect_page_images(&doc, &html, &cfg.base_url, &cfg.image_attrs);
    }
    if urls.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Madtheme pages empty at {url}"
        )));
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(index, image_url)| Page {
            index,
            image_url,
            referer: Some(url.to_string()),
            headers: Default::default(),
        })
        .collect())
}
