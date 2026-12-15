use crate::error::{Result, SourceError};
use crate::html::{
    collect_chapter_links, collect_manga_cards, collect_page_images, doc_first_text,
    extract_chapter_number, extract_image_attr, first_attr, first_content_image, first_text,
    is_junk_cover_image, looks_like_chapter_url, meta_description, meta_image, meta_title,
    parse_html, resolve_url, select, select_in,
};
use crate::http::HttpClient;
use crate::model::{
    Chapter, DeclarativeMode, DeclarativeSpec, Manga, Page, SearchFilters, SourceConfig,
};
use regex::Regex;
use serde_json::Value;

fn spec(cfg: &SourceConfig) -> Result<&DeclarativeSpec> {
    cfg.declarative
        .as_ref()
        .ok_or_else(|| SourceError::Config(format!("missing declarative spec for {}", cfg.id)))
}

fn has_page_placeholder(tmpl: &str) -> bool {
    tmpl.contains("{page}") || tmpl.contains("%d")
}

fn fill(tmpl: &str, cfg: &SourceConfig, page: u32, query: &str, id: &str, url: &str) -> String {
    let base = cfg.base_url.trim_end_matches('/');
    let enc_q: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let page_s = page.to_string();
    tmpl.replace("{base_url}", base)
        .replace("{page}", &page_s)
        .replace("%d", &page_s)
        .replace("{query}", &enc_q)
        .replace("{id}", id)
        .replace("{url}", url)
}


fn sitemap_series_url(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let segs: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
    let roots = ["manga", "comic", "comics", "series", "manhwa", "webtoon", "komik", "serie", "book", "title"];
    for (i, seg) in segs.iter().enumerate() {
        let low = seg.to_ascii_lowercase();
        if roots.contains(&low.as_str()) && segs.len() > i + 1 {
            let mut end = i + 1;
            if matches!(segs[i + 1].to_ascii_lowercase().as_str(), "comic" | "comics" | "manga" | "manhwa" | "webtoon" | "novel" | "book") && segs.len() > i + 2 {
                end = i + 2;
            }
            let mut out = parsed.clone();
            {
                let mut ps = out.path_segments_mut().ok()?;
                ps.clear();
                for part in &segs[..=end] {
                    ps.push(part);
                }
            }
            return Some(out.to_string());
        }
    }
    None
}

fn title_from_slug(url: &str) -> String {
    let slug = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let mut out = String::new();
    for word in slug.split(['-', '_']).filter(|w| !w.is_empty()) {
        if !out.is_empty() {
            out.push(' ');
        }
        let mut chars = word.chars();
        if let Some(c) = chars.next() {
            out.extend(c.to_uppercase());
            out.push_str(chars.as_str());
        }
    }
    out
}

async fn sitemap_mangas(http: &HttpClient, cfg: &SourceConfig) -> Vec<Manga> {
    let base = cfg.base_url.trim_end_matches('/');
    let loc_re = Regex::new(r"(?is)<loc>\s*([^<\s]+)\s*</loc>").expect("loc regex");
    let mut sitemaps = vec![
        format!("{base}/sitemap.xml"),
        format!("{base}/sitemap_index.xml"),
        format!("{base}/wp-sitemap.xml"),
        format!("{base}/sitemap-index.xml"),
    ];
    let mut pages: Vec<String> = Vec::new();
    let mut seen_maps = std::collections::HashSet::new();
    while let Some(map) = sitemaps.pop() {
        if !seen_maps.insert(map.clone()) || seen_maps.len() > 12 {
            continue;
        }
        let Ok(text) = http.get_text(&map, &cfg.headers, Some(base)).await else { continue };
        let locs: Vec<String> = loc_re.captures_iter(&text).filter_map(|c| c.get(1).map(|m| m.as_str().to_string())).collect();
        for loc in locs {
            let low = loc.to_ascii_lowercase();
            if low.ends_with(".xml") || low.contains("sitemap") {
                if sitemaps.len() + seen_maps.len() < 12
                    && (low.contains("post") || low.contains("manga") || low.contains("comic") || low.contains("series") || low.contains("page"))
                {
                    sitemaps.push(loc);
                }
            } else {
                pages.push(loc);
            }
        }
        if !pages.is_empty() && pages.len() > 200 {
            break;
        }
    }
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in pages {
        let Some(url) = sitemap_series_url(&p) else { continue };
        if looks_like_chapter_url(&url) || !seen.insert(url.clone()) {
            continue;
        }
        let title = title_from_slug(&url);
        if title.len() < 2 {
            continue;
        }
        let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(&url).to_string();
        out.push(Manga {
            id,
            title,
            url,
            cover_url: None,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
        if out.len() >= 30 {
            break;
        }
    }
    out
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let s = spec(cfg)?;
    if page > 1 && !has_page_placeholder(&s.popular_url) {
        return Ok(vec![]);
    }
    let url = fill(&s.popular_url, cfg, page, "", "", "");
    match s.mode {
        DeclarativeMode::Json => {
            let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
            parse_json_manga_list(&json, s, cfg)
        }
        DeclarativeMode::Html => {
            let mut first_err: Option<SourceError> = None;
            let mut res = match http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await {
                Ok(html) => parse_html_manga_list(&html, s, cfg),
                Err(e) if page == 1 && url != cfg.base_url => {
                    first_err = Some(e);
                    Err(SourceError::ParseMismatch("fallback".into()))
                }
                Err(e) => return Err(e),
            };
            if res.is_err() && page == 1 && url.trim_end_matches('/') != cfg.base_url.trim_end_matches('/') {
                match http.get_text(&cfg.base_url, &cfg.headers, Some(&cfg.base_url)).await {
                    Ok(home_html) => res = parse_html_manga_list(&home_html, s, cfg),
                    Err(e) if first_err.is_none() => first_err = Some(e),
                    Err(_) => {}
                }
            }
            if res.as_ref().map(|v| v.is_empty()).unwrap_or(true) && page == 1 {
                for path in ["/manga/", "/comic/", "/comics/", "/series/", "/manhwa/", "/webtoon/", "/komik/", "/browse", "/popular", "/catalog", "/titles", "/manga-list", "/list", "/library"] {
                    let Some(probe) = crate::html::resolve_url(&cfg.base_url, path) else { continue };
                    if let Ok(html) = http.get_text(&probe, &cfg.headers, Some(&cfg.base_url)).await {
                        if let Ok(list) = parse_html_manga_list(&html, s, cfg) {
                            if !list.is_empty() {
                                res = Ok(list);
                                break;
                            }
                        }
                    }
                }
            }
            if res.as_ref().map(|v| v.is_empty()).unwrap_or(true) && page == 1 {
                let sm = sitemap_mangas(http, cfg).await;
                if !sm.is_empty() {
                    res = Ok(sm);
                }
            }
            if res.is_err() {
                if let Some(e) = first_err {
                    return Err(e);
                }
            }
            if let Ok(ref mut list) = res {
                if !list.is_empty() && list[0].cover_url.is_none() {
                    let mut hydrated = 0usize;
                    for m in list.iter_mut() {
                        if hydrated >= 3 {
                            break;
                        }
                        if m.cover_url.is_none() {
                            if let Ok(d) = details(http, cfg, &m.url).await {
                                if let Some(c) = d.cover_url.filter(|u| !is_junk_cover_image(u)) {
                                    m.cover_url = Some(c);
                                }
                            }
                            hydrated += 1;
                        }
                    }
                }
            }
            res
        }
        DeclarativeMode::NextRsc => {
            let html = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await?;
            if let Some(next_json) = extract_next_data(&html) {
                if let Ok(list) = parse_json_manga_list(&next_json, s, cfg) {
                    return Ok(list);
                }
            }
            parse_html_manga_list(&html, s, cfg)
        }
    }
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let s = spec(cfg)?;
    if page > 1 && !has_page_placeholder(&s.search_url) {
        return Ok(vec![]);
    }
    let url = fill(&s.search_url, cfg, page, query, "", "");
    match s.mode {
        DeclarativeMode::Json => {
            let json: Value = http.get_json(&url, &cfg.headers, Some(&cfg.base_url)).await?;
            parse_json_manga_list(&json, s, cfg)
        }
        DeclarativeMode::Html => {
            let mut res = match http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await {
                Ok(html) => parse_html_manga_list(&html, s, cfg),
                Err(_) if page == 1 && url != cfg.base_url => Err(SourceError::ParseMismatch("fallback".into())),
                Err(e) => return Err(e),
            };
            if res.is_err() && page == 1 && url.trim_end_matches('/') != cfg.base_url.trim_end_matches('/') {
                if let Ok(home_html) = http.get_text(&cfg.base_url, &cfg.headers, Some(&cfg.base_url)).await {
                    res = parse_html_manga_list(&home_html, s, cfg);
                }
            }
            res
        }
        DeclarativeMode::NextRsc => {
            let html = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await?;
            if let Some(next_json) = extract_next_data(&html) {
                if let Ok(list) = parse_json_manga_list(&next_json, s, cfg) {
                    return Ok(list);
                }
            }
            parse_html_manga_list(&html, s, cfg)
        }
    }
}

fn parse_html_manga_list(
    html: &str,
    s: &DeclarativeSpec,
    cfg: &SourceConfig,
) -> Result<Vec<Manga>> {
    let doc = parse_html(html);
    let list_sel = s.list_selector.as_deref().unwrap_or("article, div.item");
    let link_sel = s.link_selector.as_deref().unwrap_or("a");
    let title_sel = s.title_selector.as_deref().unwrap_or("h3, h2, a");
    let cover_sel = s.cover_selector.as_deref().unwrap_or("img");

    let mut out = Vec::new();
    for el in select(&doc, list_sel) {
        let href = el
            .value()
            .attr("href")
            .map(|v| v.to_string())
            .or_else(|| first_attr(el, link_sel, "href"));
        let Some(href) = href else { continue };
        let Some(url) = resolve_url(&cfg.base_url, &href) else {
            continue;
        };
        if looks_like_chapter_url(&url) {
            continue;
        }
        let title = first_text(el, title_sel)
            .or_else(|| first_attr(el, link_sel, "title"))
            .unwrap_or_default();
        if title.is_empty() {
            continue;
        }
        let cover_url = select_in(el, cover_sel)
            .into_iter()
            .find_map(|img| {
                extract_image_attr(img, &cfg.image_attrs, &cfg.base_url)
                    .filter(|u| !is_junk_cover_image(u))
            })
            .or_else(|| {
                select_in(el, "img").into_iter().find_map(|img| {
                    extract_image_attr(img, &cfg.image_attrs, &cfg.base_url)
                        .filter(|u| !is_junk_cover_image(u))
                })
            })
            .or_else(|| {
                extract_image_attr(el, &cfg.image_attrs, &cfg.base_url)
                    .filter(|u| !is_junk_cover_image(u))
            });
        let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(&url).to_string();
        out.push(Manga {
            id,
            title,
            url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        for (url, title, cover_url) in collect_manga_cards(&doc, &cfg.base_url, &cfg.base_url, &cfg.image_attrs) {
            let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(&url).to_string();
            out.push(Manga {
                id,
                title,
                url,
                cover_url,
                author: None,
                description: None,
                genres: vec![],
                status: None,
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Tier2 HTML list matched 0 items for {}",
            cfg.id
        )));
    }
    Ok(out)
}

fn parse_json_manga_list(
    json: &Value,
    s: &DeclarativeSpec,
    cfg: &SourceConfig,
) -> Result<Vec<Manga>> {
    let ptr = s.json_list_path.as_deref().unwrap_or("");
    let target = if ptr.is_empty() {
        json
    } else {
        json.pointer(ptr).ok_or_else(|| {
            SourceError::ParseMismatch(format!("JSON pointer {ptr} not found for {}", cfg.id))
        })?
    };
    let arr = target
        .as_array()
        .ok_or_else(|| SourceError::ParseMismatch(format!("JSON list not array for {}", cfg.id)))?;

    let id_field = s.json_id_field.as_deref().unwrap_or("id");
    let title_field = s.json_title_field.as_deref().unwrap_or("title");
    let cover_field = s.json_cover_field.as_deref().unwrap_or("cover");

    let mut out = Vec::new();
    for item in arr {
        let id = json_str(item, id_field).unwrap_or_default();
        let title = json_str(item, title_field).unwrap_or_default();
        if id.is_empty() || title.is_empty() {
            continue;
        }
        let url = s
            .json_url_template
            .as_deref()
            .map(|t| fill(t, cfg, 1, "", &id, ""))
            .unwrap_or_else(|| format!("{}/{id}", cfg.base_url.trim_end_matches('/')));
        let cover_val = json_str(item, cover_field).unwrap_or_default();
        let cover_url = if let Some(ct) = &s.json_cover_template {
            Some(
                fill(ct, cfg, 1, "", &id, "")
                    .replace("{cover}", &cover_val),
            )
        } else if !cover_val.is_empty() {
            resolve_url(&cfg.base_url, &cover_val)
        } else {
            None
        };
        out.push(Manga {
            id,
            title,
            url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Tier2 JSON list matched 0 items for {}",
            cfg.id
        )));
    }
    Ok(out)
}

fn extract_next_data(html: &str) -> Option<Value> {
    let doc = parse_html(html);
    for el in select(&doc, "script#__NEXT_DATA__") {
        let raw = el.text().collect::<String>();
        if let Ok(v) = serde_json::from_str::<Value>(&raw) {
            return Some(v);
        }
    }
    None
}

fn json_str(val: &Value, field: &str) -> Option<String> {
    for part in field.split(',') {
        let f = part.trim();
        let target = if f.starts_with('/') {
            val.pointer(f)
        } else {
            val.get(f)
        };
        if let Some(t) = target {
            match t {
                Value::String(s) if !s.is_empty() => return Some(s.clone()),
                Value::Number(n) => return Some(n.to_string()),
                _ => {}
            }
        }
    }
    None
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let s = spec(cfg)?;
    let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let target = s
        .details_url_template
        .as_deref()
        .map(|t| fill(t, cfg, 1, "", id, url))
        .unwrap_or_else(|| url.to_string());
    if s.mode == DeclarativeMode::Json && s.details_url_template.is_some() {
        let json: Value = http
            .get_json(&target, &cfg.headers, Some(&cfg.base_url))
            .await?;
        let title_field = s.json_title_field.as_deref().unwrap_or("title");
        let title = json_str(&json, title_field).unwrap_or_else(|| id.to_string());
        return Ok(Manga {
            id: id.to_string(),
            title,
            url: url.to_string(),
            cover_url: None,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        });
    }
    let html = http
        .get_text(&target, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let title = doc_first_text(&doc, s.details_title_selector.as_deref().unwrap_or("h1"))
        .or_else(|| meta_title(&doc))
        .unwrap_or_else(|| id.to_string());
    let description = s
        .details_desc_selector
        .as_deref()
        .and_then(|sel| doc_first_text(&doc, sel))
        .or_else(|| meta_description(&doc));
    let author = s
        .details_author_selector
        .as_deref()
        .and_then(|sel| doc_first_text(&doc, sel));
    let cover_url = meta_image(&doc, &cfg.base_url)
        .or_else(|| {
            select(
                &doc,
                "img.cover, .cover img, .poster img, .thumb img, .summary_image img, main img, article img",
            )
            .into_iter()
            .find_map(|img| {
                extract_image_attr(img, &cfg.image_attrs, &cfg.base_url)
                    .filter(|u| !is_junk_cover_image(u))
            })
        })
        .or_else(|| first_content_image(&doc, &cfg.base_url, &cfg.image_attrs));
    Ok(Manga {
        id: id.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author,
        description,
        genres: vec![],
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let s = spec(cfg)?;
    let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let target = s
        .chapters_url_template
        .as_deref()
        .map(|t| fill(t, cfg, 1, "", id, url))
        .unwrap_or_else(|| url.to_string());

    if let Some(json_path) = &s.json_chapters_path {
        let json: Value = http
            .get_json(&target, &cfg.headers, Some(&cfg.base_url))
            .await?;
        let arr = json
            .pointer(json_path)
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                SourceError::ParseMismatch(format!("Tier2 chapters pointer {json_path} missing"))
            })?;
        let id_f = s.json_chapter_id_field.as_deref().unwrap_or("id");
        let name_f = s.json_chapter_name_field.as_deref().unwrap_or("name");
        let mut out = Vec::new();
        for ch in arr {
            let ch_id = json_str(ch, id_f).unwrap_or_default();
            let name = json_str(ch, name_f).unwrap_or_else(|| format!("Chapter {ch_id}"));
            let ch_url = s
                .json_chapter_url_template
                .as_deref()
                .map(|t| fill(t, cfg, 1, "", &ch_id, url).replace("{series_id}", id))
                .unwrap_or_else(|| format!("{url}/{ch_id}"));
            out.push(Chapter {
                id: ch_id,
                number: extract_chapter_number(&name),
                name,
                url: ch_url,
                date_upload: None,
            });
        }
        if out.is_empty() {
            return Err(SourceError::ParseMismatch("Tier2 JSON chapters empty".into()));
        }
        return Ok(out);
    }

    let html = http
        .get_text(&target, &cfg.headers, Some(&cfg.base_url))
        .await?;
    let doc = parse_html(&html);
    let list_sel = s
        .chapter_list_selector
        .as_deref()
        .unwrap_or("ul.chapters li, a[href*='chapter']");
    let link_sel = s.chapter_link_selector.as_deref().unwrap_or("a");
    let mut out = Vec::new();
    for el in select(&doc, list_sel) {
        let href = el
            .value()
            .attr("href")
            .map(|v| v.to_string())
            .or_else(|| first_attr(el, link_sel, "href"));
        let Some(href) = href else { continue };
        let Some(ch_url) = resolve_url(&cfg.base_url, &href) else {
            continue;
        };
        let name = first_text(el, link_sel)
            .unwrap_or_else(|| el.text().collect::<String>().trim().to_string());
        out.push(Chapter {
            id: ch_url.clone(),
            number: extract_chapter_number(&name),
            name,
            url: ch_url,
            date_upload: None,
        });
    }
    if out.is_empty() {
        for (ch_url, name) in collect_chapter_links(&doc, &cfg.base_url, url) {
            let name = if name.is_empty() { ch_url.clone() } else { name };
            out.push(Chapter {
                id: ch_url.clone(),
                number: extract_chapter_number(&name),
                name,
                url: ch_url,
                date_upload: None,
            });
        }
    }
    if out.is_empty() {
        // Gallery / doujinshi / oneshot fallback: if the detail page itself already
        // contains >= 3 non-junk content images, expose it as a single readable chapter.
        let imgs = collect_page_images(&doc, &html, &cfg.base_url, &cfg.image_attrs);
        if imgs.len() >= 3 {
            out.push(Chapter {
                id: target.clone(),
                number: Some(1.0),
                name: "Chapter 1".to_string(),
                url: target.clone(),
                date_upload: None,
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Tier2 HTML chapters empty at {target}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let s = spec(cfg)?;
    let id = url.trim_end_matches('/').rsplit('/').next().unwrap_or(url);
    let target = s
        .pages_url_template
        .as_deref()
        .map(|t| fill(t, cfg, 1, "", id, url))
        .unwrap_or_else(|| url.to_string());

    if let Some(json_path) = &s.json_pages_path {
        let json: Value = http
            .get_json(&target, &cfg.headers, Some(&cfg.base_url))
            .await?;
        let arr = json
            .pointer(json_path)
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                SourceError::ParseMismatch(format!("Tier2 pages pointer {json_path} missing"))
            })?;
        let mut out = Vec::new();
        for (idx, item) in arr.iter().enumerate() {
            let raw = if let Some(field) = &s.json_page_url_field {
                json_str(item, field)
            } else {
                item.as_str().map(|v| v.to_string())
            };
            if let Some(raw) = raw {
                let image_url = s
                    .json_page_url_template
                    .as_deref()
                    .map(|t| t.replace("{page_url}", &raw))
                    .unwrap_or(raw);
                if let Some(resolved) = resolve_url(&cfg.base_url, &image_url) {
                    out.push(Page {
                        index: idx,
                        image_url: resolved,
                        referer: Some(url.to_string()),
                        headers: Default::default(),
                    });
                }
            }
        }
        if out.is_empty() {
            return Err(SourceError::ParseMismatch("Tier2 JSON pages empty".into()));
        }
        return Ok(out);
    }

    let html = http
        .get_text(&target, &cfg.headers, Some(&cfg.base_url))
        .await?;

    if let Some(re_pat) = &s.page_regex {
        let re = Regex::new(re_pat)
            .map_err(|e| SourceError::Config(format!("invalid page_regex: {e}")))?;
        let mut out = Vec::new();
        for (idx, cap) in re.captures_iter(&html).enumerate() {
            let raw = cap.get(1).map(|m| m.as_str()).unwrap_or(&cap[0]);
            if let Some(resolved) = resolve_url(&cfg.base_url, raw) {
                out.push(Page {
                    index: idx,
                    image_url: resolved,
                    referer: Some(url.to_string()),
                    headers: Default::default(),
                });
            }
        }
        if !out.is_empty() {
            return Ok(out);
        }
    }

    let doc = parse_html(&html);
    let img_sel = s
        .page_img_selector
        .as_deref()
        .unwrap_or("main img, div.reader img");
    let mut out: Vec<Page> = select(&doc, img_sel)
        .into_iter()
        .filter_map(|img| {
            extract_image_attr(img, &cfg.image_attrs, &cfg.base_url)
                .filter(|u| !is_junk_cover_image(u))
        })
        .enumerate()
        .map(|(idx, image_url)| Page {
            index: idx,
            image_url,
            referer: Some(url.to_string()),
            headers: Default::default(),
        })
        .collect();
    if out.is_empty() {
        out = collect_page_images(&doc, &html, &cfg.base_url, &cfg.image_attrs)
            .into_iter()
            .enumerate()
            .map(|(idx, image_url)| Page {
                index: idx,
                image_url,
                referer: Some(url.to_string()),
                headers: Default::default(),
            })
            .collect();
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Tier2 HTML pages empty at {target}"
        )));
    }
    Ok(out)
}
