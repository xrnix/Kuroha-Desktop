use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn api_base(cfg: &SourceConfig) -> String {
    format!("{}/api", cfg.base_url.trim_end_matches('/'))
}

fn site_lang(lang: &str) -> &str {
    match lang {
        "es-419" => "es-la",
        "fil" => "tl",
        "pt-BR" => "pt-br",
        "zh-Hans" => "zh",
        "zh-Hant" => "zh-hk",
        other => other,
    }
}

fn resolve_cover(cfg: &SourceConfig, path: &str) -> String {
    let b = cfg.base_url.trim_end_matches('/');
    if path.starts_with("http://") || path.starts_with("https://") {
        path.to_string()
    } else if path.starts_with('/') {
        format!("{b}{path}?size=512")
    } else {
        format!("{b}/{path}?size=512")
    }
}

fn parse_manga_item(cfg: &SourceConfig, item: &Value) -> Option<Manga> {
    let id = item.get("id")?.as_str()?.to_string();
    let title = item.get("title")?.as_str()?.trim().to_string();
    let cover_url = item
        .get("coverUrl")
        .and_then(|v| v.as_str())
        .map(|p| resolve_cover(cfg, p));
    let description = item
        .get("description")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Some(Manga {
        id: id.clone(),
        title,
        url: id,
        cover_url,
        author: None,
        description,
        genres: vec![],
        status: None,
    })
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let offset = (page.saturating_sub(1)) * 24;
    let sl = site_lang(&cfg.lang);
    let mut url = format!(
        "{}/manga?source=all&sort=popular&contentRating=safe&contentRating=suggestive&limit=24&offset={offset}",
        api_base(cfg)
    );
    if sl != "all" {
        url.push_str(&format!("&languages={sl}"));
    }
    let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    let items = json
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("ComicoMoe missing items".into()))?;
    let out: Vec<Manga> = items
        .iter()
        .filter_map(|it| parse_manga_item(cfg, it))
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "ComicoMoe popular returned 0 items".into(),
        ));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let offset = (page.saturating_sub(1)) * 24;
    let enc: String = url::form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
    let url = format!(
        "{}/manga?source=all&q={enc}&limit=24&offset={offset}",
        api_base(cfg)
    );
    let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    let items = json
        .get("items")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("ComicoMoe search missing items".into()))?;
    Ok(items
        .iter()
        .filter_map(|it| parse_manga_item(cfg, it))
        .collect())
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, id: &str) -> Result<Manga> {
    let manga_id = id.trim_matches('/').rsplit('/').next().unwrap_or(id);
    let url = format!("{}/manga/{manga_id}", api_base(cfg));
    let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    parse_manga_item(cfg, &json)
        .ok_or_else(|| SourceError::ParseMismatch("ComicoMoe invalid manga details".into()))
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, id: &str) -> Result<Vec<Chapter>> {
    let manga_id = id.trim_matches('/').rsplit('/').next().unwrap_or(id);
    let api = api_base(cfg);
    let sources_url = format!("{api}/manga/{manga_id}/sources");
    let providers: Vec<Value> = http
        .get_json(&sources_url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let sl = site_lang(&cfg.lang);
    let mut out = Vec::new();
    for prov in providers {
        let readable = prov
            .get("readableChapterCount")
            .and_then(|v| v.as_u64())
            .unwrap_or(0);
        if readable == 0 {
            continue;
        }
        let Some(source_id) = prov.get("sourceId").and_then(|v| v.as_str()) else {
            continue;
        };
        for page_idx in 0u32..50 {
            let offset = page_idx * 100;
            let mut ch_url = format!(
                "{api}/manga/{manga_id}/chapters?source={source_id}&limit=100&offset={offset}"
            );
            if sl != "all" {
                ch_url.push_str(&format!("&language={sl}"));
            }
            match http.get_json::<Value>(&ch_url, &cfg.headers, Some(&cfg.base_url)).await {
                Ok(json) => {
                    let Some(items) = json.get("items").and_then(|v| v.as_array()) else {
                        break;
                    };
                    let count = items.len();
                    for ch in items {
                        let Some(cid) = ch.get("id").and_then(|v| v.as_str()) else {
                            continue;
                        };
                        let num = ch
                            .get("chapterNumber")
                            .or_else(|| ch.get("number"))
                            .and_then(|v| v.as_f64())
                            .map(|n| n as f32);
                        let title = ch
                            .get("title")
                            .and_then(|v| v.as_str())
                            .filter(|s| !s.is_empty())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| {
                                num.map(|n| format!("Ch. {n}")).unwrap_or_else(|| cid.to_string())
                            });
                        out.push(Chapter {
                            id: cid.to_string(),
                            name: title,
                            number: num,
                            url: format!("{cid}|{source_id}"),
                            date_upload: None,
                        });
                    }
                    if count < 100 {
                        break;
                    }
                }
                Err(err @ SourceError::HttpStatus { status, cloudflare, .. })
                    if cloudflare || status == 403 || status == 503 =>
                {
                    return Err(err);
                }
                Err(_) => break,
            }
        }
        if !out.is_empty() {
            break;
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ComicoMoe returned 0 chapters for {manga_id}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, chapter_id: &str) -> Result<Vec<Page>> {
    let raw = chapter_id
        .trim_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or(chapter_id);
    let (cid, reader_src) = raw.split_once('|').unwrap_or((raw, ""));
    let api = api_base(cfg);
    let access_url = format!("{api}/reader/access/{cid}");
    let access: Value = http
        .get_json(&access_url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let token = access
        .get("token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| SourceError::ParseMismatch("ComicoMoe missing reader access token".into()))?;
    let enc_tok: String = url::form_urlencoded::byte_serialize(token.as_bytes()).collect();
    let open_url = format!("{api}/reader/chapters/{cid}/open?d={enc_tok}");
    let referer = format!("{}/reader/{cid}", cfg.base_url.trim_end_matches('/'));
    let src_val = if reader_src.is_empty() {
        Value::Null
    } else {
        Value::String(reader_src.to_string())
    };
    let body = serde_json::json!({ "proxyMethod": "all", "readerSourceId": src_val }).to_string();
    let resp_text = http
        .post_json_text(&open_url, &body, &cfg.headers, Some(&referer))
        .await?;
    let session: Value = serde_json::from_str(&resp_text)
        .map_err(|e| SourceError::ParseMismatch(format!("ComicoMoe open JSON error: {e}")))?;
    let arr = session
        .get("pages")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("ComicoMoe missing session.pages".into()))?;
    let b = cfg.base_url.trim_end_matches('/');
    let pages: Vec<Page> = arr
        .iter()
        .enumerate()
        .filter_map(|(idx, p)| {
            let path = p.as_str()?;
            let image_url = if path.starts_with("http") {
                path.to_string()
            } else {
                format!("{b}{path}")
            };
            Some(Page {
                index: idx,
                image_url,
                referer: Some(referer.clone()),
                headers: Default::default(),
            })
        })
        .collect();
    if pages.is_empty() {
        return Err(SourceError::ParseMismatch(
            "ComicoMoe returned 0 pages".into(),
        ));
    }
    Ok(pages)
}
