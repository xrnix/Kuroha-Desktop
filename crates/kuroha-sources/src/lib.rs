pub mod crypto;
pub mod error;
pub mod html;
pub mod http;
pub mod model;
pub mod tier1;
pub mod tier2;
pub mod tier3;

use async_trait::async_trait;
use error::Result;
use http::HttpClient;
use model::{
    Chapter, ImageData, IndexPayload, Manga, Page, ParserTier, SearchFilters, SignedIndex,
    SourceConfig,
};

#[async_trait]
pub trait MangaSource: Send + Sync {
    fn config(&self) -> &SourceConfig;
    async fn popular(&self, page: u32) -> Result<Vec<Manga>>;
    async fn search(&self, query: &str, page: u32, filters: &SearchFilters) -> Result<Vec<Manga>>;
    async fn details(&self, url: &str) -> Result<Manga>;
    async fn chapters(&self, url: &str) -> Result<Vec<Chapter>>;
    async fn pages(&self, url: &str) -> Result<Vec<Page>>;
    async fn fetch_image(&self, page: &Page) -> Result<ImageData>;
}

pub struct ConfiguredSource {
    cfg: SourceConfig,
    http: HttpClient,
    page1_urls: std::sync::Mutex<Option<std::collections::HashSet<String>>>,
}

impl ConfiguredSource {
    pub fn new(cfg: SourceConfig, http: HttpClient) -> Self {
        Self {
            cfg,
            http,
            page1_urls: std::sync::Mutex::new(None),
        }
    }

    pub fn http_client(&self) -> &HttpClient {
        &self.http
    }
}

fn norm_url_key(u: &str) -> String {
    u.trim().trim_end_matches('/').to_ascii_lowercase()
}

fn dedup_manga(items: Vec<Manga>) -> Vec<Manga> {
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    let mut out = Vec::with_capacity(items.len());
    for m in items {
        let key = norm_url_key(&m.url);
        if !key.is_empty() && seen.insert(key) {
            out.push(m);
        }
    }
    out
}

fn is_bogus_chapter_entry(ch: &Chapter, base_url: &str) -> bool {
    let u = norm_url_key(&ch.url);
    let b = norm_url_key(base_url);
    if u.is_empty() || u == b || u.starts_with('#') || u.starts_with("javascript:") {
        return true;
    }
    const BAD_PATHS: &[&str] = &[
        "/login", "/register", "/signup", "/bookmark", "/genre/", "/genres/",
        "/tag/", "/tags/", "/category/", "/author/", "/search", "/contact",
        "/dmca", "/privacy", "/terms", "/about", "/discord", "/faq",
        "/manga-list", "/popular", "/latest", "/history", "/profile",
    ];
    if BAD_PATHS.iter().any(|p| u.contains(p)) {
        return true;
    }
    let name = ch.name.trim().to_ascii_lowercase();
    matches!(
        name.as_str(),
        "" | "home" | "login" | "register" | "sign in" | "sign up" | "next" | "prev" | "previous"
            | "popular" | "latest" | "genres" | "search" | "contact" | "about" | "dmca"
            | "privacy" | "terms" | "discord" | "bookmarks" | "bookmark" | "history"
            | "manga list" | "menu" | "read" | "read first" | "read last"
    )
}

fn sanitize_chapters(items: Vec<Chapter>, base_url: &str, manga_url: &str) -> Vec<Chapter> {
    let mut seen = std::collections::HashSet::with_capacity(items.len());
    let mut deduped = Vec::with_capacity(items.len());
    for ch in items {
        if is_bogus_chapter_entry(&ch, base_url) {
            continue;
        }
        let key = norm_url_key(&ch.url);
        if seen.insert(key) {
            deduped.push(ch);
        }
    }
    let manga_key = norm_url_key(manga_url);
    if deduped.len() >= 2 {
        let non_self: Vec<Chapter> = deduped
            .iter()
            .filter(|c| norm_url_key(&c.url) != manga_key)
            .cloned()
            .collect();
        if !non_self.is_empty() {
            return non_self;
        }
    }
    deduped
}

#[async_trait]
impl MangaSource for ConfiguredSource {
    fn config(&self) -> &SourceConfig {
        &self.cfg
    }

    async fn popular(&self, page: u32) -> Result<Vec<Manga>> {
        let res = match self.cfg.tier() {
            ParserTier::Tier1Cms => tier1::popular(&self.http, &self.cfg, page).await,
            ParserTier::Tier2Declarative => tier2::popular(&self.http, &self.cfg, page).await,
            ParserTier::Tier3QuickJs => tier3::popular(&self.http, &self.cfg, page).await,
        };
        let list = res.map(dedup_manga)?;
        if page == 1 {
            let keys: std::collections::HashSet<String> =
                list.iter().map(|m| norm_url_key(&m.url)).collect();
            if let Ok(mut guard) = self.page1_urls.lock() {
                *guard = Some(keys);
            }
            return Ok(list);
        }
        if !list.is_empty() {
            if let Ok(guard) = self.page1_urls.lock() {
                if let Some(p1) = guard.as_ref() {
                    let overlap = list
                        .iter()
                        .filter(|m| p1.contains(&norm_url_key(&m.url)))
                        .count();
                    if overlap * 100 / list.len() >= 70 {
                        return Ok(vec![]);
                    }
                }
            }
        }
        Ok(list)
    }

    async fn search(&self, query: &str, page: u32, filters: &SearchFilters) -> Result<Vec<Manga>> {
        let res = match self.cfg.tier() {
            ParserTier::Tier1Cms => tier1::search(&self.http, &self.cfg, query, page, filters).await,
            ParserTier::Tier2Declarative => {
                tier2::search(&self.http, &self.cfg, query, page, filters).await
            }
            ParserTier::Tier3QuickJs => {
                tier3::search(&self.http, &self.cfg, query, page, filters).await
            }
        }
        .map(dedup_manga);
        let q = query.trim();
        let needs_fallback = page == 1
            && !q.is_empty()
            && match &res {
                Ok(list) => list.is_empty(),
                Err(crate::error::SourceError::ParseMismatch(_))
                | Err(crate::error::SourceError::HttpStatus { status: 404, .. })
                | Err(crate::error::SourceError::HttpStatus { status: 500..=599, .. }) => true,
                _ => false,
            };
        if needs_fallback {
            if let Ok(pop) = self.popular(1).await {
                let q_low = q.to_ascii_lowercase();
                let filtered: Vec<Manga> = pop
                    .into_iter()
                    .filter(|m| m.title.to_ascii_lowercase().contains(&q_low))
                    .collect();
                if !filtered.is_empty() {
                    return Ok(filtered);
                }
            }
        }
        res
    }

    async fn details(&self, url: &str) -> Result<Manga> {
        match self.cfg.tier() {
            ParserTier::Tier1Cms => tier1::details(&self.http, &self.cfg, url).await,
            ParserTier::Tier2Declarative => tier2::details(&self.http, &self.cfg, url).await,
            ParserTier::Tier3QuickJs => tier3::details(&self.http, &self.cfg, url).await,
        }
    }

    async fn chapters(&self, url: &str) -> Result<Vec<Chapter>> {
        let res = match self.cfg.tier() {
            ParserTier::Tier1Cms => tier1::chapters(&self.http, &self.cfg, url).await,
            ParserTier::Tier2Declarative => tier2::chapters(&self.http, &self.cfg, url).await,
            ParserTier::Tier3QuickJs => tier3::chapters(&self.http, &self.cfg, url).await,
        };
        res.map(|chs| sanitize_chapters(chs, &self.cfg.base_url, url))
    }

    async fn pages(&self, url: &str) -> Result<Vec<Page>> {
        match self.cfg.tier() {
            ParserTier::Tier1Cms => tier1::pages(&self.http, &self.cfg, url).await,
            ParserTier::Tier2Declarative => tier2::pages(&self.http, &self.cfg, url).await,
            ParserTier::Tier3QuickJs => tier3::pages(&self.http, &self.cfg, url).await,
        }
    }

    async fn fetch_image(&self, page: &Page) -> Result<ImageData> {
        self.http
            .fetch_image(page, &self.cfg.headers, &self.cfg.base_url)
            .await
    }
}

/// Registry that loads sources exclusively from Ed25519-verified external repositories.
pub struct SourceRegistry {
    sources: Vec<SourceConfig>,
    http: HttpClient,
}

impl SourceRegistry {
    pub fn from_signed_index(
        signed: &SignedIndex,
        public_key_b64: &str,
        timeout_secs: u64,
    ) -> Result<Self> {
        let payload: IndexPayload = crypto::verify_and_decode_index(signed, public_key_b64)?;
        let http = HttpClient::new(timeout_secs)?;
        Ok(Self {
            sources: payload.sources,
            http,
        })
    }

    /// Build a verified registry while reusing an existing `HttpClient` (preserving warm
    /// TLS/HTTP2 connection pools, cookies, clearances, and short-lived text cache).
    pub fn from_signed_index_with_http(
        signed: &SignedIndex,
        public_key_b64: &str,
        http: HttpClient,
    ) -> Result<Self> {
        let payload: IndexPayload = crypto::verify_and_decode_index(signed, public_key_b64)?;
        Ok(Self {
            sources: payload.sources,
            http,
        })
    }

    pub fn from_configs_unverified(sources: Vec<SourceConfig>, timeout_secs: u64) -> Result<Self> {
        let http = HttpClient::new(timeout_secs)?;
        Ok(Self { sources, http })
    }

    pub fn len(&self) -> usize {
        self.sources.len()
    }

    pub fn is_empty(&self) -> bool {
        self.sources.is_empty()
    }

    pub fn configs(&self) -> &[SourceConfig] {
        &self.sources
    }

    pub fn http_client(&self) -> &HttpClient {
        &self.http
    }

    pub fn instantiate(&self, id: &str) -> Option<ConfiguredSource> {
        self.sources
            .iter()
            .find(|s| s.id == id)
            .map(|cfg| ConfiguredSource::new(cfg.clone(), self.http.clone()))
    }

    pub fn instantiate_all(&self) -> Vec<ConfiguredSource> {
        self.sources
            .iter()
            .map(|cfg| ConfiguredSource::new(cfg.clone(), self.http.clone()))
            .collect()
    }
}
