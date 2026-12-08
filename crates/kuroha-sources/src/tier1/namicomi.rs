use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use serde_json::{json, Value};
use std::collections::HashMap;

fn api_base(cfg: &SourceConfig) -> String {
    let host = cfg
        .base_url
        .split("://")
        .nth(1)
        .unwrap_or(&cfg.base_url)
        .split('/')
        .next()
        .unwrap_or("namicomi.com");
    format!("https://api.{host}")
}

fn cdn_base(cfg: &SourceConfig) -> String {
    let host = cfg
        .base_url
        .split("://")
        .nth(1)
        .unwrap_or(&cfg.base_url)
        .split('/')
        .next()
        .unwrap_or("namicomi.com");
    format!("https://uploads.{host}")
}

fn ext_lang(cfg: &SourceConfig) -> String {
    match cfg.lang.replace('_', "-").as_str() {
        "zh-Hans" => "zh-hans".to_string(),
        "zh-Hant" => "zh-hant".to_string(),
        "pt-BR" => "pt-br".to_string(),
        "pt" => "pt-pt".to_string(),
        "es" => "es-es".to_string(),
        other => other.to_string(),
    }
}

fn headers(cfg: &SourceConfig) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.insert("X-Requested-With".into(), "XMLHttpRequest".into());
    h.insert("Accept".into(), "application/json, text/plain, */*".into());
    h
}

fn includes() -> &'static str {
    "includes%5B%5D=cover_art&includes%5B%5D=organization&includes%5B%5D=tag&includes%5B%5D=primary_tag&includes%5B%5D=secondary_tag"
}

fn types() -> &'static str {
    "types%5B%5D=manhua&types%5B%5D=manwha&types%5B%5D=manga&types%5B%5D=comic"
}

fn localized(map: Option<&Value>, lang: &str) -> Option<String> {
    let m = map?.as_object()?;
    m.get(lang)
        .or_else(|| m.get("en"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn status(raw: &str) -> Option<String> {
    Some(
        match raw {
            "ongoing" => "ongoing",
            "completed" => "completed",
            "hiatus" => "hiatus",
            "cancelled" => "cancelled",
            _ => return None,
        }
        .to_string(),
    )
}

fn manga_from(v: &Value, cfg: &SourceConfig) -> Option<Manga> {
    let id = v.get("id")?.as_str()?.to_string();
    let attr = v.get("attributes")?;
    let lang = ext_lang(cfg);
    let title = localized(attr.get("title"), &lang)?;
    let rels = v.get("relationships").and_then(|r| r.as_array());
    let author = rels
        .map(|arr| {
            arr.iter()
                .filter(|r| r.get("type").and_then(|t| t.as_str()) == Some("organization"))
                .filter_map(|r| {
                    r.pointer("/attributes/name")
                        .and_then(|n| n.as_str())
                        .map(|s| s.to_string())
                })
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty());
    let mut genres = Vec::new();
    if let Some(arr) = rels {
        for r in arr {
            let ty = r.get("type").and_then(|t| t.as_str()).unwrap_or("");
            if matches!(ty, "tag" | "primary_tag" | "secondary_tag") {
                if let Some(name) = r
                    .pointer("/attributes/name")
                    .and_then(|n| localized(Some(n), &lang))
                {
                    genres.push(name);
                }
            }
        }
    }
    genres.sort();
    genres.dedup();
    let cover = rels
        .and_then(|arr| {
            arr.iter()
                .find(|r| r.get("type").and_then(|t| t.as_str()) == Some("cover_art"))
        })
        .and_then(|r| r.pointer("/attributes/fileName"))
        .and_then(|f| f.as_str())
        .map(|f| format!("{}/covers/{}/{}", cdn_base(cfg), id, f));
    Some(Manga {
        id,
        title,
        url: v.get("id").and_then(|x| x.as_str()).unwrap_or_default().to_string(),
        cover_url: cover,
        author,
        description: localized(attr.get("description"), &lang),
        genres,
        status: attr
            .get("publicationStatus")
            .and_then(|s| s.as_str())
            .and_then(status),
    })
}

fn list_mangas(v: &Value, cfg: &SourceConfig) -> Vec<Manga> {
    v.get("data")
        .and_then(|d| d.as_array())
        .map(|arr| arr.iter().filter_map(|x| manga_from(x, cfg)).collect())
        .unwrap_or_default()
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let limit = 20;
    let url = format!(
        "{}/title/search?order%5Bviews%5D=desc&availableTranslatedLanguages%5B%5D={}&limit={}&offset={}&{}&{}",
        api_base(cfg),
        ext_lang(cfg),
        limit,
        limit * page.saturating_sub(1),
        includes(),
        types()
    );
    let v: Value = http.get_json(&url, &headers(cfg), Some(&cfg.base_url)).await?;
    let out = list_mangas(&v, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "NamiComi list matched 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    q: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let limit = 20;
    let mut url = format!(
        "{}/title/search?limit={}&offset={}&{}&{}",
        api_base(cfg),
        limit,
        limit * page.saturating_sub(1),
        includes(),
        types()
    );
    if !q.trim().is_empty() {
        url.push_str(&format!("&title={}", urlencode(q.trim())));
    }
    let v: Value = http.get_json(&url, &headers(cfg), Some(&cfg.base_url)).await?;
    let out = list_mangas(&v, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "NamiComi search matched 0 items for {q}"
        )));
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let id = last_segment(url);
    let api = format!("{}/title/{}?{}", api_base(cfg), urlencode(&id), includes());
    let v: Value = http.get_json(&api, &headers(cfg), Some(&cfg.base_url)).await?;
    v.get("data")
        .and_then(|d| manga_from(d, cfg))
        .ok_or_else(|| SourceError::ParseMismatch(format!("NamiComi details missing for {id}")))
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let id = last_segment(url);
    let mut offset = 0usize;
    let mut total = usize::MAX;
    let mut items: Vec<Value> = Vec::new();
    while offset < total {
        let api = format!(
            "{}/chapter?titleId={}&includes%5B%5D=organization&limit=200&offset={}&translatedLanguages%5B%5D={}&order%5Bvolume%5D=desc&order%5Bchapter%5D=desc",
            api_base(cfg),
            urlencode(&id),
            offset,
            ext_lang(cfg)
        );
        let v: Value = http.get_json(&api, &headers(cfg), Some(&cfg.base_url)).await?;
        let limit = v.pointer("/meta/limit").and_then(|x| x.as_u64()).unwrap_or(200) as usize;
        total = v.pointer("/meta/total").and_then(|x| x.as_u64()).unwrap_or(0) as usize;
        if let Some(arr) = v.get("data").and_then(|d| d.as_array()) {
            items.extend(arr.iter().cloned());
        }
        if limit == 0 {
            break;
        }
        offset += limit;
    }
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "NamiComi chapters empty for {id}"
        )));
    }

    let ids: Vec<String> = items
        .iter()
        .filter_map(|c| c.get("id").and_then(|x| x.as_str()).map(|s| s.to_string()))
        .collect();
    let mut accessible: HashMap<String, bool> = HashMap::new();
    for chunk in ids.chunks(200) {
        let entities: Vec<Value> = chunk
            .iter()
            .map(|cid| json!({"entityId": cid, "entityType": "chapter"}))
            .collect();
        let body = json!({ "entities": entities }).to_string();
        let api = format!("{}/gating/check", api_base(cfg));
        if let Ok(v) = http
            .post_json_text(&api, &body, &headers(cfg), Some(&cfg.base_url))
            .await
            .and_then(|t| {
                serde_json::from_str::<Value>(&t)
                    .map_err(|e| SourceError::ParseMismatch(format!("gating json: {e}")))
            })
        {
            if let Some(map) = v.pointer("/data/attributes/map").and_then(|m| m.as_object()) {
                for (k, val) in map {
                    accessible.insert(k.clone(), val.as_bool().unwrap_or(true));
                }
            }
        }
    }

    let mut out = Vec::new();
    for c in &items {
        let Some(cid) = c.get("id").and_then(|x| x.as_str()) else {
            continue;
        };
        let is_accessible = *accessible.get(cid).unwrap_or(&true);
        if !is_accessible {
            continue;
        }
        let attr = c.get("attributes").cloned().unwrap_or(Value::Null);
        let mut name = String::new();
        if let Some(vol) = attr.get("volume").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
            name.push_str(&format!("Vol.{vol}"));
        }
        if let Some(ch) = attr
            .get("chapter")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            if !name.is_empty() {
                name.push(' ');
            }
            name.push_str(&format!("Ch.{ch}"));
        }
        if let Some(n) = attr
            .get("name")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
        {
            if !name.is_empty() {
                name.push_str(" - ");
            }
            name.push_str(n);
        }
        out.push(Chapter {
            id: cid.to_string(),
            name,
            url: cid.to_string(),
            number: attr
                .get("chapter")
                .and_then(|v| v.as_str())
                .and_then(|s| s.parse::<f32>().ok()),
            date_upload: attr
                .get("publishAt")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "NamiComi has no accessible chapters for {id}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let cid = last_segment(url);
    let api = format!(
        "{}/images/chapter/{}?newQualities=true",
        api_base(cfg),
        urlencode(&cid)
    );
    let v: Value = http.get_json(&api, &headers(cfg), Some(&cfg.base_url)).await?;
    let data = v
        .get("data")
        .ok_or_else(|| SourceError::ParseMismatch(format!("NamiComi images missing for {cid}")))?;
    let base = data.get("baseUrl").and_then(|x| x.as_str()).unwrap_or("");
    let hash = data.get("hash").and_then(|x| x.as_str()).unwrap_or("");
    let arr = data
        .get("source")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    let mut out = Vec::new();
    for (i, item) in arr.iter().enumerate() {
        if let Some(filename) = item.get("filename").and_then(|x| x.as_str()) {
            out.push(Page {
                index: i,
                image_url: format!("{base}/chapter/{cid}/{hash}/source/{filename}"),
                referer: Some(cfg.base_url.clone()),
                headers: HashMap::new(),
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "NamiComi returned 0 pages for {cid}"
        )));
    }
    Ok(out)
}

fn last_segment(url: &str) -> String {
    url.trim()
        .trim_end_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(url)
        .to_string()
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}
