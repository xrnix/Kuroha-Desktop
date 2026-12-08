use crate::error::{Result, SourceError};
use crate::html::{extract_image_attr, parse_html, select};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use serde_json::Value;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn fix_img(b: &str, url: &str) -> String {
    if url.starts_with("http://") || url.starts_with("https://") {
        url.to_string()
    } else if url.starts_with('/') {
        format!("{b}{url}")
    } else {
        format!("{b}/{url}")
    }
}

fn extract_props(html: &str) -> Result<Value> {
    let doc = parse_html(html);
    let app = select(&doc, "#app")
        .into_iter()
        .next()
        .ok_or_else(|| SourceError::ParseMismatch("Manhwa18Net missing #app".into()))?;
    let raw = app
        .value()
        .attr("data-page")
        .ok_or_else(|| SourceError::ParseMismatch("Manhwa18Net missing data-page".into()))?;
    let val: Value = serde_json::from_str(raw)
        .map_err(|e| SourceError::ParseMismatch(format!("Manhwa18Net JSON error: {e}")))?;
    val.get("props")
        .cloned()
        .ok_or_else(|| SourceError::ParseMismatch("Manhwa18Net missing props".into()))
}

fn parse_list(html: &str, cfg: &SourceConfig) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let props = extract_props(html)?;
    let listing = props
        .get("paginate")
        .or_else(|| props.get("popularManga"))
        .or_else(|| props.get("mangas"))
        .or_else(|| props.get("latestManhwaMain"))
        .and_then(|l| l.get("data"))
        .and_then(|d| d.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Manhwa18Net missing listing data".into()))?;
    let mut out = Vec::new();
    for m in listing {
        let Some(name) = m.get("name").and_then(|v| v.as_str()) else {
            continue;
        };
        let Some(slug) = m.get("slug").and_then(|v| v.as_str()) else {
            continue;
        };
        let cover_url = m
            .get("cover_url")
            .or_else(|| m.get("coverUrl"))
            .or_else(|| m.get("thumb_url"))
            .or_else(|| m.get("thumbUrl"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| fix_img(b, s));
        let url = format!("{b}/manga/{slug}");
        out.push(Manga {
            id: url.clone(),
            title: name.to_string(),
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
    let url = format!("{}/manga-list?sort=top&page={page}", base(cfg));
    let html = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    let items = parse_list(&html, cfg)?;
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Manhwa18Net popular returned 0 items".into(),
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
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{}/tim-kiem?q={enc}&page={page}", base(cfg));
    let html = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    parse_list(&html, cfg)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let props = extract_props(&html)?;
    let m = props
        .get("manga")
        .ok_or_else(|| SourceError::ParseMismatch("Manhwa18Net missing manga prop".into()))?;
    let title = m
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();
    let cover_url = m
        .get("cover_url")
        .or_else(|| m.get("coverUrl"))
        .or_else(|| m.get("thumb_url"))
        .or_else(|| m.get("thumbUrl"))
        .and_then(|v| v.as_str())
        .map(|s| fix_img(base(cfg), s));
    let description = m
        .get("pilot")
        .or_else(|| m.get("description"))
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author: None,
        description,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let props = extract_props(&html)?;
    let manga_slug = props
        .get("manga")
        .and_then(|m| m.get("slug"))
        .and_then(|v| v.as_str())
        .unwrap_or_else(|| url.trim_end_matches('/').rsplit('/').next().unwrap_or(""));
    let chs = props
        .get("chapters")
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("Manhwa18Net missing chapters prop".into()))?;
    let out: Vec<Chapter> = chs
        .iter()
        .filter_map(|c| {
            let name = c.get("name").and_then(|v| v.as_str())?.to_string();
            let slug = c.get("slug").and_then(|v| v.as_str())?;
            let ch_url = format!("{b}/manga/{manga_slug}/{slug}");
            Some(Chapter {
                id: ch_url.clone(),
                name,
                number: None,
                url: ch_url,
                date_upload: None,
            })
        })
        .collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Manhwa18Net returned 0 chapters".into(),
        ));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let props = extract_props(&html)?;
    let content = props
        .get("chapterContent")
        .or_else(|| props.get("chapter_content"))
        .and_then(|v| v.as_str())
        .ok_or_else(|| SourceError::ParseMismatch("Manhwa18Net missing chapterContent".into()))?;
    let doc = parse_html(content);
    let pages: Vec<Page> = select(&doc, "img")
        .into_iter()
        .filter_map(|img| extract_image_attr(img, &cfg.image_attrs, b))
        .enumerate()
        .map(|(idx, image_url)| Page {
            index: idx,
            image_url,
            referer: Some(url.to_string()),
            headers: Default::default(),
        })
        .collect();
    if pages.is_empty() {
        return Err(SourceError::ParseMismatch(
            "Manhwa18Net returned 0 pages".into(),
        ));
    }
    Ok(pages)
}
