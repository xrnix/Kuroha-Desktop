use crate::error::{Result, SourceError};
use crate::html::{parse_html, select};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use regex::Regex;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn parse_cards(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let b = base(cfg);
    let doc = parse_html(html);
    let img_re = Regex::new(r#"background-image:\s*url\("?([^")]+)"?\)"#).unwrap();
    let mut out = Vec::new();
    for el in select(&doc, ".mdc-card > .site-popunder-ad-slot") {
        let Some(href) = el.value().attr("href") else {
            continue;
        };
        let title = el
            .select(&scraper::Selector::parse(".site-manga-card__title--primary").unwrap())
            .next()
            .map(|t| t.text().collect::<String>().trim().to_string())
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let info = el
            .select(&scraper::Selector::parse(".mdc-typography--caption:last-child").unwrap())
            .next()
            .map(|c| c.text().collect::<String>())
            .unwrap_or_default();
        let page_count = info
            .split(" images")
            .next()
            .and_then(|s| s.trim().parse::<usize>().ok())
            .unwrap_or(1);
        let cover_url = el
            .select(&scraper::Selector::parse(".mdc-card__media").unwrap())
            .next()
            .and_then(|m| m.value().attr("style"))
            .and_then(|st| img_re.captures(st).map(|c| c[1].to_string()));
        let gid = href
            .trim_end_matches('/')
            .trim_end_matches("/0")
            .rsplit('/')
            .next()
            .unwrap_or(href);
        let url = format!("{b}/{gid}#{page_count}");
        out.push(Manga {
            id: url.clone(),
            title,
            url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let b = base(cfg);
    let html = http.get_text(b, &cfg.headers, Some(b)).await?;
    let items = parse_cards(&html, cfg);
    if items.is_empty() {
        return Err(SourceError::ParseMismatch(
            "RokuHentai popular returned 0 items".into(),
        ));
    }
    Ok(items)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    _page: u32,
) -> Result<Vec<Manga>> {
    let b = base(cfg);
    let enc: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = format!("{b}/?q={enc}");
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    Ok(parse_cards(&html, cfg))
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let clean = url.split('#').next().unwrap_or(url);
    let html = http.get_text(clean, &cfg.headers, Some(base(cfg))).await?;
    let doc = parse_html(&html);
    let title = select(&doc, ".site-manga-info__info h6, h1, title")
        .into_iter()
        .next()
        .map(|el| el.text().collect::<String>().trim().to_string())
        .unwrap_or_else(|| "Gallery".to_string());
    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url: None,
        author: None,
        description: None,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(_http: &HttpClient, _cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    Ok(vec![Chapter {
        id: url.to_string(),
        name: "Gallery".to_string(),
        number: Some(1.0),
        url: url.to_string(),
        date_upload: None,
    }])
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let (clean, frag) = url.split_once('#').unwrap_or((url, "0"));
    let gid = clean.trim_end_matches('/').rsplit('/').next().unwrap_or(clean);
    let mut count = frag.parse::<usize>().unwrap_or(0);
    if count == 0 {
        // Fetch details to find image count if not in fragment
        let html = http.get_text(clean, &cfg.headers, Some(b)).await?;
        let re = Regex::new(r#"(\d+)\s+images"#).unwrap();
        count = re
            .captures(&html)
            .and_then(|c| c[1].parse::<usize>().ok())
            .unwrap_or(10);
    }
    let out: Vec<Page> = (0..count)
        .map(|i| Page {
            index: i,
            image_url: format!("{b}/_images/pages/{gid}/{i}.jpg"),
            referer: Some(clean.to_string()),
            headers: Default::default(),
        })
        .collect();
    Ok(out)
}
