use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use serde_json::Value;
use std::collections::HashMap;
use url::Url;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn auth_headers(cfg: &SourceConfig, is_kavita: bool) -> HashMap<String, String> {
    let mut h = cfg.headers.clone();
    h.entry("Accept".to_string())
        .or_insert_with(|| "application/json".to_string());
    if is_kavita {
        if let Some(key) = cfg.headers.get("X-API-Key").or_else(|| cfg.headers.get("x-api-key")) {
            h.entry("Authorization".to_string())
                .or_insert_with(|| format!("Bearer {key}"));
        }
    }
    h
}

async fn get_json(http: &HttpClient, cfg: &SourceConfig, url: &str, is_kavita: bool) -> Result<Value> {
    let headers = auth_headers(cfg, is_kavita);
    http.get_json(url, &headers, Some(base(cfg))).await
}

pub async fn popular(
    http: &HttpClient,
    cfg: &SourceConfig,
    page: u32,
    is_kavita: bool,
) -> Result<Vec<Manga>> {
    let url = if !is_kavita {
        let p = page.saturating_sub(1);
        format!("{}/api/v1/series?page={p}&size=20&deleted=false", base(cfg))
    } else {
        format!("{}/api/Series/all?pageNumber={}&pageSize=20", base(cfg), page.max(1))
    };
    let root = get_json(http, cfg, &url, is_kavita).await?;
    let arr = root
        .get("content")
        .or_else(|| root.get("results"))
        .and_then(|v| v.as_array())
        .or_else(|| root.as_array())
        .cloned()
        .unwrap_or_default();

    let mut items = Vec::with_capacity(arr.len());
    for raw in arr {
        let Some(sid) = raw.get("id").map(|v| v.to_string().trim_matches('"').to_string()) else {
            continue;
        };
        let title = raw
            .get("metadata")
            .and_then(|m| m.get("title"))
            .or_else(|| raw.get("name"))
            .or_else(|| raw.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("Untitled")
            .to_string();
        let full_url = if !is_kavita {
            format!("{}/api/v1/series/{sid}", base(cfg))
        } else {
            format!("{}/api/Series/{sid}", base(cfg))
        };
        let cover_url = Some(if !is_kavita {
            format!("{full_url}/thumbnail")
        } else {
            format!("{}/api/Image/series-cover?seriesId={sid}", base(cfg))
        });
        items.push(Manga {
            id: sid,
            title,
            url: full_url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    Ok(items)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
    is_kavita: bool,
) -> Result<Vec<Manga>> {
    let q_trimmed = query.trim();
    if q_trimmed.is_empty() {
        return popular(http, cfg, page, is_kavita).await;
    }
    let encoded: String = url::form_urlencoded::byte_serialize(q_trimmed.as_bytes()).collect();
    let url = if !is_kavita {
        let p = page.saturating_sub(1);
        format!(
            "{}/api/v1/series?search={encoded}&page={p}&size=20&deleted=false",
            base(cfg)
        )
    } else {
        format!("{}/api/Search/search?queryString={encoded}", base(cfg))
    };
    let root = get_json(http, cfg, &url, is_kavita).await?;
    let arr = root
        .get("content")
        .or_else(|| root.get("series"))
        .or_else(|| root.get("results"))
        .and_then(|v| v.as_array())
        .or_else(|| root.as_array())
        .cloned()
        .unwrap_or_default();

    let mut items = Vec::with_capacity(arr.len());
    for raw in arr {
        let Some(sid) = raw
            .get("seriesId")
            .or_else(|| raw.get("id"))
            .map(|v| v.to_string().trim_matches('"').to_string())
        else {
            continue;
        };
        let title = raw
            .get("metadata")
            .and_then(|m| m.get("title"))
            .or_else(|| raw.get("name"))
            .or_else(|| raw.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("Untitled")
            .to_string();
        let full_url = if !is_kavita {
            format!("{}/api/v1/series/{sid}", base(cfg))
        } else {
            format!("{}/api/Series/{sid}", base(cfg))
        };
        let cover_url = Some(if !is_kavita {
            format!("{full_url}/thumbnail")
        } else {
            format!("{}/api/Image/series-cover?seriesId={sid}", base(cfg))
        });
        items.push(Manga {
            id: sid,
            title,
            url: full_url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    Ok(items)
}

pub async fn details(
    http: &HttpClient,
    cfg: &SourceConfig,
    url: &str,
    is_kavita: bool,
) -> Result<Manga> {
    let root = get_json(http, cfg, url, is_kavita).await?;
    let sid = root
        .get("id")
        .map(|v| v.to_string().trim_matches('"').to_string())
        .unwrap_or_else(|| url.trim_end_matches('/').rsplit('/').next().unwrap_or(url).to_string());
    let title = root
        .get("metadata")
        .and_then(|m| m.get("title"))
        .or_else(|| root.get("name"))
        .or_else(|| root.get("title"))
        .and_then(|v| v.as_str())
        .unwrap_or("Untitled")
        .to_string();
    let description = root
        .get("metadata")
        .and_then(|m| m.get("summary"))
        .or_else(|| root.get("summary"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let cover_url = Some(if !is_kavita {
        format!("{}/thumbnail", url.trim_end_matches('/'))
    } else {
        format!("{}/api/Image/series-cover?seriesId={sid}", base(cfg))
    });
    Ok(Manga {
        id: sid,
        title,
        url: url.to_string(),
        cover_url,
        author: None,
        description,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(
    http: &HttpClient,
    cfg: &SourceConfig,
    url: &str,
    is_kavita: bool,
) -> Result<Vec<Chapter>> {
    let series_id = url.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if series_id.is_empty() {
        return Err(SourceError::ParseMismatch("Missing series id".into()));
    }
    if !is_kavita {
        let books_url = format!(
            "{}/api/v1/series/{series_id}/books?size=500&sort=metadata.numberSort,asc",
            base(cfg)
        );
        let root = get_json(http, cfg, &books_url, false).await?;
        let arr = root
            .get("content")
            .and_then(|v| v.as_array())
            .cloned()
            .unwrap_or_default();
        let mut out = Vec::with_capacity(arr.len());
        for (idx, b) in arr.into_iter().enumerate() {
            let Some(bid) = b.get("id").and_then(|v| v.as_str()) else {
                continue;
            };
            let name = b
                .get("metadata")
                .and_then(|m| m.get("title"))
                .or_else(|| b.get("name"))
                .and_then(|v| v.as_str())
                .unwrap_or("Book")
                .to_string();
            let number = b
                .get("metadata")
                .and_then(|m| m.get("numberSort"))
                .and_then(|v| v.as_f64())
                .map(|n| n as f32)
                .or(Some((idx + 1) as f32));
            out.push(Chapter {
                id: bid.to_string(),
                name,
                url: format!("{}/api/v1/books/{bid}/pages", base(cfg)),
                number,
                date_upload: None,
            });
        }
        return Ok(out);
    }

    let vols_url = format!("{}/api/Series/volumes?seriesId={series_id}", base(cfg));
    let root = get_json(http, cfg, &vols_url, true).await?;
    let vols = root.as_array().cloned().unwrap_or_default();
    let mut out = Vec::new();
    for v in vols {
        let chs = v
            .get("chapters")
            .and_then(|c| c.as_array())
            .cloned()
            .unwrap_or_default();
        for c in chs {
            let Some(cid) = c
                .get("id")
                .map(|id| id.to_string().trim_matches('"').to_string())
            else {
                continue;
            };
            let pages = c.get("pages").and_then(|p| p.as_u64()).unwrap_or(0);
            let name = c
                .get("titleName")
                .or_else(|| c.get("range"))
                .and_then(|t| t.as_str())
                .unwrap_or("Chapter")
                .to_string();
            let number = c.get("number").and_then(|n| n.as_f64()).map(|n| n as f32);
            out.push(Chapter {
                id: cid.clone(),
                name,
                url: format!(
                    "{}/api/Reader/chapter-info?chapterId={cid}&pages={pages}",
                    base(cfg)
                ),
                number,
                date_upload: None,
            });
        }
    }
    Ok(out)
}

pub async fn pages(
    http: &HttpClient,
    cfg: &SourceConfig,
    url: &str,
    is_kavita: bool,
) -> Result<Vec<Page>> {
    let headers = auth_headers(cfg, is_kavita);
    if !is_kavita {
        let root = get_json(http, cfg, url, false).await?;
        let arr = root.as_array().cloned().unwrap_or_default();
        return Ok(arr
            .into_iter()
            .enumerate()
            .filter_map(|(index, p)| {
                let num = p.get("number").and_then(|n| n.as_u64())?;
                Some(Page {
                    index,
                    image_url: format!("{}/{num}", url.trim_end_matches('/')),
                    referer: Some(base(cfg).to_string()),
                    headers: headers.clone(),
                })
            })
            .collect());
    }

    let parsed = Url::parse(url).ok();
    let mut cid = String::new();
    let mut page_count = 0usize;
    if let Some(u) = parsed {
        for (k, v) in u.query_pairs() {
            if k == "chapterId" {
                cid = v.into_owned();
            } else if k == "pages" {
                page_count = v.parse().unwrap_or(0);
            }
        }
    }
    if cid.is_empty() {
        return Err(SourceError::ParseMismatch("Missing Kavita chapterId".into()));
    }
    if page_count == 0 {
        let info = get_json(
            http,
            cfg,
            &format!("{}/api/Reader/chapter-info?chapterId={cid}", base(cfg)),
            true,
        )
        .await?;
        page_count = info.get("pages").and_then(|p| p.as_u64()).unwrap_or(0) as usize;
    }
    let api_key = cfg
        .headers
        .get("X-API-Key")
        .or_else(|| cfg.headers.get("x-api-key"))
        .map(|k| {
            let enc: String = url::form_urlencoded::byte_serialize(k.as_bytes()).collect();
            format!("&apiKey={enc}")
        })
        .unwrap_or_default();

    Ok((0..page_count)
        .map(|index| Page {
            index,
            image_url: format!(
                "{}/api/Reader/image?chapterId={cid}&page={index}{api_key}",
                base(cfg)
            ),
            referer: Some(base(cfg).to_string()),
            headers: headers.clone(),
        })
        .collect())
}
