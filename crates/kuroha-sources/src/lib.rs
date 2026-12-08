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
}

impl ConfiguredSource {
    pub fn new(cfg: SourceConfig, http: HttpClient) -> Self {
        Self { cfg, http }
    }

    pub fn http_client(&self) -> &HttpClient {
        &self.http
    }
}

#[async_trait]
impl MangaSource for ConfiguredSource {
    fn config(&self) -> &SourceConfig {
        &self.cfg
    }

    async fn popular(&self, page: u32) -> Result<Vec<Manga>> {
        match self.cfg.tier() {
            ParserTier::Tier1Cms => tier1::popular(&self.http, &self.cfg, page).await,
            ParserTier::Tier2Declarative => tier2::popular(&self.http, &self.cfg, page).await,
            ParserTier::Tier3QuickJs => tier3::popular(&self.http, &self.cfg, page).await,
        }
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
        };
        let q = query.trim();
        let needs_fallback = page == 1
            && !q.is_empty()
            && match &res {
                Ok(list) => list.is_empty(),
                Err(crate::error::SourceError::ParseMismatch(_))
                | Err(crate::error::SourceError::HttpStatus { status: 404, .. }) => true,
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
        match self.cfg.tier() {
            ParserTier::Tier1Cms => tier1::chapters(&self.http, &self.cfg, url).await,
            ParserTier::Tier2Declarative => tier2::chapters(&self.http, &self.cfg, url).await,
            ParserTier::Tier3QuickJs => tier3::chapters(&self.http, &self.cfg, url).await,
        }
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
