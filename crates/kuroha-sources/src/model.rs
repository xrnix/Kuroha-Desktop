use serde::{Deserialize, Serialize};
use std::collections::HashMap;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manga {
    pub id: String,
    pub title: String,
    pub url: String,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Chapter {
    pub id: String,
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub number: Option<f32>,
    #[serde(default)]
    pub date_upload: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Page {
    pub index: usize,
    pub image_url: String,
    #[serde(default)]
    pub referer: Option<String>,
    #[serde(default)]
    pub headers: HashMap<String, String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SearchFilters {
    #[serde(default)]
    pub genres: Vec<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub sort: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ImageFormat {
    Jpeg,
    Png,
    WebP,
    Gif,
    Avif,
}

#[derive(Debug, Clone)]
pub struct ImageData {
    pub bytes: Vec<u8>,
    pub format: ImageFormat,
    pub content_type: Option<String>,
}

impl ImageData {
    /// Detect image format strictly from magic bytes.
    pub fn detect_format(bytes: &[u8]) -> Option<ImageFormat> {
        if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
            Some(ImageFormat::Jpeg)
        } else if bytes.len() >= 8
            && bytes[0..8] == [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A]
        {
            Some(ImageFormat::Png)
        } else if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
            Some(ImageFormat::WebP)
        } else if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
            Some(ImageFormat::Gif)
        } else if bytes.len() >= 12 && &bytes[4..8] == b"ftyp" && &bytes[8..12] == b"avif" {
            Some(ImageFormat::Avif)
        } else {
            None
        }
    }
}

/// Which parser tier executes a source configuration.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ParserTier {
    Tier1Cms,
    Tier2Declarative,
    Tier3QuickJs,
}

/// Supported Tier 1 generic CMS template engines.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CmsEngine {
    Madara,
    MangaThemesia,
    MangaDexApi,
    HeanCms,
    WpComics,
    FoolSlide,
    Guya,
    ZeistManga,
    Keyoapp,
    Mmrcms,
    MangaBox,
    FmReader,
    PizzaReader,
    Liliana,
    ZManga,
    OneManga,
    Iken,
    Manga18,
    GalleryAdults,
    Madtheme,
    Hotcomics,
    AnimeBootstrap,
    Scan,
    Natsu,
    Batoto,
    Gattsu,
    MangaWorld,
    ComiciViewer,
    GigaViewer,
    MangaHub,
    McCms,
    Grouple,
    SinMh,
    MangaCatalog,
    MangaBall,
    MangaDot,
    LeagueOfLegends,
    HentaiRun,
    ComicFury,
    TheLibraryOfOhara,
    Hentai3,
    HentaiHand,
    MangaMillion,
    GlobalComix,
    NamiComi,
    MangaPlus,
    MangaFire,
    CinBlue,
    Plumics,
    Xcomic,
    ToonSpace,
    PornPics,
    Swarm,
    MangaLotus,
    SexKomix2,
    Webcomics,
    FsiComics,
    Niadd,
    MyReadingManga,
    Webtoons,
    Toomics,
    AhriGallery,
    Yaoime,
    SimplyHentai,
    ComicoMoe,
    Toonsutra,
    AsuraScans,
    Manhwa18Net,
    MangaPlusCreators,
    ZinMangaArt,
    Masonry,
    RawSpa,
    DuckScans,
    Atsumaru,
    RokuHentai,
    Kemono,
    SoloManga,
    DbMultiverse,
    MangaPill,
    TcbScans,
    NineHentai,
    Mangatown,
    Tapas,
    Comix,
    MangaSwat,
    Komga,
    Kavita,
}

/// Optional CSS selector / path overrides for Tier 1 CMS engines.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SelectorOverrides {
    #[serde(default)]
    pub popular_url: Option<String>,
    #[serde(default)]
    pub search_url: Option<String>,
    #[serde(default)]
    pub popular_item: Option<String>,
    #[serde(default)]
    pub popular_title: Option<String>,
    #[serde(default)]
    pub popular_link: Option<String>,
    #[serde(default)]
    pub popular_cover: Option<String>,
    #[serde(default)]
    pub details_title: Option<String>,
    #[serde(default)]
    pub details_author: Option<String>,
    #[serde(default)]
    pub details_desc: Option<String>,
    #[serde(default)]
    pub details_cover: Option<String>,
    #[serde(default)]
    pub details_genres: Option<String>,
    #[serde(default)]
    pub chapter_item: Option<String>,
    #[serde(default)]
    pub chapter_link: Option<String>,
    #[serde(default)]
    pub chapter_date: Option<String>,
    #[serde(default)]
    pub page_img: Option<String>,
    #[serde(default)]
    pub use_new_chapter_endpoint: Option<bool>,
    #[serde(default)]
    pub api_base: Option<String>,
}

/// Tier 2 declarative extraction rule (HTML CSS selector or JSON pointer).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DeclarativeSpec {
    pub popular_url: String,
    pub search_url: String,
    #[serde(default)]
    pub mode: DeclarativeMode,
    /// For HTML mode: CSS selector for each manga card
    #[serde(default)]
    pub list_selector: Option<String>,
    #[serde(default)]
    pub title_selector: Option<String>,
    #[serde(default)]
    pub link_selector: Option<String>,
    #[serde(default)]
    pub cover_selector: Option<String>,
    /// For JSON mode: JSON pointer (e.g. "/data") to array of items
    #[serde(default)]
    pub json_list_path: Option<String>,
    #[serde(default)]
    pub json_id_field: Option<String>,
    #[serde(default)]
    pub json_title_field: Option<String>,
    #[serde(default)]
    pub json_url_template: Option<String>,
    #[serde(default)]
    pub json_cover_template: Option<String>,
    #[serde(default)]
    pub json_cover_field: Option<String>,
    /// Details & Chapters
    #[serde(default)]
    pub details_url_template: Option<String>,
    #[serde(default)]
    pub details_title_selector: Option<String>,
    #[serde(default)]
    pub details_desc_selector: Option<String>,
    #[serde(default)]
    pub details_author_selector: Option<String>,
    #[serde(default)]
    pub chapter_list_selector: Option<String>,
    #[serde(default)]
    pub chapter_link_selector: Option<String>,
    #[serde(default)]
    pub chapters_url_template: Option<String>,
    #[serde(default)]
    pub json_chapters_path: Option<String>,
    #[serde(default)]
    pub json_chapter_id_field: Option<String>,
    #[serde(default)]
    pub json_chapter_name_field: Option<String>,
    #[serde(default)]
    pub json_chapter_url_template: Option<String>,
    /// Pages
    #[serde(default)]
    pub pages_url_template: Option<String>,
    #[serde(default)]
    pub page_img_selector: Option<String>,
    #[serde(default)]
    pub page_regex: Option<String>,
    #[serde(default)]
    pub json_pages_path: Option<String>,
    #[serde(default)]
    pub json_page_url_field: Option<String>,
    #[serde(default)]
    pub json_page_url_template: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeclarativeMode {
    #[default]
    Html,
    Json,
    NextRsc,
}

/// Unified external source configuration loaded from a signed repository.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SourceConfig {
    pub id: String,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    #[serde(default)]
    pub nsfw: bool,
    #[serde(default)]
    pub requires_webview: bool,
    #[serde(default)]
    pub headers: HashMap<String, String>,
    #[serde(default = "default_lazy_attrs")]
    pub image_attrs: Vec<String>,
    #[serde(default)]
    pub engine: Option<CmsEngine>,
    #[serde(default)]
    pub selectors: SelectorOverrides,
    #[serde(default)]
    pub declarative: Option<DeclarativeSpec>,
    #[serde(default)]
    pub script: Option<String>,
    #[serde(default)]
    pub origin_repo: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
}

fn default_lazy_attrs() -> Vec<String> {
    vec![
        "data-sr-image-original".to_string(),
        "data-src".to_string(),
        "data-lazy-src".to_string(),
        "data-lzl-src".to_string(),
        "data-cfsrc".to_string(),
        "data-original".to_string(),
        "src".to_string(),
    ]
}

impl SourceConfig {
    pub fn tier(&self) -> ParserTier {
        if self.script.is_some() {
            ParserTier::Tier3QuickJs
        } else if self.declarative.is_some() {
            ParserTier::Tier2Declarative
        } else {
            ParserTier::Tier1Cms
        }
    }
}

/// Ed25519-signed repository index container.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SignedIndex {
    /// Base64-encoded UTF-8 JSON of `IndexPayload`.
    pub data: String,
    /// Base64-encoded 64-byte Ed25519 signature over `data` bytes (or raw decoded payload).
    pub sig: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IndexPayload {
    pub version: u32,
    pub generated_at: String,
    pub sources: Vec<SourceConfig>,
}
