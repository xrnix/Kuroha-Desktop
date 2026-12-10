use std::collections::HashMap;

use crate::error::{Result, SourceError};
use crate::html;
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};

const API: &str = "https://jumpg-webapi.tokyo-cdn.com/api";

fn lang_name(lang: &str) -> &'static str {
    match lang {
        "es" => "esp",
        "fr" => "fra",
        "id" => "ind",
        "pt-BR" => "ptb",
        "ru" => "rus",
        "th" => "tha",
        "vi" => "vie",
        "de" => "deu",
        _ => "eng",
    }
}

fn lang_code(lang: &str) -> u64 {
    match lang {
        "es" => 1,
        "fr" => 2,
        "id" => 3,
        "pt-BR" => 4,
        "ru" => 5,
        "th" => 6,
        "de" => 7,
        "vi" => 9,
        _ => 0,
    }
}

// ---- minimal protobuf reader ----

enum V<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
    Fixed,
}

struct Pb<'a> {
    b: &'a [u8],
    p: usize,
}

impl<'a> Pb<'a> {
    fn new(b: &'a [u8]) -> Self {
        Self { b, p: 0 }
    }
    fn varint(&mut self) -> Option<u64> {
        let mut out = 0u64;
        let mut shift = 0;
        loop {
            let byte = *self.b.get(self.p)?;
            self.p += 1;
            out |= ((byte & 0x7f) as u64) << shift;
            if byte & 0x80 == 0 {
                return Some(out);
            }
            shift += 7;
            if shift >= 64 {
                return None;
            }
        }
    }
    fn next(&mut self) -> Option<(u32, V<'a>)> {
        if self.p >= self.b.len() {
            return None;
        }
        let key = self.varint()?;
        let field = (key >> 3) as u32;
        let val = match key & 7 {
            0 => V::Varint(self.varint()?),
            1 => {
                if self.p + 8 > self.b.len() {
                    return None;
                }
                self.p += 8;
                V::Fixed
            }
            2 => {
                let len = self.varint()? as usize;
                if self.p + len > self.b.len() {
                    return None;
                }
                let s = &self.b[self.p..self.p + len];
                self.p += len;
                V::Bytes(s)
            }
            5 => {
                if self.p + 4 > self.b.len() {
                    return None;
                }
                self.p += 4;
                V::Fixed
            }
            _ => return None,
        };
        Some((field, val))
    }
}

fn all<'a>(buf: &'a [u8], num: u32) -> Vec<V<'a>> {
    let mut out = Vec::new();
    let mut p = Pb::new(buf);
    while let Some((f, v)) = p.next() {
        if f == num {
            out.push(v);
        }
    }
    out
}

fn bytes<'a>(buf: &'a [u8], num: u32) -> Option<&'a [u8]> {
    all(buf, num).into_iter().find_map(|v| match v {
        V::Bytes(b) => Some(b),
        _ => None,
    })
}

fn string(buf: &[u8], num: u32) -> Option<String> {
    bytes(buf, num).map(|b| String::from_utf8_lossy(b).to_string())
}

fn varint(buf: &[u8], num: u32) -> Option<u64> {
    all(buf, num).into_iter().find_map(|v| match v {
        V::Varint(n) => Some(n),
        _ => None,
    })
}

fn success(body: &[u8]) -> Option<&[u8]> {
    bytes(body, 1)
}

fn error_message(body: &[u8]) -> String {
    let Some(err) = bytes(body, 2) else {
        return "MangaPlus API error".into();
    };
    let popup = bytes(err, 2).or_else(|| bytes(err, 3));
    match popup {
        Some(p) => {
            let subject = string(p, 1).unwrap_or_default();
            let body = string(p, 2).unwrap_or_default();
            if body.is_empty() {
                subject
            } else {
                body
            }
        }
        None => "MangaPlus API error".into(),
    }
}

// ---- model ----

struct Title {
    id: u64,
    name: String,
    author: Option<String>,
    cover: String,
    language: u64,
}

fn title_from(buf: &[u8]) -> Option<Title> {
    Some(Title {
        id: varint(buf, 1)?,
        name: string(buf, 2)?,
        author: string(buf, 3),
        cover: string(buf, 4).unwrap_or_default(),
        language: varint(buf, 7).unwrap_or(0),
    })
}

fn to_manga(cfg: &SourceConfig, t: &Title) -> Manga {
    Manga {
        id: t.id.to_string(),
        title: t.name.clone(),
        url: format!("{}/titles/{}", cfg.base_url.trim_end_matches('/'), t.id),
        cover_url: if t.cover.is_empty() {
            None
        } else {
            Some(t.cover.clone())
        },
        author: t.author.clone(),
        description: None,
        genres: Vec::new(),
        status: None,
    }
}

async fn fetch_proto(http: &HttpClient, url: &str, cfg: &SourceConfig) -> Result<Vec<u8>> {
    let mut headers = cfg.headers.clone();
    headers.insert("SESSION-TOKEN".into(), uuid_like());
    let bytes = http.get_bytes(url, &headers, None).await?;
    if bytes.is_empty() {
        return Err(SourceError::ParseMismatch(format!("MangaPlus empty body: {url}")));
    }
    Ok(bytes)
}

fn uuid_like() -> String {
    use rand::RngCore;
    let mut b = [0u8; 16];
    rand::thread_rng().fill_bytes(&mut b);
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    if page > 1 {
        return Ok(vec![]);
    }
    let l = lang_name(&cfg.lang);
    let url = format!("{API}/title_list/rankingV2?lang={l}&type=hottest&clang={l}");
    let body = fetch_proto(http, &url, cfg).await?;
    let Some(ok) = success(&body) else {
        return Err(SourceError::ParseMismatch(error_message(&body)));
    };
    let Some(ranking) = bytes(ok, 37) else {
        return Err(SourceError::ParseMismatch("MangaPlus ranking missing".into()));
    };
    let code = lang_code(&cfg.lang);
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for ranked in all(ranking, 3) {
        let V::Bytes(ranked) = ranked else { continue };
        for t in all(ranked, 2) {
            let V::Bytes(t) = t else { continue };
            if let Some(title) = title_from(t) {
                if title.language == code && seen.insert(title.id) {
                    out.push(to_manga(cfg, &title));
                }
            }
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch("MangaPlus ranking returned 0 titles".into()));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    _page: u32,
    _filters: &crate::model::SearchFilters,
) -> Result<Vec<Manga>> {
    let l = lang_name(&cfg.lang);
    let url = format!("{API}/title_list/all_v3?type=serializing&lang={l}&clang={l}");
    let body = fetch_proto(http, &url, cfg).await?;
    let Some(ok) = success(&body) else {
        return Err(SourceError::ParseMismatch(error_message(&body)));
    };
    let Some(view) = bytes(ok, 35) else {
        return Err(SourceError::ParseMismatch("MangaPlus title list missing".into()));
    };
    let code = lang_code(&cfg.lang);
    let q = query.to_lowercase();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for entry in all(view, 3) {
        let V::Bytes(entry) = entry else { continue };
        let Some(t) = bytes(entry, 2) else { continue };
        let Some(title) = title_from(t) else { continue };
        if title.language != code || !seen.insert(title.id) {
            continue;
        }
        if !q.is_empty()
            && !title.name.to_lowercase().contains(&q)
            && !title.author.as_deref().unwrap_or("").to_lowercase().contains(&q)
        {
            continue;
        }
        out.push(to_manga(cfg, &title));
    }
    if out.is_empty() && !query.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaPlus search returned 0 items for '{query}'"
        )));
    }
    Ok(out)
}

fn title_id_from_url(url: &str) -> Option<String> {
    let path = url::Url::parse(url).ok()?;
    let segs: Vec<_> = path.path_segments()?.collect();
    match segs.as_slice() {
        ["titles", id, ..] => Some((*id).to_string()),
        ["viewer", id, ..] => Some((*id).to_string()),
        _ => segs.last().map(|s| s.to_string()),
    }
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let id = title_id_from_url(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaPlus bad title url: {url}")))?;
    let l = lang_name(&cfg.lang);
    let api = format!("{API}/title_detailV3?title_id={id}&clang={l}");
    let body = fetch_proto(http, &api, cfg).await?;
    let Some(ok) = success(&body) else {
        return Err(SourceError::ParseMismatch(error_message(&body)));
    };
    let Some(view) = bytes(ok, 8) else {
        return Err(SourceError::ParseMismatch("MangaPlus title detail missing".into()));
    };
    let Some(t) = bytes(view, 1).and_then(title_from) else {
        return Err(SourceError::ParseMismatch("MangaPlus title missing".into()));
    };
    let mut m = to_manga(cfg, &t);
    let overview = string(view, 3).unwrap_or_default();
    let period = string(view, 7).unwrap_or_default();
    m.description = Some(
        [overview, period]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"),
    )
    .filter(|s| !s.is_empty());
    m.genres = all(view, 31)
        .into_iter()
        .filter_map(|g| match g {
            V::Bytes(b) => string(b, 1),
            _ => None,
        })
        .filter(|s| !s.is_empty())
        .collect();
    let schedule = bytes(view, 32).and_then(|b| varint(b, 1)).unwrap_or(0);
    let hiatus = string(view, 8)
        .unwrap_or_default()
        .to_lowercase()
        .contains("hiatus");
    m.status = Some(match schedule {
        8 | 9 => "completed".into(),
        10 => "hiatus".into(),
        _ if hiatus => "hiatus".into(),
        _ => "ongoing".into(),
    });
    Ok(m)
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let id = title_id_from_url(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaPlus bad title url: {url}")))?;
    let l = lang_name(&cfg.lang);
    let api = format!("{API}/title_detailV3?title_id={id}&clang={l}");
    let body = fetch_proto(http, &api, cfg).await?;
    let Some(ok) = success(&body) else {
        return Err(SourceError::ParseMismatch(error_message(&body)));
    };
    let Some(view) = bytes(ok, 8) else {
        return Err(SourceError::ParseMismatch("MangaPlus title detail missing".into()));
    };
    let base = cfg.base_url.trim_end_matches('/');
    let mut out = Vec::new();
    for group in all(view, 28) {
        let V::Bytes(group) = group else { continue };
        for list_field in [2u32, 4] {
            for ch in all(group, list_field) {
                let V::Bytes(ch) = ch else { continue };
                let Some(ch_id) = varint(ch, 2) else { continue };
                if bytes(ch, 4).is_none() {
                    continue; // expired
                }
                let name = string(ch, 3).unwrap_or_else(|| ch_id.to_string());
                let sub = string(ch, 4).unwrap_or_default();
                let full = if sub.is_empty() {
                    name.clone()
                } else {
                    format!("{name} - {sub}")
                };
                let number = name
                    .rsplit('#')
                    .next()
                    .and_then(|s| s.trim().parse::<f32>().ok());
                let date = varint(ch, 6).map(|ts| ts as i64 * 1000).unwrap_or(0);
                out.push(Chapter {
                    id: ch_id.to_string(),
                    name: full,
                    url: format!("{base}/viewer/{ch_id}"),
                    number,
                    date_upload: Some(date.to_string()),
                });
            }
        }
    }
    out.reverse();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaPlus chapters empty at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let chapter_id = title_id_from_url(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaPlus bad chapter url: {url}")))?;
    let l = lang_name(&cfg.lang);
    let api = format!(
        "{API}/manga_viewer_v3?chapter_id={chapter_id}&split=yes&img_quality=super_high&clang={l}"
    );
    let body = fetch_proto(http, &api, cfg).await?;
    let Some(ok) = success(&body) else {
        return Err(SourceError::ParseMismatch(error_message(&body)));
    };
    let Some(viewer) = bytes(ok, 10) else {
        return Err(SourceError::ParseMismatch("MangaPlus viewer missing".into()));
    };
    let token = string(viewer, 19).unwrap_or_default();
    let mut out = Vec::new();
    for entry in all(viewer, 1) {
        let V::Bytes(entry) = entry else { continue };
        let Some(page) = bytes(entry, 1) else { continue };
        let Some(image_url) = string(page, 1) else { continue };
        if image_url.is_empty() {
            continue;
        }
        let key = string(page, 5).unwrap_or_default();
        let mut headers = HashMap::new();
        if !token.is_empty() {
            headers.insert("Plus-Vw-Token".to_string(), token.clone());
        }
        out.push(Page {
            index: out.len(),
            image_url: if key.is_empty() {
                image_url
            } else {
                format!("{image_url}#{key}")
            },
            referer: Some(url.to_string()),
            headers,
        });
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaPlus pages empty at {url}"
        )));
    }
    Ok(out)
}

// silence unused import when html helpers are not needed
#[allow(dead_code)]
fn _unused(doc: &scraper::Html) {
    let _ = html::meta_title(doc);
}
