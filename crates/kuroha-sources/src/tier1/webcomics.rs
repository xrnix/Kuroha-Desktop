use std::collections::HashMap;

use serde_json::Value;

use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn base(cfg: &SourceConfig) -> String {
    cfg.base_url.trim_end_matches('/').to_string()
}

fn api_base(cfg: &SourceConfig) -> String {
    let host = url::Url::parse(&cfg.base_url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| "webcomicsapp.com".to_string());
    format!("https://official-website-api.{host}/api/web/v4/book")
}

fn api_lang(cfg: &SourceConfig) -> &'static str {
    match cfg.lang.as_str() {
        "fr" => "5",
        "pt" => "6",
        "es" => "7",
        "id" => "1",
        _ => "0",
    }
}

fn headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("lang".into(), api_lang(cfg).into());
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    h.insert("Accept".into(), "application/json, text/plain, */*".into());
    h
}

fn genre_title(lang: &str) -> &'static str {
    match lang {
        "pt" => "Gêneros",
        "es" => "Géneros",
        "id" => "Genre",
        _ => "Genres",
    }
}

fn genres(lang: &str) -> &'static [&'static str] {
    match lang {
        "fr" => &[
            "Tous",
            "Amour",
            "Action",
            "Fantaisie",
            "BL",
            "Fantaisie orientale",
            "Amour orientale",
            "Drame",
            "Comédie",
            "Science-fiction",
        ],
        "pt" => &[
            "Todos",
            "Romance",
            "Ação",
            "Fantasia",
            "BL",
            "Fantasia Oriental Antiga",
            "Romance Oriental Antigo",
            "Drama",
            "Humor",
            "Ficção",
        ],
        "es" => &[
            "Todos",
            "Romance",
            "Acción",
            "Fantasía",
            "BL",
            "Fantasía Oriental",
            "Romance Oriental",
            "Drama",
            "Comedia",
            "Ciencia Ficción",
        ],
        "id" => &[
            "Semua",
            "Romantis",
            "Aksi",
            "Fantasi",
            "Boys' Love",
            "Fantasi Asia",
            "Romantis Asia",
            "Drama",
            "Komedi",
            "Sci-Fi",
        ],
        _ => &[
            "All",
            "Romance",
            "Action",
            "Fantasy",
            "BL",
            "Eastern Fantasy",
            "Eastern Romance",
            "Drama",
            "GL",
            "LGBTQ+",
            "Slice of Life",
            "Comedy",
            "Horror",
            "Mystery",
            "Sci-Fi",
        ],
    }
}

fn statuses(lang: &str) -> &'static [&'static str] {
    match lang {
        "fr" => &["Tous", "Sérialisé", "Terminé"],
        "pt" => &["Todos", "Em série", "Concluído"],
        "es" => &["Todos", "En curso", "Terminado"],
        "id" => &["Semua", "Berlangsung", "Tamat"],
        _ => &["All", "Ongoing", "Completed"],
    }
}

fn sorts(lang: &str) -> &'static [&'static str] {
    match lang {
        "fr" => &["Top", "Mieux notés", "Nouveautés"],
        "pt" => &["Mais populares", "Mais avaliados", "Mais recentes"],
        "es" => &["Populares", "Mejor calificados", "Más nuevos"],
        "id" => &["Terpopuler", "Rating Tertinggi", "Terbaru"],
        _ => &["Hottest", "Best-rated", "Newest"],
    }
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in s.to_lowercase().chars() {
        if ch.is_alphanumeric() || ch == '_' {
            out.push(ch);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn listing_url(cfg: &SourceConfig, page: u32) -> String {
    let lang = cfg.lang.as_str();
    let mut u = url::Url::parse(&format!("{}/", base(cfg)))
        .unwrap_or_else(|_| url::Url::parse("https://webcomicsapp.com/").unwrap());
    if let Ok(mut segs) = u.path_segments_mut() {
        segs.pop_if_empty();
        segs.push(lang);
        segs.push(&slug(genre_title(lang)));
        segs.push(&slug(genres(lang)[0]));
        segs.push(&slug(statuses(lang)[0]));
        segs.push(&slug(sorts(lang)[0]));
        segs.push(&page.to_string());
    }
    u.to_string()
}

fn resolve_at(root: &[Value], idx: i64, depth: u32) -> Value {
    if depth > 64 || idx < 0 || idx as usize >= root.len() {
        return Value::Null;
    }
    match &root[idx as usize] {
        Value::Array(a) => Value::Array(
            a.iter()
                .map(|v| match v {
                    Value::Number(n) => resolve_at(root, n.as_i64().unwrap_or(-1), depth + 1),
                    other => other.clone(),
                })
                .collect(),
        ),
        Value::Object(o) => {
            let mut m = serde_json::Map::new();
            for (k, v) in o {
                let rv = match v {
                    Value::Number(n) => resolve_at(root, n.as_i64().unwrap_or(-1), depth + 1),
                    other => other.clone(),
                };
                m.insert(k.clone(), rv);
            }
            Value::Object(m)
        }
        other => other.clone(),
    }
}

fn nuxt_list(html: &str) -> Option<Value> {
    let start = html.find("id=\"__NUXT_DATA__\"")?;
    let s = html[start..].find('>')? + start + 1;
    let e = html[s..].find("</script>")? + s;
    let root: Vec<Value> = serde_json::from_str(html[s..e].trim()).ok()?;
    for (i, v) in root.iter().enumerate() {
        if let Value::Object(o) = v {
            if o.contains_key("list") && o.contains_key("pagination") {
                return Some(resolve_at(&root, i as i64, 0));
            }
        }
    }
    None
}

fn manga_from(v: &Value, cfg: &SourceConfig) -> Option<Manga> {
    let id = v.get("book_id").and_then(Value::as_str)?;
    let name = v.get("name").and_then(Value::as_str).unwrap_or("").trim();
    if name.is_empty() {
        return None;
    }
    let category = v
        .get("sub_title")
        .or_else(|| v.get("category"))
        .and_then(Value::as_array)
        .and_then(|a| a.first())
        .and_then(Value::as_str)
        .unwrap_or("all");
    let url = format!(
        "{}/{}/{}/{}/{}",
        base(cfg),
        cfg.lang,
        slug(category),
        slug(name),
        id
    );
    Some(Manga {
        id: id.to_string(),
        title: name.to_string(),
        url,
        cover_url: v.get("cover").and_then(Value::as_str).map(str::to_string),
        author: None,
        description: None,
        genres: vec![],
        status: None,
    })
}

async fn fetch_list(
    http: &HttpClient,
    cfg: &SourceConfig,
    url: &str,
    referer: &str,
) -> Result<Vec<Manga>> {
    let html = http.get_text(url, &cfg.headers, Some(referer)).await?;
    let data = nuxt_list(&html)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Webcomics nuxt payload missing at {url}")))?;
    let list = data
        .get("list")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(list.iter().filter_map(|v| manga_from(v, cfg)).collect())
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = listing_url(cfg, page);
    fetch_list(http, cfg, &url, &base(cfg)).await
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let body = serde_json::json!({ "word": query, "page": page, "size": 20 }).to_string();
    let text = http
        .post_json_text(
            &format!("{}/search", api_base(cfg)),
            &body,
            &headers(cfg),
            Some(&format!("{}/", base(cfg))),
        )
        .await?;
    let v: Value = serde_json::from_str(&text).map_err(|e| SourceError::ParseMismatch(format!("Webcomics search JSON: {e}")))?;
    let list = v
        .get("data")
        .and_then(|d| d.get("list"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    Ok(list.iter().filter_map(|x| manga_from(x, cfg)).collect())
}

fn book_id(url: &str) -> Option<String> {
    url.split('/').filter(|s| !s.is_empty()).last().map(str::to_string)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let id = book_id(url).ok_or_else(|| SourceError::ParseMismatch("Webcomics missing book id".into()))?;
    let body = serde_json::json!({ "book_id": id }).to_string();
    let text = http
        .post_json_text(&format!("{}/info", api_base(cfg)), &body, &headers(cfg), Some(url))
        .await?;
    let v: Value = serde_json::from_str(&text).map_err(|e| SourceError::ParseMismatch(format!("Webcomics info JSON: {e}")))?;
    let d = v.get("data").unwrap_or(&Value::Null);
    let name = d.get("name").and_then(Value::as_str).unwrap_or("").trim().to_string();
    if name.is_empty() {
        return Err(SourceError::ParseMismatch(format!("Webcomics details empty at {url}")));
    }
    let status_raw = d.get("status").and_then(Value::as_str).unwrap_or("");
    let status = if status_raw == statuses(&cfg.lang)[1] {
        Some("ongoing".to_string())
    } else if status_raw == statuses(&cfg.lang)[2] {
        Some("completed".to_string())
    } else {
        None
    };
    Ok(Manga {
        id,
        title: name,
        url: url.to_string(),
        cover_url: d.get("cover").and_then(Value::as_str).map(str::to_string),
        author: d.get("author").and_then(Value::as_str).map(str::to_string),
        description: d.get("description").and_then(Value::as_str).map(str::to_string),
        genres: d
            .get("category")
            .and_then(Value::as_array)
            .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
            .unwrap_or_default(),
        status,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let id = book_id(url).ok_or_else(|| SourceError::ParseMismatch("Webcomics missing book id".into()))?;
    let body = serde_json::json!({ "book_id": id, "page": 1, "size": 9999, "sort": "desc" }).to_string();
    let text = http
        .post_json_text(&format!("{}/chapter/list", api_base(cfg)), &body, &headers(cfg), Some(url))
        .await?;
    let v: Value = serde_json::from_str(&text).map_err(|e| SourceError::ParseMismatch(format!("Webcomics chapters JSON: {e}")))?;
    let list = v
        .get("data")
        .and_then(|d| d.get("list"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for c in &list {
        let cid = match c.get("chapter_id").and_then(Value::as_str) {
            Some(x) => x,
            None => continue,
        };
        let idx = c.get("index").and_then(Value::as_i64).unwrap_or(0);
        let pay = c.get("is_pay").and_then(Value::as_bool).unwrap_or(false);
        let mut name = c
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(&format!("Chapter {idx}"))
            .to_string();
        if pay {
            name = format!("🔒 {name}");
        }
        let segs: Vec<&str> = url.split('/').filter(|s| !s.is_empty()).collect();
        let (slug, title_slug) = if segs.len() >= 3 {
            (segs[segs.len() - 3], segs[segs.len() - 2])
        } else {
            ("all", "series")
        };
        out.push(Chapter {
            id: cid.to_string(),
            name,
            url: format!("{}/{}/{}/{}/{}/{}", base(cfg), cfg.lang, slug, title_slug, idx, id),
            number: Some(idx as f32),
            date_upload: c.get("update_time").and_then(Value::as_i64).map(|v| v.to_string()),
        });
    }
    out.reverse();
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let segs: Vec<&str> = url.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() < 2 {
        return Err(SourceError::ParseMismatch("Webcomics chapter url malformed".into()));
    }
    let book_id = segs[segs.len() - 1];
    let index: i64 = segs[segs.len() - 2].parse().unwrap_or(0);
    // The site expects the opaque chapter id, which we do not have in the path. Use the
    // chapter list to resolve it from the index.
    let lb = serde_json::json!({ "book_id": book_id, "page": 1, "size": 9999, "sort": "desc" }).to_string();
    let lt = http
        .post_json_text(&format!("{}/chapter/list", api_base(cfg)), &lb, &headers(cfg), Some(url))
        .await?;
    let lv: Value = serde_json::from_str(&lt).map_err(|e| SourceError::ParseMismatch(format!("Webcomics chapter list JSON: {e}")))?;
    let chapter_id = lv
        .get("data")
        .and_then(|d| d.get("list"))
        .and_then(Value::as_array)
        .and_then(|a| {
            a.iter()
                .find(|c| c.get("index").and_then(Value::as_i64) == Some(index))
                .or_else(|| a.first())
        })
        .and_then(|c| c.get("chapter_id"))
        .and_then(Value::as_str)
        .unwrap_or("");
    let body = serde_json::json!({
        "book_id": book_id,
        "chapter_id": chapter_id,
        "index": index
    })
    .to_string();
    let text = http
        .post_json_text(&format!("{}/chapter/detail", api_base(cfg)), &body, &headers(cfg), Some(url))
        .await?;
    let v: Value = serde_json::from_str(&text).map_err(|e| SourceError::ParseMismatch(format!("Webcomics pages JSON: {e}")))?;
    let d = v.get("data").unwrap_or(&Value::Null);
    let base_url = d.get("base_url").and_then(Value::as_str).unwrap_or("");
    let mut out = Vec::new();
    if let Some(imgs) = d.get("images").and_then(Value::as_array) {
        for (i, img) in imgs.iter().enumerate() {
            let u = img.get("url").and_then(Value::as_str).unwrap_or("");
            if u.is_empty() {
                continue;
            }
            out.push(Page {
                index: i,
                image_url: format!("{base_url}{u}"),
                referer: Some(url.to_string()),
                headers: HashMap::new(),
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("Webcomics pages empty at {url}")));
    }
    Ok(out)
}
