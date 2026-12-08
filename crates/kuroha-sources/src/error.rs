use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Categorized failure modes for live source verification and health monitoring.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCategory {
    /// DNS resolution failure, NXDOMAIN, connection refused, or HTTP 404/410 on base URL.
    DeadDomain,
    /// HTTP 403/503 with Cloudflare/Turnstile/anti-bot challenge markers.
    CloudflareBlocked,
    /// Site responded 200 OK, but expected CSS selectors, JSON paths, or API fields matched nothing.
    SelectorMismatch,
    /// Requires unsupported JS execution, DRM, or custom tile descrambling.
    UnsupportedJsOrDrm,
    /// HTTP 5xx, TLS error, or network timeout.
    NetworkOrServer,
    /// Image endpoint returned non-image bytes (e.g. HTML error page or empty body).
    InvalidImage,
    /// Configuration or script error.
    ConfigError,
}

impl std::fmt::Display for FailureCategory {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::DeadDomain => write!(f, "dead_domain"),
            Self::CloudflareBlocked => write!(f, "cloudflare_blocked"),
            Self::SelectorMismatch => write!(f, "selector_mismatch"),
            Self::UnsupportedJsOrDrm => write!(f, "unsupported_js_or_drm"),
            Self::NetworkOrServer => write!(f, "network_or_server"),
            Self::InvalidImage => write!(f, "invalid_image"),
            Self::ConfigError => write!(f, "config_error"),
        }
    }
}

#[derive(Debug, Error)]
pub enum SourceError {
    #[error("HTTP error {status} for {url}")]
    HttpStatus {
        status: u16,
        url: String,
        cloudflare: bool,
    },

    #[error("Network/transport error for {url}: {message}")]
    Network {
        url: String,
        message: String,
        is_dns: bool,
    },

    #[error("Selector or parse mismatch: {0}")]
    ParseMismatch(String),

    #[error("Unsupported JS/DRM requirement: {0}")]
    UnsupportedJs(String),

    #[error("Invalid image data from {url}: {reason}")]
    InvalidImage { url: String, reason: String },

    #[error("Cryptographic verification failed: {0}")]
    Crypto(String),

    #[error("Configuration error: {0}")]
    Config(String),

    #[error("QuickJS runtime error: {0}")]
    QuickJs(String),

    #[error("{0}")]
    Notice(String),
}

impl SourceError {
    pub fn category(&self) -> FailureCategory {
        match self {
            Self::HttpStatus {
                status,
                cloudflare: true,
                ..
            } if *status == 403 || *status == 503 || *status == 429 => {
                FailureCategory::CloudflareBlocked
            }
            Self::HttpStatus { status: 404 | 410, .. } => FailureCategory::DeadDomain,
            Self::HttpStatus { status: 403, .. } => FailureCategory::CloudflareBlocked,
            Self::HttpStatus { .. } => FailureCategory::NetworkOrServer,
            Self::Network { is_dns: true, .. } => FailureCategory::DeadDomain,
            Self::Network { .. } => FailureCategory::NetworkOrServer,
            Self::ParseMismatch(_) => FailureCategory::SelectorMismatch,
            Self::UnsupportedJs(_) => FailureCategory::UnsupportedJsOrDrm,
            Self::InvalidImage { .. } => FailureCategory::InvalidImage,
            Self::Config(_) | Self::Crypto(_) => FailureCategory::ConfigError,
            Self::QuickJs(_) => FailureCategory::UnsupportedJsOrDrm,
            Self::Notice(_) => FailureCategory::SelectorMismatch,
        }
    }
}

pub type Result<T> = std::result::Result<T, SourceError>;
