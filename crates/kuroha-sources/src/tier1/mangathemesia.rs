use crate::error::{Result, SourceError};
use crate::html::{
    collect_chapter_links, collect_manga_cards, collect_page_images, doc_first_text,
    extract_chapter_number, extract_image_attr, first_attr, first_text, is_junk_cover_image,
    looks_like_chapter_url, meta_description, meta_image, meta_title, parse_html, resolve_url,
    select, select_in, unpack_packer_scripts,
};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use regex::Regex;

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let url = if let Some(tmpl) = &cfg.selectors.popular_url {
        tmpl.replace("{base_url}", base(cfg))
            .replace("{base}", base(cfg))
            .replace("{page}", &page.to_string())
    } else {
        format!("{}/manga/?page={page}&order=popular", base(cfg))
    };
    let mut cf_err: Option<SourceError> = None;
    let mut items = match http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await {
        Ok(html) => parse_listing(&html, cfg),
        Err(e) if page == 1 => {
            if matches!(e, SourceError::HttpStatus { status: 404 | 410 | 400 | 403, .. }) {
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
        for fb in [
            format!("{}/manga/?page={page}&order=popular", base(cfg)),
            format!("{}/series/?page={page}&order=popular", base(cfg)),
            format!("{}/komik/?page={page}&order=popular", base(cfg)),
            format!("{}/comics/?page={page}&order=popular", base(cfg)),
            format!("{}/", base(cfg)),
        ] {
            if fb == url {
                continue;
            }
            if let Ok(fb_html) = http.get_text(&fb, &cfg.headers, Some(&cfg.base_url)).await {
                items = parse_listing(&fb_html, cfg);
                if !items.is_empty() {
                    break;
                }
            }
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
        if let Some(e) = cf_err {
            return Err(e);
        }
        return Err(SourceError::ParseMismatch(format!(
            "MangaThemesia popular returned 0 items at {url}"
        )));
    }
    Ok(items)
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
        format!("{}/page/{page}/?s={encoded}", base(cfg))
    } else {
        format!("{}/?s={encoded}", base(cfg))
    };
    let html = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    Ok(parse_listing(&html, cfg))
}

fn parse_listing(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = parse_html(html);
    let item_sel = cfg
        .selectors
        .popular_item
        .as_deref()
        .unwrap_or("div.bs div.bsx, div.utao div.uta, div.animepost, article.bs");
    let link_sel = cfg.selectors.popular_link.as_deref().unwrap_or("a");
    let title_sel = cfg
        .selectors
        .popular_title
        .as_deref()
        .unwrap_or("div.tt, div.luf h4, a");
    let cover_sel = cfg
        .selectors
        .popular_cover
        .as_deref()
        .unwrap_or("img.ts-post-image, img");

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
            .unwrap_or("h1.entry-title, .infox h1"),
    )
    .or_else(|| meta_title(&doc))
    .ok_or_else(|| {
        SourceError::ParseMismatch(format!("MangaThemesia details title missing at {url}"))
    })?;
    let description = doc_first_text(
        &doc,
        cfg.selectors
            .details_desc
            .as_deref()
            .unwrap_or("div.entry-content[itemprop=description], div.wd-full p"),
    )
    .or_else(|| meta_description(&doc));
    let cover_url = select(
        &doc,
        cfg.selectors
            .details_cover
            .as_deref()
            .unwrap_or("div.thumb img"),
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
            .unwrap_or("span.mgen a, div.wd-full span.mgen a"),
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
        author: None,
        description,
        genres,
        status: None,
    })
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;
    let doc = parse_html(&html);
    let item_sel = cfg
        .selectors
        .chapter_item
        .as_deref()
        .unwrap_or("div#chapterlist li, ul.clstyle li, ul#chapter_list li, div.eps_lst li, div.list-chapter li, div.bxcl li, div.eplister li, ul.eplister li, div.cl li");
    let link_sel = cfg.selectors.chapter_link.as_deref().unwrap_or("a");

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
        let Some(ch_url) = resolve_url(&cfg.base_url, &href) else {
            continue;
        };
        let name = first_text(el, "span.chapternum")
            .or_else(|| first_text(el, link_sel))
            .unwrap_or_else(|| ch_url.clone());
        let number = extract_chapter_number(&name);
        let date_upload = first_text(el, "span.chapterdate");
        out.push(Chapter {
            id: ch_url.clone(),
            name,
            url: ch_url,
            number,
            date_upload,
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
        return Err(SourceError::ParseMismatch(format!(
            "MangaThemesia chapters returned 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let html = http.get_text(url, &cfg.headers, Some(&cfg.base_url)).await?;

    // Primary: ts_reader.run({...}) embedded JSON (raw HTML or Dean Edwards packed script)
    let unpacked;
    let search_bufs: [&str; 2] = if html.contains("ts_reader.run") {
        [&html, ""]
    } else {
        unpacked = unpack_packer_scripts(&html);
        [&html, &unpacked]
    };
    if let Ok(re) = Regex::new(r"(?s)ts_reader\.run\(\s*(\{.*?\})\s*\);?") {
        for buf in search_bufs {
            if buf.is_empty() {
                continue;
            }
            if let Some(cap) = re.captures(buf) {
                if let Ok(json) = serde_json::from_str::<serde_json::Value>(&cap[1]) {
                    if let Some(sources) = json.get("sources").and_then(|s| s.as_array()) {
                        for src in sources {
                            if let Some(imgs) = src.get("images").and_then(|i| i.as_array()) {
                                let mut pages = Vec::new();
                                for val in imgs.iter() {
                                    if let Some(s) = val.as_str() {
                                        if let Some(resolved) = resolve_url(&cfg.base_url, s) {
                                            let low = resolved.to_ascii_lowercase();
                                            if low.ends_with(".svg") || low.contains("readerarea.svg") || is_junk_cover_image(&resolved) {
                                                continue;
                                            }
                                            pages.push(Page {
                                                index: pages.len(),
                                                image_url: resolved,
                                                referer: Some(url.to_string()),
                                                headers: Default::default(),
                                            });
                                        }
                                    }
                                }
                                if !pages.is_empty() {
                                    return Ok(pages);
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // ReaderBlob.start({"k":"...","iv":"...","c":"..."}) AES-GCM encrypted pages (LectorHentai, MangaTV, etc.)
    if let Ok(re) = regex::Regex::new(r"(?s)ReaderBlob\.start\(\s*(\{.*?\})\s*\)") {
        for buf in search_bufs {
            if buf.is_empty() {
                continue;
            }
            if let Some(cap) = re.captures(buf) {
                if let Ok(blob) = serde_json::from_str::<serde_json::Value>(&cap[1]) {
                    if let (Some(k_b64), Some(iv_b64), Some(c_b64)) = (
                        blob.get("k").and_then(|v| v.as_str()),
                        blob.get("iv").and_then(|v| v.as_str()),
                        blob.get("c").and_then(|v| v.as_str()),
                    ) {
                        use aes_gcm::{aead::Aead, Aes128Gcm, Aes256Gcm, KeyInit, Nonce};
                        use base64::{engine::general_purpose::STANDARD, Engine as _};
                        if let (Ok(k), Ok(iv), Ok(c)) = (
                            STANDARD.decode(k_b64.trim()),
                            STANDARD.decode(iv_b64.trim()),
                            STANDARD.decode(c_b64.trim()),
                        ) {
                            let plain = if k.len() == 32 && iv.len() == 12 {
                                Aes256Gcm::new_from_slice(&k)
                                    .ok()
                                    .and_then(|cipher| cipher.decrypt(Nonce::from_slice(&iv), c.as_ref()).ok())
                            } else if k.len() == 16 && iv.len() == 12 {
                                Aes128Gcm::new_from_slice(&k)
                                    .ok()
                                    .and_then(|cipher| cipher.decrypt(Nonce::from_slice(&iv), c.as_ref()).ok())
                            } else {
                                None
                            };
                            if let Some(bytes) = plain {
                                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                                    let arr = v.get("p").or_else(|| v.get("images")).and_then(|a| a.as_array());
                                    if let Some(imgs) = arr {
                                        let pages: Vec<Page> = imgs
                                            .iter()
                                            .filter_map(|x| x.as_str())
                                            .filter_map(|s| resolve_url(&cfg.base_url, s))
                                            .filter(|u| {
                                                let low = u.to_ascii_lowercase();
                                                !low.ends_with(".svg")
                                                    && !low.contains("readerarea.svg")
                                                    && !is_junk_cover_image(u)
                                            })
                                            .enumerate()
                                            .map(|(idx, image_url)| Page {
                                                index: idx,
                                                image_url,
                                                referer: Some(url.to_string()),
                                                headers: Default::default(),
                                            })
                                            .collect();
                                        if !pages.is_empty() {
                                            return Ok(pages);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Fallback: DOM images inside #readerarea
    let doc = parse_html(&html);
    let img_sel = cfg
        .selectors
        .page_img
        .as_deref()
        .unwrap_or("div#readerarea img, div#readerarea p img, div.reader-area img");
    let mut pages: Vec<Page> = select(&doc, img_sel)
        .into_iter()
        .filter_map(|img| extract_image_attr(img, &cfg.image_attrs, &cfg.base_url))
        .filter(|u| {
            let low = u.to_ascii_lowercase();
            !low.ends_with(".svg") && !low.contains("readerarea.svg") && !is_junk_cover_image(u)
        })
        .enumerate()
        .map(|(idx, image_url)| Page {
            index: idx,
            image_url,
            referer: Some(url.to_string()),
            headers: Default::default(),
        })
        .collect();
    if pages.is_empty() {
        pages = collect_page_images(&doc, &html, &cfg.base_url, &cfg.image_attrs)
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
    if pages.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaThemesia pages returned 0 images at {url}"
        )));
    }
    Ok(pages)
}
