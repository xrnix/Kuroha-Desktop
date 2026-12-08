use std::collections::HashMap;
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::aead::Aead;
use aes_gcm::{Aes256Gcm, KeyInit, Nonce};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use hmac::{Hmac, Mac};
use scraper::{ElementRef, Html, Selector};
use serde::Deserialize;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{Result, SourceError};
use crate::html::{clean_text, extract_image_attr, resolve_url};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SearchFilters, SourceConfig};

const SIGN_KEY_HEX: &str = "85cedf4fed3602c3a35c18010b502584dee9594708ba673052d562c7f2b1a9de";
const SEAL_KEY_HEX: &str = "10dd8dff9911000f9286d3dfd8b9f72b3f763c2f783f89f5c384cff4a11988ac";
const IMAGE_WIDTHS: [u32; 9] = [90, 140, 200, 260, 360, 500, 720, 1000, 1400];

fn base(cfg: &SourceConfig) -> &str {
    cfg.base_url.trim_end_matches('/')
}

fn site_lang(cfg: &SourceConfig) -> String {
    cfg.lang.to_ascii_lowercase()
}

fn without_query(url: &str) -> String {
    if let Ok(mut u) = url::Url::parse(url) {
        u.set_query(None);
        u.to_string()
    } else {
        url.split('?').next().unwrap_or(url).to_string()
    }
}

/// Accept both the bare numeric series id (as used by the Kotlin extension)
/// and a full /series/<id> URL.
fn series_id(input: &str) -> Option<String> {
    let trimmed = input.trim().trim_end_matches('/');
    if let Ok(u) = url::Url::parse(trimmed) {
        let segs: Vec<&str> = u.path_segments()?.filter(|s| !s.is_empty()).collect();
        if let Some(i) = segs.iter().position(|s| *s == "series") {
            return segs.get(i + 1).filter(|s| !s.is_empty()).map(|s| s.to_string());
        }
    }
    if let Some(rest) = trimmed.rsplit("/series/").next() {
        if rest != trimmed {
            let id = rest.split('/').next().unwrap_or("");
            if !id.is_empty() {
                return Some(id.to_string());
            }
        }
    }
    if !trimmed.is_empty() && trimmed.chars().all(|c| c.is_ascii_digit()) {
        return Some(trimmed.to_string());
    }
    None
}

fn listing_url(cfg: &SourceConfig, query: &str, page: u32) -> String {
    let mut params: Vec<(String, String)> = Vec::new();
    if !query.trim().is_empty() {
        params.push(("q".into(), query.trim().to_string()));
    }
    params.push(("langs".into(), site_lang(cfg)));
    params.push(("sort".into(), "popular".into()));
    params.push(("dir".into(), "desc".into()));
    if page > 1 {
        params.push(("page".into(), page.to_string()));
    }
    let encoded: Vec<String> = params
        .into_iter()
        .map(|(k, v)| format!("{}={}", url::form_urlencoded::byte_serialize(k.as_bytes()).collect::<String>(), url::form_urlencoded::byte_serialize(v.as_bytes()).collect::<String>()))
        .collect();
    format!("{}/browse?{}", base(cfg), encoded.join("&"))
}

fn parse_listing(html: &str, cfg: &SourceConfig) -> Vec<Manga> {
    let doc = Html::parse_document(html);
    let mut covers: HashMap<String, String> = HashMap::new();
    if let Ok(tile_sel) = Selector::parse("a.tile[href]") {
        if let Ok(img_sel) = Selector::parse("img") {
            for tile in doc.select(&tile_sel) {
                let Some(href) = tile.value().attr("href") else { continue };
                let Some(img) = tile.select(&img_sel).next() else { continue };
                if let Some(src) = extract_image_attr(img, &cfg.image_attrs, &cfg.base_url) {
                    covers.insert(href.to_string(), without_query(&src));
                }
            }
        }
    }
    let Ok(card_sel) = Selector::parse("a.card-title[href]") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for card in doc.select(&card_sel) {
        let Some(href) = card.value().attr("href") else { continue };
        let Some(id) = series_id(href) else { continue };
        if !seen.insert(id.clone()) {
            continue;
        }
        let title = card
            .value()
            .attr("title")
            .map(clean_text)
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| clean_text(&card.text().collect::<String>()));
        if title.is_empty() {
            continue;
        }
        out.push(Manga {
            id: id.clone(),
            title,
            url: id,
            cover_url: covers.get(href).cloned(),
            author: None,
            description: None,
            genres: Vec::new(),
            status: None,
        });
    }
    out
}

async fn fetch_listing(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
) -> Result<Vec<Manga>> {
    let url = listing_url(cfg, query, page);
    let html = http.get_text(&url, &cfg.headers, Some(&cfg.base_url)).await?;
    let out = parse_listing(&html, cfg);
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Yaoime listing returned 0 items at {url}"
        )));
    }
    Ok(out)
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    fetch_listing(http, cfg, "", page).await
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &SearchFilters,
) -> Result<Vec<Manga>> {
    fetch_listing(http, cfg, query, page).await
}

fn is_direct_child_with_text(el: ElementRef<'_>, tag: &str, text: &str) -> bool {
    for child in el.child_elements() {
        if child.value().name() == tag
            && clean_text(&child.text().collect::<String>()).eq_ignore_ascii_case(text)
        {
            return true;
        }
    }
    false
}

fn status_from(label: &str) -> &'static str {
    match label.trim().to_ascii_lowercase().as_str() {
        "completed" => "completed",
        "releasing" | "ongoing" => "ongoing",
        "hiatus" => "hiatus",
        "cancelled" => "cancelled",
        _ => "unknown",
    }
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let id = series_id(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Yaoime bad series url: {url}")))?;
    let series_url = format!("{}/series/{id}", base(cfg));
    let html = http
        .get_text(&series_url, &cfg.headers, Some(&cfg.base_url))
        .await?;

    let mut ld_url: Option<String> = None;
    let mut ld_name: Option<String> = None;
    let mut ld_image: Option<String> = None;
    let mut alt_titles: Vec<String> = Vec::new();

    let mut title: Option<String> = None;
    let mut cover_url: Option<String> = None;
    let mut author: Option<String> = None;
    let mut artist: Option<String> = None;
    let mut genres: Vec<String> = Vec::new();
    let mut status = "unknown".to_string();
    let mut description: Option<String> = None;
    let mut links: Vec<String> = Vec::new();

    {
        let doc = Html::parse_document(&html);

        // JSON-LD carries the canonical title, cover and alternate titles.
        if let Ok(sel) = Selector::parse("script[type=application/ld+json]") {
            for script in doc.select(&sel) {
                let data = script.text().collect::<String>();
                let Ok(value) = serde_json::from_str::<Value>(&data) else { continue };
                let entries: Vec<Value> = match value {
                    Value::Array(a) => a,
                    other => vec![other],
                };
                for entry in entries {
                    if entry.get("@type").and_then(Value::as_str) != Some("ComicSeries") {
                        continue;
                    }
                    ld_url = entry.get("url").and_then(Value::as_str).map(str::to_string);
                    ld_name = entry.get("name").and_then(Value::as_str).map(str::to_string);
                    ld_image = entry.get("image").and_then(Value::as_str).map(str::to_string);
                    if let Some(names) = entry.get("alternateName").and_then(Value::as_array) {
                        alt_titles = names
                            .iter()
                            .filter_map(Value::as_str)
                            .map(str::to_string)
                            .collect();
                    }
                    break;
                }
                if ld_name.is_some() {
                    break;
                }
            }
        }

        if let Ok(sel) = Selector::parse("h1") {
            title = doc
                .select(&sel)
                .next()
                .map(|e| clean_text(&e.text().collect::<String>()))
                .filter(|s| !s.is_empty());
        }

        // Credits live in the sibling div after h1; roles are plain text nodes
        // preceding the author/artist anchors.
        if let Ok(div_sel) = Selector::parse("h1 ~ div") {
            if let Ok(author_sel) = Selector::parse("a[href^='/author/']") {
                for div in doc.select(&div_sel) {
                    if div.select(&author_sel).next().is_none() {
                        continue;
                    }
                    let mut role = String::new();
                    let mut authors = Vec::new();
                    let mut artists = Vec::new();
                    for child in div.children() {
                        if let Some(t) = child.value().as_text() {
                            if !t.trim().is_empty() {
                                role = t.to_ascii_lowercase();
                            }
                            continue;
                        }
                        let Some(el) = ElementRef::wrap(child) else { continue };
                        if el.value().name() != "a" {
                            continue;
                        }
                        let Some(href) = el.value().attr("href") else { continue };
                        if !href.starts_with("/author/") {
                            continue;
                        }
                        let name = clean_text(&el.text().collect::<String>());
                        if name.is_empty() {
                            continue;
                        }
                        if role.contains("story") {
                            authors.push(name.clone());
                        }
                        if role.contains("art") {
                            artists.push(name);
                        }
                    }
                    if !authors.is_empty() {
                        author = Some(authors.join(", "));
                    }
                    if !artists.is_empty() {
                        artist = Some(artists.join(", "));
                    }
                    break;
                }
            }
        }

        if let Ok(sel) = Selector::parse("a[href^='/genre/'], a[href^='/tag/']") {
            for a in doc.select(&sel) {
                let name = clean_text(&a.text().collect::<String>());
                if !name.is_empty() && !genres.iter().any(|g| g == &name) {
                    genres.push(name);
                }
            }
        }

        if let Ok(sel) = Selector::parse("dl dt") {
            for dt in doc.select(&sel) {
                if clean_text(&dt.text().collect::<String>()) != "Status" {
                    continue;
                }
                let mut sibling = dt.next_sibling();
                while let Some(node) = sibling {
                    if let Some(el) = ElementRef::wrap(node) {
                        if el.value().name() == "dd" {
                            status = status_from(&clean_text(&el.text().collect::<String>()))
                                .to_string();
                            break;
                        }
                    }
                    sibling = node.next_sibling();
                }
                break;
            }
        }

        if let Ok(section_sel) = Selector::parse("section") {
            if let Ok(prose_sel) = Selector::parse(".prose-text") {
                for section in doc.select(&section_sel) {
                    if is_direct_child_with_text(section, "h2", "Synopsis") {
                        if let Some(prose) = section.select(&prose_sel).next() {
                            let text = prose.text().collect::<String>().trim().to_string();
                            if !text.is_empty() {
                                description = Some(text);
                            }
                        }
                        break;
                    }
                }
            }
            if let Ok(link_sel) = Selector::parse("a[href]") {
                for section in doc.select(&section_sel) {
                    if is_direct_child_with_text(section, "h2", "Read or buy") {
                        for a in section.select(&link_sel) {
                            let name = clean_text(&a.text().collect::<String>());
                            let Some(href) = a.value().attr("href") else { continue };
                            let Some(url) = resolve_url(&cfg.base_url, href) else { continue };
                            links.push(format!("[{name}]({url})"));
                        }
                        break;
                    }
                }
            }
        }
    }

    let id = ld_url
        .as_deref()
        .and_then(series_id)
        .unwrap_or(id);
    let title = ld_name.filter(|s| !s.is_empty()).or(title).unwrap_or(id.clone());
    let cover_url = ld_image
        .map(|s| without_query(&resolve_url(&cfg.base_url, &s).unwrap_or(s)))
        .or(cover_url);

    let mut parts: Vec<String> = Vec::new();
    if let Some(desc) = description {
        parts.push(desc);
    }
    if !alt_titles.is_empty() {
        let mut block = String::from("Alternative titles:\n");
        for name in alt_titles {
            block.push_str("- ");
            block.push_str(&name);
            block.push('\n');
        }
        parts.push(block.trim_end().to_string());
    }
    if !links.is_empty() {
        let mut block = String::from("Links:\n");
        for link in links {
            block.push_str("- ");
            block.push_str(&link);
            block.push('\n');
        }
        parts.push(block.trim_end().to_string());
    }

    // The author field doubles as the credits field in the flat model.
    let credits = match (author, artist) {
        (Some(a), Some(b)) if a != b => Some(format!("{a} (story), {b} (art)")),
        (Some(a), _) => Some(a),
        (_, Some(b)) => Some(b),
        _ => None,
    };

    Ok(Manga {
        id: id.clone(),
        title,
        url: id,
        cover_url,
        author: credits,
        description: if parts.is_empty() { None } else { Some(parts.join("\n\n")) },
        genres,
        status: Some(status),
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterListDto {
    #[serde(default)]
    groups: Vec<ChapterGroupDto>,
    #[serde(default)]
    sources: HashMap<String, String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChapterGroupDto {
    #[serde(default)]
    label: String,
    num: Option<f32>,
    num_real: Option<i64>,
    vol: Option<f32>,
    created_at: i64,
    extra: Option<bool>,
    #[serde(default)]
    variants: Vec<VariantDto>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VariantDto {
    id: u64,
    s: u64,
    lang: Option<String>,
}

/// Next.js embeds the server-component flight payload as JSON string chunks in
/// `self.__next_f.push([1, "..."])`. Concatenating them yields the raw flight.
fn next_flight(html: &str) -> String {
    const MARKER: &str = "self.__next_f.push(";
    let mut out = String::new();
    let mut pos = 0usize;
    while let Some(rel) = html[pos..].find(MARKER) {
        let start = pos + rel + MARKER.len();
        let mut stream = serde_json::Deserializer::from_str(&html[start..])
            .into_iter::<(u8, String)>();
        match stream.next() {
            Some(Ok((1, chunk))) => out.push_str(&chunk),
            Some(Ok(_)) => {}
            _ => {
                pos = start + 1;
                continue;
            }
        }
        pos = start + stream.byte_offset().max(1);
    }
    out
}

fn chapter_list_from_html(html: &str, cfg: &SourceConfig) -> Result<Vec<Chapter>> {
    let flight = next_flight(html);
    let marker = "{\"groups\":[";
    let at = flight
        .find(marker)
        .ok_or_else(|| SourceError::ParseMismatch("Yaoime chapter data missing".into()))?;
    let mut stream = serde_json::Deserializer::from_str(&flight[at..]).into_iter::<ChapterListDto>();
    let list = match stream.next() {
        Some(Ok(list)) => list,
        Some(Err(e)) => {
            return Err(SourceError::ParseMismatch(format!(
                "Yaoime chapter data decode error: {e}"
            )));
        }
        None => {
            return Err(SourceError::ParseMismatch("Yaoime chapter data empty".into()));
        }
    };

    let lang = site_lang(cfg);
    let mut out = Vec::new();
    for group in &list.groups {
        for variant in &group.variants {
            let variant_lang = variant.lang.as_deref().unwrap_or("en").to_ascii_lowercase();
            if variant_lang != lang {
                continue;
            }
            let number = if group.num_real.unwrap_or(0) == 1 {
                group.num
            } else {
                None
            };
            out.push(Chapter {
                id: variant.id.to_string(),
                name: group.label.clone(),
                url: format!("{}/chapter/{}/{}", base(cfg), variant.s, variant.id),
                number,
                date_upload: if group.created_at > 0 {
                    Some(group.created_at.to_string())
                } else {
                    None
                },
            });
        }
    }
    // `sources` is only needed for scanlator names, which the flat model omits.
    let _ = list.sources;
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Yaoime chapters returned 0 rows for {lang}"
        )));
    }
    Ok(out)
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let id = series_id(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Yaoime bad series url: {url}")))?;
    let series_url = format!("{}/series/{id}", base(cfg));
    let html = http
        .get_text(&series_url, &cfg.headers, Some(&cfg.base_url))
        .await?;
    chapter_list_from_html(&html, cfg)
}

#[derive(Debug, Deserialize)]
struct ReaderDto {
    chapter: ReaderChapterDto,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ReaderChapterDto {
    #[serde(default)]
    pages: Vec<ReaderPageDto>,
    sealed: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ReaderPageDto {
    hash: String,
    w: Option<u32>,
}

fn current_millis() -> String {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
        .to_string()
}

fn sign(path: &str, time: &str) -> String {
    let key = hex::decode(SIGN_KEY_HEX).expect("valid sign key");
    let mut mac = <Hmac<Sha256> as Mac>::new_from_slice(&key).expect("HMAC accepts any key");
    mac.update(format!("{path} {time}").as_bytes());
    URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes())
}

fn unseal(sealed: &str) -> Result<Vec<String>> {
    let data = URL_SAFE_NO_PAD
        .decode(sealed.trim_end_matches('='))
        .map_err(|e| SourceError::ParseMismatch(format!("Yaoime sealed decode error: {e}")))?;
    if data.len() < 28 {
        return Err(SourceError::ParseMismatch(
            "Yaoime sealed page list too short".into(),
        ));
    }
    let (salt, rest) = data.split_at(16);
    let (iv, ciphertext) = rest.split_at(12);
    let seal_key = hex::decode(SEAL_KEY_HEX).expect("valid seal key");
    let mut key_material = Vec::with_capacity(seal_key.len() + salt.len());
    key_material.extend_from_slice(&seal_key);
    key_material.extend_from_slice(salt);
    let key = Sha256::digest(&key_material);
    let cipher = Aes256Gcm::new_from_slice(&key)
        .map_err(|e| SourceError::ParseMismatch(format!("Yaoime GCM init error: {e}")))?;
    let plain = cipher
        .decrypt(Nonce::from_slice(iv), ciphertext)
        .map_err(|e| SourceError::ParseMismatch(format!("Yaoime GCM decrypt error: {e}")))?;
    let pages: Value = serde_json::from_slice(&plain)
        .map_err(|e| SourceError::ParseMismatch(format!("Yaoime sealed JSON error: {e}")))?;
    let hashes = pages
        .get("p")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::ParseMismatch("Yaoime sealed pages missing p".into()))?
        .iter()
        .filter_map(Value::as_str)
        .map(str::to_string)
        .collect();
    Ok(hashes)
}

fn image_url(base: &str, hash: &str, width: Option<u32>) -> String {
    let query = width
        .filter(|w| *w > 0)
        .and_then(|w| IMAGE_WIDTHS.iter().find(|candidate| **candidate >= w))
        .map(|w| format!("?w={w}"))
        .unwrap_or_default();
    format!("{base}/i/p/{hash}{query}")
}

fn chapter_key(url: &str) -> Option<(String, String)> {
    let parsed = url::Url::parse(url).ok()?;
    let segs: Vec<&str> = parsed.path_segments()?.filter(|s| !s.is_empty()).collect();
    let i = segs.iter().position(|s| *s == "chapter")?;
    let s = segs.get(i + 1)?.to_string();
    let c = segs.get(i + 2)?.to_string();
    if s.is_empty() || c.is_empty() {
        return None;
    }
    Some((s, c))
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let (s, c) = chapter_key(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("Yaoime bad chapter url: {url}")))?;
    let path = format!("/api/reader/chapter?s={s}&c={c}");
    let time = current_millis();
    let mut headers = cfg.headers.clone();
    headers.insert("Accept".to_string(), "application/json".to_string());
    headers.insert("x-yf-t".to_string(), time.clone());
    headers.insert("x-yf-s".to_string(), sign(&path, &time));
    let api = format!("{}{path}", base(cfg));
    let body = http.get_text(&api, &headers, Some(url)).await?;
    let reader: ReaderDto = serde_json::from_str(&body).map_err(|e| {
        SourceError::ParseMismatch(format!("Yaoime reader decode error: {e}"))
    })?;
    let chapter = reader.chapter;
    let hashes = match chapter.sealed.as_deref().filter(|s| !s.is_empty()) {
        Some(sealed) => unseal(sealed)?,
        None => chapter.pages.iter().map(|p| p.hash.clone()).collect::<Vec<_>>(),
    };
    let mut out = Vec::new();
    for (i, page) in chapter.pages.iter().enumerate() {
        let Some(hash) = hashes.get(i) else { break };
        if hash.is_empty() {
            continue;
        }
        out.push(Page {
            index: out.len(),
            image_url: image_url(base(cfg), hash, page.w),
            referer: Some(url.to_string()),
            headers: HashMap::new(),
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "Yaoime pages returned 0 images at {url}"
        )));
    }
    Ok(out)
}
