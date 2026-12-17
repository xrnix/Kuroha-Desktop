//! Cross-platform Google Drive sync compatible with Kuroha Android (`Replica` schema v3).
//!
//! Each device publishes its own gzipped replica (`replica_<device_id>.json.gz`) inside the hidden
//! Google Drive `appDataFolder` and merges every other device's changed replicas. Because both
//! Android and Desktop target `appDataFolder` within the same Google Cloud project, they sync
//! library entries, categories, reading history, and bookmarks seamlessly without overwriting each
//! other.

use crate::store::{
    AppPrefs, LibraryEntry, NOVEL_SOURCE_PREFIX, ReadCursor, SHELF_FLAG_AUTO_DOWNLOAD,
    SHELF_FLAG_HIDDEN, SHELF_FLAG_SKIP_UPDATES, ShelfCategory, TrackerLink, epoch_ms,
};
use flate2::Compression;
use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

const AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const USERINFO_URL: &str = "https://www.googleapis.com/oauth2/v3/userinfo";
const DRIVE_FILES_URL: &str = "https://www.googleapis.com/drive/v3/files";
const DRIVE_UPLOAD_URL: &str = "https://www.googleapis.com/upload/drive/v3/files";
const SCOPES: &str = "https://www.googleapis.com/auth/drive.appdata email profile";

const KEYRING_SVC: &str = "kuroha-gdrive";
const KEYRING_ACCT: &str = "refresh_token";

pub const REPLICA_SCHEMA: i32 = 3;
const REPLICA_PREFIX: &str = "replica_";
const REPLICA_SUFFIX: &str = ".json.gz";
const LEGACY_NAME: &str = "kuroha_sync.json";
pub const TOMBSTONE_TTL_MS: i64 = 180 * 24 * 60 * 60 * 1000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GDriveContentFlags {
    pub favourites: bool,
    pub history: bool,
    pub categories: bool,
    pub bookmarks: bool,
    #[serde(default = "default_true_val")]
    pub tracking: bool,
    #[serde(default = "default_true_val")]
    pub sources: bool,
}

#[derive(Clone, Debug)]
pub struct GDriveAuthResult {
    pub email: String,
    #[allow(dead_code)]
    pub name: String,
    #[allow(dead_code)]
    pub refresh_token: String,
}

#[derive(Clone, Debug)]
pub struct GDriveSyncOutcome {
    pub merged_series: usize,
    pub merged_categories: usize,
    pub uploaded_series: usize,
    pub remote_replicas: usize,
    pub merged_md5s: HashMap<String, String>,
    pub upload_hash: String,
    pub synced_at: i64,
}

#[derive(Clone, Debug)]
pub struct SyncedDevice {
    pub file_id: String,
    pub device_id: String,
    pub device_name: String,
    pub modified_at: String,
    pub is_current_device: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Replica {
    #[serde(default = "default_schema")]
    pub schema: i32,
    #[serde(default, rename = "device")]
    pub device_id: String,
    #[serde(default)]
    pub device_name: String,
    #[serde(default)]
    pub content: Vec<String>,
    #[serde(default)]
    pub manga: Vec<MangaBackup>,
    #[serde(default)]
    pub categories: Vec<RCategory>,
    #[serde(default)]
    pub favourites: Vec<RFavourite>,
    #[serde(default)]
    pub history: Vec<RHistory>,
    #[serde(default)]
    pub bookmarks: Vec<RBookmark>,
    #[serde(default)]
    pub scrobblings: Vec<RScrobbling>,
    #[serde(default)]
    pub stats: Vec<RStats>,
    #[serde(default)]
    pub feed: Vec<RFeed>,
    #[serde(default)]
    pub manga_prefs: Vec<RMangaPrefs>,
    #[serde(default)]
    pub prefs: Vec<RPref>,
    #[serde(default)]
    pub sources: Vec<RSource>,
    #[serde(default)]
    pub tombstones: Vec<RTombstone>,
    #[serde(default)]
    pub source_presets: Vec<RSourcePreset>,
    #[serde(default)]
    pub installed_extensions: Vec<RInstalledExtension>,
    #[serde(default)]
    pub sandboxed_extensions: Option<bool>,
    #[serde(default)]
    pub hidden_images: Vec<RHiddenImage>,
    #[serde(default)]
    pub novel_bookmarks: Vec<RNovelBookmark>,
    #[serde(default)]
    pub novel_highlights: Vec<RNovelHighlight>,
    #[serde(default)]
    pub novel_reader_prefs: Option<RNovelReaderPrefs>,
    #[serde(default)]
    pub installed_novel_plugins: Vec<RInstalledNovelPlugin>,
}

fn default_schema() -> i32 {
    REPLICA_SCHEMA
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TagBackup {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub source: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MangaBackup {
    pub id: i64,
    pub title: String,
    #[serde(default, rename = "alt_title")]
    pub alt_titles: Option<String>,
    pub url: String,
    #[serde(default)]
    pub public_url: String,
    #[serde(default = "default_rating")]
    pub rating: f32,
    #[serde(default, rename = "nsfw")]
    pub is_nsfw: bool,
    #[serde(default)]
    pub content_rating: Option<String>,
    #[serde(default)]
    pub cover_url: String,
    #[serde(default)]
    pub large_cover_url: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
    #[serde(default, rename = "author")]
    pub authors: Option<String>,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub tags: Vec<TagBackup>,
}

fn default_rating() -> f32 {
    -1.0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RCategory {
    pub uid: String,
    pub title: String,
    #[serde(default)]
    pub sort_key: i32,
    #[serde(default = "default_order")]
    pub order: String,
    #[serde(default)]
    pub track: bool,
    #[serde(default)]
    pub download_new_chapters: bool,
    #[serde(default = "default_true_val", rename = "show_in_lib")]
    pub is_visible_in_library: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub deleted_at: i64,
    #[serde(default)]
    pub v: i64,
}

fn default_order() -> String {
    "NEWEST".into()
}

fn default_true_val() -> bool {
    true
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RFavourite {
    pub manga_id: i64,
    #[serde(rename = "category")]
    pub category_uid: String,
    #[serde(default)]
    pub sort_key: i32,
    #[serde(default, rename = "pinned")]
    pub is_pinned: bool,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub deleted_at: i64,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RHistory {
    pub manga_id: i64,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub updated_at: i64,
    #[serde(default)]
    pub chapter_id: i64,
    #[serde(default)]
    pub page: i32,
    #[serde(default)]
    pub scroll: f32,
    #[serde(default)]
    pub percent: f32,
    #[serde(default, rename = "chapters")]
    pub chapters_count: i32,
    #[serde(default)]
    pub deleted_at: i64,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RBookmark {
    pub manga_id: i64,
    #[serde(default)]
    pub page_id: i64,
    #[serde(default)]
    pub chapter_id: i64,
    #[serde(default)]
    pub page: i32,
    #[serde(default)]
    pub scroll: i32,
    #[serde(default, rename = "image")]
    pub image_url: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub percent: f32,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct RTombstone {
    #[serde(default)]
    pub table: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RScrobbling {
    #[serde(default)]
    pub scrobbler: i32,
    #[serde(default)]
    pub id: i32,
    #[serde(default)]
    pub manga_id: i64,
    #[serde(default)]
    pub target_id: i64,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub chapter: i32,
    #[serde(default)]
    pub comment: Option<String>,
    #[serde(default)]
    pub rating: f32,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RStats {
    #[serde(default)]
    pub manga_id: i64,
    #[serde(default)]
    pub started_at: i64,
    #[serde(default)]
    pub duration: i64,
    #[serde(default)]
    pub pages: i32,
    #[serde(default)]
    pub chapters: i32,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RFeed {
    #[serde(default)]
    pub manga_id: i64,
    #[serde(default)]
    pub chapters: String,
    #[serde(default)]
    pub chapter_ids: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default, rename = "unread")]
    pub is_unread: bool,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RMangaPrefs {
    #[serde(default)]
    pub manga_id: i64,
    #[serde(default)]
    pub mode: i32,
    #[serde(default)]
    pub cf_brightness: f32,
    #[serde(default)]
    pub cf_contrast: f32,
    #[serde(default)]
    pub cf_invert: bool,
    #[serde(default)]
    pub cf_grayscale: bool,
    #[serde(default, rename = "cf_book")]
    pub cf_book_effect: bool,
    #[serde(default)]
    pub title_override: Option<String>,
    #[serde(default)]
    pub description_override: Option<String>,
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub cover_hash: Option<String>,
    #[serde(default, rename = "cover_ext")]
    pub cover_extension: Option<String>,
    #[serde(default)]
    pub content_rating_override: Option<String>,
    #[serde(default)]
    pub merge_scanlators: bool,
    #[serde(default)]
    pub merged_scanlators: Option<String>,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RPref {
    #[serde(default)]
    pub file: String,
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub value: Option<Value>,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RSource {
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub sort_key: i32,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub v: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RSourcePreset {
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub languages: String,
    #[serde(default)]
    pub sources: String,
    #[serde(default)]
    pub sort_key: i32,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub deleted_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RInstalledExtension {
    #[serde(default, rename = "pkg")]
    pub pkg_name: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub repo_url: Option<String>,
    #[serde(default)]
    pub sandboxed: bool,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct RHiddenImage {
    #[serde(default, rename = "hh")]
    pub hash_horizontal: i64,
    #[serde(default, rename = "hv")]
    pub hash_vertical: i64,
    #[serde(default)]
    pub mean: i32,
    #[serde(default)]
    pub aspect: f32,
    #[serde(default)]
    pub x_start: f32,
    #[serde(default)]
    pub x_end: f32,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub manga_title: Option<String>,
    #[serde(default)]
    pub page_id: Option<i64>,
    #[serde(default)]
    pub y_start: Option<f32>,
    #[serde(default)]
    pub pad_top: Option<f32>,
    #[serde(default)]
    pub pad_bottom: Option<f32>,
    #[serde(default)]
    pub removes_rows: Option<bool>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct RNovelBookmark {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub book_title: String,
    #[serde(default)]
    pub chapter_index: i32,
    #[serde(default)]
    pub chapter_title: String,
    #[serde(default)]
    pub block_index: i32,
    #[serde(default)]
    pub excerpt: String,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct RNovelHighlight {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub book_title: String,
    #[serde(default)]
    pub chapter_index: i32,
    #[serde(default)]
    pub chapter_title: String,
    #[serde(default)]
    pub block_index: i32,
    #[serde(default)]
    pub excerpt: String,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub color_key: Option<String>,
    #[serde(default)]
    pub created_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct RNovelReaderPrefs {
    #[serde(default)]
    pub font_size_sp: f32,
    #[serde(default)]
    pub line_height_multiplier: f32,
    #[serde(default)]
    pub paragraph_spacing_dp: f32,
    #[serde(default)]
    pub horizontal_padding_dp: f32,
    #[serde(default)]
    pub vertical_padding_dp: f32,
    #[serde(default)]
    pub paragraph_indent_dp: f32,
    #[serde(default)]
    pub font_family: String,
    #[serde(default)]
    pub theme: String,
    #[serde(default)]
    pub custom_bg_argb: Option<i64>,
    #[serde(default)]
    pub custom_text_argb: Option<i64>,
    #[serde(default)]
    pub text_align: String,
    #[serde(default)]
    pub is_rtl: bool,
    #[serde(default)]
    pub bionic_reading: bool,
    #[serde(default)]
    pub paged_mode: bool,
    #[serde(default)]
    pub paged_tap_gestures: bool,
    #[serde(default)]
    pub chapter_divider: bool,
    #[serde(default)]
    pub keep_screen_on: bool,
    #[serde(default)]
    pub volume_key_nav: bool,
    #[serde(default)]
    pub show_info_bar: bool,
    #[serde(default)]
    pub auto_scroll_speed: f32,
    #[serde(default)]
    pub tts_speed: f32,
    #[serde(default)]
    pub tts_pitch: f32,
    #[serde(default)]
    pub tts_language_tag: Option<String>,
    #[serde(default)]
    pub tts_voice_name: Option<String>,
    #[serde(default)]
    pub bottom_bar_controls: Vec<String>,
    #[serde(default)]
    pub updated_at: i64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct RInstalledNovelPlugin {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub lang: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub site: String,
    #[serde(default)]
    pub icon_url: String,
    #[serde(default)]
    pub script_url: String,
}

/// Persisted local novel sync state stored in `<data_dir>/novel_sync_state.json`.
/// Ensures Android <-> Desktop round-trips never drop bookmarks, highlights, plugin manifests,
/// or Android-only reader preferences even before desktop UI exposes every feature.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct NovelSyncState {
    #[serde(default)]
    pub bookmarks: Vec<RNovelBookmark>,
    #[serde(default)]
    pub highlights: Vec<RNovelHighlight>,
    #[serde(default)]
    pub plugin_manifests: Vec<RInstalledNovelPlugin>,
    #[serde(default)]
    pub last_reader_prefs: Option<RNovelReaderPrefs>,
}

const LOCAL_EPUB_SOURCE: &str = "NOVEL___local_epub__";
const NOVEL_SYNC_STATE_FILE: &str = "novel_sync_state.json";

/// Returns `true` for local manga sources or local EPUB/file novel sources that must never be
/// exported to or imported from Google Drive replicas.
pub fn is_local_source(source: &str, url: &str) -> bool {
    let s = source.trim();
    let u = url.trim();
    s.eq_ignore_ascii_case("local")
        || s.eq_ignore_ascii_case(LOCAL_EPUB_SOURCE)
        || s.eq_ignore_ascii_case("__local_epub__")
        || s.to_ascii_lowercase().starts_with("novel___local_")
        || u.starts_with("file://")
}

pub fn load_novel_sync_state(data_dir: &std::path::Path) -> NovelSyncState {
    let path = data_dir.join(NOVEL_SYNC_STATE_FILE);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn save_novel_sync_state(data_dir: &std::path::Path, state: &NovelSyncState) {
    let _ = std::fs::create_dir_all(data_dir);
    let path = data_dir.join(NOVEL_SYNC_STATE_FILE);
    let tmp = data_dir.join(format!("{NOVEL_SYNC_STATE_FILE}.tmp"));
    if let Ok(json) = serde_json::to_string_pretty(state) {
        if std::fs::write(&tmp, json).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

pub fn collect_installed_novel_plugins() -> Vec<RInstalledNovelPlugin> {
    if !crate::services::novel_addon::is_installed() {
        return Vec::new();
    }
    crate::services::novel_addon::get_installed_plugins()
        .unwrap_or_default()
        .into_iter()
        .map(|p| RInstalledNovelPlugin {
            id: p.id,
            name: p.name,
            lang: p.lang,
            version: p.version,
            site: p.site,
            icon_url: p.icon_url,
            script_url: p.script_url,
        })
        .collect()
}

pub fn export_novel_reader_prefs(
    prefs: &AppPrefs,
    base: Option<&RNovelReaderPrefs>,
) -> RNovelReaderPrefs {
    let mut out = base.cloned().unwrap_or_default();
    out.font_size_sp = f32::from(prefs.novel_font_size.clamp(12, 32));
    out.line_height_multiplier = f32::from(prefs.novel_line_height.clamp(110, 250)) / 100.0;
    out.paragraph_spacing_dp = f32::from(prefs.novel_para_spacing);
    if !prefs.novel_font_family.eq_ignore_ascii_case("custom") {
        out.font_family = prefs.novel_font_family.clone();
    } else if out.font_family.is_empty() {
        out.font_family = "serif".to_string();
    }
    out.theme = prefs.novel_theme.clone();
    out.text_align = prefs.novel_text_align.clone();
    out.paragraph_indent_dp = if prefs.novel_first_line_indent {
        if out.paragraph_indent_dp > 0.0 {
            out.paragraph_indent_dp
        } else {
            24.0
        }
    } else {
        0.0
    };
    out.bionic_reading = prefs.novel_bionic;
    out.show_info_bar = prefs.novel_show_meta;
    out.updated_at = prefs.novel_prefs_updated_at.max(out.updated_at);
    out
}

pub fn populate_replica_novel_sync(
    replica: &mut Replica,
    prefs: &AppPrefs,
    data_dir: &std::path::Path,
) {
    let state = load_novel_sync_state(data_dir);
    replica.novel_bookmarks = state.bookmarks;
    replica.novel_highlights = state.highlights;
    replica.novel_reader_prefs = Some(export_novel_reader_prefs(
        prefs,
        state.last_reader_prefs.as_ref(),
    ));
    replica.installed_novel_plugins = collect_installed_novel_plugins();
}

pub fn merge_novel_sync_from_replicas(
    replicas: &[Replica],
    prefs: &mut AppPrefs,
    state: &mut NovelSyncState,
) {
    // 1. Merge novel bookmarks by id (latest created_at wins)
    let mut bm_by_id: HashMap<String, RNovelBookmark> = state
        .bookmarks
        .drain(..)
        .filter(|b| !b.id.is_empty())
        .map(|b| (b.id.clone(), b))
        .collect();
    for rep in replicas {
        for bm in &rep.novel_bookmarks {
            if bm.id.is_empty() {
                continue;
            }
            bm_by_id
                .entry(bm.id.clone())
                .and_modify(|existing| {
                    if bm.created_at >= existing.created_at {
                        *existing = bm.clone();
                    }
                })
                .or_insert_with(|| bm.clone());
        }
    }
    let mut merged_bms: Vec<RNovelBookmark> = bm_by_id.into_values().collect();
    merged_bms.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.id.cmp(&b.id)));
    state.bookmarks = merged_bms;

    // 2. Merge novel highlights by id (latest created_at wins)
    let mut hl_by_id: HashMap<String, RNovelHighlight> = state
        .highlights
        .drain(..)
        .filter(|h| !h.id.is_empty())
        .map(|h| (h.id.clone(), h))
        .collect();
    for rep in replicas {
        for hl in &rep.novel_highlights {
            if hl.id.is_empty() {
                continue;
            }
            hl_by_id
                .entry(hl.id.clone())
                .and_modify(|existing| {
                    if hl.created_at >= existing.created_at {
                        *existing = hl.clone();
                    }
                })
                .or_insert_with(|| hl.clone());
        }
    }
    let mut merged_hls: Vec<RNovelHighlight> = hl_by_id.into_values().collect();
    merged_hls.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| a.id.cmp(&b.id)));
    state.highlights = merged_hls;

    // 3. Merge incoming novel plugin manifests into local manifest cache (no JS binaries)
    let mut plugin_by_id: HashMap<String, RInstalledNovelPlugin> = state
        .plugin_manifests
        .drain(..)
        .filter(|p| !p.id.is_empty())
        .map(|p| (p.id.clone(), p))
        .collect();
    for rep in replicas {
        for pl in &rep.installed_novel_plugins {
            if pl.id.is_empty() {
                continue;
            }
            plugin_by_id.insert(pl.id.clone(), pl.clone());
        }
    }
    let mut merged_plugins: Vec<RInstalledNovelPlugin> = plugin_by_id.into_values().collect();
    merged_plugins.sort_by(|a, b| a.id.cmp(&b.id));
    state.plugin_manifests = merged_plugins;

    // 4. LWW merge for shared novel reader prefs by updated_at (never overwriting device-local font paths)
    let newest_remote = replicas
        .iter()
        .filter_map(|r| r.novel_reader_prefs.as_ref())
        .max_by_key(|p| p.updated_at);
    if let Some(remote) = newest_remote {
        if remote.updated_at > prefs.novel_prefs_updated_at {
            if remote.font_size_sp > 0.0 {
                prefs.novel_font_size = remote.font_size_sp.round().clamp(12.0, 32.0) as u8;
            }
            if remote.line_height_multiplier > 0.0 {
                prefs.novel_line_height =
                    (remote.line_height_multiplier * 100.0).round().clamp(110.0, 250.0) as u8;
            }
            if remote.paragraph_spacing_dp >= 0.0 {
                prefs.novel_para_spacing = remote.paragraph_spacing_dp.round().clamp(0.0, 48.0) as u8;
            }
            if !remote.font_family.trim().is_empty()
                && !remote.font_family.eq_ignore_ascii_case("custom")
            {
                prefs.novel_font_family = remote.font_family.clone();
            }
            if !remote.theme.trim().is_empty() {
                prefs.novel_theme = remote.theme.clone();
            }
            if !remote.text_align.trim().is_empty() {
                prefs.novel_text_align = remote.text_align.clone();
            }
            prefs.novel_first_line_indent = remote.paragraph_indent_dp > 0.0;
            prefs.novel_bionic = remote.bionic_reading;
            prefs.novel_show_meta = remote.show_info_bar;
            prefs.novel_prefs_updated_at = remote.updated_at;
            state.last_reader_prefs = Some(remote.clone());
        } else if state.last_reader_prefs.is_none() {
            state.last_reader_prefs = Some(remote.clone());
        }
    }
}

pub fn merge_and_persist_novel_sync(
    replicas: &[Replica],
    prefs: &mut AppPrefs,
    data_dir: &std::path::Path,
) {
    let mut state = load_novel_sync_state(data_dir);
    merge_novel_sync_from_replicas(replicas, prefs, &mut state);
    save_novel_sync_state(data_dir, &state);
}

/// Lightweight source descriptor passed from `ExtensionRegistry` for cross-platform source mapping.
#[derive(Clone, Debug, Default)]
pub struct SourceCatalogEntry {
    pub id: String,
    pub name: String,
    pub lang: String,
    pub pkg: String,
    pub base_url: String,
}

#[derive(Clone, Debug, Default)]
pub struct SourceMapper {
    prefer_rust: bool,
    by_id: HashMap<String, SourceCatalogEntry>,
    rust_by_norm: HashMap<String, Vec<SourceCatalogEntry>>,
    rust_by_host: HashMap<String, Vec<SourceCatalogEntry>>,
    rust_by_mihon_id: HashMap<String, Vec<SourceCatalogEntry>>,
    mihon_id_by_rust_id: HashMap<String, String>,
    jvm_by_norm: HashMap<String, Vec<SourceCatalogEntry>>,
    jvm_by_host: HashMap<String, Vec<SourceCatalogEntry>>,
}

/// Pure-Rust RFC 1321 MD5 digest (used to compute Tachiyomi/Mihon's 64-bit `HttpSource.generateId`).
fn md5_digest(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22,
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20,
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23,
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const K: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613, 0xfd469501,
        0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193, 0xa679438e, 0x49b40821,
        0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d, 0x02441453, 0xd8a1e681, 0xe7d3fbc8,
        0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed, 0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a,
        0xfffa3942, 0x8771f681, 0x6d9d6122, 0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70,
        0x289b7ec6, 0xeaa127fa, 0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665,
        0xf4292244, 0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb, 0xeb86d391,
    ];
    let mut msg = input.to_vec();
    let bit_len = (msg.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while (msg.len() % 64) != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (0x67452301u32, 0xefcdab89u32, 0x98badcfeu32, 0x10325476u32);
    for chunk in msg.chunks_exact(64) {
        let mut m = [0u32; 16];
        for (i, w) in m.iter_mut().enumerate() {
            *w = u32::from_le_bytes([
                chunk[i * 4],
                chunk[i * 4 + 1],
                chunk[i * 4 + 2],
                chunk[i * 4 + 3],
            ]);
        }
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);
        for i in 0..64 {
            let (f, g) = match i {
                0..=15 => ((b & c) | ((!b) & d), i),
                16..=31 => ((d & b) | ((!d) & c), (5 * i + 1) % 16),
                32..=47 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | (!d)), (7 * i) % 16),
            };
            let tmp = d;
            d = c;
            c = b;
            b = b.wrapping_add(
                a.wrapping_add(f)
                    .wrapping_add(K[i])
                    .wrapping_add(m[g])
                    .rotate_left(S[i]),
            );
            a = tmp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }
    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

/// Exact Tachiyomi/Mihon `HttpSource.generateId(name, lang, versionId)`.
pub fn mihon_source_id(name: &str, lang: &str, version_id: u32) -> String {
    let key = format!("{}/{}/{}", name.trim().to_lowercase(), lang.trim().to_lowercase(), version_id);
    let b = md5_digest(key.as_bytes());
    let val = u64::from_be_bytes([b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7]]) & 0x7FFF_FFFF_FFFF_FFFF;
    val.to_string()
}

fn default_mihon_version(norm_name: &str) -> u32 {
    match norm_name {
        "atsumaru" => 2,
        _ => 1,
    }
}

pub(crate) fn mihon_alias_names(norm_name: &str) -> &'static [&'static str] {
    match norm_name {
        "allmanga" | "allanime" => &["AllAnime", "AllManga"],
        "mangaplus" | "mangaplusbyshueisha" => &["MANGA Plus by SHUEISHA"],
        "weebcentral" => &["Weeb Central", "WeebCentral"],
        "asurascans" => &["Asura Scans", "AsuraScans"],
        "mangaball" => &["Manga Ball", "MangaBall"],
        "atsumaru" => &["Atsumaru"],
        _ => &[],
    }
}

pub(crate) fn norm_source_key(raw: &str) -> String {
    let mut s = raw.trim().to_ascii_lowercase();
    for suffix in ["_v2", "_v3", "_v4", "_v5", "_en", "_ja", "_es", "_fr", "_de", "_id", "_pt", "_ru", "_zh"] {
        if s.ends_with(suffix) {
            s.truncate(s.len() - suffix.len());
            break;
        }
    }
    let clean: String = s.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    match clean.as_str() {
        "atsumoe" => "atsumaru".to_string(),
        "mangaplusparser" => "mangaplusbyshueisha".to_string(),
        "allanime" => "allmanga".to_string(),
        _ => clean,
    }
}

fn extract_host_norm(raw_url: &str) -> Option<String> {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return None;
    }
    let after_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let host_port = after_scheme.split(['/', '?', '#']).next()?;
    let host = host_port.split(':').next()?.trim().to_ascii_lowercase();
    let host = host
        .strip_prefix("www.")
        .or_else(|| host.strip_prefix("m."))
        .unwrap_or(&host)
        .to_string();
    if host.is_empty() || !host.contains('.') {
        None
    } else {
        Some(host)
    }
}

fn pick_preferred_entry(list: &[SourceCatalogEntry]) -> Option<&SourceCatalogEntry> {
    list.iter()
        .find(|e| e.lang == "en")
        .or_else(|| list.iter().find(|e| e.lang == "all"))
        .or_else(|| list.first())
}

impl SourceMapper {
    pub fn new(entries: &[SourceCatalogEntry], prefer_rust: bool) -> Self {
        let mut mapper = Self {
            prefer_rust,
            ..Self::default()
        };
        for e in entries {
            mapper.by_id.insert(e.id.clone(), e.clone());
            let is_rust = e.id.starts_with("rs:") || e.pkg.starts_with("kuroha.rust.");
            let norm_name = norm_source_key(&e.name);
            let norm_brand = e
                .id
                .strip_prefix("rs:")
                .and_then(|rest| rest.split("::").next())
                .map(norm_source_key)
                .unwrap_or_default();
            let host = extract_host_norm(&e.base_url);

            if is_rust {
                if !norm_name.is_empty() {
                    mapper
                        .rust_by_norm
                        .entry(norm_name.clone())
                        .or_default()
                        .push(e.clone());
                }
                if !norm_brand.is_empty() {
                    mapper
                        .rust_by_norm
                        .entry(norm_brand.clone())
                        .or_default()
                        .push(e.clone());
                }
                if let Some(h) = host {
                    mapper.rust_by_host.entry(h).or_default().push(e.clone());
                }

                // Index Tachiyomi/Mihon 64-bit MD5 source IDs so MIHON_<id> from Android
                // resolves directly to the matching Rust source in rust_only / hybrid mode.
                let mut name_variants: Vec<String> = Vec::new();
                if !e.name.trim().is_empty() {
                    name_variants.push(e.name.trim().to_string());
                    if let Some((head, _)) = e.name.split_once('(') {
                        let h = head.trim();
                        if !h.is_empty() && h != e.name.trim() {
                            name_variants.push(h.to_string());
                        }
                    }
                    let no_space = e.name.replace(' ', "");
                    if !no_space.is_empty() && no_space != e.name {
                        name_variants.push(no_space);
                    }
                }
                for &alias in mihon_alias_names(&norm_name) {
                    name_variants.push(alias.to_string());
                }
                for &alias in mihon_alias_names(&norm_brand) {
                    name_variants.push(alias.to_string());
                }

                let mut langs: Vec<&str> = Vec::new();
                let elang = e.lang.trim();
                if !elang.is_empty() {
                    langs.push(elang);
                }
                if elang != "en" {
                    langs.push("en");
                }
                if elang != "all" {
                    langs.push("all");
                }

                for nv in &name_variants {
                    for &l in &langs {
                        for ver in 1..=4 {
                            let mid = mihon_source_id(nv, l, ver);
                            let bucket = mapper.rust_by_mihon_id.entry(mid).or_default();
                            if !bucket.iter().any(|x| x.id == e.id) {
                                bucket.push(e.clone());
                            }
                        }
                    }
                }

                // Default reverse mapping (Desktop Rust -> Android MIHON_<id>)
                let canonical_name = mihon_alias_names(&norm_name)
                    .first()
                    .copied()
                    .unwrap_or(e.name.trim());
                if !canonical_name.is_empty() {
                    let canonical_lang = if elang.is_empty() || elang == "multi" {
                        "en"
                    } else {
                        elang
                    };
                    let ver = default_mihon_version(&norm_name);
                    let mid = mihon_source_id(canonical_name, canonical_lang, ver);
                    mapper.mihon_id_by_rust_id.insert(e.id.clone(), mid);
                }
            } else {
                if !norm_name.is_empty() {
                    mapper
                        .jvm_by_norm
                        .entry(norm_name)
                        .or_default()
                        .push(e.clone());
                }
                if let Some(h) = host {
                    mapper.jvm_by_host.entry(h).or_default().push(e.clone());
                }
            }
        }
        mapper
    }

    pub fn contains_id(&self, id: &str) -> bool {
        self.by_id.contains_key(id)
    }

    /// Learn observed Android `MIHON_<id>` mappings from remote replicas so outgoing
    /// Desktop -> Android sync always prefers the exact `MIHON_<id>` installed on Android.
    pub fn learn_from_replicas(&mut self, replicas: &[Replica]) {
        for rep in replicas {
            for m in &rep.manga {
                if let Some(rest) = m.source.trim().strip_prefix("MIHON_") {
                    let num = rest.split(':').next().unwrap_or("").trim();
                    if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
                        let (desk_id, _) = self.to_desktop_source(&m.source, &m.url, &m.public_url);
                        if desk_id.starts_with("rs:") {
                            self.mihon_id_by_rust_id.insert(desk_id, num.to_string());
                        }
                    }
                }
            }
            for s in &rep.sources {
                if let Some(rest) = s.source.trim().strip_prefix("MIHON_") {
                    let num = rest.split(':').next().unwrap_or("").trim();
                    if !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()) {
                        if let Some(list) = self.rust_by_mihon_id.get(num) {
                            if let Some(best) = pick_preferred_entry(list) {
                                self.mihon_id_by_rust_id
                                    .insert(best.id.clone(), num.to_string());
                            }
                        }
                    }
                }
            }
        }
    }

    /// Map a Desktop source ID (`"12345"`, `"rs:asura_scans::en"`, `"local"`) to an Android
    /// `Replica` source ID (`"MIHON_12345"`, `"MIHON_6247824327199706550"`, `"LOCAL"`).
    pub fn to_android_source(&self, desktop_source: &str) -> String {
        let trimmed = desktop_source.trim();
        if trimmed.eq_ignore_ascii_case("local") {
            return "LOCAL".to_string();
        }
        if trimmed.starts_with(NOVEL_SOURCE_PREFIX) {
            return trimmed.to_string();
        }
        if !trimmed.is_empty() && trimmed.bytes().all(|b| b.is_ascii_digit()) {
            return format!("MIHON_{trimmed}");
        }
        if let Some(mid) = self.mihon_id_by_rust_id.get(trimmed) {
            return format!("MIHON_{mid}");
        }
        if let Some(rest) = trimmed.strip_prefix("rs:") {
            let brand = rest.split("::").next().unwrap_or(rest).trim();
            let norm = norm_source_key(brand);
            if let Some(list) = self.rust_by_norm.get(&norm) {
                if let Some(best) = pick_preferred_entry(list) {
                    if let Some(mid) = self.mihon_id_by_rust_id.get(&best.id) {
                        return format!("MIHON_{mid}");
                    }
                }
            }
            if !norm.is_empty() {
                return norm.to_ascii_uppercase();
            }
        }
        trimmed.to_string()
    }

    /// Map an Android `Replica` source ID (`"MIHON_12345"`, `"ASURASCANS"`, `"rs:mangadex::en"`)
    /// to Desktop's `(source_id, origin_label)`.
    pub fn to_desktop_source(
        &self,
        android_source: &str,
        manga_url: &str,
        public_url: &str,
    ) -> (String, String) {
        let trimmed = android_source.trim();
        if trimmed.is_empty() {
            return (String::new(), String::new());
        }
        if trimmed.eq_ignore_ascii_case("LOCAL") {
            return ("local".to_string(), "Local".to_string());
        }
        // Preserve Android/Desktop web novel sources verbatim before any manga catalog/host matching.
        if let Some(plugin_id) = trimmed.strip_prefix(NOVEL_SOURCE_PREFIX) {
            let label = if let Some(existing) = self.by_id.get(trimmed) {
                existing.name.clone()
            } else if plugin_id.is_empty() {
                "Novel".to_string()
            } else {
                plugin_id.to_string()
            };
            return (trimmed.to_string(), label);
        }

        // Check MIHON_<num> or bare numeric ID
        let mihon_num = trimmed
            .strip_prefix("MIHON_")
            .map(|rest| rest.split(':').next().unwrap_or("").trim())
            .filter(|num| !num.is_empty() && num.bytes().all(|b| b.is_ascii_digit()))
            .or_else(|| {
                if trimmed.bytes().all(|b| b.is_ascii_digit()) {
                    Some(trimmed)
                } else {
                    None
                }
            });

        if let Some(num) = mihon_num {
            // In JVM-preferred mode, use exact installed JVM source if present
            if !self.prefer_rust {
                if let Some(jvm) = self.by_id.get(num) {
                    return (num.to_string(), jvm.name.clone());
                }
            }
            // Match against Rust catalog by computed Mihon MD5 source ID
            if let Some(list) = self.rust_by_mihon_id.get(num) {
                if let Some(best) = pick_preferred_entry(list) {
                    return (best.id.clone(), best.name.clone());
                }
            }
            // Fallback: match by public_url / manga_url host
            for url in [public_url, manga_url] {
                if let Some(host) = extract_host_norm(url) {
                    if let Some(list) = self.rust_by_host.get(&host) {
                        if let Some(best) = pick_preferred_entry(list) {
                            return (best.id.clone(), best.name.clone());
                        }
                    }
                }
            }
            // Fallback to installed JVM source if present
            if let Some(jvm) = self.by_id.get(num) {
                return (num.to_string(), jvm.name.clone());
            }
            return (num.to_string(), format!("Mihon ({num})"));
        }

        if let Some(existing) = self.by_id.get(trimmed) {
            return (existing.id.clone(), existing.name.clone());
        }

        let lookup_raw = trimmed
            .strip_prefix("rs:")
            .and_then(|r| r.split("::").next())
            .unwrap_or(trimmed);
        let norm = norm_source_key(lookup_raw);

        if let Some(list) = self.rust_by_norm.get(&norm) {
            if let Some(best) = pick_preferred_entry(list) {
                return (best.id.clone(), best.name.clone());
            }
        }
        for url in [public_url, manga_url] {
            if let Some(host) = extract_host_norm(url) {
                if let Some(list) = self.rust_by_host.get(&host) {
                    if let Some(best) = pick_preferred_entry(list) {
                        return (best.id.clone(), best.name.clone());
                    }
                }
            }
        }
        if let Some(list) = self.jvm_by_norm.get(&norm) {
            if let Some(best) = pick_preferred_entry(list) {
                return (best.id.clone(), best.name.clone());
            }
        }
        for url in [public_url, manga_url] {
            if let Some(host) = extract_host_norm(url) {
                if let Some(list) = self.jvm_by_host.get(&host) {
                    if let Some(best) = pick_preferred_entry(list) {
                        return (best.id.clone(), best.name.clone());
                    }
                }
            }
        }

        (trimmed.to_string(), trimmed.to_string())
    }
}

#[derive(Clone, Debug, Deserialize)]
struct DriveFile {
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default, rename = "modifiedTime")]
    modified_time: Option<String>,
    #[serde(default, rename = "md5Checksum")]
    md5: Option<String>,
}

#[derive(Deserialize)]
struct DriveFileList {
    #[serde(default)]
    files: Vec<DriveFile>,
    #[serde(default, rename = "nextPageToken")]
    next_page_token: Option<String>,
}

#[derive(Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
}

#[derive(Deserialize)]
struct UserInfo {
    #[serde(default)]
    email: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

fn http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(45)))
            .build()
            .into()
    })
}

fn read_json_body<T: serde::de::DeserializeOwned>(body: &mut ureq::Body) -> Result<T, String> {
    let text = body
        .read_to_string()
        .map_err(|e| format!("HTTP body read error: {e}"))?;
    serde_json::from_str(&text).map_err(|e| format!("JSON decode error: {e}"))
}

fn open_system_browser(url: &str) {
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("cmd")
        .args(["/C", "start", "", url])
        .spawn();
}

include!(concat!(env!("OUT_DIR"), "/gdrive_secrets.rs"));

fn deobfuscate(enc: &[u8], key: &[u8]) -> String {
    let mut out = Vec::with_capacity(enc.len());
    for (i, &b) in enc.iter().enumerate() {
        let mask = key[i % key.len()] ^ ((i as u8).wrapping_mul(0x9E)).wrapping_add(0x5A);
        out.push(b.rotate_right(3) ^ mask);
    }
    String::from_utf8(out).unwrap_or_default()
}

pub fn resolve_client_id(pref_val: &str) -> String {
    let trimmed = pref_val.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Ok(v) = std::env::var("KUROHA_GOOGLE_CLIENT_ID") {
        let t = v.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    deobfuscate(GDRIVE_CID_ENC, GDRIVE_CID_KEY)
}

pub fn resolve_client_secret(pref_val: &str) -> String {
    let trimmed = pref_val.trim();
    if !trimmed.is_empty() {
        return trimmed.to_string();
    }
    if let Ok(v) = std::env::var("KUROHA_GOOGLE_CLIENT_SECRET") {
        let t = v.trim();
        if !t.is_empty() {
            return t.to_string();
        }
    }
    deobfuscate(GDRIVE_CSEC_ENC, GDRIVE_CSEC_KEY)
}

fn token_fallback_path(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("gdrive_refresh.tok")
}

pub fn save_refresh_token(data_dir: &std::path::Path, token: &str) {
    if crate::services::os_keyring::set(KEYRING_SVC, KEYRING_ACCT, token).is_err() {
        let path = token_fallback_path(data_dir);
        if std::fs::write(&path, token).is_ok() {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
            }
        }
    }
}

pub fn load_refresh_token(data_dir: &std::path::Path) -> Option<String> {
    if let Ok(Some(t)) = crate::services::os_keyring::get(KEYRING_SVC, KEYRING_ACCT) {
        if !t.trim().is_empty() {
            return Some(t);
        }
    }
    std::fs::read_to_string(token_fallback_path(data_dir))
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

pub fn clear_refresh_token(data_dir: &std::path::Path) {
    let _ = crate::services::os_keyring::delete(KEYRING_SVC, KEYRING_ACCT);
    let _ = std::fs::remove_file(token_fallback_path(data_dir));
}

fn random_url_safe(len: usize) -> String {
    const CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789-._~";
    let mut raw = vec![0u8; len];
    let _ = getrandom::fill(&mut raw);
    raw.into_iter()
        .map(|b| CHARS[(b as usize) % CHARS.len()] as char)
        .collect()
}

fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex_str) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(val) = u8::from_str_radix(hex_str, 16) {
                    out.push(val);
                    i += 3;
                    continue;
                }
            }
        } else if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_query_params(req_line: &str) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let path = req_line.split_whitespace().nth(1).unwrap_or("");
    let Some((_, q)) = path.split_once('?') else {
        return out;
    };
    for pair in q.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            out.insert(percent_decode(k), percent_decode(v));
        }
    }
    out
}

/// Interactive Google OAuth 2.0 sign-in using a loopback HTTP server + PKCE.
pub fn sign_in_interactive(
    client_id: &str,
    client_secret: &str,
    data_dir: &std::path::Path,
) -> Result<GDriveAuthResult, String> {
    let cid = resolve_client_id(client_id);
    if cid.is_empty() {
        return Err(
            "Enter your Google Desktop OAuth Client ID first (from the same Google Cloud project as Kuroha Android).".into(),
        );
    }
    let csec = resolve_client_secret(client_secret);

    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("Could not open local OAuth callback port: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("OAuth callback addr failed: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let state = random_url_safe(24);
    let verifier = random_url_safe(48);

    let auth_url = format!(
        "{AUTH_URL}?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=select_account%20consent&state={}&code_challenge={}&code_challenge_method=plain",
        percent_encode(&cid),
        percent_encode(&redirect_uri),
        percent_encode(SCOPES),
        percent_encode(&state),
        percent_encode(&verifier),
    );

    open_system_browser(&auth_url);

    let _ = listener.set_nonblocking(true);
    let deadline = Instant::now() + Duration::from_secs(180);
    let code = loop {
        if Instant::now() >= deadline {
            return Err("Google sign-in timed out waiting for browser callback.".into());
        }
        match listener.accept() {
            Ok((mut stream, _)) => {
                let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 4096];
                let n = stream.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let first_line = req.lines().next().unwrap_or("");
                let req_path = first_line.split_whitespace().nth(1).unwrap_or("");
                if !req_path.starts_with("/callback") {
                    let resp = "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";
                    let _ = stream.write_all(resp.as_bytes());
                    let _ = stream.flush();
                    continue;
                }
                let params = parse_query_params(first_line);

                let (status, html_msg, result) = if let Some(err) = params.get("error") {
                    let safe_err = err
                        .replace('&', "&amp;")
                        .replace('<', "&lt;")
                        .replace('>', "&gt;");
                    (
                        "400 Bad Request",
                        format!("Google sign-in declined: {safe_err}. You can close this tab."),
                        Err(format!("Google sign-in declined: {err}")),
                    )
                } else if params.get("state").map(|s| s.as_str()) != Some(state.as_str()) {
                    (
                        "400 Bad Request",
                        "Invalid OAuth state. Please try again from Kuroha.".into(),
                        Err("OAuth state mismatch.".into()),
                    )
                } else if let Some(c) = params.get("code") {
                    (
                        "200 OK",
                        "Signed in to Google Drive! You can close this tab and return to Kuroha."
                            .into(),
                        Ok(c.clone()),
                    )
                } else {
                    (
                        "400 Bad Request",
                        "Missing authorization code.".into(),
                        Err("Missing authorization code.".into()),
                    )
                };

                let body = format!(
                    "<!doctype html><html><body style='font-family:sans-serif;background:#111;color:#eee;padding:40px;text-align:center'><h2>Kuroha Google Drive Sync</h2><p>{html_msg}</p></body></html>"
                );
                let resp = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(resp.as_bytes());
                let _ = stream.flush();
                break result?;
            }
            Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(120));
            }
            Err(e) => return Err(format!("OAuth listener error: {e}")),
        }
    };

    let mut form: Vec<(&str, &str)> = vec![
        ("code", &code),
        ("client_id", &cid),
        ("redirect_uri", &redirect_uri),
        ("grant_type", "authorization_code"),
        ("code_verifier", &verifier),
    ];
    if !csec.is_empty() {
        form.push(("client_secret", &csec));
    }

    let agent = http_agent();
    let mut tok_resp = agent
        .post(TOKEN_URL)
        .send_form(form)
        .map_err(|e| format!("Token exchange failed: {e}"))?;
    let tok: TokenResponse = read_json_body(tok_resp.body_mut())?;

    let refresh = tok
        .refresh_token
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "Google did not return a refresh token. Try signing in again.".to_string())?;
    save_refresh_token(data_dir, &refresh);

    let info: UserInfo = agent
        .get(USERINFO_URL)
        .header("Authorization", &format!("Bearer {}", tok.access_token))
        .call()
        .ok()
        .and_then(|mut r| read_json_body(r.body_mut()).ok())
        .unwrap_or(UserInfo {
            email: None,
            name: None,
        });

    Ok(GDriveAuthResult {
        email: info
            .email
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "Google Drive".into()),
        name: info.name.unwrap_or_default(),
        refresh_token: refresh,
    })
}

fn refresh_access_token(
    client_id: &str,
    client_secret: &str,
    data_dir: &std::path::Path,
) -> Result<String, String> {
    let cid = resolve_client_id(client_id);
    if cid.is_empty() {
        return Err("Google OAuth Client ID is missing.".into());
    }
    let csec = resolve_client_secret(client_secret);
    let refresh = load_refresh_token(data_dir)
        .ok_or_else(|| "Not signed in to Google Drive. Sign in again.".to_string())?;

    let mut form: Vec<(&str, &str)> = vec![
        ("client_id", &cid),
        ("refresh_token", &refresh),
        ("grant_type", "refresh_token"),
    ];
    if !csec.is_empty() {
        form.push(("client_secret", &csec));
    }

    let mut tok_resp = http_agent()
        .post(TOKEN_URL)
        .send_form(form)
        .map_err(|e| format!("Google token refresh failed (sign in again): {e}"))?;
    let tok: TokenResponse = read_json_body(tok_resp.body_mut())?;
    Ok(tok.access_token)
}

pub fn sign_out(client_id: &str, client_secret: &str, data_dir: &std::path::Path) {
    if let Ok(token) = refresh_access_token(client_id, client_secret, data_dir) {
        let _ = http_agent()
            .post(REVOKE_URL)
            .send_form([("token", token.as_str())]);
    }
    clear_refresh_token(data_dir);
}

fn list_app_data(token: &str) -> Result<Vec<DriveFile>, String> {
    let agent = http_agent();
    let mut all = Vec::new();
    let mut page_token: Option<String> = None;
    loop {
        let mut url = format!(
            "{DRIVE_FILES_URL}?spaces=appDataFolder&q={}&fields={}&pageSize=1000",
            percent_encode("trashed = false"),
            percent_encode("nextPageToken,files(id,name,modifiedTime,md5Checksum)")
        );
        if let Some(pt) = &page_token {
            url.push_str(&format!("&pageToken={}", percent_encode(pt)));
        }
        let mut page_resp = agent
            .get(&url)
            .header("Authorization", &format!("Bearer {token}"))
            .call()
            .map_err(|e| format!("Drive list failed: {e}"))?;
        let page: DriveFileList = read_json_body(page_resp.body_mut())?;
        all.extend(page.files);
        match page.next_page_token {
            Some(next) if !next.is_empty() => page_token = Some(next),
            _ => break,
        }
    }
    Ok(all)
}

fn download_file(token: &str, file_id: &str) -> Result<Vec<u8>, String> {
    let url = format!("{DRIVE_FILES_URL}/{file_id}?alt=media");
    let bytes = http_agent()
        .get(&url)
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|e| format!("Drive download failed: {e}"))?
        .body_mut()
        .with_config()
        .limit(64 * 1024 * 1024)
        .read_to_vec()
        .map_err(|e| format!("Drive read failed: {e}"))?;
    Ok(bytes)
}

fn decode_replica(file: &DriveFile, bytes: &[u8]) -> Option<Replica> {
    let text = if bytes.len() > 2 && bytes[0] == 0x1f && bytes[1] == 0x8b {
        let mut dec = GzDecoder::new(bytes);
        let mut s = String::new();
        dec.read_to_string(&mut s).ok()?;
        s
    } else {
        String::from_utf8(bytes.to_vec()).ok()?
    };
    let rep: Replica = serde_json::from_str(&text).ok()?;
    if rep.schema > REPLICA_SCHEMA {
        return None;
    }
    let _ = file;
    Some(rep)
}

fn upload_replica(
    token: &str,
    existing_id: Option<&str>,
    name: &str,
    gz_bytes: &[u8],
) -> Result<DriveFile, String> {
    let agent = http_agent();
    if let Some(fid) = existing_id {
        let url = format!(
            "{DRIVE_UPLOAD_URL}/{fid}?uploadType=media&fields=id,name,modifiedTime,md5Checksum"
        );
        let mut resp = agent
            .patch(&url)
            .header("Authorization", &format!("Bearer {token}"))
            .header("Content-Type", "application/gzip")
            .send(gz_bytes)
            .map_err(|e| format!("Drive update failed: {e}"))?;
        return read_json_body(resp.body_mut());
    }

    let boundary = "kuroha_drive_sync_boundary_v3";
    let meta = json!({
        "name": name,
        "parents": ["appDataFolder"]
    })
    .to_string();

    let mut body = Vec::with_capacity(meta.len() + gz_bytes.len() + 256);
    body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Type: application/json; charset=UTF-8\r\n\r\n");
    body.extend_from_slice(meta.as_bytes());
    body.extend_from_slice(format!("\r\n--{boundary}\r\n").as_bytes());
    body.extend_from_slice(b"Content-Type: application/gzip\r\n\r\n");
    body.extend_from_slice(gz_bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let url = format!(
        "{DRIVE_UPLOAD_URL}?uploadType=multipart&fields=id,name,modifiedTime,md5Checksum"
    );
    let mut resp = agent
        .post(&url)
        .header("Authorization", &format!("Bearer {token}"))
        .header(
            "Content-Type",
            &format!("multipart/related; boundary={boundary}"),
        )
        .send(&body)
        .map_err(|e| format!("Drive create failed: {e}"))?;
    read_json_body(resp.body_mut())
}

pub fn delete_remote_data(
    client_id: &str,
    client_secret: &str,
    data_dir: &std::path::Path,
) -> Result<usize, String> {
    let token = refresh_access_token(client_id, client_secret, data_dir)?;
    let files = list_app_data(&token)?;
    let agent = http_agent();
    let mut deleted = 0usize;
    for f in &files {
        let url = format!("{DRIVE_FILES_URL}/{}", f.id);
        if agent
            .delete(&url)
            .header("Authorization", &format!("Bearer {token}"))
            .call()
            .is_ok()
        {
            deleted += 1;
        }
    }
    Ok(deleted)
}

/// Exact Java/Kotlin `String.hashCode()` over UTF-16 code units.
fn java_string_hashcode(s: &str) -> i32 {
    let mut h: i32 = 0;
    for unit in s.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(unit as i32);
    }
    h
}

/// Exact Android `MihonDataConverters.mihonMangaId(sourceName, url)`.
fn mihon_manga_id(android_source: &str, url: &str) -> i64 {
    let key = format!("{android_source}|manga|{url}");
    (java_string_hashcode(&key) as i64) & i64::MAX
}

/// Exact Android `MihonDataConverters.mihonChapterId(sourceName, url)`.
fn mihon_chapter_id(android_source: &str, ch_url: &str) -> i64 {
    let key = format!("{android_source}|chapter|{ch_url}");
    (java_string_hashcode(&key) as i64) & i64::MAX
}

/// Exact Android Kotatsu `MangaLinkResolver.getSeedManga` / `MangaParser.generateUid`.
fn kotatsu_uid(android_source: &str, url: &str) -> i64 {
    let mut h: i64 = 1_125_899_906_842_597;
    for unit in android_source.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(unit as i64);
    }
    for unit in url.encode_utf16() {
        h = h.wrapping_mul(31).wrapping_add(unit as i64);
    }
    h
}

pub(crate) fn stable_manga_id(android_source: &str, url: &str) -> i64 {
    if android_source.starts_with("MIHON_") {
        mihon_manga_id(android_source, url)
    } else {
        kotatsu_uid(android_source, url)
    }
}

fn stable_chapter_id(android_source: &str, ch_url: &str) -> i64 {
    if android_source.starts_with("MIHON_") {
        mihon_chapter_id(android_source, ch_url)
    } else {
        kotatsu_uid(android_source, ch_url)
    }
}

/// Normalize a Desktop manga/chapter URL to the relative path shape expected by Android Mihon
/// extensions when uploading newly created Desktop entries.
fn normalize_url_for_android(android_source: &str, raw_url: &str) -> String {
    let trimmed = raw_url.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let rel = if let Some((_, rest)) = trimmed.split_once("://") {
        if let Some(slash) = rest.find('/') {
            &rest[slash..]
        } else {
            trimmed
        }
    } else {
        trimmed
    };
    // Asura Scans Mihon extension (6247824327199706550) expects `/series/<slug>` rather than `/comics/<slug>`
    if android_source == "MIHON_6247824327199706550" {
        if let Some(slug) = rel.strip_prefix("/comics/") {
            let clean = slug.trim_end_matches('/');
            return format!("/series/{clean}");
        }
    }
    rel.to_string()
}

fn extract_rust_brand(desktop_source: &str) -> Option<&str> {
    let rest = desktop_source.strip_prefix("rs:")?;
    let brand = rest.split("::").next().unwrap_or(rest).trim();
    if brand.is_empty() { None } else { Some(brand) }
}

/// Compute Android's total-manga read fraction (`0.0..=1.0`, or `-1.0` if chapters are unknown)
/// matching Android `ReaderViewModel.computePercent`: `(oldest_based_ch_idx + page_frac) / total_chapters`.
fn compute_total_manga_percent(
    android_source: &str,
    chapters: &[Value],
    cur: &ReadCursor,
) -> f32 {
    let total = chapters.len();
    if total == 0 {
        return -1.0;
    }
    let cur_rel = normalize_url_for_android(android_source, &cur.ep_url);
    let Some(pos) = chapters.iter().position(|ch| {
        ch.get("url").and_then(|v| v.as_str()).is_some_and(|u| {
            u == cur.ep_url || normalize_url_for_android(android_source, u) == cur_rel
        })
    }) else {
        return -1.0;
    };

    let ch_num = |ch: &Value| -> Option<f64> {
        ch.get("chapterNumber")
            .or_else(|| ch.get("chapter_number"))
            .and_then(|v| v.as_f64())
            .filter(|n| n.is_finite() && *n >= 0.0)
    };
    let oldest_first = match (chapters.first().and_then(ch_num), chapters.last().and_then(ch_num)) {
        (Some(first), Some(last)) if (first - last).abs() > f64::EPSILON => first < last,
        _ => false, // Desktop stores chapters newest-first by default
    };
    let oldest_based_idx = if oldest_first { pos } else { (total - 1) - pos };
    let page_frac = if cur.pages > 0 {
        ((cur.page + 1).min(cur.pages) as f32 / cur.pages as f32).clamp(0.0, 1.0)
    } else {
        0.0
    };
    ((oldest_based_idx as f32 + page_frac) / total as f32).clamp(0.0, 1.0)
}

fn sha256_hex(bytes: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    let digest = hasher.finalize();
    let mut out = String::with_capacity(digest.len() * 2);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

fn desktop_device_name() -> String {
    sysinfo::System::host_name()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "Kuroha Desktop".to_string())
}

/// Map Desktop `tracker_client::SVC_*` IDs to Android `ScrobblerService.id` values.
/// Android: 1=Shikimori, 2=AniList, 3=MAL, 4=Kitsu, 5=MangaBaka, 6=Comick.
/// Desktop: 1=MAL, 2=AniList, 3=Kitsu, 4=Shikimori, 5=Bangumi, 7=MangaUpdates, 11=MangaBaka.
fn desktop_tracker_to_android(tracker: i64) -> Option<i32> {
    match tracker {
        crate::track::SVC_SHIKIMORI => Some(1),
        crate::track::SVC_ANILIST => Some(2),
        crate::track::SVC_MAL => Some(3),
        crate::track::SVC_KITSU => Some(4),
        crate::track::SVC_MANGABAKA => Some(5),
        _ => None,
    }
}

/// Map Android `ScrobblerService.id` values to Desktop `tracker_client::SVC_*` IDs.
fn android_scrobbler_to_desktop(scrobbler: i32) -> Option<i64> {
    match scrobbler {
        1 => Some(crate::track::SVC_SHIKIMORI),
        2 => Some(crate::track::SVC_ANILIST),
        3 => Some(crate::track::SVC_MAL),
        4 => Some(crate::track::SVC_KITSU),
        5 => Some(crate::track::SVC_MANGABAKA),
        _ => None,
    }
}

fn tracker_status_to_android(status: i64) -> Option<String> {
    match status {
        1 => Some("READING".into()),
        2 => Some("COMPLETED".into()),
        3 => Some("ON_HOLD".into()),
        4 => Some("DROPPED".into()),
        _ => None,
    }
}

fn android_status_to_tracker(status: Option<&str>) -> i64 {
    match status
        .unwrap_or_default()
        .trim()
        .to_ascii_uppercase()
        .as_str()
    {
        "COMPLETED" => 2,
        "ON_HOLD" | "PAUSED" => 3,
        "DROPPED" => 4,
        _ => 1,
    }
}

pub(crate) fn category_uid_for(c: &ShelfCategory) -> String {
    if !c.sync_uid.trim().is_empty() {
        c.sync_uid.trim().to_string()
    } else if !c.name.trim().is_empty() {
        format!("t:{}", c.name.trim())
    } else if c.uid != 0 {
        format!("cat_{}", c.uid)
    } else {
        "t:Default".to_string()
    }
}

/// Build an Android-compatible Schema v3 `Replica` from Desktop's local library, categories,
/// trackers, bookmarks, enabled sources, and tombstones.
pub fn build_local_replica(
    device_id: &str,
    flags: &GDriveContentFlags,
    mapper: &SourceMapper,
    entries: &HashMap<String, LibraryEntry>,
    categories: &[ShelfCategory],
    enabled_sources: &[String],
    tombstones: &[RTombstone],
) -> Replica {
    let mut content = Vec::new();
    if flags.favourites || flags.categories {
        content.push("favourites".into());
    }
    if flags.history {
        content.push("history".into());
    }
    if flags.bookmarks {
        content.push("bookmarks".into());
    }
    if flags.tracking {
        content.push("tracking".into());
    }
    if flags.sources {
        content.push("settings".into());
    }

    let mut r_cats = Vec::new();
    let mut cat_uid_by_order: HashMap<i64, String> = HashMap::new();
    let mut default_cat_uid = "t:Default".to_string();
    let mut read_later_cat_uid = "t:Read Later".to_string();
    if flags.categories || flags.favourites {
        for c in categories {
            let uid = category_uid_for(c);
            if c.name.trim().eq_ignore_ascii_case("Default") || uid == "t:Default" || uid == "cat_default" {
                default_cat_uid = uid.clone();
            }
            if c.name.trim().eq_ignore_ascii_case("Read Later") || uid == "t:Read Later" {
                read_later_cat_uid = uid.clone();
            }
            cat_uid_by_order.insert(c.order, uid.clone());
            r_cats.push(RCategory {
                uid,
                title: c.name.clone(),
                sort_key: c.order as i32,
                order: "NEWEST".into(),
                track: !c.skips_feed_updates(),
                download_new_chapters: c.auto_downloads(),
                is_visible_in_library: !c.is_hidden_in_library(),
                created_at: c.version.max(1),
                deleted_at: 0,
                v: c.version.max(1),
            });
        }
    }
    let mut needs_default_cat = false;
    let mut needs_read_later_cat = false;

    let mut manga_list = Vec::new();
    let mut favs = Vec::new();
    let mut hist = Vec::new();
    let mut bms = Vec::new();
    let mut scrobblings = Vec::new();
    let mut seen_manga = HashSet::new();

    for entry in entries.values() {
        let raw_url = entry
            .manga
            .get("url")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        if raw_url.is_empty() || is_local_source(&entry.source, &raw_url) {
            continue;
        }
        // Preserve original Android source/url/id verbatim if this entry came from Android,
        // preventing duplicate rows and preserving exact Mihon/Kotatsu identity.
        let preserved_source = entry
            .manga
            .get("_gd_source")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string());
        let android_source = preserved_source.unwrap_or_else(|| mapper.to_android_source(&entry.source));
        let android_url = entry
            .manga
            .get("_gd_url")
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| normalize_url_for_android(&android_source, &raw_url));
        let public_url = entry
            .manga
            .get("_gd_public_url")
            .or_else(|| entry.manga.get("publicUrl"))
            .or_else(|| entry.manga.get("public_url"))
            .and_then(|v| v.as_str())
            .filter(|s| !s.is_empty())
            .map(|s| s.to_string())
            .unwrap_or_else(|| raw_url.clone());
        let title = entry
            .manga
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Untitled")
            .to_string();
        let cover = entry
            .manga
            .get("thumbnailUrl")
            .or_else(|| entry.manga.get("thumbnail_url"))
            .or_else(|| entry.manga.get("cover_url"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string();
        let author = entry
            .manga
            .get("author")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string());
        let mid = entry
            .manga
            .get("_gd_id")
            .and_then(|v| v.as_i64())
            .filter(|&id| id != 0)
            .unwrap_or_else(|| stable_manga_id(&android_source, &android_url));

        if seen_manga.insert(mid) {
            manga_list.push(MangaBackup {
                id: mid,
                title,
                alt_titles: None,
                url: android_url.clone(),
                public_url,
                rating: -1.0,
                is_nsfw: false,
                content_rating: None,
                cover_url: cover,
                large_cover_url: None,
                state: None,
                authors: author,
                source: android_source.clone(),
                tags: Vec::new(),
            });
        }

        if flags.favourites && (entry.pinned || entry.read_later) {
            let v = entry.added_at.max(1);
            let mut emitted_any = false;
            if entry.pinned {
                for &shelf_id in &entry.shelves {
                    if let Some(cuid) = cat_uid_by_order.get(&shelf_id) {
                        favs.push(RFavourite {
                            manga_id: mid,
                            category_uid: cuid.clone(),
                            sort_key: 0,
                            is_pinned: false,
                            created_at: entry.added_at.max(1),
                            deleted_at: 0,
                            v,
                        });
                        emitted_any = true;
                    }
                }
                if !emitted_any {
                    needs_default_cat = true;
                    favs.push(RFavourite {
                        manga_id: mid,
                        category_uid: default_cat_uid.clone(),
                        sort_key: 0,
                        is_pinned: false,
                        created_at: entry.added_at.max(1),
                        deleted_at: 0,
                        v,
                    });
                }
            } else if entry.read_later {
                needs_read_later_cat = true;
                favs.push(RFavourite {
                    manga_id: mid,
                    category_uid: read_later_cat_uid.clone(),
                    sort_key: 0,
                    is_pinned: false,
                    created_at: entry.added_at.max(1),
                    deleted_at: 0,
                    v,
                });
            }
        }

        if flags.history {
            if let Some(cur) = &entry.progress {
                let gd_hist_at = entry
                    .manga
                    .get("_gd_hist_at")
                    .and_then(|v| v.as_i64())
                    .unwrap_or(0);
                let unchanged_remote = gd_hist_at > 0 && cur.at == gd_hist_at;
                let chapter_id = if unchanged_remote {
                    entry
                        .manga
                        .get("_gd_ch_id")
                        .and_then(|v| v.as_i64())
                        .unwrap_or_else(|| {
                            let ch_rel = normalize_url_for_android(&android_source, &cur.ep_url);
                            stable_chapter_id(&android_source, &ch_rel)
                        })
                } else {
                    let ch_rel = normalize_url_for_android(&android_source, &cur.ep_url);
                    stable_chapter_id(&android_source, &ch_rel)
                };
                let pct = if unchanged_remote {
                    entry
                        .manga
                        .get("_gd_ch_pct")
                        .and_then(|v| v.as_f64())
                        .map(|f| f as f32)
                        .unwrap_or(-1.0)
                } else {
                    compute_total_manga_percent(&android_source, &entry.chapters, cur)
                };
                let chapters_count = if unchanged_remote {
                    entry
                        .manga
                        .get("_gd_ch_count")
                        .and_then(|v| v.as_i64())
                        .map(|n| n as i32)
                        .unwrap_or(entry.chapters.len() as i32)
                } else {
                    entry.chapters.len() as i32
                };
                hist.push(RHistory {
                    manga_id: mid,
                    created_at: entry.added_at.max(cur.at),
                    updated_at: cur.at,
                    chapter_id,
                    page: cur.page as i32,
                    scroll: cur.scroll.max(0.0),
                    percent: pct,
                    chapters_count,
                    deleted_at: 0,
                    v: cur.at.max(1),
                });
            }
        }

        if flags.bookmarks {
            for ch_url in &entry.saved_marks {
                let ch_rel = normalize_url_for_android(&android_source, ch_url);
                let cid = stable_chapter_id(&android_source, &ch_rel);
                bms.push(RBookmark {
                    manga_id: mid,
                    page_id: cid,
                    chapter_id: cid,
                    page: 0,
                    scroll: 0,
                    image_url: ch_url.clone(),
                    created_at: entry.added_at.max(1),
                    percent: 0.0,
                    v: entry.added_at.max(1),
                });
            }
            if entry.bookmarked && entry.saved_marks.is_empty() {
                if let Some(cur) = &entry.progress {
                    let ch_rel = normalize_url_for_android(&android_source, &cur.ep_url);
                    let cid = stable_chapter_id(&android_source, &ch_rel);
                    bms.push(RBookmark {
                        manga_id: mid,
                        page_id: cid,
                        chapter_id: cid,
                        page: cur.page as i32,
                        scroll: cur.scroll.round().max(0.0) as i32,
                        image_url: cur.ep_url.clone(),
                        created_at: cur.at.max(1),
                        percent: if cur.pages > 0 {
                            (cur.page as f32 / cur.pages as f32).clamp(0.0, 1.0)
                        } else {
                            0.0
                        },
                        v: cur.at.max(1),
                    });
                }
            }
        }

        if flags.tracking {
            let base_v = entry
                .progress
                .as_ref()
                .map(|p| p.at)
                .unwrap_or(0)
                .max(entry.added_at);
            for link in &entry.track_links {
                let Some(android_scrobbler) = desktop_tracker_to_android(link.tracker) else {
                    continue;
                };
                let remote_id = if link.remote_id != 0 {
                    link.remote_id as i32
                } else {
                    link.media_id as i32
                };
                let v = base_v.max(link.started).max(link.finished).max(1);
                scrobblings.push(RScrobbling {
                    scrobbler: android_scrobbler,
                    id: remote_id,
                    manga_id: mid,
                    target_id: link.media_id,
                    status: tracker_status_to_android(link.status),
                    chapter: link.last_read.round().max(0.0) as i32,
                    comment: None,
                    rating: link.score,
                    v,
                });
            }
        }
    }

    let r_sources = if flags.sources {
        enabled_sources
            .iter()
            .filter(|src| !is_local_source(src, ""))
            .enumerate()
            .map(|(idx, src)| RSource {
                source: mapper.to_android_source(src),
                enabled: true,
                sort_key: idx as i32,
                pinned: false,
                v: 1,
            })
            .collect()
    } else {
        Vec::new()
    };

    if needs_default_cat && !r_cats.iter().any(|c| c.uid == default_cat_uid) {
        r_cats.push(RCategory {
            uid: default_cat_uid,
            title: "Default".into(),
            sort_key: 0,
            order: "NEWEST".into(),
            track: true,
            download_new_chapters: false,
            is_visible_in_library: true,
            created_at: 1,
            deleted_at: 0,
            v: 1,
        });
    }
    if needs_read_later_cat && !r_cats.iter().any(|c| c.uid == read_later_cat_uid) {
        let next_sk = r_cats.iter().map(|c| c.sort_key).max().unwrap_or(0) + 1;
        r_cats.push(RCategory {
            uid: read_later_cat_uid,
            title: "Read Later".into(),
            sort_key: next_sk,
            order: "NEWEST".into(),
            track: true,
            download_new_chapters: false,
            is_visible_in_library: true,
            created_at: 1,
            deleted_at: 0,
            v: 1,
        });
    }

    Replica {
        schema: REPLICA_SCHEMA,
        device_id: device_id.to_string(),
        device_name: desktop_device_name(),
        content,
        manga: manga_list,
        categories: r_cats,
        favourites: favs,
        history: hist,
        bookmarks: bms,
        scrobblings,
        stats: Vec::new(),
        feed: Vec::new(),
        manga_prefs: Vec::new(),
        prefs: Vec::new(),
        sources: r_sources,
        tombstones: tombstones.to_vec(),
        source_presets: Vec::new(),
        installed_extensions: Vec::new(),
        sandboxed_extensions: None,
        hidden_images: Vec::new(),
        novel_bookmarks: Vec::new(),
        novel_highlights: Vec::new(),
        novel_reader_prefs: None,
        installed_novel_plugins: Vec::new(),
    }
}

pub struct RemoteMergePayload {
    pub replicas: Vec<Replica>,
    pub outcome: GDriveSyncOutcome,
}

const MERGE_EPOCH: &str = "v4";

/// Full bidirectional sync cycle against Google Drive `appDataFolder`.
#[allow(clippy::too_many_arguments)]
pub fn perform_sync(
    client_id: &str,
    client_secret: &str,
    device_id: &str,
    flags: &GDriveContentFlags,
    merged_md5s: &HashMap<String, String>,
    last_upload_hash: &str,
    entries: &HashMap<String, LibraryEntry>,
    categories: &[ShelfCategory],
    enabled_sources: &[String],
    tombstones: &[RTombstone],
    source_catalog: &[SourceCatalogEntry],
    prefer_rust: bool,
    force_full_merge: bool,
    prefs: &AppPrefs,
    data_dir: &std::path::Path,
) -> Result<RemoteMergePayload, String> {
    let token = refresh_access_token(client_id, client_secret, data_dir)?;
    let files = list_app_data(&token)?;

    let own_name = format!("{REPLICA_PREFIX}{device_id}{REPLICA_SUFFIX}");
    let own_file = files
        .iter()
        .filter(|f| f.name == own_name)
        .max_by(|a, b| a.modified_time.cmp(&b.modified_time));

    let mut next_md5s = merged_md5s.clone();
    let mut remote_replicas = Vec::new();
    for f in &files {
        let is_remote_replica =
            (f.name.starts_with(REPLICA_PREFIX) && f.name != own_name) || f.name == LEGACY_NAME;
        if !is_remote_replica {
            continue;
        }
        let md5_key = format!("{MERGE_EPOCH}:{}", f.id);
        let unchanged = !force_full_merge
            && f.md5
                .as_ref()
                .is_some_and(|m| merged_md5s.get(&md5_key).map(|s| s.as_str()) == Some(m.as_str()));
        if unchanged {
            continue;
        }
        if let Ok(bytes) = download_file(&token, &f.id) {
            if let Some(rep) = decode_replica(f, &bytes) {
                remote_replicas.push(rep);
                if let Some(m) = &f.md5 {
                    next_md5s.insert(md5_key, m.clone());
                }
            }
        }
    }

    let mut mapper = SourceMapper::new(source_catalog, prefer_rust);
    mapper.learn_from_replicas(&remote_replicas);

    let mut local_replica = build_local_replica(
        device_id,
        flags,
        &mapper,
        entries,
        categories,
        enabled_sources,
        tombstones,
    );
    populate_replica_novel_sync(&mut local_replica, prefs, data_dir);
    let uploaded_series = local_replica.manga.len();
    let json_bytes = serde_json::to_vec(&local_replica)
        .map_err(|e| format!("Failed to serialize replica: {e}"))?;
    let payload_hash = sha256_hex(&json_bytes);

    let mut final_upload_hash = last_upload_hash.to_string();
    if own_file.is_none() || force_full_merge || payload_hash != last_upload_hash {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(&json_bytes)
            .map_err(|e| format!("Gzip error: {e}"))?;
        let gz_bytes = encoder.finish().map_err(|e| format!("Gzip finish: {e}"))?;

        let uploaded = upload_replica(
            &token,
            own_file.map(|f| f.id.as_str()),
            &own_name,
            &gz_bytes,
        )?;
        if let Some(m) = &uploaded.md5 {
            next_md5s.insert(uploaded.id.clone(), m.clone());
        }
        final_upload_hash = payload_hash;
    }

    let remote_count = remote_replicas.len();
    Ok(RemoteMergePayload {
        replicas: remote_replicas,
        outcome: GDriveSyncOutcome {
            merged_series: 0,
            merged_categories: 0,
            uploaded_series,
            remote_replicas: remote_count,
            merged_md5s: next_md5s,
            upload_hash: final_upload_hash,
            synced_at: epoch_ms(),
        },
    })
}

/// List all device replicas currently stored in Google Drive `appDataFolder`.
pub fn list_connected_devices(
    client_id: &str,
    client_secret: &str,
    own_device_id: &str,
    data_dir: &std::path::Path,
) -> Result<Vec<SyncedDevice>, String> {
    let token = refresh_access_token(client_id, client_secret, data_dir)?;
    let files = list_app_data(&token)?;
    let mut devices = Vec::new();
    for f in files {
        if !(f.name.starts_with(REPLICA_PREFIX) && f.name.ends_with(REPLICA_SUFFIX)) {
            continue;
        }
        let dev_id = f
            .name
            .strip_prefix(REPLICA_PREFIX)
            .and_then(|s| s.strip_suffix(REPLICA_SUFFIX))
            .unwrap_or("")
            .to_string();
        let decoded_name = download_file(&token, &f.id)
            .ok()
            .and_then(|b| decode_replica(&f, &b))
            .map(|r| r.device_name)
            .unwrap_or_default();
        let display_name = if decoded_name.trim().is_empty() {
            format!("Device {}", &dev_id.chars().take(6).collect::<String>())
        } else {
            decoded_name
        };
        devices.push(SyncedDevice {
            file_id: f.id,
            is_current_device: dev_id == own_device_id,
            device_id: dev_id,
            device_name: display_name,
            modified_at: f.modified_time.unwrap_or_default(),
        });
    }
    devices.sort_by(|a, b| {
        b.is_current_device
            .cmp(&a.is_current_device)
            .then_with(|| b.modified_at.cmp(&a.modified_at))
    });
    Ok(devices)
}

/// Remove a specific remote device replica from Google Drive `appDataFolder`.
pub fn remove_remote_device(
    client_id: &str,
    client_secret: &str,
    file_id: &str,
    data_dir: &std::path::Path,
) -> Result<(), String> {
    let token = refresh_access_token(client_id, client_secret, data_dir)?;
    let url = format!("{DRIVE_FILES_URL}/{file_id}");
    http_agent()
        .delete(&url)
        .header("Authorization", &format!("Bearer {token}"))
        .call()
        .map_err(|e| format!("Failed to remove remote device: {e}"))?;
    Ok(())
}

struct EntryIndex {
    by_gd_id: HashMap<i64, String>,
    by_src_url: HashMap<(String, String), String>,
    by_url: HashMap<String, String>,
    by_src_title: HashMap<(String, String), String>,
}

impl EntryIndex {
    fn from_entries(entries: &HashMap<String, LibraryEntry>) -> Self {
        let mut idx = Self {
            by_gd_id: HashMap::with_capacity(entries.len()),
            by_src_url: HashMap::with_capacity(entries.len()),
            by_url: HashMap::with_capacity(entries.len()),
            by_src_title: HashMap::with_capacity(entries.len()),
        };
        for (k, e) in entries {
            if let Some(id) = e.manga.get("_gd_id").and_then(|v| v.as_i64()).filter(|&id| id != 0) {
                idx.by_gd_id.entry(id).or_insert_with(|| k.clone());
            }
            if let Some(u) = e.manga.get("url").and_then(|v| v.as_str()) {
                let u_norm = u.trim_end_matches('/').to_ascii_lowercase();
                if !u_norm.is_empty() {
                    idx.by_src_url
                        .entry((e.source.clone(), u_norm.clone()))
                        .or_insert_with(|| k.clone());
                    idx.by_url.entry(u_norm).or_insert_with(|| k.clone());
                }
            }
            if let Some(t) = e.manga.get("title").and_then(|v| v.as_str()) {
                let t_norm = t.trim().to_ascii_lowercase();
                if !t_norm.is_empty() {
                    idx.by_src_title
                        .entry((e.source.clone(), t_norm))
                        .or_insert_with(|| k.clone());
                }
            }
        }
        idx
    }

    fn resolve(&self, mb: &MangaBackup, desktop_source: &str, entries: &HashMap<String, LibraryEntry>) -> Option<String> {
        if mb.id != 0 {
            if let Some(k) = self.by_gd_id.get(&mb.id) {
                return Some(k.clone());
            }
        }
        let url_norm = mb.url.trim_end_matches('/').to_ascii_lowercase();
        if !url_norm.is_empty() {
            if let Some(k) = self.by_src_url.get(&(desktop_source.to_string(), url_norm.clone())) {
                return Some(k.clone());
            }
            if let Some(k) = self.by_url.get(&url_norm) {
                let conflict = entries
                    .get(k)
                    .and_then(|e| e.manga.get("_gd_id"))
                    .and_then(|v| v.as_i64())
                    .is_some_and(|existing_id| existing_id != 0 && mb.id != 0 && existing_id != mb.id);
                if !conflict {
                    return Some(k.clone());
                }
            }
        }
        let title_norm = mb.title.trim().to_ascii_lowercase();
        if !title_norm.is_empty() {
            if let Some(k) = self.by_src_title.get(&(desktop_source.to_string(), title_norm)) {
                let conflict = entries
                    .get(k)
                    .and_then(|e| e.manga.get("_gd_id"))
                    .and_then(|v| v.as_i64())
                    .is_some_and(|existing_id| existing_id != 0 && mb.id != 0 && existing_id != mb.id);
                if !conflict {
                    return Some(k.clone());
                }
            }
        }
        None
    }

    fn record(&mut self, mb: &MangaBackup, desktop_source: &str, key: &str) {
        if mb.id != 0 {
            self.by_gd_id.insert(mb.id, key.to_string());
        }
        let url_norm = mb.url.trim_end_matches('/').to_ascii_lowercase();
        if !url_norm.is_empty() {
            self.by_src_url
                .insert((desktop_source.to_string(), url_norm.clone()), key.to_string());
            self.by_url.entry(url_norm).or_insert_with(|| key.to_string());
        }
        let title_norm = mb.title.trim().to_ascii_lowercase();
        if !title_norm.is_empty() {
            self.by_src_title
                .insert((desktop_source.to_string(), title_norm), key.to_string());
        }
    }
}

fn find_or_insert_entry<'a>(
    mb: &MangaBackup,
    mapper: &SourceMapper,
    entries: &'a mut HashMap<String, LibraryEntry>,
    index: &mut EntryIndex,
    pinned_default: bool,
    added_at: i64,
    merged_series: &mut usize,
) -> &'a mut LibraryEntry {
    let (desktop_source, origin_label) =
        mapper.to_desktop_source(&mb.source, &mb.url, &mb.public_url);

    let target_key = index
        .resolve(mb, &desktop_source, entries)
        .unwrap_or_else(|| format!("{desktop_source}::{}", mb.url));

    let entry = entries.entry(target_key.clone()).or_insert_with(|| {
        *merged_series += 1;
        index.record(mb, &desktop_source, &target_key);
        LibraryEntry {
            source: desktop_source.clone(),
            origin_label: origin_label.clone(),
            manga: json!({
                "url": mb.url,
                "title": mb.title,
                "thumbnailUrl": mb.cover_url,
                "thumbnail_url": mb.cover_url,
                "author": mb.authors,
                "_gd_id": mb.id,
                "_gd_source": mb.source,
                "_gd_url": mb.url,
                "_gd_public_url": mb.public_url,
            }),
            pinned: pinned_default,
            added_at: if added_at > 0 { added_at } else { epoch_ms() },
            chapters: std::sync::Arc::new(Vec::new()),
            progress: None,
            muted_groups: Vec::new(),
            groups_locked: false,
            sync: None,
            sync1: None,
            marks: Default::default(),
            saved_marks: Default::default(),
            shelves: Vec::new(),
            track_links: Vec::new(),
            per_chapter_marks: true,
            cleared_ts: 0,
            bookmarked: false,
            read_later: false,
            title_override: None,
            cover_override: None,
            author_override: None,
            description_override: None,
            content_rating_override: None,
        }
    });
    index.record(mb, &entry.source, &target_key);
    // Upgrade unmapped/stale source IDs when the catalog now resolves them.
    if !desktop_source.is_empty()
        && entry.source != desktop_source
        && !mapper.contains_id(&entry.source)
        && mapper.contains_id(&desktop_source)
    {
        entry.source = desktop_source;
        if !origin_label.is_empty() {
            entry.origin_label = origin_label;
        }
    }
    // Always preserve/refresh Android's canonical identity on matched entries so
    // uploading back to Google Drive updates the same Android record instead of duplicating it.
    if let Some(obj) = entry.manga.as_object_mut() {
        obj.insert("_gd_id".into(), json!(mb.id));
        obj.insert("_gd_source".into(), json!(mb.source));
        obj.insert("_gd_url".into(), json!(mb.url));
        if !mb.public_url.is_empty() {
            obj.insert("_gd_public_url".into(), json!(mb.public_url));
        }
        if !mb.cover_url.is_empty()
            && obj
                .get("thumbnailUrl")
                .and_then(|v| v.as_str())
                .is_none_or(str::is_empty)
        {
            obj.insert("thumbnailUrl".into(), json!(mb.cover_url));
            obj.insert("thumbnail_url".into(), json!(mb.cover_url));
        }
    }
    entry
}

/// Resolve a synced placeholder progress URL (`...#ch-<id>`) against freshly loaded chapters
/// using `_gd_ch_id` (falling back to `_gd_ch_pct`).
pub fn resolve_synced_chapter_progress(entry: &mut LibraryEntry) {
    if entry.chapters.is_empty() {
        return;
    }
    let Some(cur) = entry.progress.as_mut() else {
        return;
    };
    let already_exact = entry
        .chapters
        .iter()
        .any(|ch| ch.get("url").and_then(|v| v.as_str()) == Some(cur.ep_url.as_str()));
    if already_exact {
        return;
    }
    let gd_source = entry
        .manga
        .get("_gd_source")
        .and_then(|v| v.as_str())
        .unwrap_or(&entry.source);
    let gd_ch_id = entry.manga.get("_gd_ch_id").and_then(|v| v.as_i64());

    let matched = gd_ch_id.and_then(|target_id| {
        entry.chapters.iter().find_map(|ch| {
            let u = ch.get("url").and_then(|v| v.as_str())?;
            let ch_rel = normalize_url_for_android(gd_source, u);
            if stable_chapter_id(gd_source, u) == target_id
                || stable_chapter_id(gd_source, &ch_rel) == target_id
            {
                let t = ch
                    .get("name")
                    .or_else(|| ch.get("title"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("Chapter")
                    .to_string();
                Some((u.to_string(), t))
            } else {
                None
            }
        })
    });

    let resolved = matched.or_else(|| {
        let pct = entry
            .manga
            .get("_gd_ch_pct")
            .and_then(|v| v.as_f64())
            .map(|f| f as f32)?;
        if pct < 0.0 || !pct.is_finite() {
            return None;
        }
        let total = entry.chapters.len();
        // Desktop stores chapters newest-first (index 0 = newest, index total-1 = oldest/ch 1).
        let oldest_first_ix = ((pct.clamp(0.0, 1.0) * total as f32).floor() as usize).min(total - 1);
        let newest_first_ix = (total - 1).saturating_sub(oldest_first_ix);
        let ch = entry.chapters.get(newest_first_ix)?;
        let u = ch.get("url").and_then(|v| v.as_str())?.to_string();
        let t = ch
            .get("name")
            .or_else(|| ch.get("title"))
            .and_then(|v| v.as_str())
            .unwrap_or("Chapter")
            .to_string();
        Some((u, t))
    });

    if let Some((ep_url, ep_title)) = resolved {
        cur.ep_url = ep_url;
        if !ep_title.is_empty() {
            cur.ep_title = ep_title;
        }
    }
}

/// Apply downloaded Android/Desktop replicas into Desktop's library, categories, bookmarks,
/// trackers, and sources using Android-aligned cross-replica versioned merge (highest `v` wins
/// per entity across all replicas before applying).
/// Returns `(merged_series_count, merged_categories_count)`.
pub fn apply_replicas_to_library(
    replicas: &[Replica],
    flags: &GDriveContentFlags,
    mapper: &SourceMapper,
    entries: &mut HashMap<String, LibraryEntry>,
    categories: &mut Vec<ShelfCategory>,
    enabled_rust_sources: &mut Vec<String>,
    local_tombstones: &mut Vec<RTombstone>,
) -> (usize, usize) {
    let mut merged_cats = 0usize;
    let mut merged_series = 0usize;

    // 0. Build cross-replica manga lookup table so every replica can resolve MangaBackup metadata.
    // Exclude local manga sources and local EPUB/file novel sources on import.
    let mut manga_by_id: HashMap<i64, &MangaBackup> = HashMap::new();
    for rep in replicas {
        for m in &rep.manga {
            if is_local_source(&m.source, &m.url) {
                continue;
            }
            manga_by_id
                .entry(m.id)
                .and_modify(|existing| {
                    if existing.cover_url.is_empty() && !m.cover_url.is_empty() {
                        *existing = m;
                    }
                })
                .or_insert(m);
        }
    }

    // Index local tombstones by table for LWW comparison against remote records.
    let mut local_cat_del: HashMap<String, i64> = HashMap::new();
    let mut local_fav_del: HashMap<(i64, String), i64> = HashMap::new();
    let mut local_hist_del: HashMap<i64, i64> = HashMap::new();
    for t in local_tombstones.iter() {
        match t.table.as_str() {
            "favourite_categories" => {
                local_cat_del
                    .entry(t.key.clone())
                    .and_modify(|v| *v = (*v).max(t.v))
                    .or_insert(t.v);
            }
            "favourites" => {
                if let Some((mid_s, cuid)) = t.key.split_once(':') {
                    if let Ok(mid) = mid_s.parse::<i64>() {
                        local_fav_del
                            .entry((mid, cuid.to_string()))
                            .and_modify(|v| *v = (*v).max(t.v))
                            .or_insert(t.v);
                    }
                }
            }
            "history" => {
                if let Ok(mid) = t.key.parse::<i64>() {
                    local_hist_del
                        .entry(mid)
                        .and_modify(|v| *v = (*v).max(t.v))
                        .or_insert(t.v);
                }
            }
            _ => {}
        }
    }

    // 1. Cross-replica versioned Categories merge
    let mut cat_id_by_remote_uid: HashMap<String, i64> = HashMap::new();
    if flags.categories || flags.favourites {
        enum CatWin<'a> {
            Live(&'a RCategory),
            Deleted,
        }
        let mut cat_winners: HashMap<String, (i64, CatWin<'_>)> = HashMap::new();
        for rep in replicas {
            for rc in &rep.categories {
                let (v, state) = if rc.deleted_at > 0 {
                    (rc.v.max(rc.deleted_at), CatWin::Deleted)
                } else {
                    (rc.v, CatWin::Live(rc))
                };
                match cat_winners.get(&rc.uid) {
                    Some((prev_v, prev_state))
                        if *prev_v > v
                            || (*prev_v == v && matches!(prev_state, CatWin::Live(_))) => {}
                    _ => {
                        cat_winners.insert(rc.uid.clone(), (v, state));
                    }
                }
            }
            for t in &rep.tombstones {
                if t.table == "favourite_categories" {
                    match cat_winners.get(&t.key) {
                        Some((prev_v, _)) if *prev_v >= t.v => {}
                        _ => {
                            cat_winners.insert(t.key.clone(), (t.v, CatWin::Deleted));
                        }
                    }
                }
            }
        }

        let mut deleted_cat_uids: HashMap<String, i64> = HashMap::new();
        for (uid, (win_v, state)) in cat_winners {
            match state {
                CatWin::Deleted => {
                    deleted_cat_uids.insert(uid, win_v);
                }
                CatWin::Live(rc) => {
                    if local_cat_del.get(&uid).is_some_and(|&lv| lv > win_v) {
                        continue;
                    }
                    if rc.title.trim().is_empty() || uid == "cat_default" {
                        continue;
                    }
                    let mut cat_flags = 0i64;
                    if !rc.is_visible_in_library {
                        cat_flags |= SHELF_FLAG_HIDDEN;
                    }
                    if !rc.track {
                        cat_flags |= SHELF_FLAG_SKIP_UPDATES;
                    }
                    if rc.download_new_chapters {
                        cat_flags |= SHELF_FLAG_AUTO_DOWNLOAD;
                    }

                    if let Some(existing) = categories.iter_mut().find(|c| {
                        category_uid_for(c) == rc.uid || c.name.eq_ignore_ascii_case(&rc.title)
                    }) {
                        if existing.sync_uid.is_empty() {
                            existing.sync_uid = rc.uid.clone();
                        }
                        if rc.v > existing.version {
                            existing.name = rc.title.clone();
                            existing.flags = cat_flags;
                            existing.version = rc.v;
                            existing.sync_uid = rc.uid.clone();
                        }
                        cat_id_by_remote_uid.insert(rc.uid.clone(), existing.order);
                    } else {
                        let next_order = categories.iter().map(|c| c.order).max().unwrap_or(0) + 1;
                        categories.push(ShelfCategory {
                            name: rc.title.clone(),
                            order: next_order,
                            flags: cat_flags,
                            uid: next_order,
                            version: rc.v,
                            sync_uid: rc.uid.clone(),
                        });
                        cat_id_by_remote_uid.insert(rc.uid.clone(), next_order);
                        merged_cats += 1;
                    }
                }
            }
        }

        if !deleted_cat_uids.is_empty() {
            let mut removed_orders = HashSet::new();
            categories.retain(|c| {
                let uid = category_uid_for(c);
                if let Some(&del_v) = deleted_cat_uids.get(&uid) {
                    if del_v > c.version {
                        removed_orders.insert(c.order);
                        return false;
                    }
                }
                true
            });
            if !removed_orders.is_empty() {
                for e in entries.values_mut() {
                    e.shelves.retain(|o| !removed_orders.contains(o));
                }
                merged_cats += removed_orders.len();
            }
        }
    }

    let mut index = EntryIndex::from_entries(entries);

    // 2. Cross-replica versioned Favourites merge (keyed by (manga_id, category_uid))
    if flags.favourites {
        enum FavWin<'a> {
            Live(&'a RFavourite),
            Deleted,
        }
        let mut fav_winners: HashMap<(i64, String), (i64, FavWin<'_>)> = HashMap::new();
        for rep in replicas {
            for fav in &rep.favourites {
                let key = (fav.manga_id, fav.category_uid.clone());
                let (v, state) = if fav.deleted_at > 0 {
                    (fav.v.max(fav.deleted_at), FavWin::Deleted)
                } else {
                    (fav.v.max(fav.created_at), FavWin::Live(fav))
                };
                match fav_winners.get(&key) {
                    Some((prev_v, prev_state))
                        if *prev_v > v
                            || (*prev_v == v && matches!(prev_state, FavWin::Live(_))) => {}
                    _ => {
                        fav_winners.insert(key, (v, state));
                    }
                }
            }
            for t in &rep.tombstones {
                if t.table == "favourites" {
                    if let Some((mid_s, cuid)) = t.key.split_once(':') {
                        if let Ok(mid) = mid_s.parse::<i64>() {
                            let key = (mid, cuid.to_string());
                            match fav_winners.get(&key) {
                                Some((prev_v, _)) if *prev_v >= t.v => {}
                                _ => {
                                    fav_winners.insert(key, (t.v, FavWin::Deleted));
                                }
                            }
                        }
                    }
                }
            }
        }

        // Group winning states by manga_id so we apply live memberships BEFORE deletions
        // and never unpin a manga that still has an active favourite in another category.
        let mut live_by_manga: HashMap<i64, Vec<&RFavourite>> = HashMap::new();
        let mut del_by_manga: HashMap<i64, Vec<(String, i64)>> = HashMap::new();
        for ((mid, cuid), (win_v, state)) in fav_winners {
            match state {
                FavWin::Live(fav) => {
                    if local_fav_del.get(&(mid, cuid)).is_some_and(|&lv| lv > win_v) {
                        continue;
                    }
                    live_by_manga.entry(mid).or_default().push(fav);
                }
                FavWin::Deleted => {
                    del_by_manga.entry(mid).or_default().push((cuid, win_v));
                }
            }
        }

        for (&mid, favs) in &live_by_manga {
            let Some(mb) = manga_by_id.get(&mid) else {
                continue;
            };
            if mb.source.eq_ignore_ascii_case("LOCAL") {
                continue;
            }
            let min_created = favs
                .iter()
                .map(|f| f.created_at)
                .filter(|&c| c > 0)
                .min()
                .unwrap_or(0);
            let entry = find_or_insert_entry(
                mb,
                mapper,
                entries,
                &mut index,
                true,
                min_created,
                &mut merged_series,
            );
            if !entry.pinned {
                entry.pinned = true;
                merged_series += 1;
            }
            if min_created > 0 && (entry.added_at == 0 || min_created < entry.added_at) {
                entry.added_at = min_created;
            }
            for fav in favs {
                if let Some(&sid) = cat_id_by_remote_uid.get(&fav.category_uid) {
                    if !entry.shelves.contains(&sid) {
                        entry.shelves.push(sid);
                    }
                }
            }
        }

        for (mid, dels) in del_by_manga {
            let has_live_remote_fav = live_by_manga.contains_key(&mid);
            let Some(mb) = manga_by_id.get(&mid) else {
                continue;
            };
            let (desktop_source, _) = mapper.to_desktop_source(&mb.source, &mb.url, &mb.public_url);
            let Some(target_key) = index.resolve(mb, &desktop_source, entries) else {
                continue;
            };
            if let Some(entry) = entries.get_mut(&target_key) {
                let mut any_newer_del = false;
                for (cuid, del_v) in dels {
                    if del_v > entry.added_at {
                        any_newer_del = true;
                        if let Some(&sid) = cat_id_by_remote_uid.get(&cuid) {
                            entry.shelves.retain(|&o| o != sid);
                        }
                    }
                }
                // Only unpin if a newer deletion occurred AND the manga has NO live favourite
                // remaining across any category (prevents cat_default tombstones from unpinning
                // manga that Android moved into a named category).
                if any_newer_del && !has_live_remote_fav && entry.shelves.is_empty() && entry.pinned {
                    entry.pinned = false;
                    merged_series += 1;
                }
            }
        }
    }

    // 3. Cross-replica versioned History merge (keyed by manga_id)
    if flags.history {
        enum HistWin<'a> {
            Live(&'a RHistory),
            Deleted,
        }
        let mut hist_winners: HashMap<i64, (i64, HistWin<'_>)> = HashMap::new();
        for rep in replicas {
            for rh in &rep.history {
                let (v, state) = if rh.deleted_at > 0 {
                    (rh.v.max(rh.deleted_at), HistWin::Deleted)
                } else {
                    (rh.v.max(rh.updated_at), HistWin::Live(rh))
                };
                match hist_winners.get(&rh.manga_id) {
                    Some((prev_v, prev_state))
                        if *prev_v > v
                            || (*prev_v == v && matches!(prev_state, HistWin::Live(_))) => {}
                    _ => {
                        hist_winners.insert(rh.manga_id, (v, state));
                    }
                }
            }
            for t in &rep.tombstones {
                if t.table == "history" {
                    if let Ok(mid) = t.key.parse::<i64>() {
                        match hist_winners.get(&mid) {
                            Some((prev_v, _)) if *prev_v >= t.v => {}
                            _ => {
                                hist_winners.insert(mid, (t.v, HistWin::Deleted));
                            }
                        }
                    }
                }
            }
        }

        for (mid, (win_v, state)) in hist_winners {
            let Some(mb) = manga_by_id.get(&mid) else {
                continue;
            };
            if mb.source.eq_ignore_ascii_case("LOCAL") {
                continue;
            }
            match state {
                HistWin::Live(rh) => {
                    if local_hist_del.get(&mid).is_some_and(|&lv| lv > win_v) {
                        continue;
                    }
                    let entry = find_or_insert_entry(
                        mb,
                        mapper,
                        entries,
                        &mut index,
                        false,
                        rh.created_at,
                        &mut merged_series,
                    );
                    let local_at = entry.progress.as_ref().map_or(0, |p| p.at);
                    if rh.updated_at > local_at {
                        let matched_ch = entry.chapters.iter().find_map(|ch| {
                            let u = ch.get("url").and_then(|v| v.as_str())?;
                            let ch_rel = normalize_url_for_android(&mb.source, u);
                            if stable_chapter_id(&mb.source, u) == rh.chapter_id
                                || stable_chapter_id(&mb.source, &ch_rel) == rh.chapter_id
                            {
                                let t = ch
                                    .get("name")
                                    .or_else(|| ch.get("title"))
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("")
                                    .to_string();
                                Some((u.to_string(), t))
                            } else {
                                None
                            }
                        });
                        let (ep_url, ep_title) = match matched_ch {
                            Some((u, t)) => (u, if t.is_empty() { "Synced chapter".into() } else { t }),
                            None => (
                                entry
                                    .progress
                                    .as_ref()
                                    .map(|p| p.ep_url.clone())
                                    .unwrap_or_else(|| format!("{}#ch-{}", mb.url, rh.chapter_id)),
                                entry
                                    .progress
                                    .as_ref()
                                    .map(|p| p.ep_title.clone())
                                    .unwrap_or_else(|| {
                                        if rh.chapters_count > 0 && rh.percent >= 0.0 {
                                            format!("Chapter ({}%)", (rh.percent * 100.0).round() as i32)
                                        } else {
                                            "Synced chapter".into()
                                        }
                                    }),
                            ),
                        };
                        entry.progress = Some(ReadCursor {
                            ep_url,
                            ep_title,
                            page: rh.page.max(0) as usize,
                            pages: entry.progress.as_ref().map_or(0, |p| p.pages),
                            at: rh.updated_at,
                            scroll: rh.scroll.max(0.0),
                        });
                        if let Some(obj) = entry.manga.as_object_mut() {
                            obj.insert("_gd_ch_id".into(), json!(rh.chapter_id));
                            obj.insert("_gd_ch_pct".into(), json!(rh.percent));
                            obj.insert("_gd_ch_count".into(), json!(rh.chapters_count));
                            obj.insert("_gd_hist_at".into(), json!(rh.updated_at));
                        }
                        resolve_synced_chapter_progress(entry);
                        merged_series += 1;
                    }
                }
                HistWin::Deleted => {
                    let (desktop_source, _) =
                        mapper.to_desktop_source(&mb.source, &mb.url, &mb.public_url);
                    if let Some(target_key) = index.resolve(mb, &desktop_source, entries) {
                        if let Some(entry) = entries.get_mut(&target_key) {
                            let local_at = entry.progress.as_ref().map_or(0, |p| p.at);
                            if win_v > local_at && entry.progress.is_some() {
                                entry.progress = None;
                                merged_series += 1;
                            }
                        }
                    }
                }
            }
        }
    }

    // 4. Cross-replica versioned Bookmarks merge
    if flags.bookmarks {
        let mut bm_winners: HashMap<(i64, i64), (i64, &RBookmark)> = HashMap::new();
        for rep in replicas {
            for bm in &rep.bookmarks {
                let key = (bm.manga_id, bm.page_id);
                let v = bm.v.max(bm.created_at);
                match bm_winners.get(&key) {
                    Some((prev_v, _)) if *prev_v >= v => {}
                    _ => {
                        bm_winners.insert(key, (v, bm));
                    }
                }
            }
        }
        for (_, (_, bm)) in bm_winners {
            let Some(mb) = manga_by_id.get(&bm.manga_id) else {
                continue;
            };
            if mb.source.eq_ignore_ascii_case("LOCAL") {
                continue;
            }
            let entry = find_or_insert_entry(
                mb,
                mapper,
                entries,
                &mut index,
                false,
                bm.created_at,
                &mut merged_series,
            );
            if !entry.bookmarked {
                entry.bookmarked = true;
                merged_series += 1;
            }
            if !bm.image_url.is_empty() && !bm.image_url.starts_with("http") {
                entry.saved_marks.insert(bm.image_url.clone());
            } else {
                for ch in entry.chapters.iter() {
                    if let Some(u) = ch.get("url").and_then(|v| v.as_str()) {
                        let ch_rel = normalize_url_for_android(&mb.source, u);
                        let cid = stable_chapter_id(&mb.source, u);
                        let cid_rel = stable_chapter_id(&mb.source, &ch_rel);
                        if cid == bm.chapter_id
                            || cid == bm.page_id
                            || cid_rel == bm.chapter_id
                            || cid_rel == bm.page_id
                        {
                            entry.saved_marks.insert(u.to_string());
                        }
                    }
                }
            }
        }
    }

    // 5. Cross-replica versioned Tracker scrobblings merge
    if flags.tracking {
        let mut sc_winners: HashMap<(i32, i64), (i64, &RScrobbling)> = HashMap::new();
        for rep in replicas {
            for sc in &rep.scrobblings {
                let key = (sc.scrobbler, sc.manga_id);
                match sc_winners.get(&key) {
                    Some((prev_v, _)) if *prev_v >= sc.v => {}
                    _ => {
                        sc_winners.insert(key, (sc.v, sc));
                    }
                }
            }
        }
        for (_, (_, sc)) in sc_winners {
            let Some(tracker) = android_scrobbler_to_desktop(sc.scrobbler) else {
                continue;
            };
            let remote_id = sc.id as i64;
            let mapped_status = android_status_to_tracker(sc.status.as_deref());
            let (entry, fallback_title) = if let Some(mb) = manga_by_id.get(&sc.manga_id) {
                if mb.source.eq_ignore_ascii_case("LOCAL") {
                    continue;
                }
                let e = find_or_insert_entry(
                    mb,
                    mapper,
                    entries,
                    &mut index,
                    false,
                    1,
                    &mut merged_series,
                );
                (e, mb.title.clone())
            } else if let Some(existing_entry) = entries.values_mut().find(|e| {
                e.manga.get("_gd_id").and_then(|v| v.as_i64()) == Some(sc.manga_id)
            }) {
                let title = existing_entry.title().to_string();
                (existing_entry, title)
            } else {
                continue;
            };
            if let Some(existing) = entry.track_links.iter_mut().find(|t| {
                t.tracker == tracker
                    && (t.remote_id == remote_id
                        || remote_id == 0
                        || (sc.target_id > 0 && t.media_id == sc.target_id))
            }) {
                if (sc.chapter as f32) > existing.last_read {
                    existing.last_read = sc.chapter as f32;
                }
                if sc.rating > 0.0 {
                    existing.score = sc.rating;
                }
                existing.status = mapped_status;
                if sc.target_id > 0 && existing.media_id == 0 {
                    existing.media_id = sc.target_id;
                }
                if remote_id != 0 && existing.remote_id == 0 {
                    existing.remote_id = remote_id;
                }
            } else {
                entry.track_links.push(TrackerLink {
                    tracker,
                    remote_id,
                    media_id: sc.target_id,
                    url: String::new(),
                    title: fallback_title,
                    last_read: sc.chapter as f32,
                    total: 0,
                    score: sc.rating,
                    status: mapped_status,
                    started: 0,
                    finished: 0,
                    private: false,
                });
                merged_series += 1;
            }
        }
    }

    // 6. Cross-replica versioned Sources merge
    if flags.sources {
        let mut src_winners: HashMap<&str, (i64, &RSource)> = HashMap::new();
        for rep in replicas {
            for rs in &rep.sources {
                if is_local_source(&rs.source, "") {
                    continue;
                }
                match src_winners.get(rs.source.as_str()) {
                    Some((prev_v, _)) if *prev_v >= rs.v => {}
                    _ => {
                        src_winners.insert(rs.source.as_str(), (rs.v, rs));
                    }
                }
            }
        }
        for (_, (_, rs)) in src_winners {
            if !rs.enabled {
                continue;
            }
            let (mapped_id, _) = mapper.to_desktop_source(&rs.source, "", "");
            if let Some(rest) = mapped_id.strip_prefix("rs:") {
                let brand = rest.split("::").next().unwrap_or(rest).to_string();
                if !brand.is_empty() && !enabled_rust_sources.contains(&brand) {
                    enabled_rust_sources.push(brand);
                }
            }
        }
    }

    // Auto-enable any Rust source brands referenced by synced entries so they open directly
    // instead of showing a "not installed / Migrate" prompt.
    for entry in entries.values() {
        if let Some(brand) = extract_rust_brand(&entry.source) {
            if !enabled_rust_sources.iter().any(|b| b == brand) {
                enabled_rust_sources.push(brand.to_string());
            }
        }
    }

    // Prune expired local tombstones (> 180 days)
    let cutoff = epoch_ms() - TOMBSTONE_TTL_MS;
    local_tombstones.retain(|t| t.v >= cutoff);

    (merged_series, merged_cats)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_mihon_md5_source_ids() {
        assert_eq!(mihon_source_id("Asura Scans", "en", 1), "6247824327199706550");
        assert_eq!(mihon_source_id("Weeb Central", "en", 1), "2131019126180322627");
        assert_eq!(mihon_source_id("Mangago", "en", 1), "2470059397662084186");
        assert_eq!(mihon_source_id("MANGA Plus by SHUEISHA", "en", 1), "1998944621602463790");
        assert_eq!(mihon_source_id("Atsumaru", "en", 2), "2327480808438768017");
        assert_eq!(mihon_source_id("Manga Ball", "en", 1), "1448906013733277368");
        assert_eq!(mihon_source_id("AllAnime", "en", 1), "4709139914729853090");
    }

    #[test]
    fn test_source_mapper_mihon_to_rust_and_back() {
        let catalog = vec![
            SourceCatalogEntry {
                id: "rs:asura_scans::en".into(),
                name: "Asura Scans".into(),
                lang: "en".into(),
                pkg: "kuroha.rust.asura_scans".into(),
                base_url: "https://asurascans.com".into(),
            },
            SourceCatalogEntry {
                id: "rs:weeb_central::en".into(),
                name: "Weeb Central".into(),
                lang: "en".into(),
                pkg: "kuroha.rust.weeb_central".into(),
                base_url: "https://weebcentral.com".into(),
            },
            SourceCatalogEntry {
                id: "rs:atsumaru::en".into(),
                name: "Atsumaru".into(),
                lang: "en".into(),
                pkg: "kuroha.rust.atsumaru".into(),
                base_url: "https://atsu.moe".into(),
            },
        ];
        let mapper = SourceMapper::new(&catalog, true);

        // Android MIHON_<id> -> Desktop rs:<brand>::<lang>
        assert_eq!(
            mapper.to_desktop_source("MIHON_6247824327199706550", "/series/foo", "").0,
            "rs:asura_scans::en"
        );
        assert_eq!(
            mapper.to_desktop_source("MIHON_2131019126180322627", "/series/bar", "").0,
            "rs:weeb_central::en"
        );
        assert_eq!(
            mapper.to_desktop_source("MIHON_2327480808438768017", "FvDJ1", "").0,
            "rs:atsumaru::en"
        );

        // Desktop rs:<brand>::<lang> -> Android MIHON_<id>
        assert_eq!(
            mapper.to_android_source("rs:asura_scans::en"),
            "MIHON_6247824327199706550"
        );
        assert_eq!(
            mapper.to_android_source("rs:weeb_central::en"),
            "MIHON_2131019126180322627"
        );
        assert_eq!(
            mapper.to_android_source("rs:atsumaru::en"),
            "MIHON_2327480808438768017"
        );
    }

    #[test]
    fn test_android_roundtrip_preserves_id_and_progress() {
        let catalog = vec![SourceCatalogEntry {
            id: "rs:weeb_central::en".into(),
            name: "Weeb Central".into(),
            lang: "en".into(),
            pkg: "kuroha.rust.weeb_central".into(),
            base_url: "https://weebcentral.com".into(),
        }];
        let mapper = SourceMapper::new(&catalog, true);
        let android_mid = mihon_manga_id("MIHON_2131019126180322627", "/series/01J76/Overgeared");
        let android_cid = 93018181i64;
        let remote = Replica {
            schema: REPLICA_SCHEMA,
            device_id: "phone".into(),
            device_name: "Pixel".into(),
            content: vec!["history".into()],
            manga: vec![MangaBackup {
                id: android_mid,
                title: "Overgeared".into(),
                alt_titles: None,
                url: "/series/01J76/Overgeared".into(),
                public_url: "https://weebcentral.com/series/01J76/Overgeared".into(),
                rating: -1.0,
                is_nsfw: false,
                content_rating: None,
                cover_url: String::new(),
                large_cover_url: None,
                state: None,
                authors: None,
                source: "MIHON_2131019126180322627".into(),
                tags: Vec::new(),
            }],
            history: vec![RHistory {
                manga_id: android_mid,
                created_at: 1000,
                updated_at: 2000,
                chapter_id: android_cid,
                page: 18,
                scroll: 0.0,
                percent: 0.75,
                chapters_count: 200,
                deleted_at: 0,
                v: 2000,
            }],
            ..Replica::default()
        };

        let flags = GDriveContentFlags {
            favourites: true,
            history: true,
            categories: true,
            bookmarks: true,
            tracking: true,
            sources: true,
        };
        let mut entries = HashMap::new();
        let mut cats = Vec::new();
        let mut enabled = Vec::new();
        let mut tombs = Vec::new();
        apply_replicas_to_library(
            &[remote],
            &flags,
            &mapper,
            &mut entries,
            &mut cats,
            &mut enabled,
            &mut tombs,
        );

        assert_eq!(entries.len(), 1);
        let e = entries.values().next().unwrap();
        assert_eq!(e.source, "rs:weeb_central::en");
        assert!(enabled.contains(&"weeb_central".to_string()));

        // Re-exporting back to Android must keep exact Android manga_id, source, chapter_id, and percent
        let out = build_local_replica("desktop", &flags, &mapper, &entries, &cats, &enabled, &tombs);
        assert_eq!(out.manga.len(), 1);
        assert_eq!(out.manga[0].id, android_mid);
        assert_eq!(out.manga[0].source, "MIHON_2131019126180322627");
        assert_eq!(out.history.len(), 1);
        assert_eq!(out.history[0].manga_id, android_mid);
        assert_eq!(out.history[0].chapter_id, android_cid);
        assert!((out.history[0].percent - 0.75).abs() < 1e-5);
        assert_eq!(out.history[0].chapters_count, 200);
    }

    #[test]
    fn test_total_manga_percent_calculation() {
        // Desktop stores chapters newest-first: index 0 = Ch 200, index 199 = Ch 1
        let chapters: Vec<Value> = (1..=200)
            .rev()
            .map(|n| json!({ "url": format!("/ch/{n}"), "chapterNumber": n as f64 }))
            .collect();

        // Chapter 1, 0-based page 2 (3rd page) of 6 -> (0 + 3/6) / 200 = 0.0025 (0.25%, NOT 50%!)
        let cur_ch1 = ReadCursor {
            ep_url: "/ch/1".into(),
            ep_title: "Chapter 1".into(),
            page: 2,
            pages: 6,
            at: 1000,
            scroll: 0.0,
        };
        let p1 = compute_total_manga_percent("MIHON_123", &chapters, &cur_ch1);
        assert!((p1 - 0.0025).abs() < 1e-6, "got {p1}");

        // Chapter 100, last page (index 5 of 6) -> (99 + 1.0) / 200 = 0.50
        let cur_ch100 = ReadCursor {
            ep_url: "/ch/100".into(),
            ep_title: "Chapter 100".into(),
            page: 5,
            pages: 6,
            at: 2000,
            scroll: 0.0,
        };
        let p100 = compute_total_manga_percent("MIHON_123", &chapters, &cur_ch100);
        assert!((p100 - 0.50).abs() < 1e-6, "got {p100}");

        // Empty chapters -> PROGRESS_NONE (-1.0), never within-chapter page %
        let p_empty = compute_total_manga_percent("MIHON_123", &[], &cur_ch1);
        assert_eq!(p_empty, -1.0);
    }

    fn mk_empty_replica(dev: &str) -> Replica {
        Replica {
            schema: REPLICA_SCHEMA,
            device_id: dev.into(),
            device_name: dev.into(),
            content: vec!["favourites".into(), "history".into()],
            manga: Vec::new(),
            categories: Vec::new(),
            favourites: Vec::new(),
            history: Vec::new(),
            bookmarks: Vec::new(),
            scrobblings: Vec::new(),
            stats: Vec::new(),
            feed: Vec::new(),
            manga_prefs: Vec::new(),
            prefs: Vec::new(),
            sources: Vec::new(),
            tombstones: Vec::new(),
            source_presets: Vec::new(),
            installed_extensions: Vec::new(),
            sandboxed_extensions: None,
            hidden_images: Vec::new(),
            novel_bookmarks: Vec::new(),
            novel_highlights: Vec::new(),
            novel_reader_prefs: None,
            installed_novel_plugins: Vec::new(),
        }
    }

    fn mk_mb(id: i64, title: &str, url: &str, source: &str) -> MangaBackup {
        MangaBackup {
            id,
            title: title.into(),
            alt_titles: None,
            url: url.into(),
            public_url: url.into(),
            rating: -1.0,
            is_nsfw: false,
            content_rating: None,
            cover_url: String::new(),
            large_cover_url: None,
            state: None,
            authors: None,
            source: source.into(),
            tags: Vec::new(),
        }
    }

    #[test]
    fn test_cat_default_move_and_cross_replica_lww() {
        let catalog = vec![SourceCatalogEntry {
            id: "rs:asura_scans::en".into(),
            name: "Asura Scans".into(),
            lang: "en".into(),
            base_url: "https://asuracomic.net".into(),
            pkg: String::new(),
        }];
        let mapper = SourceMapper::new(&catalog, true);
        let flags = GDriveContentFlags {
            favourites: true,
            history: true,
            categories: true,
            bookmarks: true,
            tracking: true,
            sources: true,
        };

        // Replica A (newer Android): moved manga 101 from cat_default -> cat_lol (tombstoned cat_default)
        // Also has a newer live favourite for manga 202 at v=5000.
        let mut rep_a = mk_empty_replica("android-new");
        rep_a.manga.push(mk_mb(101, "Solo Leveling", "/series/solo", "MIHON_6247824327199706550"));
        rep_a.manga.push(mk_mb(202, "Omniscient Reader", "/series/orv", "MIHON_6247824327199706550"));
        rep_a.categories.push(RCategory {
            uid: "cat_lol".into(),
            title: "LoL".into(),
            sort_key: 1,
            order: "NEWEST".into(),
            track: true,
            download_new_chapters: false,
            is_visible_in_library: true,
            created_at: 1000,
            deleted_at: 0,
            v: 1000,
        });
        rep_a.favourites.push(RFavourite {
            manga_id: 101,
            category_uid: "cat_lol".into(),
            sort_key: 0,
            is_pinned: false,
            created_at: 1000,
            deleted_at: 0,
            v: 2000,
        });
        rep_a.tombstones.push(RTombstone {
            table: "favourites".into(),
            key: "101:cat_default".into(),
            v: 2500,
        });
        rep_a.favourites.push(RFavourite {
            manga_id: 202,
            category_uid: "cat_lol".into(),
            sort_key: 0,
            is_pinned: false,
            created_at: 1000,
            deleted_at: 0,
            v: 5000,
        });

        // Replica B (older stale replica): tombstoned manga 202 at v=3000 (< 5000)
        let mut rep_b = mk_empty_replica("android-old");
        rep_b.manga.push(mk_mb(202, "Omniscient Reader", "/series/orv", "MIHON_6247824327199706550"));
        rep_b.tombstones.push(RTombstone {
            table: "favourites".into(),
            key: "202:cat_lol".into(),
            v: 3000,
        });

        let mut entries = HashMap::new();
        let mut categories = Vec::new();
        let mut enabled_sources = Vec::new();
        let mut local_tombstones = Vec::new();

        apply_replicas_to_library(
            &[rep_a, rep_b],
            &flags,
            &mapper,
            &mut entries,
            &mut categories,
            &mut enabled_sources,
            &mut local_tombstones,
        );

        let solo = entries.values().find(|e| e.title() == "Solo Leveling").expect("solo exists");
        assert!(solo.pinned, "cat_default tombstone must NOT unpin manga moved to LoL");
        assert_eq!(solo.shelves.len(), 1);
        assert_eq!(solo.added_at, 1000);

        let orv = entries.values().find(|e| e.title() == "Omniscient Reader").expect("orv exists");
        assert!(orv.pinned, "stale tombstone v=3000 must NOT clobber newer live fav v=5000");
        assert_eq!(orv.shelves.len(), 1);
    }

    #[test]
    fn test_scroll_roundtrip_and_chapter_resolution() {
        let catalog = vec![SourceCatalogEntry {
            id: "rs:asura_scans::en".into(),
            name: "Asura Scans".into(),
            lang: "en".into(),
            base_url: "https://asuracomic.net".into(),
            pkg: String::new(),
        }];
        let mapper = SourceMapper::new(&catalog, true);
        let flags = GDriveContentFlags {
            favourites: true,
            history: true,
            categories: true,
            bookmarks: true,
            tracking: true,
            sources: true,
        };

        let src = "MIHON_6247824327199706550";
        let ch_id = stable_chapter_id(src, "/ch/42");
        let mut rep = mk_empty_replica("android");
        rep.manga.push(mk_mb(777, "Tower of God", "/series/tog", src));
        rep.history.push(RHistory {
            manga_id: 777,
            created_at: 1000,
            updated_at: 5000,
            chapter_id: ch_id,
            page: 7,
            scroll: 412.5,
            percent: 0.42,
            chapters_count: 100,
            deleted_at: 0,
            v: 5000,
        });

        let mut entries = HashMap::new();
        let mut categories = Vec::new();
        let mut enabled_sources = Vec::new();
        let mut local_tombstones = Vec::new();

        apply_replicas_to_library(
            &[rep],
            &flags,
            &mapper,
            &mut entries,
            &mut categories,
            &mut enabled_sources,
            &mut local_tombstones,
        );

        let tog = entries.values_mut().next().expect("tog entry");
        let cur = tog.progress.as_ref().expect("progress synced");
        assert_eq!(cur.page, 7);
        assert!((cur.scroll - 412.5).abs() < 1e-3);
        assert!(cur.ep_url.contains("#ch-"));

        // Now simulate chapters loading in series_detail.rs
        tog.chapters = std::sync::Arc::new(vec![
            json!({ "url": "/ch/43", "name": "Chapter 43" }),
            json!({ "url": "/ch/42", "name": "Chapter 42" }),
            json!({ "url": "/ch/41", "name": "Chapter 41" }),
        ]);
        resolve_synced_chapter_progress(tog);
        let cur2 = tog.progress.as_ref().unwrap();
        assert_eq!(cur2.ep_url, "/ch/42");
        assert_eq!(cur2.ep_title, "Chapter 42");
        assert!((cur2.scroll - 412.5).abs() < 1e-3);

        // Build local replica and verify scroll is preserved on upload
        let out = build_local_replica("desk", &flags, &mapper, &entries, &categories, &enabled_sources, &local_tombstones);
        assert_eq!(out.history.len(), 1);
        assert!((out.history[0].scroll - 412.5).abs() < 1e-3);
    }

    #[test]
    fn test_no_cross_source_title_collision() {
        let catalog = vec![
            SourceCatalogEntry {
                id: "rs:asura_scans::en".into(),
                name: "Asura Scans".into(),
                lang: "en".into(),
                base_url: "https://asuracomic.net".into(),
                pkg: String::new(),
            },
            SourceCatalogEntry {
                id: "rs:weebcentral::en".into(),
                name: "Weeb Central".into(),
                lang: "en".into(),
                base_url: "https://weebcentral.com".into(),
                pkg: String::new(),
            },
        ];
        let mapper = SourceMapper::new(&catalog, true);
        let flags = GDriveContentFlags {
            favourites: true,
            history: true,
            categories: true,
            bookmarks: true,
            tracking: true,
            sources: true,
        };

        let mut rep = mk_empty_replica("android");
        rep.manga.push(mk_mb(1, "Nano Machine", "/asura/nano", "MIHON_6247824327199706550"));
        rep.manga.push(mk_mb(2, "Nano Machine", "/wc/nano", "MIHON_2131019126180322627"));
        rep.favourites.push(RFavourite {
            manga_id: 1,
            category_uid: "cat_default".into(),
            sort_key: 0,
            is_pinned: false,
            created_at: 1000,
            deleted_at: 0,
            v: 1000,
        });
        rep.favourites.push(RFavourite {
            manga_id: 2,
            category_uid: "cat_default".into(),
            sort_key: 0,
            is_pinned: false,
            created_at: 1000,
            deleted_at: 0,
            v: 1000,
        });

        let mut entries = HashMap::new();
        let mut categories = Vec::new();
        let mut enabled_sources = Vec::new();
        let mut local_tombstones = Vec::new();

        apply_replicas_to_library(
            &[rep],
            &flags,
            &mapper,
            &mut entries,
            &mut categories,
            &mut enabled_sources,
            &mut local_tombstones,
        );

        assert_eq!(entries.len(), 2, "same title on different sources must stay separate");
    }

    #[test]
    fn test_library_categories_and_uncategorized_favourites_roundtrip() {
        let catalog = vec![SourceCatalogEntry {
            id: "rs:asura_scans::en".into(),
            name: "Asura Scans".into(),
            lang: "en".into(),
            pkg: "kuroha.rust.asura_scans".into(),
            base_url: "https://asurascans.com".into(),
        }];
        let mapper = SourceMapper::new(&catalog, true);
        let flags = GDriveContentFlags {
            favourites: true,
            history: true,
            categories: true,
            bookmarks: true,
            tracking: true,
            sources: true,
        };

        // Android sends a custom category with "t:Reading" + a favourite in it
        let mid1 = mihon_manga_id("MIHON_6247824327199706550", "/series/nano");
        let remote = Replica {
            schema: REPLICA_SCHEMA,
            device_id: "android-1".into(),
            device_name: "Phone".into(),
            content: vec!["favourites".into()],
            manga: vec![MangaBackup {
                id: mid1,
                title: "Nano Machine".into(),
                url: "/series/nano".into(),
                public_url: "https://asurascans.com/series/nano".into(),
                source: "MIHON_6247824327199706550".into(),
                ..MangaBackup::default()
            }],
            categories: vec![RCategory {
                uid: "t:Reading".into(),
                title: "Reading".into(),
                sort_key: 1,
                order: "NEWEST".into(),
                track: true,
                download_new_chapters: false,
                is_visible_in_library: true,
                created_at: 1000,
                deleted_at: 0,
                v: 1000,
            }],
            favourites: vec![RFavourite {
                manga_id: mid1,
                category_uid: "t:Reading".into(),
                sort_key: 0,
                is_pinned: false,
                created_at: 1000,
                deleted_at: 0,
                v: 1000,
            }],
            ..Replica::default()
        };

        let mut entries = HashMap::new();
        let mut categories = Vec::new();
        let mut enabled_sources = Vec::new();
        let mut local_tombstones = Vec::new();
        apply_replicas_to_library(
            &[remote],
            &flags,
            &mapper,
            &mut entries,
            &mut categories,
            &mut enabled_sources,
            &mut local_tombstones,
        );

        assert_eq!(categories.len(), 1);
        assert_eq!(categories[0].sync_uid, "t:Reading");
        assert!(entries.values().next().unwrap().pinned);

        // Now add an uncategorized pinned manga AND a read-later manga on Desktop
        let mut uncat = LibraryEntry::new(
            "rs:asura_scans::en".into(),
            "Asura Scans".into(),
            json!({ "url": "/series/solo", "title": "Solo Leveling" }),
        );
        uncat.pinned = true;
        uncat.added_at = 2000;
        entries.insert("rs:asura_scans::en::/series/solo".into(), uncat);

        let mut later = LibraryEntry::new(
            "rs:asura_scans::en".into(),
            "Asura Scans".into(),
            json!({ "url": "/series/orv", "title": "ORV" }),
        );
        later.read_later = true;
        later.added_at = 3000;
        entries.insert("rs:asura_scans::en::/series/orv".into(), later);

        let out = build_local_replica(
            "desktop-1",
            &flags,
            &mapper,
            &entries,
            &categories,
            &enabled_sources,
            &local_tombstones,
        );

        // Every favourite's category_uid MUST exist in out.categories with v >= 1
        let cat_uids: HashSet<&str> = out.categories.iter().map(|c| c.uid.as_str()).collect();
        assert!(cat_uids.contains("t:Reading"), "Android sync_uid must round-trip verbatim");
        assert!(cat_uids.contains("t:Default"), "Default category must be emitted even when custom categories exist");
        assert!(cat_uids.contains("t:Read Later"), "Read Later category must be emitted");
        for c in &out.categories {
            assert!(c.v >= 1, "category {} must have v >= 1", c.uid);
        }
        assert_eq!(out.favourites.len(), 3);
        for f in &out.favourites {
            assert!(
                cat_uids.contains(f.category_uid.as_str()),
                "favourite references missing category {}",
                f.category_uid
            );
        }
    }

    #[test]
    fn test_scrobbler_service_id_mapping_roundtrip() {
        // Android: 1=Shikimori, 2=AniList, 3=MAL, 4=Kitsu, 5=MangaBaka
        // Desktop: 1=MAL, 2=AniList, 3=Kitsu, 4=Shikimori, 11=MangaBaka
        assert_eq!(android_scrobbler_to_desktop(1), Some(crate::track::SVC_SHIKIMORI));
        assert_eq!(android_scrobbler_to_desktop(2), Some(crate::track::SVC_ANILIST));
        assert_eq!(android_scrobbler_to_desktop(3), Some(crate::track::SVC_MAL));
        assert_eq!(android_scrobbler_to_desktop(4), Some(crate::track::SVC_KITSU));
        assert_eq!(android_scrobbler_to_desktop(5), Some(crate::track::SVC_MANGABAKA));

        assert_eq!(desktop_tracker_to_android(crate::track::SVC_SHIKIMORI), Some(1));
        assert_eq!(desktop_tracker_to_android(crate::track::SVC_ANILIST), Some(2));
        assert_eq!(desktop_tracker_to_android(crate::track::SVC_MAL), Some(3));
        assert_eq!(desktop_tracker_to_android(crate::track::SVC_KITSU), Some(4));
        assert_eq!(desktop_tracker_to_android(crate::track::SVC_MANGABAKA), Some(5));

        let catalog = vec![SourceCatalogEntry {
            id: "rs:asura_scans::en".into(),
            name: "Asura Scans".into(),
            lang: "en".into(),
            pkg: "kuroha.rust.asura_scans".into(),
            base_url: "https://asurascans.com".into(),
        }];
        let mapper = SourceMapper::new(&catalog, true);
        let flags = GDriveContentFlags {
            favourites: true,
            history: true,
            categories: true,
            bookmarks: true,
            tracking: true,
            sources: true,
        };
        let mid = mihon_manga_id("MIHON_6247824327199706550", "/series/nano");
        let remote = Replica {
            schema: REPLICA_SCHEMA,
            device_id: "android-1".into(),
            device_name: "Phone".into(),
            content: vec!["tracking".into()],
            manga: vec![MangaBackup {
                id: mid,
                title: "Nano Machine".into(),
                url: "/series/nano".into(),
                public_url: "https://asurascans.com/series/nano".into(),
                source: "MIHON_6247824327199706550".into(),
                ..MangaBackup::default()
            }],
            scrobblings: vec![
                RScrobbling {
                    scrobbler: 3, // Android MAL
                    id: 147272,
                    manga_id: mid,
                    target_id: 147272,
                    status: Some("READING".into()),
                    chapter: 42,
                    comment: None,
                    rating: 8.5,
                    v: 5000,
                },
                RScrobbling {
                    scrobbler: 5, // Android MangaBaka
                    id: 999,
                    manga_id: mid,
                    target_id: 999,
                    status: Some("COMPLETED".into()),
                    chapter: 200,
                    comment: None,
                    rating: 9.0,
                    v: 5000,
                },
            ],
            ..Replica::default()
        };

        let mut entries = HashMap::new();
        let mut categories = Vec::new();
        let mut enabled_sources = Vec::new();
        let mut local_tombstones = Vec::new();
        apply_replicas_to_library(
            &[remote],
            &flags,
            &mapper,
            &mut entries,
            &mut categories,
            &mut enabled_sources,
            &mut local_tombstones,
        );

        let entry = entries.values().next().unwrap();
        assert_eq!(entry.track_links.len(), 2);
        assert!(entry.track_links.iter().any(|l| l.tracker == crate::track::SVC_MAL && l.last_read == 42.0));
        assert!(entry.track_links.iter().any(|l| l.tracker == crate::track::SVC_MANGABAKA && l.status == 2));

        let out = build_local_replica(
            "desktop-1",
            &flags,
            &mapper,
            &entries,
            &categories,
            &enabled_sources,
            &local_tombstones,
        );
        assert_eq!(out.scrobblings.len(), 2);
        assert!(out.scrobblings.iter().any(|s| s.scrobbler == 3 && s.chapter == 42));
        assert!(out.scrobblings.iter().any(|s| s.scrobbler == 5 && s.status.as_deref() == Some("COMPLETED")));
    }

    #[test]
    fn novel_sources_preserved_and_local_epubs_excluded() {
        assert_eq!(REPLICA_SCHEMA, 3);

        let catalog = vec![SourceCatalogEntry {
            id: "rs:novelfire::en".into(),
            name: "NovelFire Manga".into(),
            lang: "en".into(),
            pkg: String::new(),
            base_url: "https://novelfire.net".into(),
        }];
        let mapper = SourceMapper::new(&catalog, true);

        // Must short-circuit NOVEL_* verbatim before normalized-name/host matching.
        let (ds, label) = mapper.to_desktop_source(
            "NOVEL_novelfire",
            "/book/shadow-slave",
            "https://novelfire.net/book/shadow-slave",
        );
        assert_eq!(ds, "NOVEL_novelfire");
        assert_eq!(label, "novelfire");
        assert_eq!(mapper.to_android_source("NOVEL_novelfire"), "NOVEL_novelfire");

        let flags = GDriveContentFlags::default();
        let mk_novel_entry = |src: &str, label: &str, url: &str, title: &str| LibraryEntry {
            source: src.into(),
            origin_label: label.into(),
            manga: json!({
                "url": url,
                "title": title,
                "thumbnailUrl": "",
                "kind": "novel"
            }),
            pinned: true,
            added_at: 1000,
            chapters: std::sync::Arc::new(Vec::new()),
            progress: None,
            muted_groups: Vec::new(),
            groups_locked: false,
            sync: None,
            sync1: None,
            marks: Default::default(),
            saved_marks: Default::default(),
            shelves: Vec::new(),
            track_links: Vec::new(),
            per_chapter_marks: true,
            cleared_ts: 0,
            bookmarked: false,
            read_later: false,
            title_override: None,
            cover_override: None,
            author_override: None,
            description_override: None,
            content_rating_override: None,
        };
        let mut entries = HashMap::new();
        entries.insert(
            "NOVEL_novelfire::/book/shadow-slave".into(),
            mk_novel_entry(
                "NOVEL_novelfire",
                "NovelFire",
                "/book/shadow-slave",
                "Shadow Slave",
            ),
        );
        entries.insert(
            "NOVEL___local_epub__::/home/user/book.epub".into(),
            mk_novel_entry(
                "NOVEL___local_epub__",
                "Local EPUB",
                "/home/user/book.epub",
                "Local Book",
            ),
        );

        let exported = build_local_replica(
            "desk",
            &flags,
            &mapper,
            &entries,
            &[],
            &["NOVEL_novelfire".into(), "NOVEL___local_epub__".into()],
            &[],
        );
        assert_eq!(exported.schema, 3);
        assert_eq!(exported.manga.len(), 1);
        assert_eq!(exported.manga[0].source, "NOVEL_novelfire");
        assert!(exported.sources.iter().all(|s| s.source != "NOVEL___local_epub__"));

        // Incoming replica containing a local EPUB must also be skipped on import.
        let remote = Replica {
            schema: 3,
            device_id: "android-1".into(),
            manga: vec![MangaBackup {
                id: 999,
                title: "Phone Local EPUB".into(),
                url: "file:///storage/emulated/0/book.epub".into(),
                source: "NOVEL___local_epub__".into(),
                ..Default::default()
            }],
            favourites: vec![RFavourite {
                manga_id: 999,
                category_uid: "t:Default".into(),
                created_at: 2000,
                v: 2000,
                ..Default::default()
            }],
            ..Default::default()
        };
        let mut import_entries = HashMap::new();
        let mut cats = Vec::new();
        let mut enabled = Vec::new();
        let mut tombs = Vec::new();
        apply_replicas_to_library(
            &[remote],
            &flags,
            &mapper,
            &mut import_entries,
            &mut cats,
            &mut enabled,
            &mut tombs,
        );
        assert!(import_entries.is_empty());
    }

    #[test]
    fn novel_schema3_bookmarks_highlights_plugins_and_prefs_lww_merge() {
        let mut prefs = AppPrefs::default();
        prefs.novel_custom_font_path = "/usr/share/fonts/MyLocal.ttf".into();
        prefs.novel_custom_font_name = "MyLocal".into();
        prefs.novel_prefs_updated_at = 1000;

        let mut state = NovelSyncState {
            bookmarks: vec![RNovelBookmark {
                id: "bm-1".into(),
                book_title: "Book A".into(),
                chapter_index: 1,
                chapter_title: "Ch 1".into(),
                block_index: 2,
                excerpt: "Old excerpt".into(),
                created_at: 100,
            }],
            highlights: vec![RNovelHighlight {
                id: "hl-1".into(),
                book_title: "Book A".into(),
                chapter_index: 1,
                chapter_title: "Ch 1".into(),
                block_index: 3,
                excerpt: "Highlight".into(),
                note: Some("Old note".into()),
                color_key: Some("amber".into()),
                created_at: 100,
            }],
            ..Default::default()
        };

        let remote = Replica {
            schema: 3,
            device_id: "android-1".into(),
            novel_bookmarks: vec![
                RNovelBookmark {
                    id: "bm-1".into(),
                    book_title: "Book A".into(),
                    chapter_index: 1,
                    chapter_title: "Ch 1".into(),
                    block_index: 2,
                    excerpt: "Newer excerpt".into(),
                    created_at: 500,
                },
                RNovelBookmark {
                    id: "bm-2".into(),
                    book_title: "Book B".into(),
                    chapter_index: 4,
                    chapter_title: "Ch 4".into(),
                    block_index: 8,
                    excerpt: "Second bm".into(),
                    created_at: 400,
                },
            ],
            novel_highlights: vec![RNovelHighlight {
                id: "hl-1".into(),
                book_title: "Book A".into(),
                chapter_index: 1,
                chapter_title: "Ch 1".into(),
                block_index: 3,
                excerpt: "Highlight".into(),
                note: Some("Updated note".into()),
                color_key: Some("mint".into()),
                created_at: 600,
            }],
            installed_novel_plugins: vec![RInstalledNovelPlugin {
                id: "novelfire".into(),
                name: "NovelFire".into(),
                lang: "English".into(),
                version: "1.0.2".into(),
                site: "https://novelfire.net".into(),
                icon_url: "https://novelfire.net/icon.png".into(),
                script_url: "https://example.com/novelfire.js".into(),
            }],
            novel_reader_prefs: Some(RNovelReaderPrefs {
                font_size_sp: 21.0,
                line_height_multiplier: 1.85,
                paragraph_spacing_dp: 18.0,
                paragraph_indent_dp: 24.0,
                font_family: "serif".into(),
                theme: "sepia".into(),
                text_align: "center".into(),
                bionic_reading: true,
                show_info_bar: false,
                tts_speed: 1.25,
                updated_at: 2000,
                ..Default::default()
            }),
            ..Default::default()
        };

        merge_novel_sync_from_replicas(&[remote], &mut prefs, &mut state);

        assert_eq!(state.bookmarks.len(), 2);
        assert_eq!(state.bookmarks[0].id, "bm-1");
        assert_eq!(state.bookmarks[0].excerpt, "Newer excerpt");
        assert_eq!(state.highlights[0].note.as_deref(), Some("Updated note"));
        assert_eq!(state.plugin_manifests.len(), 1);
        assert_eq!(state.plugin_manifests[0].id, "novelfire");

        assert_eq!(prefs.novel_font_size, 21);
        assert_eq!(prefs.novel_line_height, 185);
        assert_eq!(prefs.novel_para_spacing, 18);
        assert_eq!(prefs.novel_font_family, "serif");
        assert_eq!(prefs.novel_theme, "sepia");
        assert_eq!(prefs.novel_text_align, "center");
        assert!(prefs.novel_first_line_indent);
        assert!(prefs.novel_bionic);
        assert!(!prefs.novel_show_meta);
        assert_eq!(prefs.novel_prefs_updated_at, 2000);
        // Device-local custom font path must never be overwritten.
        assert_eq!(prefs.novel_custom_font_path, "/usr/share/fonts/MyLocal.ttf");
        assert_eq!(prefs.novel_custom_font_name, "MyLocal");

        // Round-trip export preserves Android-only fields like tts_speed.
        let exported = export_novel_reader_prefs(&prefs, state.last_reader_prefs.as_ref());
        assert!((exported.tts_speed - 1.25).abs() < 0.001);
        assert_eq!(exported.font_size_sp, 21.0);
        assert!((exported.line_height_multiplier - 1.85).abs() < 0.001);
    }
}
