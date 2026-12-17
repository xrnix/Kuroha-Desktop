//! Application persistence: series library, reading progress, categories, trackers, and debounced SQLite writes.

use gpui::Context;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[path = "sqlite_backend.rs"]
mod db;

mod arc_vec {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use std::sync::Arc;

    pub fn serialize<S: Serializer, T: Serialize>(
        vec: &Arc<Vec<T>>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        vec.as_slice().serialize(serializer)
    }

    pub fn deserialize<'de, D: Deserializer<'de>, T: Deserialize<'de>>(
        deserializer: D,
    ) -> Result<Arc<Vec<T>>, D::Error> {
        Vec::<T>::deserialize(deserializer).map(Arc::new)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SeriesStats {
    pub unread: usize,
    pub all_read: bool,
    pub progress_ratio: Option<f32>,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct LibraryEntry {
    pub source: String,
    pub origin_label: String,
    pub manga: Value,
    pub pinned: bool,
    pub added_at: i64,
    #[serde(with = "arc_vec")]
    pub chapters: Arc<Vec<Value>>,
    pub progress: Option<ReadCursor>,
    #[serde(default)]
    pub muted_groups: Vec<String>,
    #[serde(default)]
    pub groups_locked: bool,
    #[serde(default)]
    pub sync: Option<crate::sync::SyncMeta>,
    #[serde(default)]
    pub sync1: Option<crate::sync::SyncMeta>,
    #[serde(default)]
    pub marks: BTreeMap<String, bool>,
    #[serde(default)]
    pub saved_marks: BTreeSet<String>,
    #[serde(default)]
    pub shelves: Vec<i64>,
    #[serde(default)]
    pub track_links: Vec<TrackerLink>,
    #[serde(default)]
    pub per_chapter_marks: bool,
    #[serde(default)]
    pub cleared_ts: i64,
    #[serde(default)]
    pub bookmarked: bool,
    #[serde(default)]
    pub read_later: bool,
    #[serde(default)]
    pub title_override: Option<String>,
    #[serde(default)]
    pub cover_override: Option<String>,
    #[serde(default)]
    pub author_override: Option<String>,
    #[serde(default)]
    pub description_override: Option<String>,
    #[serde(default)]
    pub content_rating_override: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub struct TrackerLink {
    pub tracker: i64,
    pub remote_id: i64,
    pub media_id: i64,
    pub url: String,
    pub title: String,
    pub last_read: f32,
    pub total: i64,
    pub score: f32,
    pub status: i64,
    pub started: i64,
    pub finished: i64,
    pub private: bool,
}

pub const SHELF_FLAG_HIDDEN: i64 = 1 << 0;
pub const SHELF_FLAG_SKIP_UPDATES: i64 = 1 << 1;
pub const SHELF_FLAG_EXCLUDE_ALL: i64 = 1 << 2;
pub const SHELF_FLAG_AUTO_DOWNLOAD: i64 = 1 << 3;
pub const SHELF_FLAG_HIDE_UNREAD: i64 = 1 << 4;

#[derive(Serialize, Deserialize, Clone, PartialEq, Debug)]
pub struct ShelfCategory {
    pub name: String,
    pub order: i64,
    #[serde(default)]
    pub flags: i64,
    #[serde(default)]
    pub uid: i64,
    #[serde(default)]
    pub version: i64,
    /// Stable cross-device sync UID (matches Android's `"t:<title>"` or UUID sync key).
    #[serde(default)]
    pub sync_uid: String,
}

impl ShelfCategory {
    pub fn is_hidden_in_library(&self) -> bool {
        self.flags & SHELF_FLAG_HIDDEN != 0
    }

    pub fn skips_feed_updates(&self) -> bool {
        self.flags & SHELF_FLAG_SKIP_UPDATES != 0
    }

    pub fn excludes_from_all(&self) -> bool {
        self.flags & SHELF_FLAG_EXCLUDE_ALL != 0
    }

    pub fn auto_downloads(&self) -> bool {
        self.flags & SHELF_FLAG_AUTO_DOWNLOAD != 0
    }

    pub fn hides_unread_badge(&self) -> bool {
        self.flags & SHELF_FLAG_HIDE_UNREAD != 0
    }
}

#[derive(Serialize, Deserialize, Clone, PartialEq)]
pub struct ReadCursor {
    pub ep_url: String,
    pub ep_title: String,
    pub page: usize,
    pub pages: usize,
    pub at: i64,
    #[serde(default)]
    pub scroll: f32,
}

pub const NOVEL_SOURCE_PREFIX: &str = "NOVEL_";

impl LibraryEntry {
    pub fn is_novel(&self) -> bool {
        self.source.starts_with(NOVEL_SOURCE_PREFIX)
            || self
                .manga
                .get("_is_novel")
                .and_then(Value::as_bool)
                .unwrap_or(false)
    }

    pub fn novel_plugin_id(&self) -> Option<&str> {
        self.source.strip_prefix(NOVEL_SOURCE_PREFIX)
    }

    pub fn new(source: String, origin_label: String, manga: Value) -> Self {
        Self {
            source,
            origin_label,
            manga,
            pinned: false,
            added_at: 0,
            chapters: Arc::default(),
            progress: None,
            muted_groups: Vec::new(),
            groups_locked: false,
            sync: None,
            sync1: None,
            marks: BTreeMap::new(),
            saved_marks: BTreeSet::new(),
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
    }

    pub fn display_title(&self) -> String {
        if let Some(t) = self.title_override.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return t.to_string();
        }
        self.manga.get("title").and_then(Value::as_str).unwrap_or("").to_string()
    }

    pub fn display_cover(&self) -> String {
        if let Some(c) = self.cover_override.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return c.to_string();
        }
        self.manga.get("thumbnail_url").and_then(Value::as_str).unwrap_or("").to_string()
    }

    pub fn display_author(&self) -> String {
        if let Some(a) = self.author_override.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return a.to_string();
        }
        self.manga.get("author").and_then(Value::as_str).unwrap_or("").to_string()
    }

    pub fn display_description(&self) -> String {
        if let Some(d) = self.description_override.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            return d.to_string();
        }
        self.manga.get("description").and_then(Value::as_str).unwrap_or("").to_string()
    }

    pub fn has_overrides(&self) -> bool {
        self.title_override.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.cover_override.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.author_override.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.description_override.as_deref().is_some_and(|s| !s.trim().is_empty())
            || self.content_rating_override.as_deref().is_some_and(|s| !s.trim().is_empty())
    }

    fn is_retained(&self) -> bool {
        self.pinned
            || self.bookmarked
            || self.read_later
            || self.progress.is_some()
            || !self.marks.is_empty()
            || !self.saved_marks.is_empty()
            || crate::sync::has_unsent(self)
    }

    pub fn url(&self) -> &str {
        self.manga["url"].as_str().unwrap_or_default()
    }

    pub fn title(&self) -> &str {
        self.manga["title"].as_str().unwrap_or("Untitled")
    }

    pub fn visible(&self) -> Vec<Value> {
        filter_visible_chapters(&self.chapters, &self.hidden())
    }

    pub fn hidden(&self) -> Vec<String> {
        if self.groups_locked {
            return self.muted_groups.clone();
        }
        let active_url = self.progress.as_ref().map(|p| p.ep_url.as_str());
        initial_hidden_groups(&self.chapters, active_url)
    }

    pub fn active_chapter_idx(&self) -> Option<usize> {
        let active = self.progress.as_ref()?;
        self.visible()
            .iter()
            .position(|entry| entry["url"] == active.ep_url.as_str())
    }

    #[cfg(test)]
    pub fn progress_ratio(&self) -> Option<f32> {
        self.compute_stats(&self.visible()).progress_ratio
    }

    pub fn completion_mask(&self, list: &[Value]) -> Vec<bool> {
        list.iter()
            .map(|entry| self.marks.get(entry["url"].as_str().unwrap_or_default()) == Some(&true))
            .collect()
    }

    pub fn unread_mask(&self, list: &[Value]) -> Vec<bool> {
        let done = self.completion_mask(list);
        let top_done = done.iter().position(|flag| *flag);
        list.iter()
            .enumerate()
            .map(|(idx, entry)| {
                let key = entry["url"].as_str().unwrap_or_default();
                self.marks.get(key) == Some(&false) || top_done.is_some_and(|pos| idx < pos && !done[idx])
            })
            .collect()
    }

    #[cfg(test)]
    pub fn all_read(&self) -> bool {
        self.compute_stats(&self.visible()).all_read
    }

    pub fn unread(&self) -> usize {
        self.unread_mask(&self.visible()).into_iter().filter(|flag| *flag).count()
    }

    pub fn compute_stats(&self, list: &[Value]) -> SeriesStats {
        let lookup = |entry: &Value| self.marks.get(entry["url"].as_str().unwrap_or_default()).copied();
        let top_done = list.iter().position(|entry| lookup(entry) == Some(true));
        let (mut done_count, mut pending_count) = (0usize, 0usize);

        for (idx, entry) in list.iter().enumerate() {
            match lookup(entry) {
                Some(true) => done_count += 1,
                Some(false) => pending_count += 1,
                None if top_done.is_some_and(|pos| idx < pos) => pending_count += 1,
                None => {}
            }
        }

        let touched = self.progress.is_some() || !self.marks.is_empty();
        let all_read = touched && !list.is_empty() && done_count == list.len();
        let progress_ratio = self.progress.as_ref().filter(|_| !list.is_empty()).map(|prog| {
            let partial = match list.iter().position(|entry| entry["url"] == prog.ep_url.as_str()) {
                Some(idx) if lookup(&list[idx]) != Some(true) && prog.pages > 0 => {
                    ((prog.page + 1) as f32 / prog.pages as f32).min(1.0)
                }
                _ => 0.0,
            };
            ((done_count as f32 + partial) / list.len() as f32).min(1.0)
        });

        SeriesStats {
            unread: pending_count,
            all_read,
            progress_ratio,
        }
    }

    pub fn mark(&mut self, urls: &[String], read: bool) {
        for key in urls {
            self.marks.insert(key.clone(), read);
        }
    }

    pub fn normalize_read_marks(&mut self) {
        if self.per_chapter_marks {
            return;
        }
        self.per_chapter_marks = true;
        let Some(prog) = &self.progress else { return };

        let mut list = self.visible();
        if !list.iter().any(|entry| entry["url"] == prog.ep_url.as_str()) {
            list = self.chapters.to_vec();
        }
        let Some(cur_pos) = list.iter().position(|entry| entry["url"] == prog.ep_url.as_str()) else {
            return;
        };

        let finished_cur = prog.pages > 0 && prog.page + 1 >= prog.pages;
        for (idx, entry) in list.iter().enumerate() {
            if idx > cur_pos || (idx == cur_pos && finished_cur) {
                if let Some(key) = entry["url"].as_str().filter(|s| !s.is_empty()) {
                    self.marks.entry(key.to_string()).or_insert(true);
                }
            }
        }
    }

    pub fn max_read_chapter(&self) -> f32 {
        let mut list = self.visible();
        if self
            .progress
            .as_ref()
            .is_some_and(|p| !list.iter().any(|entry| entry["url"] == p.ep_url.as_str()))
        {
            list = (*self.chapters).clone();
        }

        let done = self.completion_mask(&list);
        let completed: Vec<&Value> = list
            .iter()
            .zip(done)
            .filter_map(|(entry, flag)| flag.then_some(entry))
            .collect();

        let highest = completed
            .iter()
            .filter_map(|entry| crate::migrate::parse_episode_num(entry))
            .fold(0.0, f64::max) as f32;

        if highest > 0.0 {
            highest
        } else if !completed.is_empty() {
            completed.len() as f32
        } else {
            self.progress
                .as_ref()
                .and_then(|p| crate::migrate::extract_ep_number(&p.ep_title))
                .unwrap_or(0.0) as f32
        }
    }

    pub fn flip_bookmark(&mut self, url: &str) {
        if !self.saved_marks.remove(url) {
            self.saved_marks.insert(url.to_string());
        }
    }

    fn sort_timestamp(&self) -> i64 {
        self.progress.as_ref().map_or(self.added_at, |p| p.at.max(self.added_at))
    }
}

pub fn scanlator(chapter: &Value) -> &str {
    chapter["scanlator"]
        .as_str()
        .filter(|name| !name.is_empty())
        .unwrap_or("Unknown")
}

pub fn group_chapter_counts(chapters: &[Value]) -> Vec<(String, usize)> {
    let mut counts: HashMap<&str, usize> = HashMap::new();
    for entry in chapters {
        *counts.entry(scanlator(entry)).or_insert(0) += 1;
    }
    let mut ordered: Vec<(String, usize)> = counts.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    ordered.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    ordered
}

pub fn initial_hidden_groups(chapters: &[Value], reading_url: Option<&str>) -> Vec<String> {
    let ordered = group_chapter_counts(chapters);
    let active_group = reading_url
        .and_then(|u| chapters.iter().find(|entry| entry["url"] == u))
        .map(scanlator);
    let Some(keep) = active_group
        .map(str::to_string)
        .or_else(|| ordered.first().map(|(grp, _)| grp.clone()))
    else {
        return Vec::new();
    };
    ordered
        .into_iter()
        .filter(|(grp, _)| grp != &keep)
        .map(|(grp, _)| grp)
        .collect()
}

pub fn filter_visible_chapters(chapters: &[Value], hidden: &[String]) -> Vec<Value> {
    if hidden.is_empty() {
        return chapters.to_vec();
    }
    chapters
        .iter()
        .filter(|entry| !hidden.iter().any(|grp| grp == scanlator(entry)))
        .cloned()
        .collect()
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum SourceEngineMode {
    #[default]
    RustOnly,
    JvmOnly,
    Both,
}

impl SourceEngineMode {
    pub fn uses_rust(self) -> bool {
        matches!(self, Self::RustOnly | Self::Both)
    }

    pub fn uses_jvm(self) -> bool {
        matches!(self, Self::JvmOnly | Self::Both)
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::RustOnly => "rust_only",
            Self::JvmOnly => "jvm_only",
            Self::Both => "both",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "jvm_only" => Self::JvmOnly,
            "both" => Self::Both,
            _ => Self::RustOnly,
        }
    }
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "snake_case")]
pub enum ReaderBg {
    #[default]
    Default,
    Black,
    Sepia,
    White,
}

impl ReaderBg {
    pub fn rgb(self) -> u32 {
        match self {
            Self::Default => crate::CLR_BG,
            Self::Black => 0x000000,
            Self::Sepia => 0xF2E7D3,
            Self::White => 0xFAFAFA,
        }
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
pub struct AppPrefs {
    #[serde(default)]
    pub source_engine: SourceEngineMode,
    #[serde(default)]
    pub rust_sources_url: String,
    #[serde(default)]
    pub enabled_rust_sources: Vec<String>,
    #[serde(default)]
    pub host_heap_mb: Option<u32>,
    #[serde(default)]
    pub scroll_vertical: bool,
    #[serde(default)]
    pub rtl_layout: bool,
    #[serde(default)]
    pub compact_rail: bool,
    #[serde(default)]
    pub auto_download: bool,
    #[serde(default)]
    pub fonts: HashMap<String, String>,
    #[serde(default)]
    pub auto_fullscreen: bool,
    #[serde(default)]
    pub chapters_oldest_first: bool,
    #[serde(default)]
    pub updates_off: bool,
    #[serde(default)]
    pub last_update_check: i64,
    #[serde(default)]
    pub dismissed_update: String,
    #[serde(default)]
    pub source_order: Vec<String>,
    #[serde(default)]
    pub download_dir: String,
    #[serde(default)]
    pub download_format: crate::downloads::ArchiveFormat,
    #[serde(default)]
    pub nsfw: NsfwFilter,
    #[serde(default)]
    pub nsfw_sources: Vec<String>,
    #[serde(default)]
    pub mixed_sources: Vec<String>,
    #[serde(default)]
    pub nsfw_categories: Vec<i64>,
    #[serde(default)]
    pub dismissed_explore: Vec<String>,
    #[serde(default)]
    pub webtoon_gaps: bool,
    #[serde(default)]
    pub hide_page_number: bool,
    #[serde(default)]
    pub invert_nav_keys: bool,
    #[serde(default)]
    pub preload_pages: Option<u8>,
    #[serde(default)]
    pub hide_progress_badges: bool,
    #[serde(default)]
    pub light_theme: bool,
    #[serde(default = "default_color_scheme")]
    pub color_scheme: String,
    #[serde(default)]
    pub auto_clear_read_downloads: bool,
    #[serde(default)]
    pub discord_rpc: bool,
    #[serde(default)]
    pub discord_app_id: String,
    #[serde(default)]
    pub discord_allow_nsfw: bool,
    #[serde(default)]
    pub surprise_nsfw: bool,
    #[serde(default = "default_true")]
    pub detect_reader_mode: bool,
    #[serde(default = "default_true")]
    pub chapter_change_toast: bool,
    #[serde(default)]
    pub download_slowdown: bool,
    #[serde(default)]
    pub incognito_nsfw: bool,
    #[serde(default)]
    pub incognito_mode: bool,
    // Reader visual settings ported from Kuroha Android
    #[serde(default)]
    pub reader_bg: ReaderBg,
    #[serde(default)]
    pub reader_dim_percent: u8,
    #[serde(default)]
    pub reader_warm_tint: bool,
    #[serde(default = "default_color_filter")]
    pub reader_color_filter: String,
    #[serde(default)]
    pub app_lock_pin_hash: String,
    // Novel reader defaults (Settings → Novels & in-reader settings modal)
    #[serde(default = "default_novel_font")]
    pub novel_font_family: String,
    #[serde(default)]
    pub novel_custom_font_path: String,
    #[serde(default)]
    pub novel_custom_font_name: String,
    #[serde(default = "default_novel_font_size")]
    pub novel_font_size: u8,
    #[serde(default = "default_novel_line_height")]
    pub novel_line_height: u8,
    #[serde(default = "default_novel_theme")]
    pub novel_theme: String,
    #[serde(default)]
    pub novel_bionic: bool,
    #[serde(default = "default_novel_bionic_strength")]
    pub novel_bionic_strength: u8,
    #[serde(default = "default_novel_para_spacing")]
    pub novel_para_spacing: u8,
    #[serde(default = "default_novel_column_width")]
    pub novel_column_width: u16,
    #[serde(default = "default_novel_text_align")]
    pub novel_text_align: String,
    #[serde(default)]
    pub novel_first_line_indent: bool,
    #[serde(default = "default_true")]
    pub novel_show_progress_bar: bool,
    #[serde(default = "default_true")]
    pub novel_show_meta: bool,
    #[serde(default)]
    pub novel_dim_chrome: bool,
    #[serde(default = "default_true")]
    pub novel_auto_mark_read: bool,
    #[serde(default = "default_true")]
    pub novel_page_card: bool,
    #[serde(default = "default_novel_text_brightness")]
    pub novel_text_brightness: u8,
    #[serde(default)]
    pub novel_prefs_updated_at: i64,
    #[serde(default)]
    pub webtoon_zoom_out: u8,
    #[serde(default = "default_scroll_speed")]
    pub webtoon_scroll_speed: u8,
    #[serde(default = "default_true")]
    pub reader_arbitrary_zoom: bool,
    #[serde(default = "default_reader_scale_mode")]
    pub reader_scale_mode: String,
    // Cross-platform Google Drive Sync (compatible with Kuroha Android schema v3)
    #[serde(default)]
    pub gdrive_client_id: String,
    #[serde(default)]
    pub gdrive_client_secret: String,
    #[serde(default)]
    pub gdrive_email: String,
    #[serde(default)]
    pub gdrive_device_id: String,
    #[serde(default)]
    pub gdrive_auto_sync_mins: u32,
    #[serde(default = "default_true")]
    pub gdrive_sync_favourites: bool,
    #[serde(default = "default_true")]
    pub gdrive_sync_history: bool,
    #[serde(default = "default_true")]
    pub gdrive_sync_categories: bool,
    #[serde(default = "default_true")]
    pub gdrive_sync_bookmarks: bool,
    #[serde(default = "default_true")]
    pub gdrive_sync_tracking: bool,
    #[serde(default = "default_true")]
    pub gdrive_sync_sources: bool,
    #[serde(default)]
    pub gdrive_last_sync: i64,
    #[serde(default)]
    pub gdrive_last_upload_hash: String,
    #[serde(default)]
    pub gdrive_merged_md5s: HashMap<String, String>,
    #[serde(default)]
    pub gdrive_tombstones: Vec<crate::data::gdrive_sync::RTombstone>,
}

fn default_true() -> bool {
    true
}

fn default_color_scheme() -> String {
    "basalt".into()
}

fn default_color_filter() -> String {
    "none".into()
}

fn default_reader_scale_mode() -> String {
    "fit_screen".into()
}

fn default_novel_font() -> String {
    "serif".into()
}

fn default_novel_font_size() -> u8 {
    18
}

fn default_novel_line_height() -> u8 {
    165
}

fn default_novel_theme() -> String {
    "app".into()
}

fn default_novel_bionic_strength() -> u8 {
    45
}

fn default_novel_para_spacing() -> u8 {
    16
}

fn default_novel_column_width() -> u16 {
    700
}

fn default_novel_text_align() -> String {
    "left".into()
}

fn default_novel_text_brightness() -> u8 {
    100
}

/// Salted SHA-256 hash for optional Privacy App Lock PIN.
pub fn hash_app_pin(pin: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    h.update(b"kuroha-pin-v1:");
    h.update(pin.as_bytes());
    let bytes = h.finalize();
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn default_scroll_speed() -> u8 {
    100
}

#[derive(Clone, Copy, PartialEq)]
pub enum ContentArea {
    LibraryView,
    Updates,
    ReadingLog,
    Downloaded,
    Sources,
    Extensions,
    Explore,
}

#[derive(Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct NsfwFilter {
    pub all: bool,
    pub mixed: bool,
    pub library: bool,
    pub updates: bool,
    pub history: bool,
    pub downloaded: bool,
    pub sources: bool,
    pub extensions: bool,
    pub explore: bool,
}

impl Default for NsfwFilter {
    fn default() -> Self {
        Self {
            all: false,
            mixed: true,
            library: false,
            updates: false,
            history: false,
            downloaded: false,
            sources: false,
            extensions: false,
            explore: false,
        }
    }
}

impl NsfwFilter {
    pub fn get(&self, area: ContentArea) -> bool {
        self.all
            || match area {
                ContentArea::LibraryView => self.library,
                ContentArea::Updates => self.updates,
                ContentArea::ReadingLog => self.history,
                ContentArea::Downloaded => self.downloaded,
                ContentArea::Sources => self.sources,
                ContentArea::Extensions => self.extensions,
                ContentArea::Explore => self.explore,
            }
    }
}

#[derive(Serialize, Deserialize, Default, Clone)]
struct Data {
    #[serde(default)]
    series: Vec<LibraryEntry>,
    #[serde(default)]
    languages: HashMap<String, Vec<String>>,
    #[serde(default)]
    sites: HashMap<String, Vec<String>>,
    #[serde(default)]
    ui_scale: Option<f32>,
    #[serde(default)]
    active_solver_url: String,
    #[serde(default)]
    page_cache_limit_mb: Option<u32>,
    #[serde(flatten)]
    prefs: AppPrefs,
    #[serde(default)]
    sync: crate::sync::SyncAccount,
    #[serde(default)]
    repos: Vec<crate::extensions::ExtRepo>,
    #[serde(default)]
    shelves: Vec<ShelfCategory>,
    #[serde(default)]
    shelves_dirty: bool,
    #[serde(default)]
    deleted_categories: Vec<String>,
    #[serde(default)]
    trackers: BTreeMap<i64, crate::track::AuthToken>,
}

#[derive(Clone)]
pub enum SyncState {
    Idle,
    Syncing,
    Done(i64),
    Failed(String),
}

#[derive(Clone)]
pub struct GDriveSyncInput {
    pub client_id: String,
    pub client_secret: String,
    pub device_id: String,
    pub flags: crate::data::gdrive_sync::GDriveContentFlags,
    pub merged_md5s: HashMap<String, String>,
    pub last_upload_hash: String,
    pub entries: HashMap<String, LibraryEntry>,
    pub categories: Vec<ShelfCategory>,
    pub enabled_sources: Vec<String>,
    pub tombstones: Vec<crate::data::gdrive_sync::RTombstone>,
    pub source_catalog: Vec<crate::data::gdrive_sync::SourceCatalogEntry>,
    pub prefer_rust: bool,
    pub force_full_merge: bool,
    pub prefs: AppPrefs,
    pub data_dir: PathBuf,
}

pub struct LibraryStore {
    path: PathBuf,
    db: Arc<Mutex<db::SqliteStore>>,
    undo_epoch: u64,
    data: Data,
    flush_running: bool,
    has_pending_writes: bool,
    pub sync_status: SyncState,
    pub gdrive_status: SyncState,
    pub gdrive_note: String,
    gdrive_dirty_seq: u64,
    gdrive_synced_seq: u64,
    gdrive_in_flight_seq: u64,
    pub track_error: Option<String>,
    pub update: Option<crate::update::ReleaseInfo>,
    pub update_note: &'static str,
    undo_stack: Vec<UndoRecord>,
    source_catalog: Vec<crate::data::gdrive_sync::SourceCatalogEntry>,
}

pub fn epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

impl LibraryStore {
    fn import_legacy_json(src: &Path, db_file: &Path, handle: &mut db::SqliteStore, archive: bool) -> Option<Data> {
        let bytes = std::fs::read(src).ok()?;
        let mut parsed = serde_json::from_slice::<Data>(&bytes)
            .map_err(|err| eprintln!("{}: {err}", src.display()))
            .ok()?;

        for entry in &mut parsed.series {
            entry.normalize_read_marks();
        }

        let staging = db_file.with_extension("db.new");
        let _ = std::fs::remove_file(&staging);
        if let Err(err) = db::SqliteStore::new(staging.clone()).save(parsed.clone()) {
            eprintln!("{}: {err}", staging.display());
            return Some(parsed);
        }
        if std::fs::rename(&staging, db_file).is_err() {
            return Some(parsed);
        }

        match handle.load() {
            Ok(Some(reloaded)) => {
                if archive {
                    let _ = std::fs::rename(src, src.with_extension("json.migrated-bak"));
                }
                Some(reloaded)
            }
            _ => Some(parsed),
        }
    }

    fn load_from_backup(db_file: &Path, handle: &mut db::SqliteStore) -> Option<Data> {
        let bak_file = db_file.with_extension("db.bak");
        std::fs::copy(&bak_file, db_file).ok()?;
        *handle = db::SqliteStore::new(db_file.to_path_buf());
        match handle.load() {
            Ok(Some(restored)) => {
                eprintln!("{} restored from {}", db_file.display(), bak_file.display());
                Some(restored)
            }
            _ => {
                *handle = db::SqliteStore::new(db_file.to_path_buf());
                let _ = std::fs::remove_file(db_file);
                None
            }
        }
    }

    fn recover_data(json_file: &Path, db_file: &Path, handle: &mut db::SqliteStore) -> Data {
        Self::import_legacy_json(json_file, db_file, handle, true)
            .or_else(|| Self::load_from_backup(db_file, handle))
            .or_else(|| Self::import_legacy_json(&json_file.with_extension("json.migrated-bak"), db_file, handle, false))
            .unwrap_or_default()
    }

    fn quarantine_corrupt_db(db_file: &Path) {
        for (from_ext, to_ext) in [("db", "db.broken"), ("db-wal", "db.broken-wal"), ("db-shm", "db.broken-shm")] {
            let target = db_file.with_extension(to_ext);
            let _ = std::fs::remove_file(&target);
            let _ = std::fs::rename(db_file.with_extension(from_ext), target);
        }
    }

    fn snapshot_backup(db_file: &Path) {
        let from = db_file.to_path_buf();
        let to = db_file.with_extension("db.bak");
        let work = move || {
            if let Err(err) = db::backup(&from, &to) {
                eprintln!("backup {}: {err}", to.display());
            }
        };
        if cfg!(test) {
            work();
        } else {
            std::thread::spawn(work);
        }
    }

    pub fn load(path: PathBuf) -> Self {
        let db_file = path.with_extension("db");
        let mut handle = db::SqliteStore::new(db_file.clone());
        let mut data: Data = match handle.load() {
            Ok(Some(found)) => found,
            Ok(None) => Self::recover_data(&path, &db_file, &mut handle),
            Err(err) => {
                eprintln!("{}: {err}", db_file.display());
                handle = db::SqliteStore::new(db_file.clone());
                Self::quarantine_corrupt_db(&db_file);
                Self::recover_data(&path, &db_file, &mut handle)
            }
        };
        if db_file.exists() {
            Self::snapshot_backup(&db_file);
        }
        for entry in &mut data.series {
            entry.normalize_read_marks();
        }
        let repaired_novels = Self::repair_corrupted_novel_sources(&mut data.series);
        if repaired_novels {
            let _ = handle.save(data.clone());
        }
        let gdrive_last_sync = data.prefs.gdrive_last_sync;
        Self {
            path,
            db: Arc::new(Mutex::new(handle)),
            undo_epoch: 0,
            data,
            flush_running: false,
            has_pending_writes: false,
            sync_status: SyncState::Idle,
            gdrive_status: if gdrive_last_sync > 0 {
                SyncState::Done(gdrive_last_sync)
            } else {
                SyncState::Idle
            },
            gdrive_note: String::new(),
            gdrive_dirty_seq: 0,
            gdrive_synced_seq: 0,
            gdrive_in_flight_seq: 0,
            track_error: None,
            update: None,
            update_note: "",
            undo_stack: Vec::new(),
            source_catalog: Vec::new(),
        }
    }

    pub fn get(&self, source: &str, url: &str) -> Option<&LibraryEntry> {
        self.data.series.iter().find(|item| item.source == source && item.url() == url)
    }

    pub fn hides(&self, area: ContentArea, source: &str) -> bool {
        let prefs = &self.data.prefs;
        prefs.nsfw.get(area)
            && (prefs.nsfw_sources.iter().any(|id| id == source)
                || (prefs.nsfw.mixed && prefs.mixed_sources.iter().any(|id| id == source)))
    }

    pub fn is_entry_hidden(&self, area: ContentArea, series: &LibraryEntry) -> bool {
        let prefs = &self.data.prefs;
        self.hides(area, &series.source)
            || (prefs.nsfw.get(area) && series.shelves.iter().any(|cat| prefs.nsfw_categories.contains(cat)))
    }

    pub fn is_category_hidden(&self, order: i64) -> bool {
        let prefs = &self.data.prefs;
        prefs.nsfw.get(ContentArea::LibraryView) && prefs.nsfw_categories.contains(&order)
    }

    pub fn library(&self) -> Vec<&LibraryEntry> {
        let mut list: Vec<_> = self.data.series.iter().filter(|item| item.pinned).collect();
        list.sort_by_key(|item| -item.sort_timestamp());
        list
    }

    pub fn history(&self) -> Vec<&LibraryEntry> {
        let mut list: Vec<_> = self.data.series.iter().filter(|item| item.progress.is_some()).collect();
        list.sort_by_key(|item| -item.progress.as_ref().map_or(0, |p| p.at));
        list
    }

    pub fn update<T>(
        &mut self,
        source: &str,
        origin_label: &str,
        manga: &Value,
        cx: &mut Context<Self>,
        f: impl FnOnce(&mut LibraryEntry) -> T,
    ) -> T {
        let key_url = manga["url"].as_str().unwrap_or_default();
        let pos = self
            .data
            .series
            .iter()
            .position(|item| item.source == source && item.url() == key_url)
            .unwrap_or_else(|| {
                self.data.series.push(LibraryEntry::new(source.into(), origin_label.into(), manga.clone()));
                self.data.series.len() - 1
            });

        let before_num = self.data.series[pos].max_read_chapter();
        let before_prog = self.data.series[pos].progress.clone();
        let res = f(&mut self.data.series[pos]);
        let after_num = self.data.series[pos].max_read_chapter();
        let after_prog = self.data.series[pos].progress.clone();

        if after_num > before_num {
            let ts = epoch_ms();
            let entry = &mut self.data.series[pos];
            let changed_tracks: Vec<usize> = (0..entry.track_links.len())
                .filter(|&i| crate::track::advance(&mut entry.track_links[i], after_num, ts))
                .collect();
            if !changed_tracks.is_empty() {
                let series_key = (entry.source.clone(), entry.url().to_string());
                for i in changed_tracks {
                    let tr = self.data.series[pos].track_links[i].clone();
                    self.sync_remote_track(series_key.clone(), tr, cx);
                }
            }
        }

        if after_prog.is_some() && after_prog != before_prog {
            self.undo_stack.clear();
            self.undo_stack.shrink_to_fit();
        }

        self.data.series.retain(LibraryEntry::is_retained);
        self.queue_flush(cx);
        cx.notify();
        res
    }

    pub fn dir(&self) -> PathBuf {
        self.path.parent().map(Path::to_path_buf).unwrap_or_default()
    }

    pub fn entries(&self) -> &[LibraryEntry] {
        &self.data.series
    }

    fn record_tombstone(&mut self, table: &str, key: String, v: i64) {
        if self.data.prefs.gdrive_email.is_empty() {
            return;
        }
        let cutoff = v.saturating_sub(crate::data::gdrive_sync::TOMBSTONE_TTL_MS);
        self.data.prefs.gdrive_tombstones.retain(|t| {
            t.v >= cutoff && !(t.table == table && t.key == key)
        });
        self.data.prefs.gdrive_tombstones.push(crate::data::gdrive_sync::RTombstone {
            table: table.to_string(),
            key,
            v,
        });
    }

    pub fn update_source_catalog(
        &mut self,
        entries: Vec<crate::data::gdrive_sync::SourceCatalogEntry>,
        cx: &mut Context<Self>,
    ) -> bool {
        if entries.is_empty() {
            return false;
        }
        self.source_catalog = entries;
        let prefer_rust = self.data.prefs.source_engine.uses_rust();
        let mapper = crate::data::gdrive_sync::SourceMapper::new(&self.source_catalog, prefer_rust);
        let mut changed = false;
        let mut enabled_added = false;
        for s in &mut self.data.series {
            let is_numeric = !s.source.is_empty() && s.source.bytes().all(|b| b.is_ascii_digit());
            let stale_rust = s.source.starts_with("rs:") && !mapper.contains_id(&s.source);
            let needs_remap = s.source.starts_with("MIHON_")
                || stale_rust
                || (prefer_rust && is_numeric)
                || (s.source != "local" && !s.source.starts_with("rs:") && !is_numeric);
            if needs_remap {
                let url = s.url().to_string();
                let public_url = s
                    .manga
                    .get("_gd_public_url")
                    .or_else(|| s.manga.get("publicUrl"))
                    .or_else(|| s.manga.get("public_url"))
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let (mapped_id, mapped_label) = mapper.to_desktop_source(&s.source, &url, public_url);
                if !mapped_id.is_empty() && mapped_id != s.source {
                    s.source = mapped_id;
                    if !mapped_label.is_empty() {
                        s.origin_label = mapped_label;
                    }
                    changed = true;
                }
            }
            if let Some(obj) = s.manga.as_object_mut() {
                let missing_camel = obj
                    .get("thumbnailUrl")
                    .and_then(|v| v.as_str())
                    .is_none_or(str::is_empty);
                if missing_camel {
                    if let Some(snake) = obj
                        .get("thumbnail_url")
                        .and_then(|v| v.as_str())
                        .filter(|v| !v.is_empty())
                        .map(str::to_string)
                    {
                        obj.insert("thumbnailUrl".into(), serde_json::json!(snake));
                        changed = true;
                    }
                }
            }
            if let Some(rest) = s.source.strip_prefix("rs:") {
                let brand = rest.split("::").next().unwrap_or(rest).trim();
                if !brand.is_empty() && !self.data.prefs.enabled_rust_sources.iter().any(|b| b == brand) {
                    self.data.prefs.enabled_rust_sources.push(brand.to_string());
                    enabled_added = true;
                    changed = true;
                }
            }
        }
        // Deduplicate any rows that now share the same (source, normalized url) after remapping.
        let mut dedup: Vec<LibraryEntry> = Vec::with_capacity(self.data.series.len());
        let mut idx_by_key: HashMap<(String, String), usize> = HashMap::new();
        let orig_len = self.data.series.len();
        for s in self.data.series.drain(..) {
            let key = (s.source.clone(), s.url().trim_end_matches('/').to_ascii_lowercase());
            if let Some(&pos) = idx_by_key.get(&key) {
                let dst = &mut dedup[pos];
                dst.pinned |= s.pinned;
                dst.added_at = dst.added_at.min(s.added_at);
                for sh in s.shelves {
                    if !dst.shelves.contains(&sh) {
                        dst.shelves.push(sh);
                    }
                }
                let dst_at = dst.progress.as_ref().map_or(0, |p| p.at);
                let src_at = s.progress.as_ref().map_or(0, |p| p.at);
                if src_at > dst_at {
                    dst.progress = s.progress;
                }
                for (k, v) in s.marks {
                    dst.marks.entry(k).or_insert(v);
                }
                changed = true;
            } else {
                idx_by_key.insert(key, dedup.len());
                dedup.push(s);
            }
        }
        self.data.series = dedup;
        if self.data.series.len() != orig_len {
            changed = true;
        }
        if changed {
            self.queue_flush(cx);
            cx.notify();
        }
        enabled_added
    }

    pub fn mutate_entries<T>(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Vec<LibraryEntry>) -> T) -> T {
        let track_tombstones = !self.data.prefs.gdrive_email.is_empty();
        let before_pinned: HashMap<(String, String), (Vec<i64>, Option<i64>)> = if track_tombstones {
            self.data
                .series
                .iter()
                .filter(|e| e.pinned)
                .map(|e| {
                    let gd_id = e.manga.get("_gd_id").and_then(|v| v.as_i64()).filter(|&id| id != 0);
                    ((e.source.clone(), e.url().to_string()), (e.shelves.clone(), gd_id))
                })
                .collect()
        } else {
            HashMap::new()
        };
        let shelf_uids: HashMap<i64, String> = if track_tombstones {
            self.data
                .shelves
                .iter()
                .map(|c| (c.order, crate::data::gdrive_sync::category_uid_for(c)))
                .collect()
        } else {
            HashMap::new()
        };

        let res = f(&mut self.data.series);
        self.data.series.retain(LibraryEntry::is_retained);

        if track_tombstones && !before_pinned.is_empty() {
            let ts = epoch_ms();
            let after_pinned: HashMap<(String, String), Vec<i64>> = self
                .data
                .series
                .iter()
                .filter(|e| e.pinned)
                .map(|e| ((e.source.clone(), e.url().to_string()), e.shelves.clone()))
                .collect();
            for ((src, url), (old_shelves, gd_id)) in before_pinned {
                let mid = gd_id.unwrap_or_else(|| crate::data::gdrive_sync::stable_manga_id(&src, &url));
                match after_pinned.get(&(src, url)) {
                    None => {
                        if old_shelves.is_empty() {
                            self.record_tombstone("favourites", format!("{mid}:cat_default"), ts);
                        } else {
                            for ord in old_shelves {
                                if let Some(uid) = shelf_uids.get(&ord) {
                                    self.record_tombstone("favourites", format!("{mid}:{uid}"), ts);
                                }
                            }
                        }
                    }
                    Some(new_shelves) => {
                        for ord in old_shelves {
                            if !new_shelves.contains(&ord) {
                                if let Some(uid) = shelf_uids.get(&ord) {
                                    self.record_tombstone("favourites", format!("{mid}:{uid}"), ts);
                                }
                            }
                        }
                    }
                }
            }
        }

        self.gdrive_dirty_seq = self.gdrive_dirty_seq.wrapping_add(1);
        self.queue_flush(cx);
        cx.notify();
        res
    }

    pub fn undo_records(&self) -> &[UndoRecord] {
        &self.undo_stack
    }

    pub fn drop_history_entry(&mut self, source: &str, url: &str, cx: &mut Context<Self>) {
        let ts = epoch_ms();
        let gd_id = self
            .get(source, url)
            .and_then(|e| e.manga.get("_gd_id").and_then(|v| v.as_i64()))
            .filter(|&id| id != 0);
        if let Some(item) = self.mutate_entries(cx, |list| wipe_series_cursor(list, source, url, ts)) {
            let mid = gd_id.unwrap_or_else(|| crate::data::gdrive_sync::stable_manga_id(source, url));
            self.record_tombstone("history", mid.to_string(), ts);
            self.undo_stack.push(item);
            self.arm_undo_expiry(cx);
        }
    }

    pub fn purge_history(&mut self, cx: &mut Context<Self>) {
        let ts = epoch_ms();
        let gd_ids: HashMap<(String, String), i64> = self
            .data
            .series
            .iter()
            .filter_map(|e| {
                let id = e.manga.get("_gd_id").and_then(|v| v.as_i64()).filter(|&id| id != 0)?;
                Some(((e.source.clone(), e.url().to_string()), id))
            })
            .collect();
        let cleared = self.mutate_entries(cx, |list| wipe_all_cursors(list, ts));
        if !cleared.is_empty() {
            for rec in &cleared {
                let mid = match rec {
                    UndoRecord::ReadCursor { source, url, .. } => gd_ids
                        .get(&(source.clone(), url.clone()))
                        .copied()
                        .unwrap_or_else(|| crate::data::gdrive_sync::stable_manga_id(source, url)),
                    UndoRecord::Dropped(b) => b
                        .manga
                        .get("_gd_id")
                        .and_then(|v| v.as_i64())
                        .filter(|&id| id != 0)
                        .unwrap_or_else(|| crate::data::gdrive_sync::stable_manga_id(&b.source, b.url())),
                };
                self.record_tombstone("history", mid.to_string(), ts);
            }
            self.undo_stack.extend(cleared);
            self.arm_undo_expiry(cx);
        }
    }

    pub fn restore_history(&mut self, cx: &mut Context<Self>) {
        if self.undo_stack.is_empty() {
            return;
        }
        let saved = std::mem::take(&mut self.undo_stack);
        self.mutate_entries(cx, |list| restore_wiped_cursors(list, saved));
    }

    pub fn clear_undo_stack(&mut self, cx: &mut Context<Self>) {
        if !self.undo_stack.is_empty() {
            self.undo_stack.clear();
            self.undo_stack.shrink_to_fit();
            cx.notify();
        }
    }

    fn arm_undo_expiry(&mut self, cx: &mut Context<Self>) {
        self.undo_epoch = self.undo_epoch.wrapping_add(1);
        let epoch = self.undo_epoch;
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_secs(8)).await;
            let _ = weak.update(cx, |st, cx| {
                if st.undo_epoch == epoch {
                    st.clear_undo_stack(cx);
                }
            });
        })
        .detach();
    }

    pub fn sync_account(&self) -> &crate::sync::SyncAccount {
        &self.data.sync
    }

    pub fn save_sync_acct(&mut self, host: &str, key: &str, cx: &mut Context<Self>) {
        let trimmed_host = host.trim().trim_end_matches('/');
        let trimmed_key = key.trim();
        if self.data.sync.host == trimmed_host && self.data.sync.key == trimmed_key {
            return;
        }
        self.data.sync.host = trimmed_host.into();
        self.data.sync.key = trimmed_key.into();
        self.data.sync.cursor = 0;
        self.data.sync.legacy_etag.clear();
        self.mutate_entries(cx, |list| {
            for item in list {
                item.sync = None;
                item.sync1 = None;
            }
        });
    }

    pub fn update_legacy_etag(&mut self, etag: String, cx: &mut Context<Self>) {
        self.data.sync.legacy_etag = etag;
        self.queue_flush(cx);
    }

    pub fn update_sync_seq(&mut self, cursor: i64, cx: &mut Context<Self>) {
        self.data.sync.cursor = cursor;
        self.queue_flush(cx);
    }

    pub fn begin_sync(&mut self, cx: &mut Context<Self>) -> Option<crate::sync::SyncAccount> {
        let sync = &mut self.data.sync;
        if matches!(self.sync_status, SyncState::Syncing) || sync.host.is_empty() || sync.key.is_empty() {
            return None;
        }
        if sync.client_id.is_empty() {
            sync.client_id = format!("kuroha-{:x}-{:x}", epoch_ms(), std::process::id());
        }
        self.sync_status = SyncState::Syncing;
        cx.notify();
        Some(self.data.sync.clone())
    }

    pub fn end_sync(&mut self, result: Result<usize, String>, cx: &mut Context<Self>) {
        self.sync_status = match result {
            Ok(_) => SyncState::Done(epoch_ms()),
            Err(err) => SyncState::Failed(err),
        };
        cx.notify();
    }

    pub fn ui_scale(&self) -> f32 {
        self.data.ui_scale.unwrap_or(1.0)
    }

    pub fn set_ui_scale(&mut self, z: f32, cx: &mut Context<Self>) {
        self.data.ui_scale = Some(z);
        self.queue_flush(cx);
    }

    pub fn repos(&self) -> &[crate::extensions::ExtRepo] {
        &self.data.repos
    }

    pub fn register_repo(&mut self, repo: crate::extensions::ExtRepo, cx: &mut Context<Self>) {
        self.data.repos.retain(|r| r.url != repo.url);
        self.data.repos.push(repo);
        self.queue_flush(cx);
    }

    pub fn unregister_repo(&mut self, url: &str, cx: &mut Context<Self>) {
        self.data.repos.retain(|r| r.url != url);
        self.queue_flush(cx);
    }

    pub fn shelves(&self) -> Vec<ShelfCategory> {
        let mut list = self.data.shelves.clone();
        list.sort_by_key(|cat| cat.order);
        list
    }

    pub fn create_shelf(&mut self, name: &str, cx: &mut Context<Self>) {
        self.create_shelf_with_flags(name, 0, cx);
    }

    pub fn create_shelf_with_flags(&mut self, name: &str, flags: i64, cx: &mut Context<Self>) {
        let label = name.trim();
        if label.is_empty() || self.data.shelves.iter().any(|c| c.name.eq_ignore_ascii_case(label)) {
            return;
        }
        let next_pos = self.data.shelves.iter().map(|c| c.order).max().map_or(1, |n| n + 1);
        let id = (epoch_ms() ^ ((std::process::id() as i64) << 20)).abs();
        self.data.shelves.push(ShelfCategory {
            name: label.into(),
            order: next_pos,
            flags,
            uid: id,
            version: epoch_ms().max(1),
            sync_uid: format!("t:{label}"),
        });
        self.data.shelves_dirty = true;
            self.gdrive_dirty_seq = self.gdrive_dirty_seq.wrapping_add(1);
        self.queue_flush(cx);
        cx.notify();
    }

    pub fn set_shelf_flags(&mut self, order: i64, flags: i64, cx: &mut Context<Self>) {
        if let Some(cat) = self.data.shelves.iter_mut().find(|c| c.order == order) {
            cat.flags = flags;
            self.data.shelves_dirty = true;
            self.gdrive_dirty_seq = self.gdrive_dirty_seq.wrapping_add(1);
            self.queue_flush(cx);
            cx.notify();
        }
    }

    pub fn entry_skips_feed_updates(&self, entry: &LibraryEntry) -> bool {
        if entry.shelves.is_empty() {
            return false;
        }
        let matching: Vec<&ShelfCategory> = self
            .data
            .shelves
            .iter()
            .filter(|c| entry.shelves.contains(&c.order))
            .collect();
        !matching.is_empty() && matching.iter().all(|c| c.skips_feed_updates())
    }

    pub fn detach_shelf(&mut self, order: i64, cx: &mut Context<Self>) {
        self.delete_shelf(order);
        self.queue_flush(cx);
        cx.notify();
    }

    pub fn rename_shelf(&mut self, order: i64, name: &str, cx: &mut Context<Self>) {
        let label = name.trim();
        if label.is_empty()
            || self
                .data
                .shelves
                .iter()
                .any(|c| c.order != order && c.name.eq_ignore_ascii_case(label))
        {
            return;
        }
        if let Some(cat) = self.data.shelves.iter_mut().find(|c| c.order == order) {
            cat.name = label.into();
            self.data.shelves_dirty = true;
            self.gdrive_dirty_seq = self.gdrive_dirty_seq.wrapping_add(1);
            self.queue_flush(cx);
            cx.notify();
        }
    }

    pub fn toggle_series_shelf(
        &mut self,
        source: &str,
        url: &str,
        order: i64,
        cx: &mut Context<Self>,
    ) {
        if let Some(entry) = self
            .data
            .series
            .iter_mut()
            .find(|s| s.source == source && s.url() == url)
        {
            if let Some(pos) = entry.shelves.iter().position(|o| *o == order) {
                entry.shelves.remove(pos);
            } else {
                entry.shelves.push(order);
            }
            self.data.shelves_dirty = true;
            self.gdrive_dirty_seq = self.gdrive_dirty_seq.wrapping_add(1);
            self.queue_flush(cx);
            cx.notify();
        }
    }

    fn delete_shelf(&mut self, order: i64) {
        if let Some(found) = self.data.shelves.iter().find(|c| c.order == order).cloned() {
            self.data.deleted_categories.push(found.name.to_lowercase());
            let uid = crate::data::gdrive_sync::category_uid_for(&found);
            let ts = epoch_ms();
            self.record_tombstone("favourite_categories", uid, ts);
        }
        self.data.shelves.retain(|c| c.order != order);
        for item in &mut self.data.series {
            item.shelves.retain(|o| *o != order);
        }
        self.data.prefs.nsfw_categories.retain(|o| *o != order);
        self.data.shelves_dirty = true;
            self.gdrive_dirty_seq = self.gdrive_dirty_seq.wrapping_add(1);
    }

    fn reassign_category_order(&mut self, idx: usize, new_order: i64) {
        let prev = self.data.shelves[idx].order;
        self.data.shelves[idx].order = new_order;
        for item in &mut self.data.series {
            for slot in item.shelves.iter_mut().filter(|o| **o == prev) {
                *slot = new_order;
            }
        }
        self.data.shelves_dirty = true;
            self.gdrive_dirty_seq = self.gdrive_dirty_seq.wrapping_add(1);
    }

    pub(crate) fn shelves_dirty(&self) -> bool {
        self.data.shelves_dirty
    }

    pub(crate) fn apply_remote_shelves(&mut self, incoming: Vec<ShelfCategory>, pushed: bool) {
        for cat in incoming {
            if self.data.deleted_categories.contains(&cat.name.to_lowercase()) {
                continue;
            }
            if let Some(conflict) = self
                .data
                .shelves
                .iter()
                .position(|c| c.order == cat.order && !c.name.eq_ignore_ascii_case(&cat.name))
            {
                let free_order = self
                    .data
                    .shelves
                    .iter()
                    .map(|c| c.order)
                    .max()
                    .unwrap_or(0)
                    .max(cat.order)
                    + 1;
                self.reassign_category_order(conflict, free_order);
            }
            match self.data.shelves.iter_mut().find(|c| c.name.eq_ignore_ascii_case(&cat.name)) {
                Some(cur) if cur.order != cat.order => {
                    let old_order = cur.order;
                    *cur = cat.clone();
                    for item in &mut self.data.series {
                        for slot in item.shelves.iter_mut().filter(|o| **o == old_order) {
                            *slot = cat.order;
                        }
                    }
                }
                Some(cur) => *cur = cat,
                None => self.data.shelves.push(cat),
            }
        }
        if pushed {
            self.data.shelves_dirty = false;
        }
    }

    pub(crate) fn merge_shelves(&mut self, shelves: Vec<ShelfCategory>) {
        if !shelves.is_empty() {
            self.apply_remote_shelves(shelves, false);
            self.data.shelves_dirty = true;
            self.gdrive_dirty_seq = self.gdrive_dirty_seq.wrapping_add(1);
        }
    }

    pub fn login(&self, tracker: i64) -> Option<&crate::track::AuthToken> {
        self.data.trackers.get(&tracker)
    }

    pub fn store_tracker_login(&mut self, tracker: i64, login: Option<crate::track::AuthToken>, cx: &mut Context<Self>) {
        match login {
            Some(creds) => self.data.trackers.insert(tracker, creds),
            None => self.data.trackers.remove(&tracker),
        };
        self.queue_flush(cx);
        cx.notify();
    }

    pub fn sync_remote_track(&mut self, key: (String, String), mut track: TrackerLink, cx: &mut Context<Self>) {
        let Some(mut creds) = self.login(track.tracker).cloned() else {
            return;
        };
        self.upsert_track(&key, track.clone(), cx);
        cx.spawn(async move |weak, cx| {
            let service_id = track.tracker;
            let res = cx
                .background_executor()
                .spawn(async move {
                    let refreshed = crate::track::refresh(service_id, &mut creds)?;
                    crate::track::push(&creds, &mut track)?;
                    Ok::<_, String>((track, refreshed.then_some(creds)))
                })
                .await;

            let _ = weak.update(cx, |st, cx| match res {
                Ok((updated, maybe_creds)) => {
                    if let Some(new_creds) = maybe_creds {
                        st.store_tracker_login(service_id, Some(new_creds), cx);
                    }
                    st.upsert_track(&key, updated, cx);
                    st.track_error = None;
                }
                Err(err) => {
                    let msg = format!("{}: {err}", crate::track::service_label(service_id));
                    eprintln!("{msg}");
                    st.track_error = Some(msg);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn upsert_track(&mut self, key: &(String, String), track: TrackerLink, cx: &mut Context<Self>) {
        self.mutate_entries(cx, |list| {
            if let Some(entry) = list.iter_mut().find(|s| s.source == key.0 && s.url() == key.1) {
                entry.track_links.retain(|t| t.tracker != track.tracker);
                if track.media_id != 0 {
                    entry.track_links.push(track);
                }
            }
        });
    }

    pub fn prefs(&self) -> &AppPrefs {
        &self.data.prefs
    }

    pub fn data_dir(&self) -> PathBuf {
        self.path
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| PathBuf::from("."))
    }

    pub fn reading_stats(&self) -> (usize, usize, usize, usize) {
        let library_count = self.data.series.iter().filter(|s| s.pinned).count();
        let chapters_read: usize = self
            .data
            .series
            .iter()
            .map(|s| s.marks.values().filter(|&&done| done).count())
            .sum();
        let history_count = self
            .data
            .series
            .iter()
            .filter(|s| s.progress.is_some())
            .count();
        let shelves_count = self.data.shelves.len();
        (library_count, chapters_read, history_count, shelves_count)
    }

    pub fn gdrive_dirty_seq(&self) -> u64 {
        self.gdrive_dirty_seq
    }

    pub fn has_unsynced_gdrive_changes(&self) -> bool {
        self.gdrive_dirty_seq > self.gdrive_synced_seq
    }

    pub fn mark_gdrive_dirty(&mut self) {
        self.gdrive_dirty_seq = self.gdrive_dirty_seq.wrapping_add(1);
    }

    pub fn prepare_gdrive_sync(
        &mut self,
        force_full_merge: bool,
        cx: &mut Context<Self>,
    ) -> Option<GDriveSyncInput> {
        if matches!(self.gdrive_status, SyncState::Syncing) {
            return None;
        }
        if self.data.prefs.gdrive_device_id.is_empty() {
            self.data.prefs.gdrive_device_id =
                format!("desktop-{:x}-{:x}", epoch_ms(), std::process::id());
        }
        let cid = self.data.prefs.gdrive_client_id.clone();
        let csec = self.data.prefs.gdrive_client_secret.clone();
        let dev = self.data.prefs.gdrive_device_id.clone();
        let flags = crate::data::gdrive_sync::GDriveContentFlags {
            favourites: self.data.prefs.gdrive_sync_favourites,
            history: self.data.prefs.gdrive_sync_history,
            categories: self.data.prefs.gdrive_sync_categories,
            bookmarks: self.data.prefs.gdrive_sync_bookmarks,
            tracking: self.data.prefs.gdrive_sync_tracking,
            sources: self.data.prefs.gdrive_sync_sources,
        };
        let md5s = self.data.prefs.gdrive_merged_md5s.clone();
        let last_upload_hash = self.data.prefs.gdrive_last_upload_hash.clone();
        let mut entry_map = HashMap::with_capacity(self.data.series.len());
        for s in &self.data.series {
            entry_map.insert(format!("{}::{}", s.source, s.url()), s.clone());
        }
        let cats = self.data.shelves.clone();
        let enabled_sources = self.data.prefs.enabled_rust_sources.clone();
        let tombstones = self.data.prefs.gdrive_tombstones.clone();
        let source_catalog = self.source_catalog.clone();
        let prefer_rust = self.data.prefs.source_engine.uses_rust();
        let prefs_snapshot = self.data.prefs.clone();
        let dir = self.data_dir();
        self.gdrive_in_flight_seq = self.gdrive_dirty_seq;
        self.gdrive_status = SyncState::Syncing;
        self.gdrive_note.clear();
        cx.notify();
        Some(GDriveSyncInput {
            client_id: cid,
            client_secret: csec,
            device_id: dev,
            flags,
            merged_md5s: md5s,
            last_upload_hash,
            entries: entry_map,
            categories: cats,
            enabled_sources,
            tombstones,
            source_catalog,
            prefer_rust,
            force_full_merge,
            prefs: prefs_snapshot,
            data_dir: dir,
        })
    }

    pub fn finish_gdrive_sync(
        &mut self,
        res: Result<crate::data::gdrive_sync::RemoteMergePayload, String>,
        cx: &mut Context<Self>,
    ) {
        match res {
            Ok(payload) => {
                let flags = crate::data::gdrive_sync::GDriveContentFlags {
                    favourites: self.data.prefs.gdrive_sync_favourites,
                    history: self.data.prefs.gdrive_sync_history,
                    categories: self.data.prefs.gdrive_sync_categories,
                    bookmarks: self.data.prefs.gdrive_sync_bookmarks,
                    tracking: self.data.prefs.gdrive_sync_tracking,
                    sources: self.data.prefs.gdrive_sync_sources,
                };
                let prefer_rust = self.data.prefs.source_engine.uses_rust();
                let mut mapper =
                    crate::data::gdrive_sync::SourceMapper::new(&self.source_catalog, prefer_rust);
                mapper.learn_from_replicas(&payload.replicas);
                let mut entry_map = HashMap::with_capacity(self.data.series.len());
                for s in self.data.series.drain(..) {
                    entry_map.insert(format!("{}::{}", s.source, s.url()), s);
                }
                let (merged_series, merged_cats) = crate::data::gdrive_sync::apply_replicas_to_library(
                    &payload.replicas,
                    &flags,
                    &mapper,
                    &mut entry_map,
                    &mut self.data.shelves,
                    &mut self.data.prefs.enabled_rust_sources,
                    &mut self.data.prefs.gdrive_tombstones,
                );
                self.data.series = entry_map.into_values().collect();
                let sync_dir = self.data_dir();
                crate::data::gdrive_sync::merge_and_persist_novel_sync(
                    &payload.replicas,
                    &mut self.data.prefs,
                    &sync_dir,
                );
                self.data.prefs.gdrive_merged_md5s = payload.outcome.merged_md5s;
                self.data.prefs.gdrive_last_sync = payload.outcome.synced_at;
                self.data.prefs.gdrive_last_upload_hash = payload.outcome.upload_hash;
                self.gdrive_synced_seq = self.gdrive_synced_seq.max(self.gdrive_in_flight_seq);
                self.gdrive_status = SyncState::Done(payload.outcome.synced_at);
                self.gdrive_note = format!(
                    "Uploaded {} series · merged {} updates & {} categories from {} remote replica(s)",
                    payload.outcome.uploaded_series,
                    merged_series,
                    merged_cats,
                    payload.outcome.remote_replicas
                );
                self.queue_flush(cx);
            }
            Err(err) => {
                self.gdrive_status = SyncState::Failed(err.clone());
                self.gdrive_note = err;
            }
        }
        cx.notify();
    }

    pub fn mutate_prefs(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut AppPrefs)) {
        let before_novel = (
            self.data.prefs.novel_font_size,
            self.data.prefs.novel_line_height,
            self.data.prefs.novel_para_spacing,
            self.data.prefs.novel_font_family.clone(),
            self.data.prefs.novel_theme.clone(),
            self.data.prefs.novel_text_align.clone(),
            self.data.prefs.novel_first_line_indent,
            self.data.prefs.novel_bionic,
            self.data.prefs.novel_show_meta,
        );
        f(&mut self.data.prefs);
        let after_novel = (
            self.data.prefs.novel_font_size,
            self.data.prefs.novel_line_height,
            self.data.prefs.novel_para_spacing,
            self.data.prefs.novel_font_family.clone(),
            self.data.prefs.novel_theme.clone(),
            self.data.prefs.novel_text_align.clone(),
            self.data.prefs.novel_first_line_indent,
            self.data.prefs.novel_bionic,
            self.data.prefs.novel_show_meta,
        );
        if before_novel != after_novel {
            self.data.prefs.novel_prefs_updated_at = epoch_ms();
            self.mark_gdrive_dirty();
        }
        self.queue_flush(cx);
        cx.notify();
    }

    pub fn active_solver_url(&self) -> &str {
        &self.data.active_solver_url
    }

    pub fn save_solver_url(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.data.active_solver_url != url {
            self.data.active_solver_url = url.to_string();
            crate::solver::set_url(url);
            self.queue_flush(cx);
        }
    }

    pub fn page_cache_limit_mb(&self) -> u32 {
        self.data.page_cache_limit_mb.unwrap_or(crate::page_cache::DEFAULT_CACHE_MB)
    }

    pub fn save_page_cache_mb(&mut self, mb: u32, cx: &mut Context<Self>) {
        self.data.page_cache_limit_mb = Some(mb);
        crate::page_cache::configure_cache_cap_mb(mb);
        self.queue_flush(cx);
        cx.notify();
    }

    pub fn languages(&self, pkg: &str) -> Option<&Vec<String>> {
        self.data.languages.get(pkg)
    }

    pub fn save_enabled_langs(&mut self, pkg: &str, langs: Vec<String>, cx: &mut Context<Self>) {
        self.data.languages.insert(pkg.to_string(), langs);
        self.queue_flush(cx);
        cx.notify();
    }

    pub fn sites(&self, pkg: &str) -> Option<&Vec<String>> {
        self.data.sites.get(pkg)
    }

    fn repair_corrupted_novel_sources(series: &mut Vec<LibraryEntry>) -> bool {
        let mut changed = false;
        let mut to_remove: Vec<usize> = Vec::new();
        for i in 0..series.len() {
            if !series[i].is_novel() || series[i].source.starts_with(NOVEL_SOURCE_PREFIX) {
                continue;
            }
            let brand = if let Some(rest) = series[i].source.strip_prefix("rs:") {
                rest.split("::").next().unwrap_or(rest).to_ascii_lowercase()
            } else {
                series[i]
                    .origin_label
                    .chars()
                    .filter(|c| c.is_ascii_alphanumeric())
                    .map(|c| c.to_ascii_lowercase())
                    .collect()
            };
            if brand.is_empty() {
                continue;
            }
            let fixed_src = format!("{NOVEL_SOURCE_PREFIX}{brand}");
            let url = series[i].url().to_string();
            if let Some(existing_idx) = series
                .iter()
                .position(|e| e.source == fixed_src && e.url() == url)
            {
                let (pinned, added_at, progress, marks, chapters) = {
                    let bad = &series[i];
                    (
                        bad.pinned,
                        bad.added_at,
                        bad.progress.clone(),
                        bad.marks.clone(),
                        bad.chapters.clone(),
                    )
                };
                let target = &mut series[existing_idx];
                if pinned && !target.pinned {
                    target.pinned = true;
                    if target.added_at == 0 {
                        target.added_at = added_at;
                    }
                }
                if let Some(bad_prog) = progress {
                    let take = target
                        .progress
                        .as_ref()
                        .map_or(true, |cur| bad_prog.at > cur.at);
                    if take {
                        target.progress = Some(bad_prog);
                    }
                }
                for (ch, read) in marks {
                    if read {
                        target.marks.insert(ch, true);
                    }
                }
                if target.chapters.is_empty() && !chapters.is_empty() {
                    target.chapters = chapters;
                }
                to_remove.push(i);
            } else {
                series[i].source = fixed_src;
            }
            changed = true;
        }
        for idx in to_remove.into_iter().rev() {
            series.remove(idx);
        }
        changed
    }

    pub fn remap_sources_for_engine(
        &mut self,
        map_fn: impl Fn(&str, &str) -> Option<(String, String)>,
        cx: &mut Context<Self>,
    ) -> usize {
        if self.data.prefs.source_engine == SourceEngineMode::Both {
            return 0;
        }
        let mut occupied: std::collections::HashSet<(String, String)> = self
            .data
            .series
            .iter()
            .map(|e| (e.source.clone(), e.url().to_string()))
            .collect();
        let mut remapped = 0usize;
        for entry in &mut self.data.series {
            if entry.is_novel() {
                continue;
            }
            let Some((new_id, new_name)) = map_fn(&entry.source, &entry.origin_label) else {
                continue;
            };
            if new_id == entry.source {
                continue;
            }
            let url = entry.url().to_string();
            if occupied.contains(&(new_id.clone(), url.clone())) {
                continue;
            }
            occupied.remove(&(entry.source.clone(), url.clone()));
            occupied.insert((new_id.clone(), url));
            entry.source = new_id;
            if entry.origin_label.trim().is_empty() && !new_name.trim().is_empty() {
                entry.origin_label = new_name;
            }
            remapped += 1;
        }
        if remapped > 0 {
            self.queue_flush(cx);
            cx.notify();
        }
        remapped
    }

    pub fn save_enabled_sites(&mut self, pkg: &str, sites: Vec<String>, cx: &mut Context<Self>) {
        self.data.sites.insert(pkg.to_string(), sites);
        self.queue_flush(cx);
        cx.notify();
    }

    pub fn flush_sync(&mut self) {
        if !self.has_pending_writes {
            return;
        }
        self.has_pending_writes = false;
        let snapshot = self.data.clone();
        let mut guard = self.db.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(err) = guard.save(snapshot) {
            eprintln!("flush_sync save error: {err}");
        }
    }

    fn queue_flush(&mut self, cx: &mut Context<Self>) {
        self.has_pending_writes = true;
        if self.flush_running {
            return;
        }
        self.flush_running = true;
        cx.spawn(async move |weak, cx| loop {
            cx.background_executor().timer(Duration::from_secs(1)).await;
            let Ok(Some((db_arc, snapshot))) = weak.update(cx, |st, _| {
                if !st.has_pending_writes {
                    st.flush_running = false;
                    return None;
                }
                st.has_pending_writes = false;
                Some((st.db.clone(), st.data.clone()))
            }) else {
                return;
            };
            cx.background_executor()
                .spawn(async move {
                    let mut guard = db_arc.lock().unwrap_or_else(|e| e.into_inner());
                    if let Err(err) = guard.save(snapshot) {
                        eprintln!("save: {err}");
                    }
                })
                .await;
            let more = weak
                .update(cx, |st, _| {
                    if st.has_pending_writes {
                        true
                    } else {
                        st.flush_running = false;
                        false
                    }
                })
                .unwrap_or(false);
            if !more {
                break;
            }
        })
        .detach();
    }
}

impl Drop for LibraryStore {
    fn drop(&mut self) {
        self.flush_sync();
    }
}

#[derive(Clone)]
pub enum UndoRecord {
    ReadCursor {
        source: String,
        url: String,
        progress: ReadCursor,
        cleared_at: i64,
    },
    Dropped(Box<LibraryEntry>),
}

fn detach_progress(series: &mut LibraryEntry, at: i64) -> Option<UndoRecord> {
    let prog = series.progress.take()?;
    let prev_cleared = series.cleared_ts;
    series.cleared_ts = prev_cleared.max(at).max(prog.at);
    if series.is_retained() {
        Some(UndoRecord::ReadCursor {
            source: series.source.clone(),
            url: series.url().to_string(),
            progress: prog,
            cleared_at: prev_cleared,
        })
    } else {
        let mut copy = series.clone();
        copy.progress = Some(prog);
        copy.cleared_ts = prev_cleared;
        Some(UndoRecord::Dropped(Box::new(copy)))
    }
}

pub(crate) fn wipe_series_cursor(series: &mut [LibraryEntry], source: &str, url: &str, at: i64) -> Option<UndoRecord> {
    series
        .iter_mut()
        .find(|entry| entry.source == source && entry.url() == url)
        .and_then(|entry| detach_progress(entry, at))
}

pub(crate) fn wipe_all_cursors(series: &mut [LibraryEntry], at: i64) -> Vec<UndoRecord> {
    series.iter_mut().filter_map(|entry| detach_progress(entry, at)).collect()
}

pub(crate) fn restore_wiped_cursors(series: &mut Vec<LibraryEntry>, saved: Vec<UndoRecord>) {
    for item in saved {
        let (src, url, prog, cleared_at, maybe_dropped) = match item {
            UndoRecord::ReadCursor {
                source,
                url,
                progress,
                cleared_at,
            } => (source, url, progress, cleared_at, None),
            UndoRecord::Dropped(mut boxed) => {
                let Some(prog) = boxed.progress.take() else {
                    continue;
                };
                let cleared = boxed.cleared_ts;
                (boxed.source.clone(), boxed.url().to_string(), prog, cleared, Some(boxed))
            }
        };
        match series.iter_mut().find(|s| s.source == src && s.url() == url) {
            Some(cur) if cur.progress.is_none() => {
                cur.progress = Some(prog);
                cur.cleared_ts = cleared_at;
            }
            Some(_) => {}
            None => {
                if let Some(mut boxed) = maybe_dropped {
                    boxed.progress = Some(prog);
                    boxed.cleared_ts = cleared_at;
                    series.push(*boxed);
                }
            }
        }
    }
}

impl LibraryStore {
    pub fn set_entry_overrides(
        &mut self,
        source: &str,
        url: &str,
        title: Option<String>,
        cover: Option<String>,
        author: Option<String>,
        description: Option<String>,
        content_rating: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let clean = |v: Option<String>| -> Option<String> {
            v.and_then(|s| {
                let t = s.trim().to_string();
                if t.is_empty() { None } else { Some(t) }
            })
        };
        self.mutate_entries(cx, |list| {
            if let Some(entry) = list.iter_mut().find(|s| s.source == source && s.url() == url) {
                entry.title_override = clean(title);
                entry.cover_override = clean(cover);
                entry.author_override = clean(author);
                entry.description_override = clean(description);
                entry.content_rating_override = clean(content_rating);
            }
        });
    }
}

pub fn ago(ms: i64, now: i64) -> String {
    let mins = (now - ms).max(0) / 60_000;
    match mins {
        0 => "just now".into(),
        1..60 => format!("{mins} min ago"),
        60..1440 => format!("{} h ago", mins / 60),
        1440..2880 => "Yesterday".into(),
        2880..10080 => format!("{} days ago", mins / 1440),
        _ => crate::manga::format_iso_date(ms),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_relative_timestamps() {
        let base_ts = 1_709_251_200_000; // 2024-03-01 UTC
        assert_eq!(ago(base_ts - 15_000, base_ts), "just now");
        assert_eq!(ago(base_ts - 12 * 60_000, base_ts), "12 min ago");
        assert_eq!(ago(base_ts - 6 * 3_600_000, base_ts), "6 h ago");
        assert_eq!(ago(base_ts - 36 * 3_600_000, base_ts), "Yesterday");
        assert_eq!(ago(base_ts - 5 * 86_400_000, base_ts), "5 days ago");
        assert_eq!(ago(base_ts - 40 * 86_400_000, base_ts), "2024-01-21");
    }

    #[test]
    fn test_max_read_chapter_handles_unnumbered() {
        let mut rec = LibraryEntry::new("src1".into(), "Origin".into(), json!({ "url": "/series" }));
        rec.chapters = Arc::new(
            (0..5)
                .rev()
                .map(|idx| json!({ "url": format!("/ep-{idx}"), "chapterNumber": -1.0 }))
                .collect(),
        );
        rec.mark(&["/ep-0".into(), "/ep-1".into()], true);
        rec.progress = Some(mk_progress("/ep-2", "", 0, 2, 0));
        assert_eq!(rec.max_read_chapter(), 2.0);
        Arc::make_mut(&mut rec.chapters)[3] = json!({ "url": "/ep-1", "chapterNumber": -1.0, "name": "Chapter 11" });
        assert_eq!(rec.max_read_chapter(), 11.0);
        rec.marks.clear();
        rec.progress = Some(mk_progress("/missing", "Ep. 13", 1, 2, 0));
        assert_eq!(rec.max_read_chapter(), 13.0);
    }

    fn mk_progress(url: &str, name: &str, page: usize, pages: usize, at: i64) -> ReadCursor {
        ReadCursor {
            ep_url: url.into(),
            ep_title: name.into(),
            page,
            pages,
            at,
            scroll: 0.0,
        }
    }

    fn mk_category(name: &str, order: i64) -> ShelfCategory {
        ShelfCategory {
            name: name.into(),
            order,
            flags: 0,
            uid: order,
            version: 1,
            sync_uid: String::new(),
        }
    }

    fn mk_chapters(range: std::ops::Range<usize>) -> Arc<Vec<Value>> {
        Arc::new(range.rev().map(|i| json!({ "url": format!("/c{i}") })).collect())
    }

    #[test]
    fn test_unread_counts_above_latest_read() {
        let mut entry = LibraryEntry::new("1".into(), "S".into(), json!({ "url": "/m" }));
        entry.pinned = true;
        entry.chapters = mk_chapters(0..5);
        assert_eq!(entry.unread(), 0);
        entry.mark(&["/c1".into()], true);
        entry.progress = Some(mk_progress("/c1", "", 0, 2, 0));
        assert_eq!(entry.unread(), 3);
        assert_eq!(entry.progress_ratio(), Some(0.2));
        assert!(!entry.all_read());
        entry.mark(&["/c0".into(), "/c2".into(), "/c3".into(), "/c4".into()], true);
        entry.progress = Some(mk_progress("/c4", "", 1, 2, 0));
        assert!(entry.all_read());
    }

    #[test]
    fn test_remote_shelves_claim_orders() {
        let mut st = LibraryStore::load(std::env::temp_dir().join("kuroha-no-such-library.json"));
        st.data.shelves = vec![mk_category("Reading", 1), mk_category("Plan", 2)];
        let mut entry = LibraryEntry::new("1".into(), "S".into(), json!({ "url": "/m" }));
        entry.shelves = vec![2];
        st.data.series.push(entry);
        st.apply_remote_shelves(vec![mk_category("reading", 2), mk_category("Done", 3)], false);
        let order_of = |label: &str| {
            st.data
                .shelves
                .iter()
                .find(|cat| cat.name.eq_ignore_ascii_case(label))
                .map(|cat| cat.order)
        };
        assert_eq!(order_of("Reading"), Some(2));
        let plan_id = order_of("Plan").unwrap();
        assert!(plan_id != 2 && plan_id != 3, "Shelf relocated");
        assert_eq!(st.data.series[0].shelves, [plan_id]);
        assert_eq!(order_of("Done"), Some(3));
        assert!(st.shelves_dirty());
    }

    #[test]
    fn test_removing_shelf_clears_nsfw_flag() {
        let mut st = LibraryStore::load(std::env::temp_dir().join("kuroha-no-such-library.json"));
        st.data.shelves = vec![mk_category("Reading", 1), mk_category("Spicy", 2)];
        st.data.prefs.nsfw_categories = vec![2];
        st.delete_shelf(2);
        assert!(st.data.prefs.nsfw_categories.is_empty());
        let next_order = st.data.shelves.iter().map(|c| c.order).max().map_or(1, |v| v + 1);
        assert!(!st.data.prefs.nsfw_categories.contains(&next_order));
    }

    #[test]
    fn test_marks_control_read_state() {
        let mut entry = LibraryEntry::new("1".into(), "S".into(), json!({ "url": "/m" }));
        entry.chapters = mk_chapters(0..5);
        entry.mark(&["/c1".into(), "/c0".into()], true);
        entry.progress = Some(mk_progress("/c2", "", 0, 4, 0));
        assert_eq!(entry.completion_mask(&entry.chapters), [false, false, false, true, true]);
        assert_eq!(entry.unread(), 3);
        entry.mark(&["/c4".into(), "/c3".into()], true);
        entry.mark(&["/c0".into()], false);
        assert_eq!(entry.completion_mask(&entry.chapters), [true, true, false, true, false]);
        assert_eq!(entry.unread_mask(&entry.chapters), [false, false, false, false, true]);
        assert_eq!(entry.unread(), 1);
        assert!(!entry.all_read());
        entry.mark(&["/c2".into(), "/c0".into()], true);
        assert!(entry.all_read());
        entry.flip_bookmark("/c3");
        assert!(entry.saved_marks.contains("/c3"));
        entry.flip_bookmark("/c3");
        assert!(entry.saved_marks.is_empty());
    }

    #[test]
    fn test_independent_chapter_marks() {
        let mut entry = LibraryEntry::new("1".into(), "S".into(), json!({ "url": "/m" }));
        entry.pinned = true;
        entry.chapters = Arc::new(
            (1..=10)
                .rev()
                .map(|n| json!({ "url": format!("/c{n}"), "chapterNumber": n as f64 }))
                .collect(),
        );

        entry.mark(&["/c10".into()], true);
        entry.progress = Some(mk_progress("/c10", "Ch. 10", 9, 10, 100));
        assert!(entry.completion_mask(&entry.chapters)[0]);
        assert!(entry.completion_mask(&entry.chapters)[1..].iter().all(|flag| !*flag));
        assert_eq!(entry.unread(), 0);
        assert!(!entry.all_read());

        entry.mark(&["/c5".into()], true);
        entry.progress = Some(mk_progress("/c5", "Ch. 5", 7, 8, 200));
        assert_eq!(entry.marks.get("/c10"), Some(&true));
        assert_eq!(entry.marks.get("/c5"), Some(&true));
        assert_eq!(entry.marks.get("/c4"), None);
        assert_eq!(entry.max_read_chapter(), 10.0);
        assert_eq!(entry.progress_ratio(), Some(0.2));
    }

    #[test]
    fn test_legacy_cursor_normalizes_once() {
        let payload = json!({
            "source": "1",
            "origin_label": "S",
            "manga": { "url": "/m" },
            "pinned": true,
            "added_at": 0,
            "chapters": (0..5).rev().map(|n| json!({ "url": format!("/c{n}") })).collect::<Vec<_>>(),
            "progress": { "ep_url": "/c2", "ep_title": "", "page": 1, "pages": 2, "at": 100 },
            "marks": { "/c0": false }
        });
        let mut entry: LibraryEntry = serde_json::from_value(payload).unwrap();
        assert!(!entry.per_chapter_marks);
        entry.normalize_read_marks();
        assert!(entry.per_chapter_marks);
        assert_eq!(entry.marks.get("/c2"), Some(&true));
        assert_eq!(entry.marks.get("/c1"), Some(&true));
        assert_eq!(entry.marks.get("/c0"), Some(&false));
        assert_eq!(entry.marks.get("/c3"), None);
        assert_eq!(entry.marks.get("/c4"), None);

        entry.mark(&["/c1".into()], false);
        entry.normalize_read_marks();
        assert_eq!(entry.marks.get("/c1"), Some(&false));
    }

    #[test]
    fn test_initial_filter_keeps_primary_group() {
        let mk = |u: &str, grp: &str| json!({ "url": u, "scanlator": grp });
        let list = vec![mk("/1", "A"), mk("/2", "B"), mk("/3", "B"), mk("/4", "")];
        assert_eq!(initial_hidden_groups(&list, None), vec!["A".to_string(), "Unknown".to_string()]);
        assert_eq!(
            initial_hidden_groups(&list, Some("/1")),
            vec!["B".to_string(), "Unknown".to_string()]
        );
        assert!(initial_hidden_groups(&[], None).is_empty());
    }

    #[test]
    fn test_compute_stats_parity() {
        let mut entry = LibraryEntry::new("1".into(), "S".into(), json!({ "url": "/m" }));
        let verify = |target: &LibraryEntry| {
            let mut cloned = target.clone();
            cloned.chapters = Arc::new(target.visible());
            cloned.muted_groups.clear();
            cloned.groups_locked = true;
            let expected = SeriesStats {
                unread: cloned.unread(),
                all_read: cloned.all_read(),
                progress_ratio: cloned.progress_ratio(),
            };
            assert_eq!(cloned.compute_stats(&cloned.chapters), expected);
        };
        verify(&entry);
        entry.chapters = mk_chapters(0..5);
        entry.groups_locked = true;
        verify(&entry);
        entry.progress = Some(mk_progress("/c2", "", 0, 4, 0));
        verify(&entry);
        entry.mark(&["/c4".into(), "/c3".into()], true);
        entry.mark(&["/c0".into()], false);
        verify(&entry);
        entry.mark(&["/c2".into(), "/c0".into()], true);
        verify(&entry);
        entry.progress = Some(mk_progress("/c4", "", 1, 2, 0));
        entry.marks.clear();
        verify(&entry);
    }

    #[test]
    fn test_arc_vec_serde_roundtrip() {
        let mut entry = LibraryEntry::new("1".into(), "S".into(), json!({ "url": "/m" }));
        entry.chapters = Arc::new(vec![json!({ "url": "/c1", "memo": { "k": "v" } })]);
        let raw = serde_json::to_string(&entry).unwrap();
        assert!(raw.contains(r#""chapters":[{"#));
        let parsed: LibraryEntry = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.chapters.as_ref(), entry.chapters.as_ref());
    }

    #[test]
    fn test_history_purge_and_undo() {
        let mut saved = LibraryEntry::new("1".into(), "S".into(), json!({ "url": "/a" }));
        saved.pinned = true;
        saved.progress = Some(mk_progress("/c1", "Ch.1", 1, 5, 100));

        let mut ephem = LibraryEntry::new("1".into(), "S".into(), json!({ "url": "/b" }));
        ephem.progress = Some(mk_progress("/c2", "Ch.2", 2, 5, 200));

        let mut items = vec![saved, ephem];
        let removed = wipe_series_cursor(&mut items, "1", "/b", 500).unwrap();
        assert!(matches!(removed, UndoRecord::Dropped(_)));
        items.retain(LibraryEntry::is_retained);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].url(), "/a");

        restore_wiped_cursors(&mut items, vec![removed]);
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].url(), "/b");
        assert_eq!(items[1].progress.as_ref().map(|p| p.at), Some(200));

        let all_cleared = wipe_all_cursors(&mut items, 600);
        assert_eq!(all_cleared.len(), 2);
        items.retain(LibraryEntry::is_retained);
        assert_eq!(items.len(), 1);
        assert!(items[0].pinned);
        assert!(items[0].progress.is_none());
        assert_eq!(items[0].cleared_ts, 600);

        items[0].progress = Some(mk_progress("/c9", "Ch.9", 0, 4, 700));
        restore_wiped_cursors(&mut items, all_cleared);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].progress.as_ref().map(|p| p.ep_url.as_str()), Some("/c9"));

        let h1 = wipe_series_cursor(&mut items, "1", "/a", 800).unwrap();
        let h2 = wipe_series_cursor(&mut items, "1", "/b", 810).unwrap();
        items.retain(LibraryEntry::is_retained);
        assert_eq!(items.len(), 1);
        assert!(items[0].progress.is_none());
        restore_wiped_cursors(&mut items, vec![h1, h2]);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].progress.as_ref().map(|p| p.ep_url.as_str()), Some("/c9"));
        assert_eq!(items[1].progress.as_ref().map(|p| p.ep_url.as_str()), Some("/c2"));
    }

    #[test]
    fn test_prefs_deserialize_defaults() {
        let parsed: Data = serde_json::from_str(r#"{"series":[],"scroll_vertical":true,"host_heap_mb":128}"#).unwrap();
        assert!(parsed.prefs.scroll_vertical && !parsed.prefs.auto_download);
        assert_eq!(parsed.prefs.host_heap_mb, Some(128));
        assert!(serde_json::to_string(&parsed).unwrap().contains(r#""scroll_vertical":true"#));
    }

    #[test]
    fn test_json_migrates_to_sqlite_once() {
        let root = std::env::temp_dir().join(format!("kuroha-move-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let legacy_path = root.join("library.json");
        let mut entry = LibraryEntry::new("1".into(), "S".into(), json!({ "url": "/m", "title": "T" }));
        entry.pinned = true;
        entry.chapters = Arc::new(vec![json!({ "url": "/c1" })]);
        let payload = Data {
            series: vec![entry],
            ..Default::default()
        };
        std::fs::write(&legacy_path, serde_json::to_vec(&payload).unwrap()).unwrap();

        let first_load = LibraryStore::load(legacy_path.clone());
        assert_eq!(first_load.entries().len(), 1);
        assert!(root.join("library.db").exists());
        assert!(!legacy_path.exists() && root.join("library.json.migrated-bak").exists());

        let second_load = LibraryStore::load(legacy_path);
        assert_eq!(second_load.entries()[0].chapters.len(), 1);
        assert!(second_load.entries()[0].pinned);
    }

    #[test]
    #[ignore]
    fn bench_sqlite_vs_json_library() {
        use std::time::Instant;
        let bench_src: PathBuf = std::env::var_os("KUROHA_BENCH_FILE").expect("set KUROHA_BENCH_FILE").into();
        let root = std::env::temp_dir().join(format!("kuroha-real-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let legacy_path = root.join("library.json");
        std::fs::copy(&bench_src, &legacy_path).unwrap();
        let elapsed_ms = |t: Instant| t.elapsed().as_secs_f64() * 1e3;

        let t0 = Instant::now();
        let mut baseline: Data = serde_json::from_slice(&std::fs::read(&legacy_path).unwrap()).unwrap();
        for entry in &mut baseline.series {
            entry.normalize_read_marks();
        }
        println!("BENCH json_load_ms {:.1}", elapsed_ms(t0));
        let expected_json = serde_json::to_value(&baseline.series).unwrap();

        let t1 = Instant::now();
        let st1 = LibraryStore::load(legacy_path.clone());
        println!("BENCH migrate_ms {:.1}", elapsed_ms(t1));
        assert_eq!(serde_json::to_value(st1.entries()).unwrap(), expected_json, "migrated library mismatch");
        drop(st1);

        let t2 = Instant::now();
        let st2 = LibraryStore::load(legacy_path.clone());
        println!("BENCH sqlite_load_ms {:.1}", elapsed_ms(t2));
        assert_eq!(serde_json::to_value(st2.entries()).unwrap(), expected_json, "reloaded library mismatch");
        drop(st2);

        let json_len = std::fs::metadata(root.join("library.json.migrated-bak")).unwrap().len();
        let db_len = std::fs::metadata(root.join("library.db")).unwrap().len();
        println!("BENCH json_bytes {json_len} db_bytes {db_len}");

        let mut handle = db::SqliteStore::new(root.join("library.db"));
        let mut snapshot = handle.load().unwrap().unwrap();
        let idx = snapshot.series.iter().position(|s| s.progress.is_some()).unwrap_or(0);
        snapshot.series[idx].progress = Some(mk_progress("/x", "x", 7, 9, 1));
        let t3 = Instant::now();
        let changed = handle.save(snapshot.clone()).unwrap();
        println!("BENCH sqlite_one_change_save_ms {:.2} rows {changed}", elapsed_ms(t3));
        let t4 = Instant::now();
        let unchanged = handle.save(snapshot.clone()).unwrap();
        println!("BENCH sqlite_no_change_save_ms {:.2} rows {unchanged}", elapsed_ms(t4));
        let t5 = Instant::now();
        std::fs::write(root.join("old.json"), serde_json::to_vec(&snapshot).unwrap()).unwrap();
        println!("BENCH json_save_ms {:.2}", elapsed_ms(t5));
    }

    fn seed_migrated_db(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("kuroha-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let legacy_path = root.join("library.json");
        let mut entry = LibraryEntry::new("1".into(), "S".into(), json!({ "url": "/m", "title": "T" }));
        entry.pinned = true;
        entry.chapters = Arc::new(vec![json!({ "url": "/c1" })]);
        let payload = Data {
            series: vec![entry],
            ..Default::default()
        };
        std::fs::write(&legacy_path, serde_json::to_vec(&payload).unwrap()).unwrap();
        drop(LibraryStore::load(legacy_path.clone()));
        (root, legacy_path)
    }

    fn corrupt_db(root: &Path) {
        std::fs::write(root.join("library.db"), vec![0xAB; 4096]).unwrap();
        let _ = std::fs::remove_file(root.join("library.db-wal"));
        let _ = std::fs::remove_file(root.join("library.db-shm"));
    }

    #[test]
    fn test_corrupt_db_recovers_from_bak() {
        let (root, legacy_path) = seed_migrated_db("from-backup");
        assert!(root.join("library.db.bak").exists());
        let mut handle = db::SqliteStore::new(root.join("library.db"));
        let mut snapshot = handle.load().unwrap().unwrap();
        snapshot.series[0].added_at = 42;
        handle.save(snapshot).unwrap();
        drop(handle);
        db::backup(&root.join("library.db"), &root.join("library.db.bak")).unwrap();
        corrupt_db(&root);

        let recovered = LibraryStore::load(legacy_path);
        assert_eq!(recovered.entries().len(), 1);
        assert_eq!(recovered.entries()[0].added_at, 42);
        assert!(root.join("library.db.broken").exists());
    }

    #[test]
    fn test_corrupt_db_falls_back_to_json() {
        let (root, legacy_path) = seed_migrated_db("from-snapshot");
        std::fs::remove_file(root.join("library.db.bak")).unwrap();
        corrupt_db(&root);

        let recovered = LibraryStore::load(legacy_path.clone());
        assert_eq!(recovered.entries().len(), 1);
        assert!(recovered.entries()[0].pinned);
        assert!(root.join("library.db.broken").exists());
        assert!(root.join("library.json.migrated-bak").exists());
        assert!(!legacy_path.exists());
        drop(recovered);
        assert_eq!(LibraryStore::load(legacy_path).entries().len(), 1);
    }

    #[test]
    fn test_corrupt_db_starts_clean_when_empty() {
        let (root, legacy_path) = seed_migrated_db("nothing-left");
        std::fs::remove_file(root.join("library.db.bak")).unwrap();
        std::fs::remove_file(root.join("library.json.migrated-bak")).unwrap();
        corrupt_db(&root);
        assert!(LibraryStore::load(legacy_path).entries().is_empty());
    }
}
