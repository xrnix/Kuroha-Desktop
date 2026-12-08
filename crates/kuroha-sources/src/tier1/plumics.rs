use std::collections::HashMap;

use serde_json::Value;

use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn api(cfg: &SourceConfig) -> String {
    format!("{}/api", cfg.base_url.trim_end_matches('/'))
}

fn json_get<'a>(
    http: &'a HttpClient,
    url: &'a str,
    referer: &'a str,
) -> impl std::future::Future<Output = Result<Value>> + 'a {
    let mut h = HashMap::new();
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    h.insert("Accept".into(), "application/json, text/plain, */*".into());
    async move { http.get_json(url, &h, Some(referer)).await }
}

fn text(v: &Value, key: &str) -> Option<String> {
    v.get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
}

fn project_id(cfg: &SourceConfig, url: &str) -> Option<u64> {
    let path = url.strip_prefix(&cfg.base_url).unwrap_or(url).trim_start_matches('/');
    let last = path.rsplit('/').next().unwrap_or(path);
    let tail = last.rsplit('_').next().unwrap_or(last);
    tail.parse().ok().or_else(|| {
        // Fallback: numeric-only slug.
        path.rsplit('/')
            .next()
            .and_then(|s| s.parse().ok())
    })
}

fn cover_url(cfg: &SourceConfig, v: &Value) -> Option<String> {
    let cover = text(v, "cover")?;
    if cover.starts_with("http") {
        return Some(cover);
    }
    Some(format!("{}/storage/{}", cfg.base_url.trim_end_matches('/'), cover.trim_start_matches('/')))
}

fn manga_from(cfg: &SourceConfig, v: &Value) -> Option<Manga> {
    let id = v.get("id").and_then(Value::as_u64)?;
    let slug = text(v, "slug")?;
    let title = text(v, "name")?;
    let category = text(v, "category").unwrap_or_else(|| "manga".into());
    Some(Manga {
        id: id.to_string(),
        title,
        url: format!("{}/{}/{}", cfg.base_url.trim_end_matches('/'), category, slug),
        cover_url: cover_url(cfg, v),
        author: v
            .get("author_name")
            .and_then(Value::as_str)
            .map(str::to_owned),
        description: None,
        genres: text(v, "genre")
            .map(|g| g.split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect())
            .unwrap_or_default(),
        status: match text(v, "status").as_deref() {
            Some("ongoing") => Some("ongoing".into()),
            Some("completed") => Some("completed".into()),
            Some("paused") => Some("hiatus".into()),
            _ => None,
        },
    })
}

async fn fetch_list(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Manga>> {
    let v = json_get(http, url, &cfg.base_url).await?;
    let items = v
        .get("data")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in items {
        if let Some(m) = manga_from(cfg, &item) {
            if seen.insert(m.id.clone()) {
                out.push(m);
            }
        }
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let base = api(cfg);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for kind in ["pro", "starter"] {
        let url = format!(
            "{base}/project/{kind}?popular=1&lang={}&page={page}",
            cfg.lang
        );
        match fetch_list(http, cfg, &url).await {
            Ok(items) => {
                for m in items {
                    if seen.insert(m.id.clone()) {
                        out.push(m);
                    }
                }
            }
            Err(e) => {
                if out.is_empty() {
                    return Err(e);
                }
            }
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("Plumics list matched 0 items for {}", cfg.id)));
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
    let q = url_encode(query);
    let url = format!("{}/search?q={q}&c=project&page={page}", api(cfg));
    let mut out = fetch_list(http, cfg, &url).await?;
    out.retain(|m| m.url.contains(&format!("/{}", cfg.lang)) || m.id != "0");
    // The search endpoint covers all languages; keep only this source's language.
    let v = json_get(http, &url, &cfg.base_url).await?;
    let allowed: std::collections::HashSet<String> = v
        .get("data")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| {
            item.get("lang").and_then(Value::as_str) == Some(cfg.lang.as_str())
                && item.get("category").and_then(Value::as_str) != Some("novel")
        })
        .filter_map(|item| item.get("id").and_then(Value::as_u64).map(|n| n.to_string()))
        .collect();
    out.retain(|m| allowed.contains(&m.id));
    Ok(out)
}

fn url_encode(s: &str) -> String {
    url::form_urlencoded::byte_serialize(s.as_bytes()).collect()
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let id = project_id(cfg, url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("cannot resolve Plumics project from {url}")))?;
    let endpoint = format!("{}/project/{id}", api(cfg));
    let v = json_get(http, &endpoint, &cfg.base_url).await?;
    let p = v
        .get("project")
        .ok_or_else(|| SourceError::ParseMismatch("Plumics project missing".into()))?;
    let mut m = manga_from(cfg, p)
        .ok_or_else(|| SourceError::ParseMismatch("Plumics project unreadable".into()))?;
    let author = text(p, "author_name")
        .or_else(|| p.get("author").and_then(|a| text(a, "name")))
        .or_else(|| p.get("user").and_then(|a| text(a, "name")));
    if author.is_some() {
        m.author = author;
    }
    m.description = text(p, "description");
    let mut genres = Vec::new();
    if let Some(cat) = text(p, "category") {
        genres.push(cat);
    }
    if let Some(g) = text(p, "genre") {
        for part in g.split(',') {
            let part = part.trim();
            if !part.is_empty() {
                genres.push(part.to_owned());
            }
        }
    }
    if !genres.is_empty() {
        m.genres = genres;
    }
    Ok(m)
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let id = project_id(cfg, url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("cannot resolve Plumics project from {url}")))?;
    let project = json_get(http, &format!("{}/project/{id}", api(cfg)), &cfg.base_url).await?;
    let project = project.get("project").unwrap_or(&Value::Null);
    let chapter_mode = project
        .get("chapter_mode")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    if !chapter_mode {
        return Ok(vec![Chapter {
            id: id.to_string(),
            name: "Chapter".into(),
            url: format!("{}/reader/p/{id}", cfg.base_url.trim_end_matches('/')),
            number: Some(1.0),
            date_upload: text(project, "created_at"),
        }]);
    }
    let mut out = Vec::new();
    let mut page = 1u32;
    let mut last_page = 1u32;
    loop {
        let endpoint = format!("{}/project/{id}/chapters?page={page}", api(cfg));
        let v = json_get(http, &endpoint, &cfg.base_url).await?;
        let total = v.get("total").and_then(Value::as_u64).unwrap_or(0) as u32;
        let per = v.get("per_page").and_then(Value::as_u64).unwrap_or(20).max(1) as u32;
        last_page = total.div_ceil(per).max(1);
        for ch in v.get("data").and_then(Value::as_array).into_iter().flatten() {
            let cid = ch.get("id").and_then(Value::as_u64);
            let Some(cid) = cid else { continue };
            let number = ch.get("number").and_then(Value::as_f64).unwrap_or(0.0) as f32;
            let title = text(ch, "title").unwrap_or_default();
            let locked = ch.get("coins").and_then(Value::as_u64).unwrap_or(0) > 0;
            let name = if locked {
                format!("🔒 Chapter {}", fmt_num(number))
            } else {
                format!("Chapter {}", fmt_num(number))
            };
            let name = if title.is_empty() {
                name
            } else {
                format!("{name}: {title}")
            };
            out.push(Chapter {
                id: cid.to_string(),
                name,
                url: format!("{}/reader/c/{cid}", cfg.base_url.trim_end_matches('/')),
                number: Some(number),
                date_upload: text(ch, "published_at"),
            });
        }
        if page >= last_page || page >= 50 {
            break;
        }
        page += 1;
    }
    out.reverse();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("Plumics chapters matched 0 items at {url}")));
    }
    Ok(out)
}

fn fmt_num(n: f32) -> String {
    if n.fract() == 0.0 {
        format!("{}", n as i64)
    } else {
        format!("{n}")
    }
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let (owner, id) = url
        .rsplit("/reader/")
        .next()
        .and_then(|rest| {
            let mut parts = rest.split('/');
            let mode = parts.next()?;
            let id = parts.next()?.split('?').next()?.parse::<u64>().ok()?;
            Some((if mode == "p" { "project" } else { "chapter" }, id))
        })
        .ok_or_else(|| SourceError::ParseMismatch(format!("invalid Plumics chapter url {url}")))?;
    let endpoint = format!("{}/{owner}/{id}/pages", api(cfg));
    let v = json_get(http, &endpoint, &cfg.base_url).await?;
    let items = v
        .get("pages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for item in items {
        let pid = item.get("id").and_then(Value::as_u64);
        let Some(pid) = pid else { continue };
        out.push(Page {
            index: out.len(),
            image_url: format!("{}/page/{pid}", api(cfg)),
            referer: Some(cfg.base_url.clone()),
            headers: HashMap::new(),
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("Plumics pages matched 0 images at {url}")));
    }
    Ok(out)
}
