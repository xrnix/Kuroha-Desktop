use crate::error::{Result, SourceError};
use crate::html::resolve_url;
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use serde_json::{json, Value};

const COMIC_NODE: &str = r#"
    data {
        id
        name
        authors
        originalStatus
        genres
        summary
        urlCoverOri
    }
"#;

fn endpoint(cfg: &SourceConfig) -> String {
    let base = cfg.base_url.trim_end_matches('/');
    format!("{base}/ap2/")
}

fn extract_id(id_or_url: &str) -> String {
    let trimmed = id_or_url.trim().trim_end_matches('/');
    if let Some(last) = trimmed.rsplit('/').next() {
        // Bato.to URLs can be /title/12345-slug or /series/12345/slug
        if let Some(prefix) = last.split('-').next() {
            if !prefix.is_empty() && prefix.chars().all(|c| c.is_ascii_digit()) {
                return prefix.to_string();
            }
        }
        return last.to_string();
    }
    trimmed.to_string()
}

async fn graphql(http: &HttpClient, cfg: &SourceConfig, query: &str, variables: Value) -> Result<Value> {
    let base = cfg.base_url.trim_end_matches('/');
    let url = endpoint(cfg);
    let mut hdrs = cfg.headers.clone();
    hdrs.entry("Origin".into()).or_insert_with(|| base.to_string());
    let payload = json!({
        "query": query,
        "variables": variables,
    })
    .to_string();
    let text = http.post_json_text(&url, &payload, &hdrs, Some(&format!("{base}/"))).await?;
    let trimmed = text.trim_start();
    if !trimmed.starts_with('{') && !trimmed.starts_with('[') {
        return Err(SourceError::ParseMismatch(format!(
            "Batoto non-JSON GraphQL response: {}",
            trimmed.chars().take(120).collect::<String>()
        )));
    }
    let val: Value = serde_json::from_str(trimmed)
        .map_err(|e| SourceError::ParseMismatch(format!("Batoto JSON decode error: {e}")))?;
    if let Some(errs) = val.get("errors").and_then(|v| v.as_array()) {
        if !errs.is_empty() {
            let msg = errs
                .iter()
                .filter_map(|e| e.get("message").and_then(|m| m.as_str()))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(SourceError::ParseMismatch(format!("Batoto GraphQL error: {msg}")));
        }
    }
    Ok(val)
}

fn parse_manga(cfg: &SourceConfig, node: &Value) -> Option<Manga> {
    let id = node.get("id").and_then(|v| v.as_str())?.to_string();
    let title = node.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if title.is_empty() {
        return None;
    }
    let base = cfg.base_url.trim_end_matches('/');
    let cover_url = node
        .get("urlCoverOri")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .and_then(|s| resolve_url(base, s));
    let description = node
        .get("summary")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    let author = node
        .get("authors")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.as_str().map(str::trim))
                .filter(|s| !s.is_empty())
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty());
    let genres = node
        .get("genres")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|g| g.as_str().map(str::trim))
                .filter(|s| !s.is_empty())
                .map(ToString::to_string)
                .collect()
        })
        .unwrap_or_default();
    let status = node
        .get("originalStatus")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);
    Some(Manga {
        id: id.clone(),
        title,
        url: id,
        cover_url,
        author,
        description,
        genres,
        status,
    })
}

async fn browse(
    http: &HttpClient,
    cfg: &SourceConfig,
    sortby: &str,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let gql = format!(
        r#"query ($select: Comic_Browse_Select) {{
            get_comic_browse(select: $select) {{
                items {{ {COMIC_NODE} }}
            }}
        }}"#
    );
    let inc_t_langs: Vec<&str> = if cfg.lang.is_empty() || cfg.lang.eq_ignore_ascii_case("all") {
        vec![]
    } else {
        vec![cfg.lang.as_str()]
    };
    let select = json!({
        "page": page.max(1),
        "size": 24,
        "word": query,
        "sortby": sortby,
        "where": if query.trim().is_empty() { "browse" } else { "search" },
        "incGenres": [],
        "excGenres": [],
        "incOLangs": [],
        "incTLangs": inc_t_langs,
        "origStatus": "",
        "siteStatus": "",
        "chapCount": "",
    });
    let val = graphql(http, cfg, &gql, json!({ "select": select })).await?;
    let items = val
        .pointer("/data/get_comic_browse/items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Batoto get_comic_browse.items missing".into()))?;
    let out: Vec<Manga> = items
        .iter()
        .filter_map(|item| item.get("data").and_then(|d| parse_manga(cfg, d)))
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("Batoto returned 0 items".into()));
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    browse(http, cfg, "field_score", "", page).await
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let sortby = match filters.sort.as_deref() {
        Some("latest") | Some("updated") => "field_upload",
        Some("newest") => "field_public",
        Some("alphabetical") | Some("title") => "field_name",
        _ => "field_score",
    };
    browse(http, cfg, sortby, query, page).await
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let id = extract_id(url);
    let gql = format!(
        r#"query get_comicNode($id: ID!) {{
            get_comicNode(id: $id) {{ {COMIC_NODE} }}
        }}"#
    );
    let val = graphql(http, cfg, &gql, json!({ "id": id })).await?;
    let node = val
        .pointer("/data/get_comicNode/data")
        .ok_or_else(|| SourceError::ParseMismatch("Batoto get_comicNode.data missing".into()))?;
    parse_manga(cfg, node)
        .ok_or_else(|| SourceError::ParseMismatch("Batoto details missing title".into()))
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let comic_id = extract_id(url);
    let gql = r#"query get_comic_chapterList($comicId: ID!, $start: Int) {
        get_comic_chapterList(comicId: $comicId, start: $start) {
            data {
                id
                serial
                dname
                title
                dateCreate
                dateModify
            }
        }
    }"#;
    let val = graphql(http, cfg, gql, json!({ "comicId": comic_id, "start": -1 })).await?;
    let arr = val
        .pointer("/data/get_comic_chapterList")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Batoto get_comic_chapterList missing".into()))?;
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(d) = item.get("data") else { continue };
        let Some(ch_id) = d.get("id").and_then(|v| v.as_str()) else { continue };
        let dname = d.get("dname").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty() && *s != "null");
        let title = d.get("title").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty() && *s != "null");
        let name = match (dname, title) {
            (Some(dn), Some(t)) => format!("{dn}: {t}"),
            (Some(dn), None) => dn.to_string(),
            (None, Some(t)) => t.to_string(),
            (None, None) => format!("Chapter {ch_id}"),
        };
        let number = d.get("serial").and_then(|v| v.as_f64()).map(|n| n as f32);
        let date_upload = d
            .get("dateModify")
            .or_else(|| d.get("dateCreate"))
            .and_then(|v| v.as_i64())
            .map(|ms| ms.to_string());
        out.push(Chapter {
            id: format!("{comic_id}/{ch_id}"),
            name,
            url: format!("{comic_id}/{ch_id}"),
            number,
            date_upload,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("Batoto returned 0 chapters".into()));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let ch_id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let gql = r#"query get_chapterNode($id: ID!) {
        get_chapterNode(id: $id) {
            data {
                imageFile {
                    urlList
                }
            }
        }
    }"#;
    let val = graphql(http, cfg, gql, json!({ "id": ch_id })).await?;
    let urls = val
        .pointer("/data/get_chapterNode/data/imageFile/urlList")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Batoto imageFile.urlList missing".into()))?;
    let base = cfg.base_url.trim_end_matches('/');
    let out: Vec<Page> = urls
        .iter()
        .enumerate()
        .filter_map(|(i, u)| {
            let s = u.as_str()?.trim();
            if s.is_empty() {
                return None;
            }
            Some(Page {
                index: i,
                image_url: resolve_url(base, s).unwrap_or_else(|| s.to_string()),
                referer: Some(format!("{base}/")),
                headers: Default::default(),
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("Batoto returned 0 pages".into()));
    }
    Ok(out)
}
