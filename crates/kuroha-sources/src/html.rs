use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use regex::Regex;
use scraper::{ElementRef, Html, Selector};
use std::collections::{HashMap, HashSet};
use std::sync::{OnceLock, RwLock};
use url::Url;

static SELECTOR_CACHE: OnceLock<RwLock<HashMap<String, Option<Selector>>>> = OnceLock::new();

fn cached_selector(css: &str) -> Option<Selector> {
    let cache = SELECTOR_CACHE.get_or_init(|| RwLock::new(HashMap::with_capacity(128)));
    if let Ok(guard) = cache.read() {
        if let Some(found) = guard.get(css) {
            return found.clone();
        }
    }
    let parsed = Selector::parse(css).ok();
    if let Ok(mut guard) = cache.write() {
        if guard.len() >= 1024 {
            guard.clear();
        }
        guard.insert(css.to_string(), parsed.clone());
    }
    parsed
}

pub fn parse_html(html: &str) -> Html {
    Html::parse_document(html)
}

pub fn select<'a>(doc: &'a Html, css: &str) -> Vec<ElementRef<'a>> {
    let Some(sel) = cached_selector(css) else {
        return Vec::new();
    };
    doc.select(&sel).collect()
}

pub fn select_in<'a>(el: ElementRef<'a>, css: &str) -> Vec<ElementRef<'a>> {
    let Some(sel) = cached_selector(css) else {
        return Vec::new();
    };
    el.select(&sel).collect()
}

/// Split a comma-separated CSS selector list in priority order (ignoring commas inside `[...]` or `(...)`).
fn split_css_priority(css: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth_sq = 0usize;
    let mut depth_paren = 0usize;
    let mut start = 0usize;
    for (i, ch) in css.char_indices() {
        match ch {
            '[' => depth_sq += 1,
            ']' => depth_sq = depth_sq.saturating_sub(1),
            '(' => depth_paren += 1,
            ')' => depth_paren = depth_paren.saturating_sub(1),
            ',' if depth_sq == 0 && depth_paren == 0 => {
                let s = css[start..i].trim();
                if !s.is_empty() {
                    parts.push(s);
                }
                start = i + 1;
            }
            _ => {}
        }
    }
    let tail = css[start..].trim();
    if !tail.is_empty() {
        parts.push(tail);
    }
    parts
}

/// Returns true if a scraped title string is just a UI badge (e.g. "HOT", "NEW", "18+ NSFW").
pub fn is_badge_text(s: &str) -> bool {
    let low = s.trim().to_ascii_lowercase();
    matches!(
        low.as_str(),
        "hot"
            | "new"
            | "18+"
            | "18+ nsfw"
            | "nsfw"
            | "adult"
            | "color"
            | "full color"
            | "up"
            | "end"
            | "raw"
            | "vip"
            | "free"
            | "ongoing"
            | "completed"
            | "latest"
            | "hiatus"
            | "dropped"
            | "manhwa"
            | "manga"
            | "manhua"
            | "webtoon"
            | "comic"
            | "comics"
            | "series"
            | "read"
            | "read now"
            | "read first"
            | "read first chap"
            | "read last chap"
            | "first chapter"
            | "latest chapter"
            | "for readers 18 and over."
            | "for readers 18 and over"
            | "18 and over"
    )
}

pub fn first_text(el: ElementRef<'_>, css: &str) -> Option<String> {
    for part in split_css_priority(css) {
        let Some(sel) = cached_selector(part) else {
            continue;
        };
        for matched in el.select(&sel) {
            let mut txt = clean_text(&matched.text().collect::<Vec<_>>().join(" "));
            if txt.is_empty() {
                if let Some(enc) = matched.value().attr("data-enc") {
                    if let Ok(bytes) = B64.decode(enc.trim()) {
                        txt = clean_text(&String::from_utf8_lossy(&bytes));
                    }
                }
            }
            if !txt.is_empty() && !is_badge_text(&txt) {
                return Some(txt);
            }
        }
    }
    None
}

pub fn doc_first_text(doc: &Html, css: &str) -> Option<String> {
    for part in split_css_priority(css) {
        let Some(sel) = cached_selector(part) else {
            continue;
        };
        for matched in doc.select(&sel) {
            let mut txt = clean_text(&matched.text().collect::<Vec<_>>().join(" "));
            if txt.is_empty() {
                if let Some(enc) = matched.value().attr("data-enc") {
                    if let Ok(bytes) = B64.decode(enc.trim()) {
                        txt = clean_text(&String::from_utf8_lossy(&bytes));
                    }
                }
            }
            if !txt.is_empty() && !is_badge_text(&txt) {
                return Some(txt);
            }
        }
    }
    None
}

pub fn first_attr(el: ElementRef<'_>, css: &str, attr: &str) -> Option<String> {
    for part in split_css_priority(css) {
        let Some(sel) = cached_selector(part) else {
            continue;
        };
        for matched in el.select(&sel) {
            if let Some(val) = matched.value().attr(attr) {
                let s = val.trim();
                if !s.is_empty() && !(attr == "title" && is_badge_text(s)) {
                    return Some(s.to_string());
                }
            }
        }
    }
    None
}

/// Extract an image URL from an `<img>` element using prioritized lazy-load attributes.
pub fn extract_image_attr(el: ElementRef<'_>, attrs: &[String], base_url: &str) -> Option<String> {
    for attr in attrs {
        if let Some(raw) = el.value().attr(attr.as_str()) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() && !trimmed.starts_with("data:image/") {
                if let Some(resolved) = resolve_url(base_url, trimmed) {
                    return Some(resolved);
                }
            }
        }
    }
    // Fallback to highest-resolution srcset / data-srcset candidate
    if let Some(srcset) = el.value().attr("srcset").or_else(|| el.value().attr("data-srcset")) {
        let best = srcset
            .split(',')
            .filter_map(|token| {
                let mut parts = token.trim().split_whitespace();
                let raw_url = parts.next()?.trim();
                if raw_url.is_empty()
                    || raw_url.starts_with("data:image/")
                    || raw_url.starts_with("about:")
                {
                    return None;
                }
                let score = parts
                    .next()
                    .and_then(|s| s.trim_end_matches(['w', 'x']).parse::<f32>().ok())
                    .unwrap_or(1.0);
                let resolved = resolve_url(base_url, raw_url)?;
                Some((resolved, score))
            })
            .max_by(|a, b| a.1.partial_cmp(&b.1).unwrap_or(std::cmp::Ordering::Equal))
            .map(|(u, _)| u);
        if best.is_some() {
            return best;
        }
    }
    // Fallback to CSS inline style background-image: url(...) (used by FmReader div.img-in-ratio, etc.)
    if let Some(style) = el.value().attr("style") {
        let lower = style.to_ascii_lowercase();
        if let Some(pos) = lower.find("url(") {
            let rest = &style[pos + 4..];
            if let Some(end) = rest.find(')') {
                let raw_url = rest[..end].trim().trim_matches(|c| c == '\'' || c == '"');
                if !raw_url.is_empty() && !raw_url.starts_with("data:image/") {
                    if let Some(resolved) = resolve_url(base_url, raw_url) {
                        return Some(resolved);
                    }
                }
            }
        }
    }
    None
}

pub fn resolve_url(base: &str, href: &str) -> Option<String> {
    let href = href.trim();
    if href.is_empty() || href.starts_with("javascript:") || href == "#" {
        return None;
    }
    let safe_href = if href.contains(' ') {
        std::borrow::Cow::Owned(href.replace(' ', "%20"))
    } else {
        std::borrow::Cow::Borrowed(href)
    };
    let href = safe_href.as_ref();
    if href.starts_with("//") {
        let scheme = if base.starts_with("http://") { "http:" } else { "https:" };
        let joined = format!("{scheme}{href}");
        return Some(Url::parse(&joined).map(|u| u.to_string()).unwrap_or(joined));
    }
    if href.starts_with("http://") || href.starts_with("https://") {
        return Some(Url::parse(href).map(|u| u.to_string()).unwrap_or_else(|_| href.to_string()));
    }
    let base_url = Url::parse(base).ok()?;
    base_url.join(href).ok().map(|u| u.to_string())
}

pub fn extract_chapter_number(name: &str) -> Option<f32> {
    static CH_RE: OnceLock<Regex> = OnceLock::new();
    static NUM_RE: OnceLock<Regex> = OnceLock::new();
    let re = CH_RE.get_or_init(|| {
        Regex::new(r"(?i)(?:ch(?:apter)?\.?\s*|#)(\d+(?:\.\d+)?)").expect("chapter regex")
    });
    if let Some(cap) = re.captures(name) {
        return cap.get(1)?.as_str().parse::<f32>().ok();
    }
    let num_re = NUM_RE.get_or_init(|| Regex::new(r"(\d+(?:\.\d+)?)").expect("num regex"));
    num_re
        .captures(name)
        .and_then(|c| c.get(1))
        .and_then(|m| m.as_str().parse::<f32>().ok())
}

/// Collapse whitespace in a text node collection.
pub fn clean_text(raw: &str) -> String {
    if raw.contains('<') && raw.contains('>') {
        let mut stripped = String::with_capacity(raw.len());
        let mut in_tag = false;
        for ch in raw.chars() {
            match ch {
                '<' => in_tag = true,
                '>' => {
                    in_tag = false;
                    stripped.push(' ');
                }
                _ if !in_tag => stripped.push(ch),
                _ => {}
            }
        }
        return stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    }
    raw.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn absolute_image_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?i)(?:https?:)?//[^\s"'<>\\]+?\.(?:jpe?g|png|webp|gif|avif|bmp)(?:\?[^\s"'<>\\]*)?"#,
        )
        .expect("valid image url regex")
    })
}

fn relative_image_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r#"(?i)(?:["'(=\s])(/[^\s"'<>\\]+?\.(?:jpe?g|png|webp|gif|avif|bmp)(?:\?[^\s"'<>\\]*)?)"#,
        )
        .expect("valid relative image url regex")
    })
}

fn chapter_hint_re() -> &'static regex::Regex {
    static RE: OnceLock<regex::Regex> = OnceLock::new();
    RE.get_or_init(|| {
        regex::Regex::new(
            r"(?i)(?:\b(?:chapter|chap\.?\s*\d|ch\.?\s*\d|episode|ep\.?\s*\d|b[oö]l[uü]m|cap[ií]tulo|chapitre|volume|vol\.?\s*\d|read)\b|第\s*\d+\s*[话話回巻卷章]|\d+\s*[话話回巻卷章화])",
        )
        .expect("valid chapter hint regex")
    })
}

fn is_image_path(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let path = lower.split(['?', '#']).next().unwrap_or(&lower);
    [".jpg", ".jpeg", ".png", ".webp", ".gif", ".avif", ".bmp"]
        .iter()
        .any(|ext| path.ends_with(ext))
}

/// Reject assets that are UI chrome, icons, flags, or placeholders rather than manga covers.
/// Upgrade WordPress/CDN thumbnail URLs (e.g. `-150x200.jpg`, `?resize=`, `?w=`) to full-res covers.
pub fn normalize_cover_url(raw: &str) -> String {
    static THUMB_SIZE_RE: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    let re = THUMB_SIZE_RE.get_or_init(|| {
        regex::Regex::new(r"-\d{2,4}x\d{2,4}(\.[a-zA-Z0-9]+)(?:\?.*)?$").expect("valid thumb regex")
    });
    let mut s = re.replace(raw.trim(), "$1").into_owned();
    for param in ["?resize=", "?w=", "?fit=", "?zoom="] {
        if let Some(pos) = s.find(param) {
            s.truncate(pos);
            break;
        }
    }
    s
}

pub fn is_junk_cover_image(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    let path = lower.split('?').next().unwrap_or(&lower);
    path.ends_with(".svg")
        || [
            "logo", "icon", "favicon", "avatar", "loader", "spinner", "discord", "banner",
            "badge", "flag-", "/flags/", "placeholder", "no-image", "pixel", "1x1", "transparent",
            "blank", "gravatar", "emoji", "sprite", "dflazy",
        ]
        .iter()
        .any(|needle| lower.contains(needle))
}

/// Reject assets that are almost never manga pages (chrome, ads, avatars, covers).
fn is_junk_image(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    [
        "logo", "avatar", "favicon", "icon", "sprite", "placeholder", "spinner", "emoji",
        "gravatar", "advert", "/ads/", "/ad/", "banner", "badge", "pixel", "blank", "loading",
        "1x1", "transparent", "thumbnail", "/thumb", "-thumb", "_thumb", "cover",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
}

/// URLs that look like they belong to a chapter image CDN path.
fn looks_like_chapter_asset(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if [
        "/chapter", "/uploads/", "/wp-content/", "/manga", "/comic", "/read", "/images/",
        "/image/", "/img", "/cdn", "/media", "/pages/", "/page/", "/scan", "/data/",
        "/system/", "/releases/", "/storage/",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return true;
    }
    let filename = lower.rsplit('/').next().unwrap_or(&lower);
    regex::Regex::new(r"(?i)^(?:p|page|img|image|0?)\d{1,4}[._-]")
        .map(|re| re.is_match(filename))
        .unwrap_or(false)
}

fn in_chrome(el: ElementRef<'_>) -> bool {
    el.ancestors().any(|node| {
        node.value()
            .as_element()
            .map(|e| matches!(e.name(), "header" | "nav" | "footer" | "aside"))
            .unwrap_or(false)
    })
}

fn tiny_img(el: ElementRef<'_>) -> bool {
    let dim = |name: &str| {
        el.value()
            .attr(name)
            .and_then(|v| v.trim().parse::<u32>().ok())
    };
    matches!((dim("width"), dim("height")), (Some(w), _) if w > 0 && w < 80)
        || matches!((dim("width"), dim("height")), (_, Some(h)) if h > 0 && h < 80)
}

/// Pull every plausible image URL out of raw HTML, including JSON/JS-embedded ones.
pub fn extract_image_urls(html: &str, base_url: &str) -> Vec<String> {
    let normalized = html
        .replace("\\/", "/")
        .replace("\\u002F", "/")
        .replace("\\u002f", "/");
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for cap in absolute_image_re().find_iter(&normalized) {
        let raw = cap.as_str().trim_end_matches(['"', '\'', ')', ',', ';']);
        if let Some(url) = resolve_url(base_url, raw) {
            if seen.insert(url.clone()) {
                out.push(url);
            }
        }
    }
    for cap in relative_image_re().captures_iter(&normalized) {
        if let Some(raw) = cap.get(1) {
            if let Some(url) = resolve_url(base_url, raw.as_str()) {
                if seen.insert(url.clone()) {
                    out.push(url);
                }
            }
        }
    }
    out
}

/// Universal chapter-page image extraction: content `<img>` tags first, then script/JSON URLs.
pub fn collect_page_images(
    doc: &Html,
    html: &str,
    base_url: &str,
    attrs: &[String],
) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();

    for img in select(doc, "img") {
        if in_chrome(img) || tiny_img(img) {
            continue;
        }
        let Some(url) = extract_image_attr(img, attrs, base_url) else {
            continue;
        };
        if !is_image_path(&url) || is_junk_image(&url) {
            continue;
        }
        if seen.insert(url.clone()) {
            out.push(url);
        }
    }

    for url in extract_image_urls(html, base_url) {
        if !is_image_path(&url) || is_junk_image(&url) || !looks_like_chapter_asset(&url) {
            continue;
        }
        if seen.insert(url.clone()) {
            out.push(url);
        }
    }
    out
}

/// Universal chapter-link extraction keyed on href hints and link text (Chapter/Bölüm/…).
pub fn collect_chapter_links(doc: &Html, base_url: &str, page_url: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for a in select(doc, "a[href]") {
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let Some(url) = resolve_url(base_url, href) else {
            continue;
        };
        if url == page_url {
            continue;
        }
        let lower = url.to_ascii_lowercase();
        let trimmed_lower = lower.trim_end_matches('/');
        if lower.contains("/genre")
            || lower.contains("-genre")
            || lower.contains("/tag")
            || lower.contains("-tag")
            || lower.contains("/author")
            || lower.contains("/artist")
            || lower.contains("/login")
            || lower.contains("/register")
            || lower.contains("/search")
            || lower.contains("/page/")
            || trimmed_lower.ends_with("/chapters")
            || trimmed_lower.ends_with("/chapters/added")
            || trimmed_lower.ends_with("/chapters/latest")
            || trimmed_lower.ends_with("/chapters/recent")
            || trimmed_lower.ends_with("/chapters/popular")
            || lower.contains("facebook.com")
            || lower.contains("twitter.com")
            || lower.contains("discord.")
            || lower.contains("t.me/")
            || lower.contains("patreon.com")
            || lower.contains("ko-fi.com")
            || lower.contains("paypal.")
        {
            continue;
        }
        let text = clean_text(&a.text().collect::<Vec<_>>().join(" "));
        let title_attr = a.value().attr("title").map(clean_text).unwrap_or_default();
        let name = if !text.is_empty() { text } else { title_attr };
        let href_hint = lower.contains("/chapter")
            || lower.contains("-chapter-")
            || lower.contains("_chapter_")
            || lower.contains("/chapters/")
            || lower.contains("/read/")
            || lower.contains("/view/")
            || lower.contains("/episode")
            || lower.contains("/bolum")
            || lower.contains("/bölüm")
            || lower.contains("/capitulo")
            || lower.contains("/capítulo")
            || lower.contains("/chapitre")
            || lower.contains("/leer/")
            || lower.contains("/ver/")
            || lower.contains("/scan/");
        if !href_hint && !chapter_hint_re().is_match(&name) {
            continue;
        }
        // Avoid treating nav menu / CTA button labels ("Read", "Read First", "Chapter List") as chapter links.
        let name_low = name.trim().to_ascii_lowercase();
        if matches!(
            name_low.as_str(),
            "read"
                | "read first"
                | "read last"
                | "read now"
                | "read online"
                | "read manga"
                | "start reading"
                | "continue reading"
                | "first chapter"
                | "last chapter"
                | "chapter list"
                | "chapters"
                | "all chapters"
                | "manga list"
        ) || (!href_hint && name.len() < 2)
        {
            continue;
        }
        if !seen.insert(url.clone()) {
            continue;
        }
        out.push((url, name));
    }
    out
}

/// Heuristic: does this URL point at a chapter/reader page rather than a series page?
pub fn looks_like_chapter_url(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    if [
        "chapter", "/read/", "/view/", "episode", "-bolum-", "/bolum/", "capitulo", "capítulo",
        "chapitre", "/leer/", "/ver/", "-chapter", "chapter-",
    ]
    .iter()
    .any(|needle| lower.contains(needle))
    {
        return true;
    }
    let Ok(parsed) = Url::parse(url) else {
        return false;
    };
    let segments: Vec<&str> = parsed
        .path_segments()
        .map(|s| s.filter(|p| !p.is_empty()).collect())
        .unwrap_or_default();
    let roots = ["manga", "comic", "series", "manhwa", "webtoon", "komik", "serie"];
    if let Some(idx) = segments.iter().position(|s| roots.contains(&s.to_ascii_lowercase().as_str())) {
        if segments.len().saturating_sub(idx + 1) <= 1 {
            return false;
        }
        // Extra segments after the series root are only a chapter when the final
        // segment itself looks like a chapter. `/manga/<id>/<slug>` is a series URL.
        let last = segments.last().copied().unwrap_or_default();
        let numeric = !last.is_empty() && last.chars().all(|c| c.is_ascii_digit());
        let ends_number = last
            .rsplit(['-', '_'])
            .next()
            .map(|tail| !tail.is_empty() && tail.chars().all(|c| c.is_ascii_digit()))
            .unwrap_or(false);
        return chapter_hint_re().is_match(last) || numeric || ends_number;
    }
    false
}

/// Universal series-card extraction (URL, title, and nearby `<img>` cover).
pub fn collect_manga_cards(
    doc: &Html,
    base_url: &str,
    page_url: &str,
    image_attrs: &[String],
) -> Vec<(String, String, Option<String>)> {
    let default_attrs: Vec<String> = if image_attrs.is_empty() {
        vec![
            "data-src".into(),
            "data-lazy-src".into(),
            "data-original".into(),
            "src".into(),
        ]
    } else {
        image_attrs.to_vec()
    };

    let mut out: Vec<(String, String, Option<String>)> = Vec::new();
    let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for a in select(doc, "a[href]") {
        let Some(href) = a.value().attr("href") else {
            continue;
        };
        let Some(url) = resolve_url(base_url, href) else {
            continue;
        };
        if url == page_url {
            continue;
        }
        let lower = url.to_ascii_lowercase();
        let series_hint = lower.contains("/manga/")
            || lower.contains("/comic/")
            || lower.contains("/comics/")
            || lower.contains("/series/")
            || lower.contains("/manhwa/")
            || lower.contains("/manhua/")
            || lower.contains("/webtoon/")
            || lower.contains("/komik/")
            || lower.contains("/truyen/")
            || lower.contains("/title/")
            || lower.contains("/title-detail/")
            || lower.contains("/book/")
            || lower.contains("/novel/")
            || lower.contains("/seri/")
            || lower.contains("/catalog/")
            || lower.contains("/g/")
            || lower.contains("/gallery/")
            || lower.contains("/doujin")
            || lower.contains("/hentai/")
            || lower.contains("/album")
            || lower.contains("/read/")
            || lower.contains("/view/")
            || lower.contains("/detail/")
            || lower.contains("/work/")
            || lower.contains("/works/")
            || lower.contains("/toon/")
            || lower.contains("/obra/")
            || lower.contains("/reader/")
            || lower.contains("/manga-")
            || lower.contains("/comic-")
            || lower.contains("/series-")
            || lower.contains("/webtoon-");
        if !series_hint {
            continue;
        }
        if lower.contains("chapter")
            || lower.contains("episode")
            || looks_like_chapter_url(&url)
            || lower.contains("/genre")
            || lower.contains("-genre")
            || lower.contains("/tag")
            || lower.contains("-tag")
            || lower.contains("/author")
            || lower.contains("/artist")
            || lower.contains("/page/")
            || lower.contains("/login")
            || lower.contains("/register")
            || lower.contains("/search")
            || lower.contains("/manga-list")
            || lower.contains("/list-")
            || lower.contains("/directory")
            || lower.ends_with("/manga/")
            || lower.ends_with("/comic/")
            || lower.ends_with("/series/")
            || lower.ends_with("/komik/")
            || lower.ends_with("/manhwa/")
            || lower.ends_with("/webtoon/")
        {
            continue;
        }

        // Look for cover <img> inside <a>, or inside up to 3 ancestor card containers
        let find_cover = |el: ElementRef<'_>| -> Option<String> {
            select_in(el, "img")
                .into_iter()
                .filter(|img| !tiny_img(*img))
                .find_map(|img| {
                    extract_image_attr(img, &default_attrs, base_url)
                        .filter(|u| !is_junk_cover_image(u))
                        .map(|u| normalize_cover_url(&u))
                })
                .or_else(|| {
                    select_in(el, "source[srcset], source[data-srcset]")
                        .into_iter()
                        .find_map(|s| {
                            s.value()
                                .attr("data-srcset")
                                .or_else(|| s.value().attr("srcset"))
                                .and_then(|v| v.split(',').next())
                                .and_then(|v| v.split_whitespace().next())
                                .and_then(|u| resolve_url(base_url, u))
                                .filter(|u| !is_junk_cover_image(u))
                        })
                })
        };

        let mut cover = find_cover(a);
        if cover.is_none() {
            let mut cur = a.parent().and_then(ElementRef::wrap);
            for _ in 0..3 {
                let Some(anc) = cur else { break };
                let imgs = select_in(anc, "img");
                if imgs.len() <= 3 {
                    if let Some(c) = imgs
                        .into_iter()
                        .filter(|img| !tiny_img(*img))
                        .find_map(|img| {
                            extract_image_attr(img, &default_attrs, base_url)
                                .filter(|u| !is_junk_cover_image(u))
                        })
                    {
                        cover = Some(c);
                        break;
                    }
                } else {
                    break;
                }
                cur = anc.parent().and_then(ElementRef::wrap);
            }
        }

        // If we already saw this URL without a cover, hydrate its cover from this duplicate link!
        if let Some(&idx) = seen.get(&url) {
            if out[idx].2.is_none() && cover.is_some() {
                out[idx].2 = cover;
            }
            continue;
        }

        let attr_title = a.value().attr("title").map(clean_text).filter(|s| s.len() >= 2 && !is_badge_text(s));
        let img_alt = select_in(a, "img[alt]")
            .into_iter()
            .next()
            .and_then(|img| img.value().attr("alt"))
            .map(clean_text)
            .filter(|s| s.len() >= 2 && !is_badge_text(s));
        let text = clean_text(&a.text().collect::<Vec<_>>().join(" "));
        let text_ok = (text.len() >= 2 && !is_badge_text(&text)).then_some(text);
        let aria = a.value().attr("aria-label").map(clean_text).filter(|s| s.len() >= 2 && !is_badge_text(s));

        let Some(title) = attr_title.or(img_alt).or(text_ok).or(aria) else {
            continue;
        };
        if title.len() < 2 || is_badge_text(&title) || chapter_hint_re().is_match(&title) {
            continue;
        }
        if out.len() >= 30 {
            continue;
        }
        seen.insert(url.clone(), out.len());
        out.push((url, title, cover));
    }
    if out.is_empty() {
        let base_host = url::Url::parse(base_url)
            .ok()
            .and_then(|u| u.host_str().map(|s| s.to_ascii_lowercase()));
        for a in select(doc, "a[href]") {
            let Some(href) = a.value().attr("href") else {
                continue;
            };
            let Some(url) = resolve_url(base_url, href) else {
                continue;
            };
            if url == page_url {
                continue;
            }
            let Ok(parsed) = url::Url::parse(&url) else {
                continue;
            };
            if base_host.as_deref() != parsed.host_str().map(|s| s.to_ascii_lowercase()).as_deref() {
                continue;
            }
            let path = parsed.path().trim_matches('/');
            if path.is_empty() || path.contains('.') && is_image_path(path) {
                continue;
            }
            let lower = url.to_ascii_lowercase();
            if lower.contains("chapter")
                || lower.contains("episode")
                || looks_like_chapter_url(&url)
                || lower.contains("/genre")
                || lower.contains("/tag")
                || lower.contains("/category")
                || lower.contains("/author")
                || lower.contains("/artist")
                || lower.contains("/page/")
                || lower.contains("/login")
                || lower.contains("/register")
                || lower.contains("/search")
                || lower.contains("/about")
                || lower.contains("/privacy")
                || lower.contains("/terms")
                || lower.contains("/contact")
                || lower.contains("/dmca")
                || lower.contains("/discord")
            {
                continue;
            }
            let cover = select_in(a, "img")
                .into_iter()
                .filter(|img| !tiny_img(*img))
                .find_map(|img| {
                    extract_image_attr(img, &default_attrs, base_url)
                        .filter(|u| !is_junk_cover_image(u))
                        .map(|u| normalize_cover_url(&u))
                });
            let Some(cover_url) = cover else {
                continue;
            };
            if let Some(&idx) = seen.get(&url) {
                if out[idx].2.is_none() {
                    out[idx].2 = Some(cover_url);
                }
                continue;
            }
            let attr_title = a.value().attr("title").map(clean_text).filter(|s| s.len() >= 2 && !is_badge_text(s));
            let img_alt = select_in(a, "img[alt]")
                .into_iter()
                .next()
                .and_then(|img| img.value().attr("alt"))
                .map(clean_text)
                .filter(|s| s.len() >= 2 && !is_badge_text(s));
            let text = clean_text(&a.text().collect::<Vec<_>>().join(" "));
            let text_ok = (text.len() >= 2 && !is_badge_text(&text)).then_some(text);
            let Some(title) = attr_title.or(img_alt).or(text_ok) else {
                continue;
            };
            if title.len() < 2 || is_badge_text(&title) || chapter_hint_re().is_match(&title) {
                continue;
            }
            if out.len() >= 30 {
                break;
            }
            seen.insert(url.clone(), out.len());
            out.push((url, title, Some(cover_url)));
        }
    }
    out
}

/// Universal series-link extraction from a listing/home page.
pub fn collect_manga_links(doc: &Html, base_url: &str, page_url: &str) -> Vec<(String, String)> {
    collect_manga_cards(doc, base_url, page_url, &[])
        .into_iter()
        .map(|(u, t, _)| (u, t))
        .collect()
}

/// Fallback cover extractor: returns the first non-UI/non-logo `<img>` on a details or listing page.
pub fn first_content_image(doc: &Html, base_url: &str, image_attrs: &[String]) -> Option<String> {
    let default_attrs: Vec<String> = if image_attrs.is_empty() {
        vec![
            "data-src".into(),
            "data-lazy-src".into(),
            "data-original".into(),
            "src".into(),
        ]
    } else {
        image_attrs.to_vec()
    };
    for img in select(doc, "img") {
        if in_chrome(img) || tiny_img(img) {
            continue;
        }
        let Some(url) = extract_image_attr(img, &default_attrs, base_url) else {
            continue;
        };
        if is_junk_cover_image(&url) {
            continue;
        }
        return Some(normalize_cover_url(&url));
    }
    None
}

/// Best-effort document title from OpenGraph / `<title>` / first `<h1>`.
pub fn meta_title(doc: &Html) -> Option<String> {
    for sel in [
        "meta[property='og:title']",
        "meta[name='og:title']",
        "meta[name='twitter:title']",
    ] {
        if let Some(content) = select(doc, sel)
            .first()
            .and_then(|m| m.value().attr("content"))
            .map(clean_text)
            .filter(|s| !s.is_empty())
        {
            return Some(content);
        }
    }
    doc_first_text(doc, "h1").or_else(|| doc_first_text(doc, "title"))
}

/// Best-effort cover image from OpenGraph / Twitter meta tags.
pub fn meta_image(doc: &Html, base_url: &str) -> Option<String> {
    for sel in [
        "meta[property='og:image']",
        "meta[name='og:image']",
        "meta[name='twitter:image']",
    ] {
        if let Some(content) = select(doc, sel)
            .first()
            .and_then(|m| m.value().attr("content"))
            .and_then(|raw| resolve_url(base_url, raw))
            .filter(|u| !is_junk_cover_image(u))
        {
            return Some(normalize_cover_url(&content));
        }
    }
    None
}

/// Best-effort synopsis/description from OpenGraph / standard meta description.
pub fn meta_description(doc: &Html) -> Option<String> {
    for sel in [
        "meta[property='og:description']",
        "meta[name='description']",
        "meta[name='twitter:description']",
    ] {
        if let Some(content) = select(doc, sel)
            .first()
            .and_then(|m| m.value().attr("content"))
            .map(clean_text)
            .filter(|s| s.len() >= 10)
        {
            return Some(content);
        }
    }
    None
}

/// Unpack Dean Edwards `eval(function(p,a,c,k,e,d){...}(...))` scripts embedded in HTML.
pub fn unpack_packer_scripts(html: &str) -> String {
    let Ok(re) = regex::Regex::new(
        r#"(?s)eval\(function\(p,a,c,k,e,[dr]\)\{.*?\}\('((?:[^'\\]|\\.)*)',(\d+),(\d+),'((?:[^'\\]|\\.)*)'\.split\('\|'\)"#,
    ) else {
        return String::new();
    };
    fn encode_base(mut n: usize, radix: usize) -> String {
        const DIGITS: &[u8] = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ";
        if radix <= 1 || radix > DIGITS.len() {
            return n.to_string();
        }
        let mut buf = Vec::new();
        loop {
            buf.push(DIGITS[n % radix]);
            n /= radix;
            if n == 0 {
                break;
            }
        }
        buf.reverse();
        String::from_utf8(buf).unwrap_or_default()
    }
    let Ok(word_re) = regex::Regex::new(r"\b[0-9a-zA-Z]+\b") else {
        return String::new();
    };
    let mut out = String::new();
    for cap in re.captures_iter(html) {
        let payload = cap[1]
            .replace("\\'", "'")
            .replace("\\\"", "\"")
            .replace("\\\\", "\\");
        let radix: usize = cap[2].parse().unwrap_or(36);
        let count: usize = cap[3].parse().unwrap_or(0);
        let dict: Vec<&str> = cap[4].split('|').collect();
        let mut map = std::collections::HashMap::with_capacity(count);
        for i in 0..count {
            if let Some(&word) = dict.get(i) {
                if !word.is_empty() {
                    map.insert(encode_base(i, radix), word);
                }
            }
        }
        let unpacked = word_re.replace_all(&payload, |m: &regex::Captures| {
            let tok = &m[0];
            map.get(tok).copied().unwrap_or(tok).to_string()
        });
        out.push_str(&unpacked);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod packer_tests {
    use super::unpack_packer_scripts;
    #[test]
    fn test_unpack_packer_basic() {
        let s = r#"eval(function(p,a,c,k,e,d){return p}('1.0({"k":"abc"});',2,2,'start|ReaderBlob'.split('|'),0,{}))"#;
        let out = unpack_packer_scripts(s);
        assert!(out.contains("ReaderBlob.start({\"k\":\"abc\"})"), "got: {out}");
        if let Ok(html) = std::fs::read_to_string("/tmp/lh.html") {
            let u = unpack_packer_scripts(&html);
            assert!(!u.is_empty(), "unpacked empty for lh.html");
            assert!(u.contains("ReaderBlob.start"), "no ReaderBlob.start in unpacked: {}", &u[..u.len().min(300)]);
        }
    }
}
