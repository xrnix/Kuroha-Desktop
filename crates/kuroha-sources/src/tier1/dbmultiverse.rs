use crate::error::{Result, SourceError};
use crate::html::{extract_chapter_number, extract_image_attr, parse_html, select};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};
use regex::Regex;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn internal_lang(lang: &str) -> &str {
    match lang {
        "en" => "en",
        "fr" => "fr",
        "ja" => "jp",
        "zh" => "cn",
        "es" => "es",
        "it" => "it",
        "pt" => "pt",
        "de" => "de",
        "pl" => "pl",
        "nl" => "nl",
        "tr" => "tr_TR",
        "pt-BR" => "pt_BR",
        "hu" => "hu_HU",
        "ga" => "ga_ES",
        "ca" => "ct_CT",
        "no" => "no_NO",
        "ru" => "ru_RU",
        "ro" => "ro_RO",
        "eu" => "eu_EH",
        "lt" => "lt_LT",
        "hr" => "hr_HR",
        "ko" => "kr_KR",
        "fi" => "fi_FI",
        "he" => "he_HE",
        "bg" => "bg_BG",
        "sv" => "sv_SE",
        "el" => "gr_GR",
        "es-419" => "es_CO",
        "ar" => "ar_JO",
        "fil" => "tl_PI",
        "la" => "la_LA",
        "da" => "da_DK",
        "co" => "co_FR",
        "br" => "br_FR",
        "vec" => "xx_VE",
        "lmo" => "xx_LMO",
        "all" => "en",
        other => other,
    }
}

fn resolve_with_lang(b: &str, il: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else if href.starts_with('/') {
        format!("{b}{href}")
    } else {
        format!("{b}/{il}/{href}")
    }
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let b = base(cfg);
    let il = internal_lang(&cfg.lang);
    let url = format!("{b}/{il}/read.html");
    let html = http.get_text(&url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for el in select(&doc, "#dbm-reads .dbm-read") {
        let Some(a) = el.select(&scraper::Selector::parse("a[href]").unwrap()).next() else {
            continue;
        };
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let title = el
            .select(&scraper::Selector::parse("h3").unwrap())
            .next()
            .map(|h| h.text().collect::<String>().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "Dragon Ball Multiverse".to_string());
        let cover_url = el
            .select(&scraper::Selector::parse("img").unwrap())
            .next()
            .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b));
        let full_url = resolve_with_lang(b, il, href);
        out.push(Manga {
            id: full_url.clone(),
            title,
            url: full_url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "DbMultiverse popular returned 0 items at {url}"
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
    let all = popular(http, cfg, page).await?;
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Ok(all);
    }
    Ok(all
        .into_iter()
        .filter(|m| m.title.to_lowercase().contains(&q))
        .collect())
}

pub async fn details(_http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    Ok(Manga {
        id: url.to_string(),
        title: cfg.name.clone(),
        url: url.to_string(),
        cover_url: None,
        author: None,
        description: None,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let b = base(cfg);
    let il = internal_lang(&cfg.lang);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let doc = parse_html(&html);
    let mut out = Vec::new();
    for el in select(&doc, ".cadrelect.chapter") {
        let Some(a) = el.select(&scraper::Selector::parse("a[href]").unwrap()).next() else {
            continue;
        };
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let name = el
            .select(&scraper::Selector::parse("h4").unwrap())
            .next()
            .map(|h| h.text().collect::<String>().trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| a.text().collect::<String>().trim().to_string());
        let ch_url = resolve_with_lang(b, il, href);
        out.push(Chapter {
            id: ch_url.clone(),
            number: extract_chapter_number(&name),
            name,
            url: ch_url,
            date_upload: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "DbMultiverse chapters returned 0 items at {url}"
        )));
    }
    out.reverse();
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let b = base(cfg);
    let il = internal_lang(&cfg.lang);
    let html = http.get_text(url, &cfg.headers, Some(b)).await?;
    let page_urls: Vec<String> = {
        let doc = parse_html(&html);
        select(&doc, ".pageslist a[href]")
            .into_iter()
            .filter_map(|a| a.value().attr("href").map(|h| resolve_with_lang(b, il, h)))
            .collect()
    };
    if page_urls.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "DbMultiverse pageslist empty at {url}"
        )));
    }
    let style_re = Regex::new(r#"url\(['"]?([^'")]+)['"]?\)"#).unwrap();
    let mut out = Vec::new();
    for (idx, pu) in page_urls.iter().take(10).enumerate() {
        let Ok(phtml) = http.get_text(pu, &cfg.headers, Some(url)).await else {
            continue;
        };
        let pdoc = parse_html(&phtml);
        let Some(el) = select(&pdoc, "#balloonsimg").into_iter().next() else {
            continue;
        };
        let src = el
            .value()
            .attr("src")
            .map(|s| resolve_with_lang(b, il, s))
            .or_else(|| {
                el.select(&scraper::Selector::parse("img").unwrap())
                    .next()
                    .and_then(|img| extract_image_attr(img, &cfg.image_attrs, b))
            })
            .or_else(|| {
                el.value()
                    .attr("style")
                    .and_then(|st| style_re.captures(st).map(|c| resolve_with_lang(b, il, &c[1])))
            });
        if let Some(image_url) = src {
            out.push(Page {
                index: idx,
                image_url,
                referer: Some(pu.clone()),
                headers: Default::default(),
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "DbMultiverse resolved 0 page images at {url}"
        )));
    }
    Ok(out)
}
