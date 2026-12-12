use crate::error::{Result, SourceError};
use crate::html::{
    clean_text, collect_chapter_links, collect_manga_cards, collect_page_images,
    extract_chapter_number, extract_image_attr, first_content_image, is_junk_cover_image,
    meta_image, parse_html, resolve_url, select, select_in,
};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};
use aes::cipher::{block_padding::{Pkcs7, ZeroPadding}, BlockDecryptMut, KeyIvInit};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use md5::{Digest as _, Md5};
use rquickjs::{Context, Function, Runtime};
use scraper::ElementRef;
use sha2::Sha256;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;
type Aes256CbcDec = cbc::Decryptor<aes::Aes256>;

fn script(cfg: &SourceConfig) -> Result<&str> {
    cfg.script
        .as_deref()
        .ok_or_else(|| SourceError::Config(format!("missing QuickJS script for {}", cfg.id)))
}

struct JsCallMeta {
    discovered_covers: HashMap<String, String>,
    fetched_html: Vec<(String, String)>,
}

async fn run_js_call(
    http: &HttpClient,
    cfg: &SourceConfig,
    fn_name: &str,
    arg_json: &str,
) -> Result<(String, JsCallMeta)> {
    let code = script(cfg)?.to_string();
    let http_client = http.clone();
    let default_headers = cfg.headers.clone();
    let default_base = cfg.base_url.clone();
    let image_attrs = cfg.image_attrs.clone();
    let cfg_lang = cfg.lang.clone();
    let cfg_name = cfg.name.clone();
    let fn_name_owned = fn_name.to_string();
    let arg_owned = arg_json.to_string();
    let source_id = cfg.id.clone();

    let outer_handle = tokio::runtime::Handle::current();
    let discovered_covers: Arc<Mutex<HashMap<String, String>>> = Arc::new(Mutex::new(HashMap::new()));
    let fetched_html: Arc<Mutex<Vec<(String, String)>>> = Arc::new(Mutex::new(Vec::new()));
    let covers_ret = Arc::clone(&discovered_covers);
    let html_ret = Arc::clone(&fetched_html);

    let out = tokio::task::spawn_blocking(move || {
        let rt = Runtime::new()
            .map_err(|e| SourceError::QuickJs(format!("QuickJS Runtime init failed: {e}")))?;
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(11);
        rt.set_interrupt_handler(Some(Box::new(move || std::time::Instant::now() > deadline)));
        let ctx = Context::full(&rt)
            .map_err(|e| SourceError::QuickJs(format!("QuickJS Context init failed: {e}")))?;

        let res: std::result::Result<String, String> = ctx.with(|ctx| {
            let fmt_err = |e: rquickjs::Error| -> String {
                if e.is_exception() {
                    let val = ctx.catch();
                    if let Some(exc) = val.as_exception() {
                        let msg = exc.message().unwrap_or_default();
                        let stk = exc.stack().unwrap_or_default();
                        let first_stk = stk.lines().next().unwrap_or("");
                        if first_stk.is_empty() {
                            return msg;
                        }
                        return format!("{msg} ({first_stk})");
                    }
                    if let Ok(s) = val.get::<String>() {
                        return s;
                    }
                }
                e.to_string()
            };
            let globals = ctx.globals();
            let init_res: rquickjs::Result<String> = (|| {
                globals.set("__base_url", default_base.trim_end_matches('/').to_string())?;
            globals.set("__lang", cfg_lang.clone())?;
            globals.set("__name", cfg_name.clone())?;

            // Host function: __http_get(url, referer) -> string
            let hc = http_client.clone();
            let hdrs = default_headers.clone();
            let base = default_base.clone();
            let h = outer_handle.clone();
            let html_cap = Arc::clone(&fetched_html);
            globals.set(
                "__http_get",
                Function::new(
                    ctx.clone(),
                    move |url: String, referer: Option<String>| -> rquickjs::Result<String> {
                        let hc = hc.clone();
                        let hdrs = hdrs.clone();
                        let ref_url = referer.unwrap_or_else(|| base.clone());
                        let u_clone = url.clone();
                        let body = h
                            .block_on(async move { hc.get_text(&url, &hdrs, Some(&ref_url)).await })
                            .map_err(|e| {
                                rquickjs::Error::new_from_js_message("host", "string", e.to_string())
                            })?;
                        if body.as_bytes().iter().take(256).any(|&b| b == b'<') {
                            if let Ok(mut guard) = html_cap.lock() {
                                if guard.len() < 4 {
                                    guard.push((u_clone, body.clone()));
                                }
                            }
                        }
                        Ok(body)
                    },
                )?,
            )?;

            // Host function: __http_get_headers(url, headers_json, referer) -> string
            let hc = http_client.clone();
            let hdrs = default_headers.clone();
            let base = default_base.clone();
            let h = outer_handle.clone();
            let html_cap = Arc::clone(&fetched_html);
            globals.set(
                "__http_get_headers",
                Function::new(
                    ctx.clone(),
                    move |url: String, headers_json: Option<String>, referer: Option<String>| -> rquickjs::Result<String> {
                        let hc = hc.clone();
                        let mut merged = hdrs.clone();
                        if let Some(hj) = headers_json {
                            if let Ok(extra) = serde_json::from_str::<HashMap<String, String>>(&hj) {
                                merged.extend(extra);
                            }
                        }
                        let ref_url = referer.unwrap_or_else(|| base.clone());
                        let u_clone = url.clone();
                        let body = h
                            .block_on(async move { hc.get_text(&url, &merged, Some(&ref_url)).await })
                            .map_err(|e| {
                                rquickjs::Error::new_from_js_message("host", "string", e.to_string())
                            })?;
                        if body.as_bytes().iter().take(256).any(|&b| b == b'<') {
                            if let Ok(mut guard) = html_cap.lock() {
                                if guard.len() < 4 {
                                    guard.push((u_clone, body.clone()));
                                }
                            }
                        }
                        Ok(body)
                    },
                )?,
            )?;

            // Host function: __http_post(url, body, headers_json, referer) -> string
            let hc = http_client.clone();
            let hdrs = default_headers.clone();
            let base = default_base.clone();
            let h = outer_handle.clone();
            globals.set(
                "__http_post",
                Function::new(
                    ctx.clone(),
                    move |url: String, body: String, headers_json: Option<String>, referer: Option<String>| -> rquickjs::Result<String> {
                        let hc = hc.clone();
                        let mut merged = hdrs.clone();
                        if let Some(hj) = headers_json {
                            if let Ok(extra) = serde_json::from_str::<HashMap<String, String>>(&hj) {
                                merged.extend(extra);
                            }
                        }
                        let ref_url = referer.unwrap_or_else(|| base.clone());
                        h.block_on(async move { hc.post_json_text(&url, &body, &merged, Some(&ref_url)).await })
                            .map_err(|e| {
                                rquickjs::Error::new_from_js_message("host", "string", e.to_string())
                            })
                    },
                )?,
            )?;

            // Host function: __http_post_form(url, form_json, headers_json, referer) -> string
            let hc = http_client.clone();
            let hdrs = default_headers.clone();
            let base = default_base.clone();
            let h = outer_handle.clone();
            globals.set(
                "__http_post_form",
                Function::new(
                    ctx.clone(),
                    move |url: String, form_json: String, headers_json: Option<String>, referer: Option<String>| -> rquickjs::Result<String> {
                        let hc = hc.clone();
                        let mut merged = hdrs.clone();
                        if let Some(hj) = headers_json {
                            if let Ok(extra) = serde_json::from_str::<HashMap<String, String>>(&hj) {
                                merged.extend(extra);
                            }
                        }
                        let form: HashMap<String, String> = serde_json::from_str(&form_json).unwrap_or_default();
                        let ref_url = referer.unwrap_or_else(|| base.clone());
                        h.block_on(async move {
                            let pairs: Vec<(&str, &str)> = form
                                .iter()
                                .map(|(k, v)| (k.as_str(), v.as_str()))
                                .collect();
                            hc.post_form_text(&url, &pairs, &merged, Some(&ref_url)).await
                        })
                            .map_err(|e| {
                                rquickjs::Error::new_from_js_message("host", "string", e.to_string())
                            })
                    },
                )?,
            )?;

            // Host function: __collect_manga_links(html, base_url, page_url) -> JSON array of { url, title, cover_url }
            let covers_cap = Arc::clone(&discovered_covers);
            let img_attrs = image_attrs.clone();
            globals.set(
                "__collect_manga_links",
                Function::new(ctx.clone(), move |html: String, base_url: String, page_url: String| -> rquickjs::Result<String> {
                    let doc = parse_html(&html);
                    let cards = collect_manga_cards(&doc, &base_url, &page_url, &img_attrs);
                    if let Ok(mut guard) = covers_cap.lock() {
                        for (url, _, cov) in &cards {
                            if let Some(c) = cov {
                                guard.insert(url.trim_end_matches('/').to_string(), c.clone());
                            }
                        }
                    }
                    let items: Vec<serde_json::Value> = cards
                        .into_iter()
                        .map(|(url, title, cover_url)| serde_json::json!({ "url": url, "title": title, "cover_url": cover_url }))
                        .collect();
                    Ok(serde_json::to_string(&items).unwrap_or_else(|_| "[]".into()))
                })?,
            )?;

            // Host function: __collect_chapter_links(html, base_url, page_url) -> JSON array of { url, name }
            globals.set(
                "__collect_chapter_links",
                Function::new(ctx.clone(), |html: String, base_url: String, page_url: String| -> rquickjs::Result<String> {
                    let doc = parse_html(&html);
                    let items: Vec<serde_json::Value> = collect_chapter_links(&doc, &base_url, &page_url)
                        .into_iter()
                        .map(|(url, name)| serde_json::json!({ "url": url, "name": name }))
                        .collect();
                    Ok(serde_json::to_string(&items).unwrap_or_else(|_| "[]".into()))
                })?,
            )?;

            // Host function: __collect_page_images(html, base_url) -> JSON array of strings
            globals.set(
                "__collect_page_images",
                Function::new(ctx.clone(), |html: String, base_url: String| -> rquickjs::Result<String> {
                    let doc = parse_html(&html);
                    let imgs = collect_page_images(&doc, &html, &base_url, &[]);
                    Ok(serde_json::to_string(&imgs).unwrap_or_else(|_| "[]".into()))
                })?,
            )?;

            // Host function: __html_select(html, css) -> JSON array of { text, attrs }
            globals.set(
                "__html_select",
                Function::new(ctx.clone(), |html: String, css: String| -> rquickjs::Result<String> {
                    let doc = parse_html(&html);
                    let els = select(&doc, &css);
                    let items: Vec<serde_json::Value> = els
                        .into_iter()
                        .map(|el| {
                            let text = el.text().collect::<Vec<_>>().join(" ").trim().to_string();
                            let mut attrs = HashMap::new();
                            for (k, v) in el.value().attrs() {
                                attrs.insert(k.to_string(), v.to_string());
                            }
                            serde_json::json!({ "text": text, "attrs": attrs })
                        })
                        .collect();
                    Ok(serde_json::to_string(&items).unwrap_or_else(|_| "[]".into()))
                })?,
            )?;

            // Host function: __crypto_hash(algo, input) -> hex string
            globals.set(
                "__crypto_hash",
                Function::new(ctx.clone(), |algo: String, input: String| -> String {
                    match algo.to_ascii_lowercase().as_str() {
                        "md5" => hex::encode(Md5::digest(input.as_bytes())),
                        _ => hex::encode(Sha256::digest(input.as_bytes())),
                    }
                })?,
            )?;

            // Host function: __aes_cbc_decrypt_b64(cipher_b64, key, iv) -> utf8 string
            globals.set(
                "__aes_cbc_decrypt_b64",
                Function::new(
                    ctx.clone(),
                    |cipher_b64: String, key: String, iv: String| -> rquickjs::Result<String> {
                        let mut buf = B64.decode(cipher_b64.trim()).map_err(|e| {
                            rquickjs::Error::new_from_js_message("b64", "string", e.to_string())
                        })?;
                        let kb = key.as_bytes();
                        let ivb = iv.as_bytes();
                        let pt = if kb.len() == 16 && ivb.len() == 16 {
                            Aes128CbcDec::new_from_slices(kb, ivb)
                                .map_err(|e| {
                                    rquickjs::Error::new_from_js_message("aes", "string", e.to_string())
                                })?
                                .decrypt_padded_mut::<Pkcs7>(&mut buf)
                                .map_err(|e| {
                                    rquickjs::Error::new_from_js_message("aes", "string", e.to_string())
                                })?
                        } else if kb.len() == 32 && ivb.len() == 16 {
                            Aes256CbcDec::new_from_slices(kb, ivb)
                                .map_err(|e| {
                                    rquickjs::Error::new_from_js_message("aes", "string", e.to_string())
                                })?
                                .decrypt_padded_mut::<Pkcs7>(&mut buf)
                                .map_err(|e| {
                                    rquickjs::Error::new_from_js_message("aes", "string", e.to_string())
                                })?
                        } else {
                            return Err(rquickjs::Error::new_from_js_message(
                                "aes",
                                "string",
                                "invalid key/iv length",
                            ));
                        };
                        Ok(String::from_utf8_lossy(pt).to_string())
                    },
                )?,
            )?;

            // Host function: __aes_cbc_decrypt_hex(cipher_b64, key_hex, iv_hex, padding) -> utf8 string
            globals.set(
                "__aes_cbc_decrypt_hex",
                Function::new(
                    ctx.clone(),
                    |cipher_b64: String, key_hex: String, iv_hex: String, padding: Option<String>| -> rquickjs::Result<String> {
                        let mut buf = B64.decode(cipher_b64.trim()).map_err(|e| {
                            rquickjs::Error::new_from_js_message("b64", "string", e.to_string())
                        })?;
                        let kb = hex::decode(key_hex.trim()).map_err(|e| {
                            rquickjs::Error::new_from_js_message("hex", "string", e.to_string())
                        })?;
                        let ivb = hex::decode(iv_hex.trim()).map_err(|e| {
                            rquickjs::Error::new_from_js_message("hex", "string", e.to_string())
                        })?;
                        let use_zero = padding.as_deref().map(|p| p.eq_ignore_ascii_case("zero")).unwrap_or(false);
                        let pt: &[u8] = match (kb.len(), ivb.len(), use_zero) {
                            (16, 16, false) => Aes128CbcDec::new_from_slices(&kb, &ivb)
                                .map_err(|e| rquickjs::Error::new_from_js_message("aes", "string", e.to_string()))?
                                .decrypt_padded_mut::<Pkcs7>(&mut buf)
                                .map_err(|e| rquickjs::Error::new_from_js_message("aes", "string", e.to_string()))?,
                            (32, 16, false) => Aes256CbcDec::new_from_slices(&kb, &ivb)
                                .map_err(|e| rquickjs::Error::new_from_js_message("aes", "string", e.to_string()))?
                                .decrypt_padded_mut::<Pkcs7>(&mut buf)
                                .map_err(|e| rquickjs::Error::new_from_js_message("aes", "string", e.to_string()))?,
                            (16, 16, true) => Aes128CbcDec::new_from_slices(&kb, &ivb)
                                .map_err(|e| rquickjs::Error::new_from_js_message("aes", "string", e.to_string()))?
                                .decrypt_padded_mut::<ZeroPadding>(&mut buf)
                                .map_err(|e| rquickjs::Error::new_from_js_message("aes", "string", e.to_string()))?,
                            (32, 16, true) => Aes256CbcDec::new_from_slices(&kb, &ivb)
                                .map_err(|e| rquickjs::Error::new_from_js_message("aes", "string", e.to_string()))?
                                .decrypt_padded_mut::<ZeroPadding>(&mut buf)
                                .map_err(|e| rquickjs::Error::new_from_js_message("aes", "string", e.to_string()))?,
                            _ => {
                                return Err(rquickjs::Error::new_from_js_message(
                                    "aes",
                                    "string",
                                    "invalid key/iv length",
                                ));
                            }
                        };
                        Ok(String::from_utf8_lossy(pt).to_string())
                    },
                )?,
            )?;

                ctx.eval::<(), _>(code.as_str())?;
                let call_expr = format!("JSON.stringify({fn_name_owned}({arg_owned}))");
                ctx.eval::<String, _>(call_expr.as_str())
            })();
            init_res.map_err(fmt_err)
        });

        res.map_err(|e| {
            SourceError::QuickJs(format!("JS execution failed in {source_id}::{fn_name_owned}: {e}"))
        })
    })
    .await
    .map_err(|e| SourceError::QuickJs(format!("QuickJS worker panicked: {e}")))??;

    let meta = JsCallMeta {
        discovered_covers: covers_ret.lock().map(|g| g.clone()).unwrap_or_default(),
        fetched_html: html_ret.lock().map(|g| g.clone()).unwrap_or_default(),
    };
    Ok((out, meta))
}

fn hydrate_listing_covers(items: &mut [Manga], cfg: &SourceConfig, meta: &JsCallMeta) {
    // First normalize relative/non-ASCII URLs and clear junk covers (SVG/favicon/logo)
    for m in items.iter_mut() {
        if let Some(cov) = m.cover_url.take() {
            if let Some(resolved) = resolve_url(&cfg.base_url, &cov) {
                if !is_junk_cover_image(&resolved) {
                    m.cover_url = Some(resolved);
                }
            }
        }
        if let Some(resolved_u) = resolve_url(&cfg.base_url, &m.url) {
            m.url = resolved_u;
        }
    }
    if items.iter().all(|m| m.cover_url.is_some()) {
        return;
    }
    let mut map = meta.discovered_covers.clone();
    let mut title_map: HashMap<String, String> = HashMap::new();
    let default_attrs: Vec<String> = if cfg.image_attrs.is_empty() {
        vec![
            "data-src".into(),
            "data-lazy-src".into(),
            "data-original".into(),
            "src".into(),
        ]
    } else {
        cfg.image_attrs.clone()
    };

    for (page_url, html) in &meta.fetched_html {
        let doc = parse_html(html);
        for (u, t, cov) in collect_manga_cards(&doc, &cfg.base_url, page_url, &cfg.image_attrs) {
            if let Some(c) = cov {
                map.entry(u.trim_end_matches('/').to_string())
                    .or_insert_with(|| c.clone());
                title_map
                    .entry(t.trim().to_ascii_lowercase())
                    .or_insert(c);
            }
        }
        // Also match any <a href> directly against item URLs (covers non-standard URL paths like /title-detail/ or root slugs)
        for a in select(&doc, "a[href]") {
            let Some(href) = a.value().attr("href") else {
                continue;
            };
            let Some(abs_u) = resolve_url(&cfg.base_url, href) else {
                continue;
            };
            let key = abs_u.trim_end_matches('/').to_string();
            if map.contains_key(&key) {
                continue;
            }
            let mut cov = select_in(a, "img")
                .into_iter()
                .find_map(|img| {
                    extract_image_attr(img, &default_attrs, &cfg.base_url)
                        .filter(|u| !is_junk_cover_image(u))
                });
            if cov.is_none() {
                let mut cur = a.parent().and_then(ElementRef::wrap);
                for _ in 0..4 {
                    let Some(anc) = cur else { break };
                    let imgs = select_in(anc, "img");
                    if imgs.len() <= 2 {
                        if let Some(c) = imgs
                            .into_iter()
                            .find_map(|img| {
                                extract_image_attr(img, &default_attrs, &cfg.base_url)
                                    .filter(|u| !is_junk_cover_image(u))
                            })
                        {
                            cov = Some(c);
                            break;
                        }
                    } else {
                        break;
                    }
                    cur = anc.parent().and_then(ElementRef::wrap);
                }
            }
            if let Some(c) = cov {
                map.insert(key, c);
            }
        }
        // Fallback: match <img alt="..."> against item titles
        for img in select(&doc, "img[alt]") {
            if let Some(alt) = img.value().attr("alt").map(clean_text) {
                if alt.len() >= 2 {
                    if let Some(c) = extract_image_attr(img, &default_attrs, &cfg.base_url)
                        .filter(|u| !is_junk_cover_image(u))
                    {
                        title_map.entry(alt.to_ascii_lowercase()).or_insert(c);
                    }
                }
            }
        }
    }

    for m in items.iter_mut() {
        if let Some(cov) = m.cover_url.as_deref() {
            if !cov.starts_with("http://") && !cov.starts_with("https://") {
                m.cover_url = resolve_url(&cfg.base_url, cov);
            }
        }
        if m.cover_url.is_none() {
            let key = m.url.trim_end_matches('/');
            if let Some(c) = map.get(key) {
                m.cover_url = Some(c.clone());
            } else if let Some(c) = title_map.get(&m.title.trim().to_ascii_lowercase()) {
                m.cover_url = Some(c.clone());
            }
        }
    }
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let (raw, meta) = run_js_call(http, cfg, "popular", &page.to_string()).await?;
    let mut items: Vec<Manga> = serde_json::from_str(&raw)
        .map_err(|e| SourceError::ParseMismatch(format!("QuickJS popular JSON invalid: {e}")))?;
    hydrate_listing_covers(&mut items, cfg, &meta);
    if !items.is_empty() && items[0].cover_url.is_none() {
        let mut hydrated = 0usize;
        for m in items.iter_mut() {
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
    Ok(items)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    let arg = serde_json::json!({ "query": query, "page": page }).to_string();
    let (raw, meta) = run_js_call(http, cfg, "search", &arg).await?;
    let mut items: Vec<Manga> = serde_json::from_str(&raw)
        .map_err(|e| SourceError::ParseMismatch(format!("QuickJS search JSON invalid: {e}")))?;
    hydrate_listing_covers(&mut items, cfg, &meta);
    Ok(items)
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let arg = serde_json::to_string(url).unwrap_or_else(|_| "\"\"".into());
    let (raw, meta) = run_js_call(http, cfg, "details", &arg).await?;
    let mut manga: Manga = serde_json::from_str(&raw)
        .map_err(|e| SourceError::ParseMismatch(format!("QuickJS details JSON invalid: {e}")))?;
    if let Some(cov) = manga.cover_url.take() {
        if let Some(resolved) = resolve_url(&cfg.base_url, &cov) {
            if !is_junk_cover_image(&resolved) {
                manga.cover_url = Some(resolved);
            }
        }
    }
    if manga.cover_url.is_none() {
        if let Some((_, html)) = meta.fetched_html.last() {
            let doc = parse_html(html);
            manga.cover_url = meta_image(&doc, &cfg.base_url)
                .filter(|u| !is_junk_cover_image(u))
                .or_else(|| first_content_image(&doc, &cfg.base_url, &cfg.image_attrs));
        }
    }
    Ok(manga)
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let arg = serde_json::to_string(url).unwrap_or_else(|_| "\"\"".into());
    let (raw, meta) = run_js_call(http, cfg, "chapters", &arg).await?;
    let mut out: Vec<Chapter> = serde_json::from_str(&raw)
        .map_err(|e| SourceError::ParseMismatch(format!("QuickJS chapters JSON invalid: {e}")))?;
    for c in out.iter_mut() {
        if let Some(resolved) = resolve_url(&cfg.base_url, &c.url) {
            c.url = resolved;
        }
    }
    if out.is_empty() {
        if let Some((_, html)) = meta.fetched_html.last() {
            let doc = parse_html(html);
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
            if out.is_empty() && collect_page_images(&doc, html, &cfg.base_url, &cfg.image_attrs).len() >= 2 {
                out.push(Chapter {
                    id: url.to_string(),
                    number: Some(1.0),
                    name: "Chapter 1".to_string(),
                    url: url.to_string(),
                    date_upload: None,
                });
            }
        }
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let arg = serde_json::to_string(url).unwrap_or_else(|_| "\"\"".into());
    let (raw, meta) = run_js_call(http, cfg, "pages", &arg).await?;
    let mut out: Vec<Page> = serde_json::from_str(&raw)
        .map_err(|e| SourceError::ParseMismatch(format!("QuickJS pages JSON invalid: {e}")))?;
    for p in out.iter_mut() {
        if let Some(resolved) = resolve_url(&cfg.base_url, &p.image_url) {
            p.image_url = resolved;
        }
    }
    out.retain(|p| !p.image_url.is_empty() && !is_junk_cover_image(&p.image_url));
    if out.is_empty() {
        if let Some((_, html)) = meta.fetched_html.last() {
            let doc = parse_html(html);
            for (idx, img_url) in collect_page_images(&doc, html, &cfg.base_url, &cfg.image_attrs).into_iter().enumerate() {
                out.push(Page {
                    index: idx,
                    image_url: img_url,
                    referer: Some(url.to_string()),
                    headers: HashMap::new(),
                });
            }
        }
    }
    Ok(out)
}
