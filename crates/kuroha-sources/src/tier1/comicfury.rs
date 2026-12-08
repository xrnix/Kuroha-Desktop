use std::collections::HashSet;

use scraper::{Html, Selector};

use crate::error::{Result, SourceError};
use crate::html::{clean_text, extract_image_attr, resolve_url};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn site_lang(cfg: &SourceConfig) -> String {
    match cfg.lang.as_str() {
        "pt-BR" => "pt".into(),
        l => l.to_string(),
    }
}

fn list_url(cfg: &SourceConfig, query: &str, page: u32) -> String {
    format!(
        "{}/search.php?query={}&page={}&language={}&sort=1",
        cfg.base_url.trim_end_matches('/'),
        urlencode(query.trim()),
        page,
        site_lang(cfg)
    )
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

fn parse_list(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = Html::parse_document(html);
    let item = Selector::parse("div.webcomic-result").unwrap();
    let avatar = Selector::parse("div.webcomic-result-avatar a").unwrap();
    let title_sel = Selector::parse("div.webcomic-result-title").unwrap();
    let img = Selector::parse("div.webcomic-result-avatar a img").unwrap();
    let mut out = Vec::new();
    for el in doc.select(&item) {
        let a = match el.select(&avatar).next() {
            Some(a) => a,
            None => continue,
        };
        let href = a.value().attr("href").unwrap_or("").to_string();
        if href.is_empty() {
            continue;
        }
        let title = el
            .select(&title_sel)
            .next()
            .and_then(|t| t.value().attr("title").map(|s| s.to_string()))
            .unwrap_or_else(|| {
                el.select(&title_sel)
                    .next()
                    .map(|t| clean_text(&t.text().collect::<String>()))
                    .unwrap_or_default()
            });
        if title.is_empty() {
            continue;
        }
        let cover = el
            .select(&img)
            .next()
            .and_then(|i| extract_image_attr(i, &cfg.image_attrs, &cfg.base_url));
        out.push(Manga {
            id: href
                .split("?url=")
                .nth(1)
                .unwrap_or(&href)
                .trim_matches('/')
                .to_string(),
            title,
            url: href,
            cover_url: cover,
            author: None,
            description: None,
            genres: Vec::new(),
            status: None,
        });
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = list_url(cfg, "", page);
    let html = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_list(&html, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ComicFury list matched 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let url = list_url(cfg, query, page);
    let html = http.get_text(&url, &cfg.headers, None).await?;
    let out = parse_list(&html, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "ComicFury search matched 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let abs = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let h = Selector::parse("h1, h2.webcomic-title-content-inner").unwrap();
    let title = doc
        .select(&h)
        .next()
        .map(|e| clean_text(&e.text().collect::<String>()))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "ComicFury".into());

    let desc_sel = Selector::parse("div.description-tags").unwrap();
    let author_sel = Selector::parse("a.authorname").unwrap();
    let mut genres = Vec::new();
    let mut description = None;
    if let Some(d) = doc.select(&desc_sel).next() {
        let tag_sel = Selector::parse("a, span").unwrap();
        for c in d.select(&tag_sel) {
            let t = clean_text(&c.text().collect::<String>());
            if !t.is_empty() && !genres.contains(&t) {
                genres.push(t);
            }
        }
        if let Some(parent) = d.parent().and_then(scraper::ElementRef::wrap) {
            let t = clean_text(&parent.text().collect::<String>());
            if !t.is_empty() {
                description = Some(t);
            }
        }
    }
    let author = {
        let names: Vec<String> = doc
            .select(&author_sel)
            .map(|a| clean_text(&a.text().collect::<String>()))
            .filter(|s| !s.is_empty())
            .collect();
        if names.is_empty() {
            None
        } else {
            Some(names.join(", "))
        }
    };

    let slug = abs
        .split("?url=")
        .nth(1)
        .unwrap_or(url)
        .trim_matches('/')
        .to_string();
    Ok(Manga {
        id: slug,
        title,
        url: url.to_string(),
        cover_url: None,
        author,
        description,
        genres,
        status: None,
    })
}

async fn group_chapters(
    http: &HttpClient,
    cfg: &SourceConfig,
    group_url: &str,
    header: &str,
) -> Result<Vec<Chapter>> {
    let html = http.get_text(group_url, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let a_sel = Selector::parse("a[href]").unwrap();
    let comic_sel = Selector::parse("div.archive-comic").unwrap();
    let title_sel = Selector::parse("span.archive-comic-title").unwrap();
    let date_sel = Selector::parse("span.archive-comic-date").unwrap();
    let mut out = Vec::new();
    for a in doc.select(&a_sel) {
        if a.select(&comic_sel).next().is_none() {
            continue;
        }
        let href = a.value().attr("href").unwrap_or("").to_string();
        if href.is_empty() {
            continue;
        }
        let ctitle = a
            .select(&title_sel)
            .next()
            .map(|e| clean_text(&e.text().collect::<String>()))
            .unwrap_or_default();
        let date = a
            .select(&date_sel)
            .next()
            .map(|e| clean_text(&e.text().collect::<String>()));
        let name = if header.is_empty() || ctitle.is_empty() {
            if ctitle.is_empty() { header.to_string() } else { ctitle }
        } else {
            format!("{header} - {ctitle}")
        };
        out.push(Chapter {
            id: href.clone(),
            name,
            url: href,
            number: None,
            date_upload: date,
        });
    }
    Ok(out)
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let slug = url
        .split("?url=")
        .nth(1)
        .unwrap_or(url)
        .trim_matches('/')
        .split('/')
        .next()
        .unwrap_or("")
        .to_string();
    if slug.is_empty() {
        return Err(SourceError::ParseMismatch(
            "ComicFury chapters: bad comic url".into(),
        ));
    }
    let archive = format!("{}/read/{}/archive", cfg.base_url.trim_end_matches('/'), slug);
    let html = http.get_text(&archive, &cfg.headers, None).await?;
    let (groups, direct): (Vec<(String, String)>, Vec<(String, String)>) = {
        let doc = Html::parse_document(&html);
        let a_sel = Selector::parse("a[href]").unwrap();
        let chap_sel = Selector::parse("div.archive-chapter").unwrap();
        let comic_sel = Selector::parse("div.archive-comic").unwrap();
        let mut groups: Vec<(String, String)> = Vec::new();
        let mut direct: Vec<(String, String)> = Vec::new();
        for a in doc.select(&a_sel) {
            let href = a.value().attr("href").unwrap_or("").to_string();
            if href.is_empty() {
                continue;
            }
            if let Some(g) = a.select(&chap_sel).next() {
                let header = clean_text(&g.text().collect::<String>());
                groups.push((href, header));
            } else if let Some(c) = a.select(&comic_sel).next() {
                let name = clean_text(&c.text().collect::<String>());
                direct.push((href, name));
            }
        }
        (groups, direct)
    };

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (href, header) in groups {
        let group_url = resolve_url(&cfg.base_url, &href).unwrap_or_else(|| href.clone());
        if let Ok(mut list) = group_chapters(http, cfg, &group_url, &header).await {
            for c in list.drain(..) {
                if seen.insert(c.url.clone()) {
                    out.push(c);
                }
            }
        }
    }

    if out.is_empty() {
        for (href, name) in direct {
            if !seen.insert(href.clone()) {
                continue;
            }
            out.push(Chapter {
                id: href.clone(),
                name,
                url: href,
                number: None,
                date_upload: None,
            });
        }
    }

    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "ComicFury archive returned 0 chapters".into(),
        ));
    }
    for (i, c) in out.iter_mut().enumerate() {
        if c.number.is_none() {
            c.number = Some(i as f32);
        }
    }
    out.reverse();
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let abs = resolve_url(&cfg.base_url, url).unwrap_or_else(|| url.to_string());
    let html = http.get_text(&abs, &cfg.headers, None).await?;
    let doc = Html::parse_document(&html);
    let sel = Selector::parse(
        "div.is--comic-page div.is--image-segment img, div.is--image-segment img, #comicimage",
    )
    .unwrap();
    let mut urls = Vec::new();
    let mut seen = HashSet::new();
    for img in doc.select(&sel) {
        if let Some(u) = img.value().attr("src").map(|s| s.trim().to_string()) {
            if u.is_empty() || u.starts_with("data:") || !seen.insert(u.clone()) {
                continue;
            }
            if let Some(abs) = resolve_url(&cfg.base_url, &u) {
                urls.push(abs);
            }
        }
    }
    if urls.is_empty() {
        return Err(SourceError::ParseMismatch(
            "ComicFury chapter returned 0 images".into(),
        ));
    }
    Ok(urls
        .into_iter()
        .enumerate()
        .map(|(i, u)| Page {
            index: i,
            image_url: u,
            referer: Some(abs.clone()),
            headers: Default::default(),
        })
        .collect())
}
