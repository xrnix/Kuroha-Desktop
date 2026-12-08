use std::collections::HashMap;

use base64::Engine as _;
use serde_json::Value;

use crate::error::{Result, SourceError};
use crate::http::HttpClient;
use crate::model::{Chapter, Manga, Page, SourceConfig};

const TABLE_1: &str = "yINlmUNho8VYJT+ibTIP+9ESiULpVEtMOoD6U6lRE0R/xwXo/Xp9NrUgC4cw/Lmo33vUyjUE40kUoEWIr/fxfNNcq2s79ShQ5NhNrFnJ4hXPwOu/SuXzIbuTQKGFvfm08E9jvCfqAtoDqvQq3dVWPQFmJjgvkISBeXY3BgANR+yVnjGbcxZ47d6kLNfZPIayTq3/YGySb1KuVZodWp/WGNAO5pfMcpaK53Hhs0allBszaMaxuouOwdxbwgxIw6YunSsXjI05Yi0j9j4eHKfSXR8Ifo/Od+8iamRfCXTyvm7NGRGYdcQ0ywcK/u6RXhrbcCm4t2eCtrDgQVecJGkQ+A==";
const KEY_1: &str = "0Ec58JOY3uBzJK9m3zqIOpdlF7UFiax9DmA=";
const TABLE_2: &str = "IUFltCxD3Oc2cwCgkJffthaOg9cgPUb0LgW6H/VtfcF0kc5F25t+aWj6JH9VOhOaY0rAFdUxlDnl5BLNvwEJvQtP5qcw7vdb/K+chnbwnspSHT8mz5lqwz41TezG0hkO06FTjJZhsyNuFLDpD2ZZxQj/QIRcF90zpmQ7Byu483WsQqUE0C342HL+JXngRB6fRzxRyVTaKu83h7UYTJ0QMt6ixFh6S3F8gqkKwrGTL3jHNBsD45UnifK8+RGtishQV2K3rujLKEkiZxpr2dYcudFW4oFsDKhad3CLBvuyTqsCo4B7mL5IKQ1vXo/MOOvq1I1d8ar9X6Ttu5KF4fZgiA==";
const KEY_2: &str = "AAdjb1iPY8CiDmq9H34tKTBF8a3oDQ==";
const TABLE_3: &str = "NQHlu1/wVO5EmkwQymF810qqY2xG1k2obcas4Z9mCsPEIFl9pRIjFxbJ7ybMHbBckT5Ton85E0FOeHezbh/mjlEYpmpnlXOS8dgrqeq2KfxImTh1YK9y0PeMNhzA1OQzSY9brYOJq/l2QnE/hwOeZIhPixVSKIUlDb5vLcH6RWKxkIEMuP0bDwIqQ71AJJaEaMJL7A6YtyIwoRT+L5v4aZzodN/0+3nOGsfblFjgxSfPzVDjNFeNl5P26+kEC/8AHgdrpAbt3hHz3HrRN1Y6e+JHgF7ncFWnoF0y3THL1S71WgWGCa6KtSzTCCG58n68nTyj2T3Sshk7utqCtMi/ZQ==";
const KEY_3: &str = "DELOJgPsVaCcblDtTGMdHzM=";

fn b64(s: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD
        .decode(s)
        .expect("static base64")
}

fn encrypt_stage(data: &[u8], table: &[u8], key: &[u8], iv: u8) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len());
    let mut prev = iv;
    for (i, b) in data.iter().enumerate() {
        let idx = (*b ^ key[i % key.len()] ^ prev) as usize;
        prev = table[idx];
        out.push(prev);
    }
    out
}

fn sign(path: &str) -> String {
    let stages = [
        (b64(TABLE_1), b64(KEY_1), 0x5A),
        (b64(TABLE_2), b64(KEY_2), 0x35),
        (b64(TABLE_3), b64(KEY_3), 0xBA),
    ];
    let mut data = path.as_bytes().to_vec();
    for (table, key, iv) in &stages {
        data = encrypt_stage(&data, table, key, *iv);
    }
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(data)
}

fn lang_code(lang: &str) -> &str {
    match lang {
        "es-419" => "es-la",
        "pt-BR" => "pt-br",
        other => other,
    }
}

fn sorted_query(params: &[(&str, String)]) -> String {
    let mut sorted: Vec<(&str, String)> = params.to_vec();
    sorted.sort_by(|a, b| a.0.cmp(b.0));
    let mut out = String::new();
    let mut last = "";
    let mut index = 0usize;
    for (key, value) in sorted {
        if !out.is_empty() {
            out.push('&');
        }
        let k = if key.ends_with("[]") {
            if last != key {
                index = 0;
            }
            last = key;
            let replacement = format!("[{}]", index);
            index += 1;
            key.replacen("[]", &replacement, 1)
        } else {
            key.to_string()
        };
        out.push_str(&k);
        out.push('=');
        out.push_str(&value);
    }
    out
}

async fn api_get(
    http: &HttpClient,
    cfg: &SourceConfig,
    path: &str,
    params: &[(&str, String)],
) -> Result<Value> {
    let query = sorted_query(params);
    let sign_route = path.strip_prefix("/api").unwrap_or(path);
    let sign_path = if query.is_empty() {
        sign_route.to_string()
    } else {
        format!("{sign_route}?{query}")
    };
    let vrf = sign(&sign_path);
    let actual = {
        let mut serializer = url::form_urlencoded::Serializer::new(String::new());
        for (k, v) in params {
            serializer.append_pair(k, v);
        }
        serializer.append_pair("vrf", &vrf);
        serializer.finish()
    };
    let url = format!(
        "{}{}?{}",
        cfg.base_url.trim_end_matches('/'),
        path,
        actual
    );
    let mut headers = cfg.headers.clone();
    headers.insert("Accept".into(), "application/json".into());
    let text = http.get_text(&url, &headers, None).await?;
    serde_json::from_str::<Value>(&text)
        .map_err(|e| SourceError::ParseMismatch(format!("MangaFire JSON error: {e}")))
}

fn poster(item: &Value) -> Option<String> {
    let p = item.get("poster")?;
    p.get("large")
        .or_else(|| p.get("medium"))
        .or_else(|| p.get("small"))
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn manga_from(cfg: &SourceConfig, item: &Value) -> Option<Manga> {
    let hid = item.get("hid")?.as_str()?;
    let slug = item.get("slug").and_then(Value::as_str);
    let title = item.get("title")?.as_str()?;
    Some(Manga {
        id: hid.to_string(),
        title: title.to_string(),
        url: format!(
            "{}/title/{}{}",
            cfg.base_url.trim_end_matches('/'),
            hid,
            slug.map(|s| format!("-{s}")).unwrap_or_default()
        ),
        cover_url: poster(item),
        author: None,
        description: None,
        genres: Vec::new(),
        status: None,
    })
}

pub async fn popular(http: &HttpClient, cfg: &SourceConfig, page: u32) -> Result<Vec<Manga>> {
    let data = api_get(
        http,
        cfg,
        "/api/titles",
        &[
            ("order[views_30d]", "desc".into()),
            ("languages[]", lang_code(&cfg.lang).into()),
            ("page", page.to_string()),
            ("limit", "50".into()),
        ],
    )
    .await?;
    let items = data
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::ParseMismatch("MangaFire popular missing items".into()))?;
    let out: Vec<Manga> = items.iter().filter_map(|i| manga_from(cfg, i)).collect();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(
            "MangaFire popular returned 0 items".into(),
        ));
    }
    Ok(out)
}

pub async fn search(
    http: &HttpClient,
    cfg: &SourceConfig,
    query: &str,
    page: u32,
    _filters: &crate::model::SearchFilters,
) -> Result<Vec<Manga>> {
    let mut params: Vec<(&str, String)> = vec![
        ("languages[]", lang_code(&cfg.lang).into()),
        ("page", page.to_string()),
        ("limit", "50".into()),
    ];
    if !query.trim().is_empty() {
        params.push(("keyword", query.trim().to_string()));
    }
    let data = api_get(http, cfg, "/api/titles", &params).await?;
    let items = data
        .get("items")
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::ParseMismatch("MangaFire search missing items".into()))?;
    let out: Vec<Manga> = items.iter().filter_map(|i| manga_from(cfg, i)).collect();
    if out.is_empty() && !query.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaFire search returned 0 items for '{query}'"
        )));
    }
    Ok(out)
}

fn hid_from_url(url: &str) -> Option<String> {
    let parsed = url::Url::parse(url).ok()?;
    let last = parsed.path_segments()?.filter(|s| !s.is_empty()).next_back()?;
    Some(if last.contains('.') {
        last.rsplit('.').next().unwrap_or(last).to_string()
    } else {
        last.split('-').next().unwrap_or(last).to_string()
    })
}

pub async fn details(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Manga> {
    let hid = hid_from_url(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaFire bad url: {url}")))?;
    let data = api_get(http, cfg, &format!("/api/titles/{hid}"), &[]).await?;
    let d = data
        .get("data")
        .ok_or_else(|| SourceError::ParseMismatch("MangaFire details missing data".into()))?;
    let mut m = manga_from(cfg, d).ok_or_else(|| {
        SourceError::ParseMismatch("MangaFire details missing title".into())
    })?;
    m.author = d
        .get("authors")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(|x| x.get("title").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .filter(|s| !s.is_empty());
    let synopsis = d
        .get("synopsisHtml")
        .and_then(Value::as_str)
        .map(|html| {
            let doc = scraper::Html::parse_fragment(html);
            let sel = scraper::Selector::parse("body").unwrap();
            doc.select(&sel)
                .next()
                .map(|e| e.text().collect::<Vec<_>>().join(" "))
                .unwrap_or_else(|| html.to_string())
        });
    m.description = synopsis;
    let mut genres = Vec::new();
    if let Some(t) = d.get("type").and_then(Value::as_str) {
        let mut c = t.chars();
        if let Some(f) = c.next() {
            genres.push(f.to_uppercase().collect::<String>() + c.as_str());
        }
    }
    for key in ["genres", "demographics", "themes"] {
        if let Some(arr) = d.get(key).and_then(Value::as_array) {
            for g in arr {
                if let Some(t) = g.get("title").and_then(Value::as_str) {
                    genres.push(t.to_string());
                }
            }
        }
    }
    m.genres = genres;
    m.status = Some(
        match d.get("status").and_then(Value::as_str).unwrap_or("").to_lowercase().as_str() {
            "releasing" => "ongoing",
            "finished" => "completed",
            "on_hiatus" => "hiatus",
            "discontinued" => "cancelled",
            _ => "unknown",
        }
        .to_string(),
    );
    Ok(m)
}

pub async fn chapters(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Chapter>> {
    let hid = hid_from_url(url)
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaFire bad url: {url}")))?;
    let lang = lang_code(&cfg.lang);
    let mut all = Vec::new();
    let mut page = 1u32;
    loop {
        let data = api_get(
            http,
            cfg,
            &format!("/api/titles/{hid}/chapters"),
            &[
                ("language", lang.to_string()),
                ("sort", "number".into()),
                ("order", "desc".into()),
                ("page", page.to_string()),
                ("limit", "200".into()),
            ],
        )
        .await?;
        if let Some(items) = data.get("items").and_then(Value::as_array) {
            all.extend(items.iter().cloned());
        }
        let last = data
            .get("meta")
            .and_then(|m| m.get("lastPage"))
            .and_then(Value::as_u64)
            .unwrap_or(1) as u32;
        if page >= last {
            break;
        }
        page += 1;
    }
    let base = url.trim_end_matches('/');
    let mut out = Vec::new();
    for item in &all {
        let Some(id) = item.get("id").and_then(Value::as_u64) else { continue };
        let number = item.get("number").and_then(Value::as_f64).unwrap_or(0.0);
        let num_text = format!("{}", number)
            .trim_end_matches(".0")
            .to_string();
        let mut name = format!("Ch. {num_text}");
        if let Some(n) = item.get("name").and_then(Value::as_str) {
            if !n.is_empty() {
                name.push_str(" - ");
                name.push_str(n);
            }
        }
        out.push(Chapter {
            id: id.to_string(),
            name,
            url: format!("{base}/{id}-chapter-{num_text}-{lang}"),
            number: Some(number as f32),
            date_upload: item
                .get("createdAt")
                .and_then(Value::as_i64)
                .map(|ts| (ts * 1000).to_string()),
        });
    }
    out.reverse();
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaFire chapters empty at {url}"
        )));
    }
    Ok(out)
}

pub async fn pages(http: &HttpClient, cfg: &SourceConfig, url: &str) -> Result<Vec<Page>> {
    let parsed = url::Url::parse(url)
        .map_err(|_| SourceError::ParseMismatch(format!("MangaFire bad chapter url: {url}")))?;
    let last = parsed
        .path_segments()
        .and_then(|s| s.filter(|x| !x.is_empty()).next_back())
        .ok_or_else(|| SourceError::ParseMismatch("MangaFire chapter id missing".into()))?;
    let id = last
        .split('-')
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .ok_or_else(|| SourceError::ParseMismatch(format!("MangaFire bad chapter id: {last}")))?;
    let data = api_get(http, cfg, &format!("/api/chapters/{id}"), &[]).await?;
    let pages = data
        .get("data")
        .and_then(|d| d.get("pages"))
        .and_then(Value::as_array)
        .ok_or_else(|| SourceError::ParseMismatch("MangaFire pages missing".into()))?;
    let mut out = Vec::new();
    for p in pages {
        if let Some(u) = p.get("url").and_then(Value::as_str) {
            out.push(Page {
                index: out.len(),
                image_url: u.to_string(),
                referer: Some(url.to_string()),
                headers: HashMap::new(),
            });
        }
    }
    if out.is_empty() {
        return Err(SourceError::ParseMismatch(format!(
            "MangaFire pages empty at {url}"
        )));
    }
    Ok(out)
}
