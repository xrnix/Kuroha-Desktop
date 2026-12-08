use crate::error::{Result, SourceError};
use crate::html::resolve_url;
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use serde_json::Value;
use std::collections::HashMap;

fn xhr_headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("Accept".into(), "application/json, text/plain, */*".into());
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    h
}

fn query_lang(cfg: &SourceConfig) -> String {
    match cfg.lang.as_str() {
        "pt-BR" => "pt-br".into(),
        "es-419" => "es-la".into(),
        "zh-Hant" => "zh-hk".into(),
        other => other.into(),
    }
}

/// React Server Components flight payloads are a flat array where integers are
/// references into the array, `_N` object keys are references to key strings and
/// negative integers are null/undefined.
fn resolve(v: &Value, arr: &[Value], depth: usize, stack: &mut Vec<usize>, memo: &mut HashMap<usize, Value>) -> Value {
    if depth > 64 {
        return Value::Null;
    }
    match v {
        Value::Number(n) => {
            let Some(i) = n.as_i64() else { return v.clone() };
            if i < 0 {
                return Value::Null;
            }
            let i = i as usize;
            if i >= arr.len() {
                return v.clone();
            }
            if stack.contains(&i) {
                return Value::Null;
            }
            if let Some(done) = memo.get(&i) {
                return done.clone();
            }
            stack.push(i);
            let out = resolve(&arr[i], arr, depth + 1, stack, memo);
            stack.pop();
            memo.insert(i, out.clone());
            out
        }
        Value::Array(items) => Value::Array(
            items
                .iter()
                .map(|x| resolve(x, arr, depth + 1, stack, memo))
                .collect(),
        ),
        Value::Object(map) => {
            let mut out = serde_json::Map::new();
            for (k, val) in map {
                let key = if let Some(idx) = k.strip_prefix('_').and_then(|s| s.parse::<usize>().ok()) {
                    match resolve(&Value::from(idx), arr, depth + 1, stack, memo) {
                        Value::String(s) => s,
                        _ => k.clone(),
                    }
                } else {
                    k.clone()
                };
                out.insert(key, resolve(val, arr, depth + 1, stack, memo));
            }
            Value::Object(out)
        }
        _ => v.clone(),
    }
}

fn parse_rsc(body: &str) -> Option<Value> {
    let arr: Vec<Value> = serde_json::from_str(body.trim()).ok()?;
    if arr.is_empty() {
        return None;
    }
    let mut memo = HashMap::new();
    Some(resolve(&arr[0], &arr, 0, &mut Vec::new(), &mut memo))
}

fn find_key<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(map) => {
            if let Some(found) = map.get(key) {
                return Some(found);
            }
            map.values().find_map(|x| find_key(x, key))
        }
        Value::Array(items) => items.iter().find_map(|x| find_key(x, key)),
        _ => None,
    }
}

fn str_field(v: &Value, key: &str) -> Option<String> {
    v.get(key).and_then(|x| x.as_str()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn json_string_list(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|x| x.as_str().map(|s| s.trim().to_string()))
            .filter(|s| !s.is_empty())
            .collect(),
        Some(Value::String(s)) => serde_json::from_str::<Vec<String>>(s).unwrap_or_default(),
        _ => Vec::new(),
    }
}

fn image_url(cfg: &SourceConfig, raw: &str) -> Option<String> {
    let raw = raw.trim();
    if raw.is_empty() {
        None
    } else if raw.starts_with("http") {
        Some(raw.to_string())
    } else if raw.starts_with('/') {
        Some(format!("{}{}", cfg.base_url.trim_end_matches('/'), raw))
    } else {
        resolve_url(&cfg.base_url, raw)
    }
}

fn manga_from(v: &Value, cfg: &SourceConfig) -> Option<Manga> {
    let id = v.get("manga_id").or_else(|| v.get("id"))?;
    let id = if let Some(s) = id.as_str() {
        s.to_string()
    } else {
        id.as_i64()?.to_string()
    };
    let title = str_field(v, "title")?;
    let cover = str_field(v, "photo").and_then(|p| image_url(cfg, &p));
    Some(Manga {
        id,
        title,
        url: String::new(),
        cover_url: cover,
        author: None,
        description: None,
        genres: Vec::new(),
        status: None,
    })
}

async fn fetch_list(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Manga>> {
    let body = http
        .get_text(url, &xhr_headers(cfg), Some(&format!("{}/", cfg.base_url.trim_end_matches('/'))))
        .await?;
    let root = parse_rsc(&body)
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaDot invalid RSC payload at {url}")))?;
    let list = find_key(&root, "manga_list")
        .and_then(|x| x.as_array())
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaDot list matched 0 items at {url}")))?;
    let mut out: Vec<Manga> = list.iter().filter_map(|x| manga_from(x, cfg)).collect();
    for m in &mut out {
        m.url = m.id.clone();
    }
    out.dedup_by(|a, b| a.id == b.id);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("MangaDot list matched 0 items at {url}")));
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    // The public view-all RSC payload is not language-filtered; the search API
    // accepts a language and is what the app effectively browses per source.
    let url = format!(
        "{}/api/search?lang={}&page={}&limit=56&sortBy=views&sortOrder=desc",
        cfg.base_url.trim_end_matches('/'),
        query_lang(cfg),
        page
    );
    let body = http
        .get_text(&url, &xhr_headers(cfg), Some(&format!("{}/", cfg.base_url.trim_end_matches('/'))))
        .await?;
    let root: Value = serde_json::from_str(&body)
        .map_err(|e| SourceError::ParseMismatch(format!("MangaDot popular json: {e}")))?;
    let list = find_key(&root, "manga_list")
        .or_else(|| find_key(&root, "results"))
        .and_then(|x| x.as_array())
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaDot popular matched 0 items at {url}")))?;
    let mut out: Vec<Manga> = list.iter().filter_map(|x| manga_from(x, cfg)).collect();
    for m in &mut out {
        m.url = m.id.clone();
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("MangaDot popular matched 0 items at {url}")));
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
    let mut url = format!(
        "{}/api/search?lang={}&page={}&limit=56&sortBy=views&sortOrder=desc",
        cfg.base_url.trim_end_matches('/'),
        query_lang(cfg),
        page
    );
    if !query.trim().is_empty() {
        url.push_str(&format!("&search={}", urlencoding(query.trim())));
    }
    let body = http
        .get_text(&url, &xhr_headers(cfg), Some(&format!("{}/", cfg.base_url.trim_end_matches('/'))))
        .await?;
    let root: Value = serde_json::from_str(&body)
        .map_err(|e| SourceError::ParseMismatch(format!("MangaDot search json: {e}")))?;
    let list = find_key(&root, "manga_list")
        .or_else(|| find_key(&root, "results"))
        .and_then(|x| x.as_array())
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaDot search matched 0 items at {url}")))?;
    let mut out: Vec<Manga> = list.iter().filter_map(|x| manga_from(x, cfg)).collect();
    for m in &mut out {
        m.url = m.id.clone();
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("MangaDot search matched 0 items at {url}")));
    }
    Ok(out)
}

fn urlencoding(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(b as char),
            b' ' => out.push_str("%20"),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

async fn detail_rsc(http: &HttpClient, cfg: &SourceConfig, id: &str) -> Result<Value> {
    let url = format!(
        "{}/manga/{}.data?_routes=pages%2FMangaDetailPage",
        cfg.base_url.trim_end_matches('/'),
        id
    );
    let referer = format!("{}/manga/{}", cfg.base_url.trim_end_matches('/'), id);
    let body = http.get_text(&url, &xhr_headers(cfg), Some(&referer)).await?;
    parse_rsc(&body).ok_or_else(|| SourceError::ParseMismatch(format!("MangaDot invalid detail RSC at {url}")))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let root = detail_rsc(http, cfg, id).await?;
    let data = find_key(&root, "mangaData")
        .and_then(|x| x.get("manga"))
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaDot detail missing mangaData for {url}")))?;
    let title = str_field(data, "title").unwrap_or_else(|| id.to_string());
    let mut genres = json_string_list(data.get("genres"));
    if let Some(origin) = str_field(data, "country_of_origin") {
        let label = match origin.as_str() {
            "JP" => Some("Manga"),
            "KR" => Some("Manhwa"),
            "CN" => Some("Manhua"),
            "EN" => Some("OEL"),
            _ => None,
        };
        if let Some(label) = label {
            genres.insert(0, label.to_string());
        }
    }
    let status = str_field(data, "status").map(|s| match s.to_lowercase().as_str() {
        "ongoing" => "ongoing".to_string(),
        "completed" => "completed".to_string(),
        "hiatus" => "hiatus".to_string(),
        "cancelled" => "cancelled".to_string(),
        _ => s,
    });
    let author = json_string_list(data.get("authors")).join(", ");
    Ok(Manga {
        id: id.to_string(),
        title,
        url: url.to_string(),
        cover_url: str_field(data, "photo").and_then(|p| image_url(cfg, &p)),
        author: if author.is_empty() { None } else { Some(author) },
        description: str_field(data, "description"),
        genres,
        status,
    })
}

fn chapter_from(v: &Value, cfg: &SourceConfig) -> Option<Chapter> {
    let id = v.get("id")?.as_i64()?;
    let source = str_field(v, "source").unwrap_or_else(|| "user".into());
    let number = v
        .get("chapter_number")
        .and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok())));
    let title = str_field(v, "chapter_title").unwrap_or_default();
    let num_label = number.map(|n| {
        let s = format!("{n}");
        s.strip_suffix(".0").unwrap_or(&s).to_string()
    });
    let name = match (&num_label, title.is_empty()) {
        (Some(n), true) => format!("Chapter {n}"),
        (Some(n), false) if title.contains(n.as_str()) => title,
        (Some(n), false) => format!("Chapter {n}: {title}"),
        (None, _) => title,
    };
    let mut url = format!("{}/chapter/{}", cfg.base_url.trim_end_matches('/'), id);
    if source == "user" {
        url.push_str("?source=user");
    }
    Some(Chapter {
        id: id.to_string(),
        name,
        url,
        number: number.map(|n| n as f32),
        date_upload: str_field(v, "date_added").or_else(|| str_field(v, "date")),
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let api = format!(
        "{}/api/manga/{}/chapters/list?lang={}",
        cfg.base_url.trim_end_matches('/'),
        id,
        query_lang(cfg)
    );
    let referer = format!("{}/manga/{}", cfg.base_url.trim_end_matches('/'), id);
    let mut out = Vec::new();
    if let Ok(body) = http.get_text(&api, &xhr_headers(cfg), Some(&referer)).await {
        if let Ok(Value::Array(items)) = serde_json::from_str::<Value>(&body) {
            for v in &items {
                let lang_ok = match str_field(v, "language") {
                    None => true,
                    Some(l) => l.eq_ignore_ascii_case(&cfg.lang) || l.eq_ignore_ascii_case(&query_lang(cfg)),
                };
                if !lang_ok {
                    continue;
                }
                if let Some(c) = chapter_from(v, cfg) {
                    out.push(c);
                }
            }
        }
    }
    if out.is_empty() {
        // Fall back to the chapter rows embedded in the detail RSC payload.
        let root = detail_rsc(http, cfg, id).await?;
        if let Some(rows) = find_key(&root, "chapterHead")
            .and_then(|x| x.get("rows"))
            .and_then(|x| x.as_array())
        {
            for v in rows {
                if let Some(c) = chapter_from(v, cfg) {
                    out.push(c);
                }
            }
        }
    }
    out.reverse();
    out.dedup_by(|a, b| a.id == b.id);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("MangaDot chapters empty at {url}")));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let parsed = url::Url::parse(url).map_err(|e| SourceError::ParseMismatch(format!("MangaDot chapter url: {e}")))?;
    let id = parsed
        .path_segments()
        .and_then(|mut s| s.next_back().map(|x| x.to_string()))
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaDot chapter id missing in {url}")))?;
    let source = parsed
        .query_pairs()
        .find(|(k, _)| k == "source")
        .map(|(_, v)| v.to_string())
        .unwrap_or_else(|| "user".into());
    let segment = if source == "user" { "uploads" } else { "chapters" };
    let api = format!("{}/api/{}/{}/images", cfg.base_url.trim_end_matches('/'), segment, id);
    let body = http.get_text(&api, &xhr_headers(cfg), Some(url)).await?;
    let root: Value = serde_json::from_str(&body)
        .map_err(|e| SourceError::ParseMismatch(format!("MangaDot images json: {e}")))?;
    let images = root
        .get("images")
        .and_then(|x| x.as_array())
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaDot images empty at {url}")))?;
    let mut out = Vec::new();
    for img in images {
        let Some(raw) = img.get("url").and_then(|x| x.as_str()) else { continue };
        let Some(image_url) = image_url(cfg, raw) else { continue };
        out.push(Page {
            index: out.len(),
            image_url,
            referer: Some(url.to_string()),
            headers: Default::default(),
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("MangaDot pages empty at {url}")));
    }
    Ok(out)
}
