use crate::error::{Result, SourceError};
use crate::html::{parse_html, select};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

const API: &str = "https://api.asurascans.com/api";

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn unwrap_astro(v: &Value) -> Value {
    match v {
        Value::Array(arr) => {
            if arr.is_empty() {
                Value::Null
            } else if arr.len() == 1 && arr[0].is_i64() {
                Value::Null
            } else if arr.len() == 2 && arr[0].is_i64() {
                unwrap_astro(&arr[1])
            } else {
                Value::Array(arr.iter().map(unwrap_astro).collect())
            }
        }
        Value::Object(map) => {
            let mut m = serde_json::Map::new();
            for (k, val) in map {
                m.insert(k.clone(), unwrap_astro(val));
            }
            Value::Object(m)
        }
        other => other.clone(),
    }
}

fn extract_astro_prop(html: &str, key: &str) -> Result<Value> {
    let doc = parse_html(html);
    let sel = format!("[props*={key}]");
    let el = select(&doc, &sel)
        .into_iter()
        .next()
        .ok_or_else(|| SourceError::ParseMismatch(format!("AsuraScans missing astro prop {key}")))?;
    let raw = el
        .value()
        .attr("props")
        .ok_or_else(|| SourceError::ParseMismatch("AsuraScans missing props attr".into()))?;
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| SourceError::ParseMismatch(format!("AsuraScans astro JSON error: {e}")))?;
    Ok(unwrap_astro(&val))
}

fn parse_series_list(json: &Value, cfg: &SourceConfig) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let arr = json
        .get("data")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("AsuraScans missing data array".into()))?;
    let mut out = Vec::new();
    for m in arr {
        let Some(title) = m.get("title").and_then(|v| v.as_str()) else {
            continue;
        };
        let pub_url = m.get("public_url").and_then(|v| v.as_str());
        let slug = m.get("slug").and_then(|v| v.as_str());
        let url = if let Some(p) = pub_url {
            if p.starts_with("http") {
                p.to_string()
            } else {
                format!("{b}{p}")
            }
        } else if let Some(s) = slug {
            format!("{b}/comics/{s}")
        } else {
            continue;
        };
        let cover_url = m
            .get("cover")
            .or_else(|| m.get("coverUrl"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        out.push(Manga {
            id: url.clone(),
            title: title.to_string(),
            url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let offset = (page.saturating_sub(1)) * 20;
    let url = format!("{API}/series?offset={offset}&limit=20&sort=popular");
    let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    let items = parse_series_list(&json, cfg)?;
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(
            "AsuraScans popular returned 0 items".into(),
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
    let offset = (page.saturating_sub(1)) * 20;
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{API}/series?offset={offset}&limit=20&search={enc}");
    let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    parse_series_list(&json, cfg)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let val = extract_astro_prop(&html, "title")?;
    let title = val
        .get("title")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let cover_url = val
        .get("coverUrl")
        .or_else(|| val.get("cover"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let description = val
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let author = val
        .get("author")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author,
        description,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let slug = if let Ok(u) = extract_astro_prop(&html, "publicUrl") {
        u.get("publicUrl")
            .and_then(|v| v.as_str())
            .and_then(|s| s.trim_end_matches('/').rsplit('/').next())
            .map(|s| s.to_string())
    } else {
        None
    }
    .unwrap_or_else(|| {
        url.trim_end_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or("")
            .to_string()
    });
    let ch_val = extract_astro_prop(&html, "chapters")?;
    let arr = ch_val
        .get("chapters")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("AsuraScans missing chapters prop".into()))?;
    let out: Vec<Chapter> = arr
        .iter()
        .filter_map(|c| {
            let locked = c
                .get("is_locked")
                .or_else(|| c.get("isLocked"))
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            if locked {
                return None;
            }
            let num = c
                .get("number")
                .and_then(|v| v.as_f64())
                .map(|n| n as f32);
            let ch_slug = c
                .get("slug")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| num.map(|n| n.to_string()))?;
            let num_label = num.map(|n| {
                if (n - n.round()).abs() < 0.001 {
                    format!("Chapter {}", n.round() as i64)
                } else {
                    format!("Chapter {n}")
                }
            });
            let name = c
                .get("title")
                .or_else(|| c.get("name"))
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| {
                    if let Some(ref nl) = num_label {
                        if s.to_ascii_lowercase().contains("chapter") {
                            s.to_string()
                        } else {
                            format!("{nl} - {s}")
                        }
                    } else {
                        s.to_string()
                    }
                })
                .or(num_label)
                .unwrap_or_else(|| format!("Chapter {ch_slug}"));
            let ch_url = format!("{b}/comics/{slug}/chapter/{ch_slug}");
            Some(Chapter {
                id: ch_url.clone(),
                name,
                number: num,
                url: ch_url,
                date_upload: None,
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "AsuraScans returned 0 unlocked chapters".into(),
        ));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let val = extract_astro_prop(&html, "pages")?;
    let arr = val
        .get("pages")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("AsuraScans missing pages prop".into()))?;
    let out: Vec<Page> = arr
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| {
            let image_url = p.get("url")?.as_str()?.to_string();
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
            "AsuraScans returned 0 pages".into(),
        ));
    }
    Ok(out)
}
