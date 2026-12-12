use crate::error::{Result, SourceError};
use crate::html::{
    collect_chapter_links, collect_manga_cards, collect_page_images, doc_first_text,
    extract_chapter_number, extract_image_attr, first_attr, first_text, is_junk_cover_image,
    looks_like_chapter_url, meta_description, meta_image, meta_title, parse_html, resolve_url,
    select, select_in,
};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = if let Some(tmpl) = &cfg.selectors.popular_url {
        tmpl.replace("{base_url}", base(cfg))
            .replace("{base}", base(cfg))
            .replace("{page}", &page.to_string())
    } else {
        format!("{}/manga/page/{page}/?m_orderby=views", base(cfg))
    };
    let mut cf_err: Option<SourceError> = None;
    let mut items = match http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await {
        Ok(html) => parse_listing(&html, cfg),
        Err(e) if page == 1 => {
            if matches!(
                e,
                SourceError::HttpStatus {
                    status: 404 | 410 | 400 | 403,
                    ..
                }
            ) {
                if matches!(e, SourceError::HttpStatus { status: 403, .. }) {
                    cf_err = Some(e);
                }
                Vec::new()
            } else {
                return Err(e);
            }
        }
        Err(e) => return Err(e),
    };
    if items.is_empty() && page == 1 {
        for fallback_path in [
            "/manga/page/1/?m_orderby=views",
            "/comics/page/1/?m_orderby=views",
            "/webtoon/page/1/?m_orderby=views",
            "/series/page/1/?m_orderby=views",
            "/?s=&post_type=wp-manga&m_orderby=views",
            "/",
        ] {
            let fallback_url = format!("{}{fallback_path}", base(cfg));
            if fallback_url == url {
                continue;
            }
            if let Ok(fallback_html) = http
                .get_text(&fallback_url, &cfg.headers, Some(&cfg.base_url))
                .await
            {
                items = parse_listing(&fallback_html, cfg);
                if !items.is_empty() {
                    break;
                }
            }
        }
    }
    if items.is_empty() && page == 1 {
        // Madara AJAX load_more fallback (used by postReq sites)
        let ajax_url = format!("{}/wp-admin/admin-ajax.php", base(cfg));
        if let Ok(ajax_html) = http
            .post_form_text(
                &ajax_url,
                &[
                    ("action", "madara_load_more"),
                    ("page", "0"),
                    ("template", "madara-core/content/content-archive"),
                    ("vars[paged]", "1"),
                    ("vars[post_type]", "wp-manga"),
                ],
                &cfg.headers,
                Some(&cfg.base_url),
            )
            .await
        {
            items = parse_listing(&ajax_html, cfg);
        }
    }
    if items.is_empty() && page == 1 {
        // Generic manga-link fallback on homepage HTML
        if let Ok(home_html) = http.get_text(&cfg.base_url, &cfg.headers, Some(&cfg.base_url)).await {
            items = generic_manga_links(&home_html, cfg);
        }
    }
    if items.is_empty() {
        if let Some(e) = cf_err {
            return Err(e);
        }
        return Err(SourceError::ParseMismatch(format!(
            "Madara popular returned 0 items at {url}"
        )));
    }
    Ok(items)
}

fn generic_manga_links(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = parse_html(html);
    collect_manga_cards(&doc, &cfg.base_url, &cfg.base_url, &cfg.image_attrs)
        .into_iter()
        .map(|(url, title, cover_url)| Manga {
            id: url.clone(),
            title,
            url,
            cover_url,
            author: None,
            description: None,
            genres: vec![],
            status: None,
        })
        .collect()
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = if page > 1 {
        format!("{}/page/{page}/?s={encoded}&post_type=wp-manga", base(cfg))
    } else {
        format!("{}/?s={encoded}&post_type=wp-manga", base(cfg))
    };
    let html = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    let mut items = parse_listing(&html, cfg);
    if items.is_empty() {
        items = generic_manga_links(&html, cfg);
    }
    if items.is_empty() {
        let fb_url = format!("{}/?s={encoded}", base(cfg));
        if let Ok(fb_html) = http.get_text(&fb_url, &cfg.headers, Some(&cfg.base_url)).await {
            items = parse_listing(&fb_html, cfg);
            if items.is_empty() {
                items = generic_manga_links(&fb_html, cfg);
            }
        }
    }
    Ok(items)
}

fn parse_listing(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = parse_html(html);
    let item_sel = cfg
        .selectors
        .popular_item
        .as_deref()
        .unwrap_or("div.page-item-detail, div.c-tabs-item__content, div.manga__item, div.manga-item");
    let link_sel = cfg
        .selectors
        .popular_link
        .as_deref()
        .unwrap_or("div.post-title a, .post-title h3 a, .post-title h5 a, h3 a, h4 a, a");
    let cover_sel = cfg
        .selectors
        .popular_cover
        .as_deref()
        .unwrap_or("div.item-thumb img, div.tab-thumb img, img");

    let mut out = Vec::new();
    for el in select(&doc, item_sel) {
        let Some(href) = el
            .value()
            .attr("href")
            .map(|s| s.to_string())
            .or_else(|| first_attr(el, link_sel, "href"))
        else {
            continue;
        };
        let Some(url) = resolve_url(&cfg.base_url, &href) else {
            continue;
        };
        if looks_like_chapter_url(&url) {
            continue;
        }
        let title = first_text(el, link_sel)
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
            });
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

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let title = doc_first_text(
        &doc,
        cfg.selectors
            .details_title
            .as_deref()
            .unwrap_or("div.post-title h1, div.post-title h3, h1"),
    )
    .or_else(|| meta_title(&doc))
    .ok_or_else(|| SourceError::ParseMismatch(format!("Madara details title missing at {url}")))?;
    let author = doc_first_text(
        &doc,
        cfg.selectors
            .details_author
            .as_deref()
            .unwrap_or("div.author-content a, div.author-content"),
    );
    let description = doc_first_text(
        &doc,
        cfg.selectors
            .details_desc
            .as_deref()
            .unwrap_or("div.description-summary div.summary__content, div.summary__content"),
    )
    .or_else(|| meta_description(&doc));
    let cover_url = select(
        &doc,
        cfg.selectors
            .details_cover
            .as_deref()
            .unwrap_or("div.summary_image img"),
    )
    .into_iter()
    .find_map(|img| {
        extract_image_attr(img, &cfg.image_attrs, &cfg.base_url)
            .filter(|u| !is_junk_cover_image(u))
    })
    .or_else(|| meta_image(&doc, &cfg.base_url));
    let genres = select(
        &doc,
        cfg.selectors
            .details_genres
            .as_deref()
            .unwrap_or("div.genres-content a"),
    )
    .into_iter()
    .map(|e| e.text().collect::<String>().trim().to_string())
    .filter(|s| !s.is_empty())
    .collect();

    Ok(Manga {
        id: url.to_string(),
        title,
        url: url.to_string(),
        cover_url,
        author,
        description,
        genres,
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let mut list = parse_chapters_html(&html, cfg);

    let mut ajax_hdrs = cfg.headers.clone();
    ajax_hdrs
        .entry("X-Requested-With".to_string())
        .or_insert_with(|| "XMLHttpRequest".to_string());

    // Modern Madara sites load chapters via POST <manga_url>/ajax/chapters/ (or ?t=1)
    if list.is_empty() || cfg.selectors.use_new_chapter_endpoint.unwrap_or(false) {
        let mut cf_err: Option<SourceError> = None;
        for suffix in ["/ajax/chapters/", "/ajax/chapters/?t=1"] {
            let ajax_url = format!("{}{suffix}", url.trim_end_matches('/'));
            match http.post_form_text(&ajax_url, &[], &ajax_hdrs, Some(url)).await {
                Ok(ajax_html) => {
                    let mut ajax_list = parse_chapters_html(&ajax_html, cfg);
                    if ajax_list.is_empty() {
                        let doc = parse_html(&ajax_html);
                        for (ch_url, name) in collect_chapter_links(&doc, &cfg.base_url, url) {
                            let name = if name.is_empty() { ch_url.clone() } else { name };
                            ajax_list.push(Chapter {
                                id: ch_url.clone(),
                                number: extract_chapter_number(&name),
                                name,
                                url: ch_url,
                                date_upload: None,
                            });
                        }
                    }
                    if !ajax_list.is_empty() {
                        list = ajax_list;
                        cf_err = None;
                        break;
                    }
                }
                Err(err @ SourceError::HttpStatus { status, cloudflare, .. })
                    if cloudflare || status == 403 || status == 503 =>
                {
                    if cf_err.is_none() {
                        cf_err = Some(err);
                    }
                }
                Err(_) => {}
            }
        }
        if list.is_empty()
            && let Some(err) = cf_err
        {
            return Err(err);
        }
    }

    // Legacy Madara sites use wp-admin/admin-ajax.php with manga_get_chapters
    if list.is_empty() {
        let manga_id = {
            let doc = parse_html(&html);
            select(&doc, "div#manga-chapters-holder, input.rating-post-id, a.wp-manga-action-button")
                .into_iter()
                .find_map(|el| {
                    el.value()
                        .attr("data-id")
                        .or_else(|| el.value().attr("data-post"))
                        .or_else(|| el.value().attr("value"))
                        .map(|s| s.to_string())
                })
                .or_else(|| {
                    regex::Regex::new(r#"(?:manga_id|post_id)["']?\s*[:=]\s*["']?(\d+)"#)
                        .ok()
                        .and_then(|re| re.captures(&html))
                        .map(|c| c[1].to_string())
                })
        };
        if let Some(manga_id) = manga_id {
            let admin_ajax = format!("{}/wp-admin/admin-ajax.php", base(cfg));
            if let Ok(ajax_html) = http
                .post_form_text(
                    &admin_ajax,
                    &[("action", "manga_get_chapters"), ("manga", &manga_id)],
                    &ajax_hdrs,
                    Some(url),
                )
                .await
            {
                let mut ajax_list = parse_chapters_html(&ajax_html, cfg);
                if ajax_list.is_empty() {
                    let doc = parse_html(&ajax_html);
                    for (ch_url, name) in collect_chapter_links(&doc, &cfg.base_url, url) {
                        let name = if name.is_empty() { ch_url.clone() } else { name };
                        ajax_list.push(Chapter {
                            id: ch_url.clone(),
                            number: extract_chapter_number(&name),
                            name,
                            url: ch_url,
                            date_upload: None,
                        });
                    }
                }
                if !ajax_list.is_empty() {
                    list = ajax_list;
                }
            }
        }
    }

    if list.is_empty() {
        // Generic chapter-link fallback for customized Madara themes
        let doc = parse_html(&html);
        for (ch_url, name) in collect_chapter_links(&doc, &cfg.base_url, url) {
            let name = if name.is_empty() { ch_url.clone() } else { name };
            list.push(Chapter {
                id: ch_url.clone(),
                number: extract_chapter_number(&name),
                name,
                url: ch_url,
                date_upload: None,
            });
        }
    }

    if list.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Madara chapters returned 0 items at {url}"
        )));
    }
    Ok(list)
}

fn parse_chapters_html(html: &str, cfg: &SourceConfig) -> Vec<Chapter> {
    let doc = parse_html(html);
    let item_sel = cfg
        .selectors
        .chapter_item
        .as_deref()
        .unwrap_or("li.wp-manga-chapter, div.listing-chapters_wrap li, ul.main li.wp-manga-chapter, div.chapter-list div.row");
    let link_sel = cfg.selectors.chapter_link.as_deref().unwrap_or("a");
    let date_sel = cfg
        .selectors
        .chapter_date
        .as_deref()
        .unwrap_or("span.chapter-release-date i, span.chapter-release-date");

    let mut out = Vec::new();
    for el in select(&doc, item_sel) {
        let Some(href) = el
            .value()
            .attr("href")
            .map(|s| s.to_string())
            .or_else(|| first_attr(el, link_sel, "href"))
        else {
            continue;
        };
        let Some(url) = resolve_url(&cfg.base_url, &href) else {
            continue;
        };
        let name = first_text(el, link_sel).unwrap_or_else(|| url.clone());
        let number = extract_chapter_number(&name);
        let date_upload = first_text(el, date_sel);
        out.push(Chapter {
            id: url.clone(),
            name,
            url,
            number,
            date_upload,
        });
    }
    out
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let target = if url.contains("style=list") {
        url.to_string()
    } else if url.contains('?') {
        format!("{url}&style=list")
    } else {
        format!("{url}?style=list")
    };
    let img_sel = cfg.selectors.page_img.as_deref().unwrap_or(
        "div.reading-content img.wp-manga-chapter-img, div.reading-content img, div.page-break img, #readerarea img, .chapter-content img, div.read-container img, div.text-left img",
    );

    let mut pages = Vec::new();
    if let Ok(html) = http.get_text(&target, &cfg.headers, Some(&cfg.base_url)).await {
        pages = parse_page_html(&html, cfg, url, img_sel);
    }
    if pages.is_empty() && target != url {
        if let Ok(html) = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await {
            pages = parse_page_html(&html, cfg, url, img_sel);
        }
    }
    if pages.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Madara pages returned 0 images at {target}"
        )));
    }
    Ok(pages)
}

fn parse_page_html(html: &str, cfg: &SourceConfig, referer: &str, img_sel: &str) -> Vec<Page> {
    let is_junk = |u: &str| {
        let l = u.to_ascii_lowercase();
        l.contains("banner-")
            || l.contains("/banner")
            || l.contains("discord")
            || l.contains("patreon")
            || l.contains("ko-fi")
            || l.contains("paypal")
            || l.contains("favicon")
            || l.contains("logo.")
            || l.contains("avatar")
    };
    let doc = parse_html(html);
    let raw_urls: Vec<String> = select(&doc, img_sel)
        .into_iter()
        .filter_map(|img| extract_image_attr(img, &cfg.image_attrs, &cfg.base_url))
        .collect();
    let filtered: Vec<String> = raw_urls.iter().filter(|u| !is_junk(u)).cloned().collect();
    let chosen = if !filtered.is_empty() { filtered } else { raw_urls };
    let mut pages: Vec<Page> = chosen
        .into_iter()
        .enumerate()
        .map(|(idx, image_url)| Page {
            index: idx,
            image_url,
            referer: Some(referer.to_string()),
            headers: Default::default(),
        })
        .collect();

    // Check WP-Manga chapter_preloaded_images JSON in <script>
    if pages.is_empty() {
        if let Ok(re) = regex::Regex::new(r"(?s)chapter_preloaded_images\s*=\s*(\[.*?\])") {
            if let Some(cap) = re.captures(html) {
                if let Ok(arr) = serde_json::from_str::<Vec<String>>(&cap[1]) {
                    pages = arr
                        .into_iter()
                        .filter_map(|s| resolve_url(&cfg.base_url, &s))
                        .filter(|u| !is_junk(u))
                        .enumerate()
                        .map(|(idx, image_url)| Page {
                            index: idx,
                            image_url,
                            referer: Some(referer.to_string()),
                            headers: Default::default(),
                        })
                        .collect();
                }
            }
        }
    }

    if pages.is_empty() {
        pages = collect_page_images(&doc, html, &cfg.base_url, &cfg.image_attrs)
            .into_iter()
            .filter(|u| !is_junk(u))
            .enumerate()
            .map(|(idx, image_url)| Page {
                index: idx,
                image_url,
                referer: Some(referer.to_string()),
                headers: Default::default(),
            })
            .collect();
    }
    pages
}
