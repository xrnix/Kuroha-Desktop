use crate::error::{Result, SourceError};
use crate::html::{
    collect_chapter_links, collect_manga_cards, collect_page_images, doc_first_text,
    extract_chapter_number, extract_image_attr, first_attr, first_content_image, first_text,
    looks_like_chapter_url, meta_image, meta_title, parse_html, resolve_url, select, select_in,
};
use crate::http::HttpClient;
use crate::model::{Chapter, CmsEngine, Manga, Page, SourceConfig};

struct CmsProfile {
    popular_path: &'static str,
    search_path: &'static str,
    item_sel: &'static str,
    link_sel: &'static str,
    title_sel: &'static str,
    cover_sel: &'static str,
    details_title_sel: &'static str,
    details_desc_sel: &'static str,
    chapter_item_sel: &'static str,
    chapter_link_sel: &'static str,
    page_img_sel: &'static str,
}

fn profile(engine: CmsEngine) -> CmsProfile {
    match engine {
        CmsEngine::WpComics => CmsProfile {
            popular_path: "/?page={page}",
            search_path: "/tim-truyen?keyword={query}&page={page}",
            item_sel: "div.items div.item, div.row div.item",
            link_sel: "h3 a, a.jtip",
            title_sel: "h3 a, a.jtip",
            cover_sel: "div.image img, img",
            details_title_sel: "h1.title-detail, h1",
            details_desc_sel: "div.detail-content p",
            chapter_item_sel: "div.list-chapter li.row, div#nt_listchapter li.row",
            chapter_link_sel: "a",
            page_img_sel: "div.reading-detail div.page-chapter img, div.reading-detail img",
        },
        CmsEngine::FoolSlide => CmsProfile {
            popular_path: "/directory/{page}/",
            search_path: "/search/",
            item_sel: "div.group, div.list div.group",
            link_sel: "div.title a, a",
            title_sel: "div.title a",
            cover_sel: "img",
            details_title_sel: "h1.title, h1",
            details_desc_sel: "div.info",
            chapter_item_sel: "div.list div.element",
            chapter_link_sel: "div.title a, a",
            page_img_sel: "div#page img, img.open",
        },
        CmsEngine::Keyoapp => CmsProfile {
            popular_path: "/",
            search_path: "/series/?search={query}&page={page}",
            item_sel: "div.grid > div.group, div#searched_series_page button, div.gap-1 a[href*='/series/'], a[href*='/series/']",
            link_sel: "a",
            title_sel: "h3, span, a",
            cover_sel: "img",
            details_title_sel: "h1",
            details_desc_sel: "div#expand_content, p",
            chapter_item_sel: "div#chapters a, a[href*='/chapter']",
            chapter_link_sel: "a",
            page_img_sel: "div#pages img, div.mx-auto img, main img, img[src*='/uploads/'], img[data-src]",
        },
        CmsEngine::Mmrcms => CmsProfile {
            popular_path: "/filterList?page={page}&sortBy=views&asc=false",
            search_path: "/search?query={query}",
            item_sel: "div.media, div.manga-item",
            link_sel: "h5.media-heading a, a",
            title_sel: "h5.media-heading a, a",
            cover_sel: "img",
            details_title_sel: "h2.widget-title, h1",
            details_desc_sel: "div.well p",
            chapter_item_sel: "ul.chapters li",
            chapter_link_sel: "a",
            page_img_sel: "div#all img.img-responsive, div#all img",
        },
        CmsEngine::MangaBox => CmsProfile {
            popular_path: "/manga-list/hot-manga?page={page}",
            search_path: "/search/story/{query}?page={page}",
            item_sel: "div.list-truyen-item-wrap, div.content-genres-item, div.panel-story-list div.story-item",
            link_sel: "h3 a, a.genres-item-name, a.item-img",
            title_sel: "h3 a, a.genres-item-name",
            cover_sel: "img",
            details_title_sel: "div.story-info-right h1, ul.manga-info-text h1, h1",
            details_desc_sel: "div#panel-story-info-description, div#noidungm",
            chapter_item_sel: "ul.row-content-chapter li, div.chapter-list div.row",
            chapter_link_sel: "a",
            page_img_sel: "div.container-chapter-reader img, div.vung-doc img",
        },
        CmsEngine::FmReader => CmsProfile {
            popular_path: "/manga-list.html?listType=pagination&page={page}&sort=views&sort_type=DESC",
            search_path: "/manga-list.html?name={query}&page={page}",
            item_sel: "div.thumb-item-flow, div.media",
            link_sel: "div.series-title a, a",
            title_sel: "div.series-title a",
            cover_sel: "div.img-in-ratio, img",
            details_title_sel: "ul.manga-info h3, h1",
            details_desc_sel: "div.summary-content p",
            chapter_item_sel: "ul.list-chapters a, table.table tr a",
            chapter_link_sel: "a",
            page_img_sel: "img.chapter-img, div.chapter-content img",
        },
        CmsEngine::PizzaReader => CmsProfile {
            popular_path: "/comics?page={page}",
            search_path: "/search/{query}",
            item_sel: "div.card, div.comic-item",
            link_sel: "a",
            title_sel: "h5, h4, .card-title",
            cover_sel: "img",
            details_title_sel: "h1",
            details_desc_sel: "p.description, div.description",
            chapter_item_sel: "div.chapter-list a, ul.chapters li a",
            chapter_link_sel: "a",
            page_img_sel: "div.reader img, main img",
        },
        CmsEngine::Liliana | CmsEngine::ZManga | CmsEngine::Manga18 => CmsProfile {
            popular_path: "/?page={page}",
            search_path: "/?s={query}&page={page}",
            item_sel: "div.manga-item, div.thumb, div.bsx, div.page-item-detail, article.post, div.gallery, div.item",
            link_sel: "a",
            title_sel: "h3, h2, .tt, .title, a",
            cover_sel: "img",
            details_title_sel: "h1",
            details_desc_sel: "div.description, div.summary__content, p",
            chapter_item_sel: "ul.chapters li, li.wp-manga-chapter, div#chapterlist li, ul.list-chapter li, a[href*='chapter']",
            chapter_link_sel: "a",
            page_img_sel: "div.reading-content img, div#readerarea img, div.chapter-content img, main img",
        },
        CmsEngine::OneManga => CmsProfile {
            popular_path: "/",
            search_path: "/?s={query}",
            item_sel: "ul.elementor-nav-menu li, div.elementor-widget-container article, div.elementor-post",
            link_sel: "a",
            title_sel: "a, h3",
            cover_sel: "img",
            details_title_sel: "h1",
            details_desc_sel: "div.elementor-widget-text-editor p, p",
            chapter_item_sel: "ul li a, div.elementor-widget-text-editor a[href*='chap']",
            chapter_link_sel: "a",
            page_img_sel: "div.elementor-widget-container img, main img",
        },
        CmsEngine::GalleryAdults => CmsProfile {
            popular_path: "/?page={page}",
            search_path: "/search/?q={query}&page={page}",
            item_sel: "div.gallery, div.thumb, div.preview_item, article.gallery-item, div.index-container div.gallery",
            link_sel: "a.cover, a",
            title_sel: "div.caption, h2, h3, a",
            cover_sel: "img",
            details_title_sel: "h1, h2",
            details_desc_sel: "div#info, p",
            chapter_item_sel: "div#info, div#thumbnail-container",
            chapter_link_sel: "a",
            page_img_sel: "div#thumbnail-container img, div.thumbs img, div.preview_thumb img, div#append_thumbs img, div.g_th img, div.gallery_content img, div.pages img, main img",
        },
        CmsEngine::Madtheme => CmsProfile {
            popular_path: "/?page={page}",
            search_path: "/search?q={query}&page={page}",
            item_sel: "div.book-item, div.manga-item",
            link_sel: "div.title a, a",
            title_sel: "div.title h3 a, div.title a, h3 a",
            cover_sel: "img",
            details_title_sel: "div.name h1, h1",
            details_desc_sel: "div.section-body p, p.content",
            chapter_item_sel: "ul.chapter-list li",
            chapter_link_sel: "a",
            page_img_sel: "div.chapter-image img, div#chapter-images img, main img",
        },
        CmsEngine::Hotcomics => CmsProfile {
            popular_path: "/?page={page}",
            search_path: "/?s={query}",
            item_sel: "div.manga-item, div.item, li.item, article",
            link_sel: "a",
            title_sel: "h3, h2, .title, a",
            cover_sel: "img",
            details_title_sel: "h1",
            details_desc_sel: "div.desc, p",
            chapter_item_sel: "ul.chapter-list li, ul.chapters li, a[href*='chapter']",
            chapter_link_sel: "a",
            page_img_sel: "div.viewer img, div.reader img, main img",
        },
        CmsEngine::AnimeBootstrap | CmsEngine::Scan | CmsEngine::Natsu | CmsEngine::Batoto | CmsEngine::Gattsu | CmsEngine::MangaWorld => CmsProfile {
            popular_path: "/?page={page}",
            search_path: "/?s={query}&page={page}",
            item_sel: "div.product__item, div.item, div.manga-item, div.comics-grid > div, article, div.entry",
            link_sel: "a",
            title_sel: "h5 a, h3 a, h2 a, .title, a",
            cover_sel: "img",
            details_title_sel: "h1, h2",
            details_desc_sel: "div.anime__details__text p, div.desc, p",
            chapter_item_sel: "ul.chapters li, div.chapters a, ul.list-chapter li, a[href*='chapter']",
            chapter_link_sel: "a",
            page_img_sel: "div.reading-content img, div#readerarea img, div.page-chapter img, main img",
        },
        // MangaReader family (mangakakalot / mangahub / mangapanda / mangahere clones)
        CmsEngine::MangaHub | CmsEngine::MangaCatalog => CmsProfile {
            popular_path: "/popular/page/{page}",
            search_path: "/search?q={query}",
            item_sel: "div.media-manga, div.list-item, div.manga-item",
            link_sel: "h4.media-heading a, div.media-left a, a",
            title_sel: "h4.media-heading a, div.media-left img, a",
            cover_sel: "div.media-left img, img",
            details_title_sel: "h1",
            details_desc_sel: "p._3Czbn, div.ZyMp7, p",
            chapter_item_sel: "a[href*='/chapter/'], a[href*='/chap/']",
            chapter_link_sel: "a",
            page_img_sel: "img[src*='/chapter'], img[src*='mghcdn'], img[src*='/chapters/'], div.reader img, div.reading-content img",
        },
        CmsEngine::ComiciViewer | CmsEngine::GigaViewer | CmsEngine::McCms | CmsEngine::Grouple | CmsEngine::SinMh => CmsProfile {
            popular_path: "/?page={page}",
            search_path: "/search?q={query}",
            item_sel: "div.tile, div.series-item, li.series-list-item, div.media, div.manga-item, div.book-item, article",
            link_sel: "a",
            title_sel: "h3, h4, h2, .title, .name, a",
            cover_sel: "img",
            details_title_sel: "h1, h2",
            details_desc_sel: "div.description, div.summary, p",
            chapter_item_sel: "ul.chapters li, ul.chapter-list li, div.chapters a, a[href*='chapter'], a[href*='episode']",
            chapter_link_sel: "a",
            page_img_sel: "div.reader img, div.chapter-content img, main img",
        },
        _ => CmsProfile {
            popular_path: "/?page={page}",
            search_path: "/?s={query}&page={page}",
            item_sel: "article, div.item, div.card",
            link_sel: "a",
            title_sel: "h2, h3, a",
            cover_sel: "img",
            details_title_sel: "h1",
            details_desc_sel: "p",
            chapter_item_sel: "ul li a, div.chapters a",
            chapter_link_sel: "a",
            page_img_sel: "main img, div.reader img",
        },
    }
}

pub async fn popular(
    http: &HttpClient,
    cfg: &SourceConfig,
    engine: CmsEngine,
    page: u32,
) -> Result<Vec<Manga>> {
    let p = profile(engine);
    let base = cfg.base_url.trim_end_matches('/');
    let url = if let Some(tmpl) = &cfg.selectors.popular_url {
        tmpl.replace("{base_url}", base)
            .replace("{page}", &page.to_string())
    } else {
        format!("{base}{}", p.popular_path.replace("{page}", &page.to_string()))
    };
    let mut first_err = None;
    let mut fetched_ok = false;
    let mut items = Vec::new();
    match http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await {
        Ok(html) => {
            fetched_ok = true;
            items = parse_listing(&html, cfg, &p);
            if items.is_empty() {
                let doc = parse_html(&html);
                items = collect_manga_cards(&doc, &cfg.base_url, &url, &cfg.image_attrs)
                    .into_iter()
                    .map(|(u, title, cover_url)| Manga {
                        id: u.clone(),
                        title,
                        url: u,
                        cover_url,
                        author: None,
                        description: None,
                        genres: vec![],
                        status: None,
                    })
                    .collect();
            }
        }
        Err(e) => first_err = Some(e),
    }
    if items.is_empty() && page == 1 && cfg.selectors.popular_url.is_none() && p.popular_path != "/" {
        let fb = format!("{base}/");
        if let Ok(fb_html) = http.get_text(&fb, &cfg.headers, Some(&cfg.base_url)).await {
            items = parse_listing(&fb_html, cfg, &p);
        }
    }
    if items.is_empty() && page == 1 {
        if let Ok(home_html) = http.get_text(&cfg.base_url, &cfg.headers, Some(&cfg.base_url)).await {
            let doc = parse_html(&home_html);
            items = collect_manga_cards(&doc, &cfg.base_url, &cfg.base_url, &cfg.image_attrs)
                .into_iter()
                .map(|(u, title, cover_url)| Manga {
                    id: u.clone(),
                    title,
                    url: u,
                    cover_url,
                    author: None,
                    description: None,
                    genres: vec![],
                    status: None,
                })
                .collect();
        }
    }
    if items.is_empty() {
        if page > 1 && fetched_ok {
            return Ok(Vec::new());
        }
        if let Some(e) = first_err {
            return Err(e);
        }
        return Err(SourceError::ParseMismatch(format!(
            "{engine:?} popular returned 0 items at {url}"
        )));
    }
    Ok(items)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    engine: CmsEngine,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    // MangaCatalog sites have no server-side search endpoint (Mihon filters popular client-side).
    if matches!(engine, CmsEngine::MangaCatalog) {
        let all = popular(http, cfg, engine, 1).await?;
        let q = query.trim().to_ascii_lowercase();
        if q.is_empty() {
            return Ok(all);
        }
        let filtered: Vec<Manga> = all
            .iter()
            .filter(|m| m.title.to_ascii_lowercase().contains(&q))
            .cloned()
            .collect();
        return Ok(if filtered.is_empty() { all } else { filtered });
    }
    let p = profile(engine);
    let base = cfg.base_url.trim_end_matches('/');
    let encoded: String = if matches!(engine, CmsEngine::MangaBox) && cfg.selectors.search_url.is_none() {
        query
            .trim()
            .split_whitespace()
            .collect::<Vec<_>>()
            .join("_")
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect()
    } else {
        url::form_urlencoded::byte_serialize(query.as_bytes()).collect()
    };
    let encoded_q: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = if let Some(tmpl) = &cfg.selectors.search_url {
        tmpl.replace("{base_url}", base)
            .replace("{query}", &encoded)
            .replace("{page}", &page.to_string())
    } else {
        format!(
            "{base}{}",
            p.search_path
                .replace("{query}", &encoded)
                .replace("{page}", &page.to_string())
        )
    };
    let parse_search_html = |html: &str, page_url: &str| -> Vec<Manga> {
        let mut items = parse_listing(html, cfg, &p);
        if items.is_empty() {
            let doc = parse_html(html);
            items = collect_manga_cards(&doc, &cfg.base_url, page_url, &cfg.image_attrs)
                .into_iter()
                .map(|(u, title, cover_url)| Manga {
                    id: u.clone(),
                    title,
                    url: u,
                    cover_url,
                    author: None,
                    description: None,
                    genres: vec![],
                    status: None,
                })
                .collect();
        }
        items
    };
    match http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await {
        Ok(h) => {
            let items = parse_listing(&h, cfg, &p);
            if !items.is_empty() {
                return Ok(items);
            }
            if !query.trim().is_empty() {
                let q_url = format!("{base}/search?q={encoded_q}&page={page}");
                if let Ok(q_html) = http.get_text(&q_url, &cfg.headers, Some(&cfg.base_url)).await {
                    let q_items = parse_search_html(&q_html, &q_url);
                    if !q_items.is_empty() {
                        return Ok(q_items);
                    }
                }
            }
            Ok(parse_search_html(&h, &url))
        }
        Err(SourceError::HttpStatus { status: 403 | 404, .. }) => {
            let q_url = format!("{base}/search?q={encoded_q}&page={page}");
            if let Ok(q_html) = http.get_text(&q_url, &cfg.headers, Some(&cfg.base_url)).await {
                let q_items = parse_search_html(&q_html, &q_url);
                if !q_items.is_empty() || page > 1 {
                    return Ok(q_items);
                }
            }
            let wp_url = if page > 1 {
                format!("{base}/?s={encoded_q}&page={page}")
            } else {
                format!("{base}/?s={encoded_q}")
            };
            if let Ok(wp_html) = http.get_text(&wp_url, &cfg.headers, Some(&cfg.base_url)).await {
                let wp_items = parse_search_html(&wp_html, &wp_url);
                if !wp_items.is_empty() || page > 1 {
                    return Ok(wp_items);
                }
            }
            let all = popular(http, cfg, engine, 1).await?;
            let q = query.trim().to_ascii_lowercase();
            let filtered: Vec<Manga> = all
                .iter()
                .filter(|m| q.is_empty() || m.title.to_ascii_lowercase().contains(&q))
                .cloned()
                .collect();
            Ok(filtered)
        }
        Err(e) => Err(e),
    }
}

fn parse_listing(html: &str, cfg: &SourceConfig, p: &CmsProfile) -> Vec<Manga> {
    let doc = parse_html(html);
    let item_sel = cfg.selectors.popular_item.as_deref().unwrap_or(p.item_sel);
    let link_sel = cfg.selectors.popular_link.as_deref().unwrap_or(p.link_sel);
    let title_sel = cfg.selectors.popular_title.as_deref().unwrap_or(p.title_sel);
    let cover_sel = cfg.selectors.popular_cover.as_deref().unwrap_or(p.cover_sel);

    let mut out = Vec::new();
    for el in select(&doc, item_sel) {
        let href = el
            .value()
            .attr("href")
            .map(|s| s.to_string())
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
                    .filter(|u| !crate::html::is_junk_cover_image(u))
            })
            .or_else(|| {
                select_in(el, "img").into_iter().find_map(|img| {
                    extract_image_attr(img, &cfg.image_attrs, &cfg.base_url)
                        .filter(|u| !crate::html::is_junk_cover_image(u))
                })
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

pub async fn details(
    http: &HttpClient,
    cfg: &SourceConfig,
    engine: CmsEngine,
    url: &str,
) -> Result<Manga> {
    let p = profile(engine);
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let title = doc_first_text(
        &doc,
        cfg.selectors
            .details_title
            .as_deref()
            .unwrap_or(p.details_title_sel),
    )
    .or_else(|| meta_title(&doc))
    .ok_or_else(|| SourceError::ParseMismatch(format!("{engine:?} details title missing at {url}")))?;
    let description = doc_first_text(
        &doc,
        cfg.selectors
            .details_desc
            .as_deref()
            .unwrap_or(p.details_desc_sel),
    );
    let cover_url = meta_image(&doc, &cfg.base_url)
        .or_else(|| first_content_image(&doc, &cfg.base_url, &cfg.image_attrs));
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

pub async fn chapters(
    http: &HttpClient,
    cfg: &SourceConfig,
    engine: CmsEngine,
    url: &str,
) -> Result<Vec<Chapter>> {
    let p = profile(engine);
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    if engine == CmsEngine::MangaBox {
        let api_info = {
            let doc = parse_html(&html);
            select(&doc, "[data-api-url][data-chapter-url-template]")
                .into_iter()
                .next()
                .and_then(|container| {
                    let slug = container.value().attr("data-comic-slug").map(str::trim).filter(|s| !s.is_empty())?.to_string();
                    let api_tpl = container.value().attr("data-api-url").map(str::trim).filter(|s| !s.is_empty())?.to_string();
                    let ch_tpl = container.value().attr("data-chapter-url-template").unwrap_or("").to_string();
                    let raw_api = resolve_url(&cfg.base_url, &api_tpl.replace("__SLUG__", &slug))?;
                    let abs_api = if raw_api.contains("limit=") {
                        raw_api
                    } else if raw_api.contains('?') {
                        format!("{raw_api}&limit=-1")
                    } else {
                        format!("{raw_api}?limit=-1")
                    };
                    Some((slug, ch_tpl, abs_api))
                })
        };
        if let Some((slug, ch_tpl, abs_api)) = api_info {
            match http.get_json::<serde_json::Value>(&abs_api, &cfg.headers, Some(&cfg.base_url)).await {
                Ok(val) => {
                    if let Some(arr) = val.pointer("/data/chapters").and_then(|v| v.as_array()) {
                        let base = cfg.base_url.trim_end_matches('/');
                        let mut api_out = Vec::with_capacity(arr.len());
                        for o in arr {
                            let Some(ch_slug) = o.get("chapter_slug").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()) else {
                                continue;
                            };
                            let ch_url = if !ch_tpl.is_empty() {
                                let rel = ch_tpl
                                    .replace("__SLUG__", &slug)
                                    .replace("__MANGA__", &slug)
                                    .replace("__CHAPTER__", ch_slug);
                                resolve_url(base, &rel).unwrap_or_else(|| format!("{base}/manga/{slug}/{ch_slug}"))
                            } else {
                                format!("{base}/manga/{slug}/{ch_slug}")
                            };
                            let name = o.get("chapter_name").and_then(|v| v.as_str()).map(str::trim).filter(|s| !s.is_empty()).unwrap_or(ch_slug).to_string();
                            let number = o.get("chapter_num").and_then(|v| v.as_f64()).map(|n| n as f32).or_else(|| extract_chapter_number(&name));
                            let date_upload = o.get("updated_at").and_then(|v| v.as_str()).map(str::to_string);
                            api_out.push(Chapter {
                                id: ch_url.clone(),
                                number,
                                name,
                                url: ch_url,
                                date_upload,
                            });
                        }
                        if !api_out.is_empty() {
                            return Ok(api_out);
                        }
                    }
                }
                Err(err @ SourceError::HttpStatus { status, cloudflare, .. })
                    if cloudflare || status == 403 || status == 503 =>
                {
                    return Err(err);
                }
                Err(_) => {}
            }
        }
    }
    let doc = parse_html(&html);
    let item_sel = cfg
        .selectors
        .chapter_item
        .as_deref()
        .unwrap_or(p.chapter_item_sel);
    let link_sel = cfg
        .selectors
        .chapter_link
        .as_deref()
        .unwrap_or(p.chapter_link_sel);
    let mut out = Vec::new();
    for el in select(&doc, item_sel) {
        let href = el
            .value()
            .attr("href")
            .map(|s| s.to_string())
            .or_else(|| first_attr(el, link_sel, "href"));
        let Some(href) = href else { continue };
        let Some(ch_url) = resolve_url(&cfg.base_url, &href) else {
            continue;
        };
        let name = first_text(el, link_sel)
            .unwrap_or_else(|| el.text().collect::<String>().trim().to_string());
        if name.is_empty() {
            continue;
        }
        out.push(Chapter {
            id: ch_url.clone(),
            number: extract_chapter_number(&name),
            name,
            url: ch_url,
            date_upload: None,
        });
    }
    // MangaReader-style pages repeat each chapter link (latest + full list).
    let mut seen = std::collections::HashSet::new();
    out.retain(|c| seen.insert(c.url.clone()));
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
    if out.is_empty() && matches!(engine, CmsEngine::GalleryAdults) {
        out.push(Chapter {
            id: url.to_string(),
            name: "Gallery".to_string(),
            url: url.to_string(),
            number: Some(1.0),
            date_upload: None,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "{engine:?} chapters returned 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(
    http: &HttpClient,
    cfg: &SourceConfig,
    engine: CmsEngine,
    url: &str,
) -> Result<Vec<Page>> {
    let p = profile(engine);
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let img_sel = cfg.selectors.page_img.as_deref().unwrap_or(p.page_img_sel);
    let root_referer = format!("{}/", cfg.base_url.trim_end_matches('/'));
    // Some image CDNs (2xstorage, mghcdn) only accept the site root as Referer.
    let referer_for = |image_url: &str| {
        let lower = image_url.to_ascii_lowercase();
        if lower.contains("2xstorage.") || lower.contains("mghcdn.") {
            Some(root_referer.clone())
        } else {
            Some(url.to_string())
        }
    };
    let mut pages: Vec<Page> = select(&doc, img_sel)
        .into_iter()
        .filter_map(|img| extract_image_attr(img, &cfg.image_attrs, &cfg.base_url))
        .enumerate()
        .map(|(idx, image_url)| Page {
            referer: referer_for(&image_url),
            index: idx,
            image_url,
            headers: Default::default(),
        })
        .collect();
    if pages.is_empty() {
        pages = collect_page_images(&doc, &html, &cfg.base_url, &cfg.image_attrs)
            .into_iter()
            .enumerate()
            .map(|(idx, image_url)| Page {
                referer: referer_for(&image_url),
                index: idx,
                image_url,
                headers: Default::default(),
            })
            .collect();
    }
    if pages.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "{engine:?} pages returned 0 images at {url}"
        )));
    }
    Ok(pages)
}
