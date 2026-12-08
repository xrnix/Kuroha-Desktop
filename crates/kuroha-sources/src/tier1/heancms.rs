use crate::error::{Result, SourceError};
use crate::html::{extract_chapter_number, extract_image_attr, parse_html, resolve_url, select};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use serde_json::Value;

fn api_base(cfg: &SourceConfig) -> String {
    cfg.selectors
        .api_base
        .clone()
        .unwrap_or_else(|| format!("{}/api", cfg.base_url.trim_end_matches('/')))
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let api = api_base(cfg);
    let url = format!("{api}/query?page={page}&perPage=20&orderBy=totalViews&order=desc");
    let json: Value = http
        .get_json(&url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    parse_series_list(&json, cfg)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let api = api_base(cfg);
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{api}/query?page={page}&perPage=20&searchTerm={encoded}");
    let json: Value = http
        .get_json(&url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    parse_series_list(&json, cfg)
}

fn parse_series_list(json: &Value, cfg: &SourceConfig) -> Result<Vec<Manga>> {
    let arr = json
        .get("posts")
        .or_else(|| json.get("data"))
        .and_then(|v| v.as_array())
        .ok_or_else(|| SourceError::ParseMismatch("HeanCms/Iken missing posts/data array".into()))?;
    let base = cfg.base_url.trim_end_matches('/');
    let mut out = Vec::new();
    for item in arr {
        let Some(slug) = item.get("slug").and_then(|v| v.as_str()) else {
            continue;
        };
        let title = item
            .get("postTitle")
            .or_else(|| item.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or(slug)
            .to_string();
        let cover_url = item
            .get("featuredImage")
            .or_else(|| item.get("thumbnail"))
            .and_then(|v| v.as_str())
            .and_then(|s| resolve_url(&cfg.base_url, s));
        let url = format!("{base}/series/{slug}");
        out.push(Manga {
            id: item
                .get("id")
                .map(|v| v.to_string())
                .unwrap_or_else(|| slug.to_string()),
            title,
            url,
            cover_url,
            author: item
                .get("author")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            description: item
                .get("postContent")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "HeanCms/Iken returned 0 series".into(),
        ));
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let slug = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let api_url = format!("{}/post?postSlug={slug}", api_base(cfg));
    if let Ok(json) = http
        .get_json::<Value>(&api_url, &cfg.headers, Some(&cfg.base_url))
        .await
    {
        if let Some(post) = json.get("post") {
            return Ok(Manga {
                id: post
                    .get("id")
                    .map(|v| v.to_string())
                    .unwrap_or_else(|| slug.to_string()),
                title: post
                    .get("postTitle")
                    .and_then(|v| v.as_str())
                    .unwrap_or(slug)
                    .to_string(),
                url: url.to_string(),
                cover_url: post
                    .get("featuredImage")
                    .and_then(|v| v.as_str())
                    .and_then(|s| resolve_url(&cfg.base_url, s)),
                author: post
                    .get("author")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                description: post
                    .get("postContent")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                genres: vec![],
                status: None,
            });
        }
    }
    Ok(Manga {
        id: slug.to_string(),
        title: slug.to_string(),
        url: url.to_string(),
        cover_url: None,
        author: None,
        description: None,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let slug = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let api_url = format!("{}/post?postSlug={slug}", api_base(cfg));
    if let Ok(json) = http
        .get_json::<Value>(&api_url, &cfg.headers, Some(&cfg.base_url))
        .await
    {
        if let Some(arr) = json
            .get("post")
            .and_then(|p| p.get("chapters"))
            .and_then(|c| c.as_array())
        {
            let out = parse_chapter_array(arr, slug, cfg);
            if !out.is_empty() {
                return Ok(out);
            }
        }
        // Iken variant: fetch /api/chapters?postId={id}&skip=0&take=900&order=desc
        if let Some(post_id) = json.get("post").and_then(|p| p.get("id")).and_then(|v| v.as_i64()) {
            let iken_url = format!(
                "{}/chapters?postId={post_id}&skip=0&take=900&order=desc&userid=",
                api_base(cfg)
            );
            if let Ok(ch_json) = http
                .get_json::<Value>(&iken_url, &cfg.headers, Some(&cfg.base_url))
                .await
            {
                if let Some(arr) = ch_json
                    .get("post")
                    .and_then(|p| p.get("chapters"))
                    .or_else(|| ch_json.get("chapters"))
                    .and_then(|c| c.as_array())
                {
                    let out = parse_chapter_array(arr, slug, cfg);
                    if !out.is_empty() {
                        return Ok(out);
                    }
                }
            }
        }
    }

    // Also try /api/query?searchTerm={slug} to discover postId for Iken sites
    let query_url = format!("{}/query?page=1&perPage=5&searchTerm={slug}", api_base(cfg));
    if let Ok(qjson) = http.get_json::<Value>(&query_url, &cfg.headers, Some(&cfg.base_url)).await {
        if let Some(post_id) = qjson
            .get("posts")
            .and_then(|p| p.as_array())
            .and_then(|a| a.first())
            .and_then(|p| p.get("id"))
            .and_then(|v| v.as_i64())
        {
            let iken_url = format!(
                "{}/chapters?postId={post_id}&skip=0&take=900&order=desc&userid=",
                api_base(cfg)
            );
            if let Ok(ch_json) = http
                .get_json::<Value>(&iken_url, &cfg.headers, Some(&cfg.base_url))
                .await
            {
                if let Some(arr) = ch_json
                    .get("post")
                    .and_then(|p| p.get("chapters"))
                    .or_else(|| ch_json.get("chapters"))
                    .and_then(|c| c.as_array())
                {
                    let out = parse_chapter_array(arr, slug, cfg);
                    if !out.is_empty() {
                        return Ok(out);
                    }
                }
            }
        }
    }

    Err(SourceError::ParseMismatch(format!(
        "HeanCms/Iken chapters returned 0 items at {url}"
    )))
}

fn parse_chapter_array(arr: &[Value], slug: &str, cfg: &SourceConfig) -> Vec<Chapter> {
    let mut out = Vec::new();
    for ch in arr {
        let Some(ch_slug) = ch.get("slug").and_then(|v| v.as_str()) else {
            continue;
        };
        let num = ch
            .get("number")
            .and_then(|v| v.as_f64())
            .map(|n| n as f32)
            .or_else(|| extract_chapter_number(ch_slug));
        let name = ch
            .get("title")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| format!("Chapter {}", num.unwrap_or(0.0)));
        let ch_url = format!("{}/series/{slug}/{ch_slug}", cfg.base_url.trim_end_matches('/'));
        out.push(Chapter {
            id: ch_slug.to_string(),
            name,
            url: ch_url,
            number: num,
            date_upload: ch
                .get("createdAt")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string()),
        });
    }
    out
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let img_sel = cfg
        .selectors
        .page_img
        .as_deref()
        .unwrap_or("main img[src], div.flex img");
    let mut pages = Vec::new();
    for (idx, img) in select(&doc, img_sel).into_iter().enumerate() {
        if let Some(image_url) = extract_image_attr(img, &cfg.image_attrs, &cfg.base_url) {
            if !image_url.contains("logo") && !image_url.contains("avatar") {
                pages.push(Page {
                    index: idx,
                    image_url,
                    referer: Some(url.to_string()),
                    headers: Default::default(),
                });
            }
        }
    }
    if pages.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "HeanCms/Iken pages returned 0 images at {url}"
        )));
    }
    Ok(pages)
}
