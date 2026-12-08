use std::collections::{HashMap, HashSet};

use serde_json::{json, Value};

use crate::error::{Result, SourceError};
use crate::html::clean_text;
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};

const BROWSE_QUERY: &str = r#"query get_title_browse($select: Title_Browse_Select) {
  get_title_browse_items(select: $select) {
    id
    data { title native_title romanized_title original_language translated_languages type cover_local_url cover_url comic_ids chap_last_public_at }
  }
}"#;

const TITLE_NODE_QUERY: &str = r#"query get_title_titleNode($id: ID!) {
  get_title_titleNode(id: $id) {
    id
    data { id title alt_titles native_title romanized_title original_language translated_languages authors artists year type status description cover_local_url cover_local cover_url urlPath total_chapters comic_ids genre_ids content_rating_id }
  }
}"#;

const COMIC_NODE_QUERY: &str = r#"query get_comicNode($id: ID!) {
  get_comicNode(id: $id) {
    id
    data { id name subName translatedLanguage originalStatus uploadStatus genres tags summary { text } urlCover }
  }
}"#;

const CHAPTER_LIST_QUERY: &str = r#"query get_comic_chapterList_fullList($select: Select_Comic_ChapterList) {
  get_comic_chapterList_fullList(select: $select) {
    paging { next total }
    items { id data { id dname title urlPath chaNum volNum count_images datePublic } }
  }
}"#;

const PAGES_QUERY: &str = r#"query($id: ID!) {
  get_chapterNode(id: $id) { id data { imageUrls } }
}"#;

fn lang_code(cfg: &SourceConfig) -> Option<String> {
    if cfg.lang == "all" {
        return None;
    }
    Some(match cfg.lang.as_str() {
        "pt-BR" => "pt_br".into(),
        "es-419" => "es_419".into(),
        "zh-Hant" => "zh_hk".into(),
        "other" => "_t".into(),
        other => other.to_string(),
    })
}

fn headers() -> HashMap<String, String> {
    let mut h = HashMap::new();
    h.insert("Accept".into(), "application/json".into());
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    h
}

async fn gql(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    variables: Value,
) -> Result<Value> {
    let body = json!({ "query": query, "variables": variables }).to_string();
    let text = http
        .post_json_text(
            &format!("{}/query/", cfg.base_url.trim_end_matches('/')),
            &body,
            &headers(),
            Some(&format!("{}/", cfg.base_url.trim_end_matches('/'))),
        )
        .await?;
    let v: Value = serde_json::from_str(&text)
        .map_err(|e| SourceError::ParseMismatch(format!("xcomic invalid json: {e}")))?;
    if let Some(errors) = v.get("errors") {
        return Err(SourceError::ParseMismatch(format!(
            "xcomic graphql error: {errors}"
        )));
    }
    Ok(v)
}

fn browse_vars(cfg: &SourceConfig, query: &str, page: u32, sort: &str) -> Value {
    let mut select = json!({
        "word": query,
        "page": page,
        "size": 12,
        "init": (page.saturating_sub(1)) * 12,
        "sortby": sort,
        "where": "browse",
        "incTLangs": [],
        "ignoreGlobalGenres": false,
        "ignoreGlobalULangs": false,
        "ignoreGlobalBlocks": false,
    });
    if let Some(lang) = lang_code(cfg) {
        select["incTLangs"] = json!([lang]);
    }
    json!({ "select": select })
}

fn absolute(base: &str, url: &str) -> String {
    if url.starts_with("http") {
        url.to_string()
    } else {
        format!("{}{}", base.trim_end_matches('/'), if url.starts_with('/') { url.to_string() } else { format!("/{url}") })
    }
}

fn manga_from(node: &Value, base: &str) -> Option<Manga> {
    let id = node.get("id")?.as_str()?.to_string();
    let d = node.get("data")?;
    let title = ["title", "romanized_title", "native_title"]
        .iter()
        .find_map(|k| d.get(*k).and_then(Value::as_str))
        .map(clean_text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| id.clone());
    let cover = ["cover_local_url", "cover_url", "cover_local"]
        .iter()
        .find_map(|k| d.get(*k).and_then(Value::as_str))
        .map(|u| absolute(base, u));
    Some(Manga {
        id,
        title,
        url: node.get("id").and_then(Value::as_str).unwrap_or_default().to_string(),
        cover_url: cover,
        author: None,
        description: None,
        genres: vec![],
        status: None,
    })
}

async fn fetch_list(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    sort: &str,
) -> Result<Vec<Manga>> {
    let v = gql(
        http,
        cfg,
        BROWSE_QUERY,
        browse_vars(cfg, query, page, sort),
    )
    .await?;
    let items = v
        .pointer("/data/get_title_browse_items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let out: Vec<Manga> = items.iter().filter_map(|n| manga_from(n, &cfg.base_url)).collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "xcomic list matched 0 items (page {page})"
        )));
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    fetch_list(http, cfg, "", page, "field_score").await
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &crate::model::SearchFilters,
) -> Result<Vec<Manga>> {
    fetch_list(http, cfg, query, page, "field_score").await
}

async fn title_node(http: &HttpClient, cfg: &SourceConfig, id: &str) -> Result<Value> {
    let v = gql(http, cfg, TITLE_NODE_QUERY, json!({ "id": id })).await?;
    v.pointer("/data/get_title_titleNode/data")
        .cloned()
        .ok_or_else(|| SourceError::ParseMismatch(format!("xcomic title {id} not found")))
}

fn status_from(s: Option<&str>) -> Option<String> {
    let s = s?.to_ascii_lowercase();
    Some(match s.as_str() {
        "ongoing" | "releasing" => "ongoing",
        "completed" | "finished" => "completed",
        "hiatus" | "on_hiatus" => "hiatus",
        "cancelled" | "canceled" | "discontinued" => "cancelled",
        _ => return None,
    }
    .to_string())
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let d = title_node(http, cfg, url).await?;
    let id = d.get("id").and_then(Value::as_str).unwrap_or(url).to_string();
    let title = ["title", "romanized_title", "native_title"]
        .iter()
        .find_map(|k| d.get(*k).and_then(Value::as_str))
        .map(clean_text)
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| id.clone());
    let cover = ["cover_local_url", "cover_url", "cover_local"]
        .iter()
        .find_map(|k| d.get(*k).and_then(Value::as_str))
        .map(|u| absolute(&cfg.base_url, u));
    let author = d
        .get("authors")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).collect::<Vec<_>>().join(", "))
        .filter(|s| !s.is_empty());
    let genres = d
        .get("genre_ids")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(|s| s.replace(['_', '-'], " "))
                .collect()
        })
        .unwrap_or_default();
    Ok(Manga {
        id,
        title,
        url: url.to_string(),
        cover_url: cover,
        author,
        description: d.get("description").and_then(Value::as_str).map(clean_text),
        genres,
        status: status_from(d.get("status").and_then(Value::as_str)),
    })
}

async fn comic_node(http: &HttpClient, cfg: &SourceConfig, id: &str) -> Option<Value> {
    let v = gql(http, cfg, COMIC_NODE_QUERY, json!({ "id": id })).await.ok()?;
    v.pointer("/data/get_comicNode/data").cloned()
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let d = title_node(http, cfg, url).await?;
    let ids: Vec<String> = d
        .get("comic_ids")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    let want = lang_code(cfg);
    let mut chosen: Vec<String> = Vec::new();
    for id in ids.iter().take(16) {
        if let Some(c) = comic_node(http, cfg, id).await {
            let lang = c.get("translatedLanguage").and_then(Value::as_str);
            if want.as_deref().map(|w| lang == Some(w)).unwrap_or(true) {
                chosen.push(id.clone());
                break;
            }
        }
    }
    if chosen.is_empty() {
        chosen.extend(ids.into_iter().take(1));
    }
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for cid in chosen {
        let vars = json!({ "select": { "comic_id": cid, "page": 1, "size": 500, "sortby": "chapter_desc" } });
        let Ok(v) = gql(http, cfg, CHAPTER_LIST_QUERY, vars).await else { continue };
        let items = v
            .pointer("/data/get_comic_chapterList_fullList/items")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        for it in items {
            let Some(cid) = it.get("id").and_then(Value::as_str) else { continue };
            if !seen.insert(cid.to_string()) {
                continue;
            }
            let cd = it.get("data").cloned().unwrap_or(Value::Null);
            let name = ["dname", "title"]
                .iter()
                .find_map(|k| cd.get(*k).and_then(Value::as_str))
                .map(clean_text)
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| format!("Chapter {}", out.len() + 1));
            let number = cd.get("chaNum").and_then(Value::as_f64).map(|n| n as f32);
            let date = cd.get("datePublic").and_then(Value::as_i64);
            out.push(Chapter {
                id: cid.to_string(),
                name,
                url: format!("{}/chapter/{cid}", cfg.base_url.trim_end_matches('/')),
                number,
                date_upload: date.map(|d| d.to_string()),
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("xcomic chapters empty at {url}")));
    }
    out.sort_by(|a, b| b.number.partial_cmp(&a.number).unwrap_or(std::cmp::Ordering::Equal));
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let v = gql(http, cfg, PAGES_QUERY, json!({ "id": id })).await?;
    let urls = v
        .pointer("/data/get_chapterNode/data/imageUrls")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let out: Vec<Page> = urls
        .iter()
        .filter_map(Value::as_str)
        .enumerate()
        .map(|(i, u)| Page {
            index: i,
            image_url: absolute(&cfg.base_url, u),
            referer: Some(url.to_string()),
            headers: HashMap::new(),
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!("xcomic pages empty at {url}")));
    }
    Ok(out)
}
