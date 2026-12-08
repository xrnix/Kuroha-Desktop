use crate::error::{Result, SourceError};
use crate::html::{clean_text, extract_chapter_number, parse_html, resolve_url, select, select_in};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;
use std::collections::HashSet;

fn series_hash(id_or_url: &str) -> String {
    let s = id_or_url.trim().trim_end_matches('/');
    if let Some(pos) = s.find("/series/") {
        let rest = &s[pos + 8..];
        if let Some(seg) = rest.split('/').next() {
            if !seg.is_empty() && seg != "list" {
                return seg.to_string();
            }
        }
    }
    s.rsplit('/').next().unwrap_or(s).to_string()
}

fn parse_summary(base: &str, s: &Value) -> Option<Manga> {
    let id = s.get("id").and_then(|v| v.as_str())?.to_string();
    let title = s.get("name").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
    if title.is_empty() {
        return None;
    }
    let cover_url = s
        .get("images")
        .and_then(|v| v.as_array())
        .and_then(|a| a.first())
        .and_then(|img| img.get("url").and_then(|v| v.as_str()))
        .and_then(|u| resolve_url(base, u));
    let author = s
        .get("author")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|a| a.get("name").and_then(|n| n.as_str()))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|a| !a.is_empty());
    let genres = s
        .get("tag")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.get("name").and_then(|n| n.as_str()).map(ToString::to_string))
                .collect()
        })
        .unwrap_or_default();
    let status = s
        .get("isCompleted")
        .and_then(|v| v.as_bool())
        .map(|c| if c { "Completed".into() } else { "Ongoing".into() });
    Some(Manga {
        id: id.clone(),
        title,
        url: id,
        cover_url,
        author,
        description: None,
        genres,
        status,
    })
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let base = cfg.base_url.trim_end_matches('/');
    let url = format!("{base}/series/list/up/{}", page.max(1));
    let html = http.get_text(&url, &cfg.headers, Some(base)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for item in select(&doc, "div.series-list-item") {
        let Some(href) = select_in(item, "a.series-list-item-link")
            .into_iter()
            .next()
            .and_then(|a| a.value().attr("href"))
        else {
            continue;
        };
        let hash = series_hash(href);
        if hash.is_empty() {
            continue;
        }
        let title = select_in(item, "div.series-list-item-h span[data-e2e=sliTitle]")
            .into_iter()
            .next()
            .map(|e| clean_text(&e.text().collect::<String>()))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let cover_url = select_in(item, "img.series-list-item-img")
            .into_iter()
            .next()
            .and_then(|img| img.value().attr("src").or_else(|| img.value().attr("data-src")))
            .and_then(|u| resolve_url(base, u));
        out.push(Manga {
            id: hash.clone(),
            title,
            url: hash,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ComiciViewer returned 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    if query.trim().is_empty() {
        return popular(http, cfg, page).await;
    }
    let base = cfg.base_url.trim_end_matches('/');
    let enc: String = url::form_urlencoded::byte_serialize(query.trim().as_bytes()).collect();
    let url = format!("{base}/api/search?q={enc}&page={}&size=24", page.max(1));
    let val: Value = http.get_json(&url, &cfg.headers, Some(base)).await?;
    let arr = val
        .pointer("/searchResult/series/series")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("ComiciViewer searchResult.series.series missing".into()))?;
    let out: Vec<Manga> = arr.iter().filter_map(|s| parse_summary(base, s)).collect();
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let base = cfg.base_url.trim_end_matches('/');
    let hash = series_hash(url);
    let api_url = format!("{base}/api/episodes?seriesHash={hash}&episodeFrom=1&episodeTo=9999");
    let val: Value = http.get_json(&api_url, &cfg.headers, Some(base)).await?;
    let summary = val
        .pointer("/series/summary")
        .ok_or_else(|| SourceError::ParseMismatch("ComiciViewer series.summary missing".into()))?;
    parse_summary(base, summary)
        .ok_or_else(|| SourceError::ParseMismatch("ComiciViewer details missing title".into()))
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let base = cfg.base_url.trim_end_matches('/');
    let hash = series_hash(url);
    let ep_url = format!("{base}/api/episodes?seriesHash={hash}&episodeFrom=1&episodeTo=9999");
    let acc_url = format!("{base}/api/series/access?seriesHash={hash}&episodeFrom=1&episodeTo=9999");
    let (ep_val, acc_res) = tokio::join!(
        http.get_json::<Value>(&ep_url, &cfg.headers, Some(base)),
        http.get_json::<Value>(&acc_url, &cfg.headers, Some(base)),
    );
    let ep_val = ep_val?;
    let mut locked_ids = HashSet::new();
    if let Ok(acc) = acc_res {
        if let Some(arr) = acc.pointer("/seriesAccess/episodeAccesses").and_then(|v| v.as_array()) {
            for a in arr {
                let has_access = a.get("hasAccess").and_then(|v| v.as_bool()).unwrap_or(true);
                if !has_access {
                    if let Some(eid) = a.get("episodeId").and_then(|v| v.as_str()) {
                        locked_ids.insert(eid.to_string());
                    }
                }
            }
        }
    }
    let episodes = ep_val
        .pointer("/series/episodes")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("ComiciViewer series.episodes missing".into()))?;
    let mut out = Vec::new();
    for ep in episodes.iter().rev() {
        let Some(eid) = ep.get("id").and_then(|v| v.as_str()) else { continue };
        if locked_ids.contains(eid) && !episodes.is_empty() {
            continue;
        }
        let name = ep
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or(eid)
            .trim()
            .to_string();
        let date_upload = ep.get("datePublished").and_then(|v| v.as_i64()).map(|s| (s * 1000).to_string());
        out.push(Chapter {
            id: eid.to_string(),
            number: extract_chapter_number(&name),
            name,
            url: eid.to_string(),
            date_upload,
        });
    }
    if out.is_empty() {
        // If all episodes were locked, include them anyway so details/chapters doesn't appear broken
        for ep in episodes.iter().rev() {
            let Some(eid) = ep.get("id").and_then(|v| v.as_str()) else { continue };
            let name = ep.get("title").and_then(|v| v.as_str()).unwrap_or(eid).trim().to_string();
            out.push(Chapter {
                id: eid.to_string(),
                number: extract_chapter_number(&name),
                name: format!("🔒 {name}"),
                url: eid.to_string(),
                date_upload: None,
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("ComiciViewer returned 0 chapters".into()));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let base = cfg.base_url.trim_end_matches('/');
    let ep_id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let ep_url = format!("{base}/api/episodes/{ep_id}");
    let val: Value = http.get_json(&ep_url, &cfg.headers, Some(base)).await?;
    let ep = val
        .get("episode")
        .ok_or_else(|| SourceError::ParseMismatch("ComiciViewer episode missing".into()))?;
    let content = ep
        .get("content")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("ComiciViewer episode.content missing".into()))?;
    let viewer_id = content
        .iter()
        .find(|c| c.get("type").and_then(|t| t.as_str()) == Some("viewer"))
        .and_then(|c| c.get("viewerId").and_then(|v| v.as_str()));

    let Some(viewer_id) = viewer_id else {
        let out: Vec<Page> = content
            .iter()
            .filter(|c| c.get("type").and_then(|t| t.as_str()) == Some("image"))
            .filter_map(|c| c.get("url").and_then(|u| u.as_str()))
            .enumerate()
            .map(|(i, u)| Page {
                index: i,
                image_url: resolve_url(base, u).unwrap_or_else(|| u.to_string()),
                referer: Some(format!("{base}/")),
                headers: Default::default(),
            })
            .collect();
        if out.is_empty() {
            return Err(SourceError::ParseMismatch("ComiciViewer episode has 0 free pages".into()));
        }
        return Ok(out);
    };

    let content_id = ep
        .get("contentId")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let info_0 = format!(
        "{base}/api/book/contentsInfo?comici-viewer-id={viewer_id}&contentId={content_id}&page-from=0&page-to=0"
    );
    let v0: Value = http.get_json(&info_0, &cfg.headers, Some(base)).await?;
    let total = v0.get("totalPages").and_then(|v| v.as_i64()).unwrap_or(1).max(1);
    let info_all = format!(
        "{base}/api/book/contentsInfo?comici-viewer-id={viewer_id}&contentId={content_id}&page-from=0&page-to={total}"
    );
    let vall: Value = http.get_json(&info_all, &cfg.headers, Some(base)).await?;
    let res = vall
        .get("result")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("ComiciViewer contentsInfo.result missing".into()))?;
    let out: Vec<Page> = res
        .iter()
        .enumerate()
        .filter_map(|(i, p)| {
            let img = p.get("imageUrl").and_then(|v| v.as_str())?;
            Some(Page {
                index: i,
                image_url: img.to_string(),
                referer: Some(format!("{base}/")),
                headers: Default::default(),
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("ComiciViewer returned 0 pages".into()));
    }
    Ok(out)
}
