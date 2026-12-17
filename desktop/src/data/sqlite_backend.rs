//! Incremental SQLite storage backend for `LibraryStore` using per-series metadata hashing.

use super::{ShelfCategory, Data, ReadCursor, LibraryEntry, TrackerLink};
use crate::downloads::ArchiveFormat;
use crate::extensions::ExtRepo;
use crate::sync::{SyncMeta, SyncDigest};
use crate::track::AuthToken;
use rusqlite::types::Value as Sql;
use rusqlite::{Connection, Transaction, params};
use serde_json::Value;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hasher};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

type DbResult<T> = Result<T, Box<dyn std::error::Error>>;
type ChapterArc = Arc<Vec<Value>>;

const DB_LAYOUT_VERSION: i64 = 2;

const DDL_SCRIPT: &str = concat!(
    "CREATE TABLE IF NOT EXISTS prefs_kv (key CLR_TEXT PRIMARY KEY, value);\n",
    "CREATE TABLE IF NOT EXISTS prefs_list (key CLR_TEXT NOT NULL, sub CLR_TEXT NOT NULL, pos INTEGER NOT NULL, value, PRIMARY KEY (key, sub, pos)) WITHOUT ROWID;\n",
    "CREATE TABLE IF NOT EXISTS font_prefs (key CLR_TEXT PRIMARY KEY, value CLR_TEXT NOT NULL);\n",
    "CREATE TABLE IF NOT EXISTS ext_repos (pos INTEGER PRIMARY KEY, url CLR_TEXT NOT NULL, name CLR_TEXT NOT NULL, key CLR_TEXT NOT NULL);\n",
    "CREATE TABLE IF NOT EXISTS shelves (pos INTEGER PRIMARY KEY, name CLR_TEXT NOT NULL, sort INTEGER NOT NULL, flags INTEGER NOT NULL, uid INTEGER NOT NULL, version INTEGER NOT NULL, sync_uid CLR_TEXT NOT NULL DEFAULT '');\n",
    "CREATE TABLE IF NOT EXISTS trackers (tracker INTEGER PRIMARY KEY, access CLR_TEXT NOT NULL, refresh CLR_TEXT NOT NULL, expires INTEGER NOT NULL, user CLR_TEXT NOT NULL, user_id INTEGER NOT NULL);\n",
    "CREATE TABLE IF NOT EXISTS library_entries (\n",
    "  key CLR_TEXT PRIMARY KEY, pos INTEGER NOT NULL, source CLR_TEXT NOT NULL, source_name CLR_TEXT NOT NULL, manga CLR_TEXT NOT NULL,\n",
    "  in_library INTEGER NOT NULL, added_at INTEGER NOT NULL, scanlators_chosen INTEGER NOT NULL, independent_chapters INTEGER NOT NULL,\n",
    "  history_cleared_at INTEGER NOT NULL, read_url CLR_TEXT, read_name CLR_TEXT, read_page INTEGER, read_pages INTEGER, read_at INTEGER, read_scroll REAL NOT NULL DEFAULT 0.0\n",
    ");\n",
    "CREATE INDEX IF NOT EXISTS series_pos ON library_entries(pos);\n",
    "CREATE TABLE IF NOT EXISTS ep_cache (key CLR_TEXT PRIMARY KEY REFERENCES library_entries(key) ON DELETE CASCADE, list CLR_TEXT NOT NULL);\n",
    "CREATE TABLE IF NOT EXISTS muted_groups (key CLR_TEXT NOT NULL REFERENCES library_entries(key) ON DELETE CASCADE, pos INTEGER NOT NULL, name CLR_TEXT NOT NULL, PRIMARY KEY (key, pos)) WITHOUT ROWID;\n",
    "CREATE TABLE IF NOT EXISTS sync_state (key CLR_TEXT NOT NULL REFERENCES library_entries(key) ON DELETE CASCADE, kind INTEGER NOT NULL, in_library INTEGER NOT NULL, read_url CLR_TEXT, read_page INTEGER, read_at INTEGER, PRIMARY KEY (key, kind)) WITHOUT ROWID;\n",
    "CREATE TABLE IF NOT EXISTS ep_marks (key CLR_TEXT NOT NULL REFERENCES library_entries(key) ON DELETE CASCADE, kind INTEGER NOT NULL, chapter CLR_TEXT NOT NULL, read INTEGER NOT NULL, PRIMARY KEY (key, kind, chapter)) WITHOUT ROWID;\n",
    "CREATE TABLE IF NOT EXISTS ep_bookmarks (key CLR_TEXT NOT NULL REFERENCES library_entries(key) ON DELETE CASCADE, kind INTEGER NOT NULL, chapter CLR_TEXT NOT NULL, PRIMARY KEY (key, kind, chapter)) WITHOUT ROWID;\n",
    "CREATE TABLE IF NOT EXISTS entry_shelves (key CLR_TEXT NOT NULL REFERENCES library_entries(key) ON DELETE CASCADE, kind INTEGER NOT NULL, pos INTEGER NOT NULL, category INTEGER NOT NULL, PRIMARY KEY (key, kind, pos)) WITHOUT ROWID;\n",
    "CREATE TABLE IF NOT EXISTS entry_trackers (\n",
    "  key CLR_TEXT NOT NULL REFERENCES library_entries(key) ON DELETE CASCADE, kind INTEGER NOT NULL, pos INTEGER NOT NULL, tracker INTEGER NOT NULL, library_id INTEGER NOT NULL,\n",
    "  media_id INTEGER NOT NULL, url CLR_TEXT NOT NULL, title CLR_TEXT NOT NULL, last_read REAL NOT NULL, total INTEGER NOT NULL, score REAL NOT NULL, status INTEGER NOT NULL,\n",
    "  started INTEGER NOT NULL, finished INTEGER NOT NULL, private INTEGER NOT NULL, PRIMARY KEY (key, kind, pos)\n",
    ") WITHOUT ROWID;\n",
    "CREATE TABLE IF NOT EXISTS entry_overrides (\n",
    "  key CLR_TEXT PRIMARY KEY REFERENCES library_entries(key) ON DELETE CASCADE,\n",
    "  title CLR_TEXT, cover CLR_TEXT, author CLR_TEXT, description CLR_TEXT, content_rating CLR_TEXT\n",
    ");\n",
);

struct CachedSeriesRow {
    pos: usize,
    meta_digest: u64,
    chapters: ChapterArc,
}

pub struct SqliteStore {
    path: PathBuf,
    conn: Option<Connection>,
    cached_rows: HashMap<String, CachedSeriesRow>,
    cached_sections: HashMap<&'static str, u64>,
}

struct ByteHasher(DefaultHasher);

impl Write for ByteHasher {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        self.0.write(data);
        Ok(data.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl std::fmt::Write for ByteHasher {
    fn write_str(&mut self, text: &str) -> std::fmt::Result {
        self.0.write(text.as_bytes());
        Ok(())
    }
}

fn digest_debug<T: std::fmt::Debug>(val: &T) -> u64 {
    let mut hasher = ByteHasher(DefaultHasher::new());
    let _ = std::fmt::Write::write_fmt(&mut hasher, format_args!("{val:?}"));
    hasher.0.finish()
}

fn digest_series_meta(series: &mut LibraryEntry) -> DbResult<u64> {
    let stashed = std::mem::take(&mut series.chapters);
    let mut hasher = ByteHasher(DefaultHasher::new());
    let res = serde_json::to_writer(&mut hasher, &*series);
    series.chapters = stashed;
    res?;
    Ok(hasher.0.finish())
}

fn build_unique_keys(series: &[LibraryEntry]) -> Vec<String> {
    let mut seen: HashMap<String, usize> = HashMap::with_capacity(series.len());
    series
        .iter()
        .map(|s| {
            let stem = format!("{}\u{1}{}", s.source, s.url());
            let count = seen.entry(stem.clone()).or_insert(0);
            *count += 1;
            if *count == 1 {
                stem
            } else {
                format!("{stem}\u{1}{count}")
            }
        })
        .collect()
}

pub fn backup(from: &Path, to: &Path) -> DbResult<()> {
    let staged = to.with_extension("bak.new");
    let _ = std::fs::remove_file(&staged);
    Connection::open(from)?.execute("VACUUM INTO ?1", params![staged.to_string_lossy()])?;
    let integrity: String =
        Connection::open(&staged)?.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if integrity != "ok" {
        let _ = std::fs::remove_file(&staged);
        return Err(format!("backup integrity check failed: {integrity}").into());
    }
    let _ = std::fs::remove_file(to);
    std::fs::rename(&staged, to)?;
    Ok(())
}

#[derive(Debug, Default)]
struct SettingsSnapshot {
    scalars: Vec<(&'static str, Sql)>,
    lists: Vec<(&'static str, String, i64, Sql)>,
    fonts: Vec<(String, String)>,
}

fn format_tag(fmt: ArchiveFormat) -> &'static str {
    match fmt {
        ArchiveFormat::Pages => "pages",
        ArchiveFormat::Cbz => "cbz",
    }
}

macro_rules! push_bools {
    ($out:expr, $($k:literal => $v:expr),* $(,)?) => {
        $($out.push(($k, Sql::Integer(i64::from($v))));)*
    };
}

macro_rules! load_bools {
    ($get:expr, $($k:literal => $dst:expr),* $(,)?) => {
        $($dst = $get($k, $dst);)*
    };
}

fn snapshot_settings(doc: &Data) -> SettingsSnapshot {
    let (p, n, sy) = (&doc.prefs, &doc.prefs.nsfw, &doc.sync);
    let opt_u32 = |v: Option<u32>| v.map_or(Sql::Null, |x| Sql::Integer(x as i64));

    let mut scalars = vec![
        ("source_engine", Sql::Text(p.source_engine.as_str().into())),
        ("rust_sources_url", Sql::Text(p.rust_sources_url.clone())),
        ("host_heap_mb", opt_u32(p.host_heap_mb)),
        ("last_update_check", Sql::Integer(p.last_update_check)),
        ("dismissed_update", Sql::Text(p.dismissed_update.clone())),
        ("download_dir", Sql::Text(p.download_dir.clone())),
        ("download_format", Sql::Text(format_tag(p.download_format).into())),
        ("ui_scale", doc.ui_scale.map_or(Sql::Null, |z| Sql::Real(z as f64))),
        ("color_scheme", Sql::Text(p.color_scheme.clone())),
        ("reader_color_filter", Sql::Text(p.reader_color_filter.clone())),
        ("app_lock_pin_hash", Sql::Text(p.app_lock_pin_hash.clone())),
        ("novel_font_family", Sql::Text(p.novel_font_family.clone())),
        ("novel_font_size", Sql::Integer(p.novel_font_size as i64)),
        ("novel_line_height", Sql::Integer(p.novel_line_height as i64)),
        ("novel_theme", Sql::Text(p.novel_theme.clone())),
        ("novel_bionic", Sql::Integer(if p.novel_bionic { 1 } else { 0 })),
        ("solver_url", Sql::Text(doc.active_solver_url.clone())),
        ("page_cache_mb", opt_u32(doc.page_cache_limit_mb)),
        ("sync.host", Sql::Text(sy.host.clone())),
        ("sync.key", Sql::Text(sy.key.clone())),
        ("sync.device_id", Sql::Text(sy.client_id.clone())),
        ("sync.cursor", Sql::Integer(sy.cursor)),
        ("sync.v1_etag", Sql::Text(sy.legacy_etag.clone())),
        ("preload_pages", p.preload_pages.map_or(Sql::Null, |n| Sql::Integer(n as i64))),
        ("discord_app_id", Sql::Text(p.discord_app_id.clone())),
        ("reader_bg", Sql::Text(match p.reader_bg {
            super::ReaderBg::Default => "default",
            super::ReaderBg::Black => "black",
            super::ReaderBg::Sepia => "sepia",
            super::ReaderBg::White => "white",
        }.into())),
        ("reader_dim_percent", Sql::Integer(p.reader_dim_percent as i64)),
        ("webtoon_zoom_out", Sql::Integer(p.webtoon_zoom_out as i64)),
        ("webtoon_scroll_speed", Sql::Integer(p.webtoon_scroll_speed as i64)),
        ("gdrive.client_id", Sql::Text(p.gdrive_client_id.clone())),
        ("gdrive.client_secret", Sql::Text(p.gdrive_client_secret.clone())),
        ("gdrive.email", Sql::Text(p.gdrive_email.clone())),
        ("gdrive.device_id", Sql::Text(p.gdrive_device_id.clone())),
        ("gdrive.auto_sync_mins", Sql::Integer(p.gdrive_auto_sync_mins as i64)),
        ("gdrive.last_sync", Sql::Integer(p.gdrive_last_sync)),
        ("gdrive.last_upload_hash", Sql::Text(p.gdrive_last_upload_hash.clone())),
        ("gdrive.merged_md5s", Sql::Text(serde_json::to_string(&p.gdrive_merged_md5s).unwrap_or_else(|_| "{}".into()))),
        ("gdrive.tombstones", Sql::Text(serde_json::to_string(&p.gdrive_tombstones).unwrap_or_else(|_| "[]".into()))),
    ];
    push_bools!(
        scalars,
        "vertical_reader" => p.scroll_vertical,
        "right_to_left" => p.rtl_layout,
        "sidebar_collapsed" => p.compact_rail,
        "auto_download" => p.auto_download,
        "reader_fullscreen" => p.auto_fullscreen,
        "chapters_oldest_first" => p.chapters_oldest_first,
        "updates_off" => p.updates_off,
        "webtoon_gaps" => p.webtoon_gaps,
        "hide_page_number" => p.hide_page_number,
        "invert_nav_keys" => p.invert_nav_keys,
        "hide_progress_badges" => p.hide_progress_badges,
        "light_theme" => p.light_theme,
        "auto_clear_read_downloads" => p.auto_clear_read_downloads,
        "discord_rpc" => p.discord_rpc,
        "discord_allow_nsfw" => p.discord_allow_nsfw,
        "surprise_nsfw" => p.surprise_nsfw,
        "incognito_mode" => p.incognito_mode,
        "reader_warm_tint" => p.reader_warm_tint,
        "gdrive.sync_favourites" => p.gdrive_sync_favourites,
        "gdrive.sync_history" => p.gdrive_sync_history,
        "gdrive.sync_categories" => p.gdrive_sync_categories,
        "gdrive.sync_bookmarks" => p.gdrive_sync_bookmarks,
        "gdrive.sync_tracking" => p.gdrive_sync_tracking,
        "gdrive.sync_sources" => p.gdrive_sync_sources,
        "nsfw.all" => n.all,
        "nsfw.mixed" => n.mixed,
        "nsfw.library" => n.library,
        "nsfw.updates" => n.updates,
        "nsfw.history" => n.history,
        "nsfw.downloaded" => n.downloaded,
        "nsfw.sources" => n.sources,
        "nsfw.extensions" => n.extensions,
        "nsfw.explore" => n.explore,
        "categories_changed" => doc.shelves_dirty,
    );

    let mut snap = SettingsSnapshot { scalars, ..Default::default() };
    let mut emit_list = |k: &'static str, sub: &str, items: Vec<Sql>| {
        if items.is_empty() {
            snap.lists.push((k, sub.to_string(), -1, Sql::Null));
        } else {
            for (idx, val) in items.into_iter().enumerate() {
                snap.lists.push((k, sub.to_string(), idx as i64, val));
            }
        }
    };
    let to_sql_strs = |src: &[String]| -> Vec<Sql> { src.iter().map(|s| Sql::Text(s.clone())).collect() };

    for (k, src) in [
        ("source_order", &p.source_order),
        ("nsfw_sources", &p.nsfw_sources),
        ("mixed_sources", &p.mixed_sources),
        ("dismissed_explore", &p.dismissed_explore),
        ("deleted_categories", &doc.deleted_categories),
        ("enabled_rust_sources", &p.enabled_rust_sources),
    ] {
        if !src.is_empty() {
            emit_list(k, "", to_sql_strs(src));
        }
    }
    if !p.nsfw_categories.is_empty() {
        emit_list("nsfw_categories", "", p.nsfw_categories.iter().map(|c| Sql::Integer(*c)).collect());
    }
    for (k, tbl) in [("languages", &doc.languages), ("sites", &doc.sites)] {
        for (sub, src) in tbl {
            emit_list(k, sub, to_sql_strs(src));
        }
    }

    snap.fonts = p.fonts.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    snap.lists.sort_by(|lhs, rhs| (lhs.0, &lhs.1, lhs.2).cmp(&(rhs.0, &rhs.1, rhs.2)));
    snap.fonts.sort();
    snap
}

fn hydrate_settings(
    doc: &mut Data,
    scalars: HashMap<String, Sql>,
    lists: Vec<(String, String, Sql)>,
    fonts: Vec<(String, String)>,
) {
    let get_bool = |k: &str, fallback: bool| match scalars.get(k) {
        Some(Sql::Integer(n)) => *n != 0,
        _ => fallback,
    };
    let get_i64 = |k: &str, fallback: i64| match scalars.get(k) {
        Some(Sql::Integer(n)) => *n,
        _ => fallback,
    };
    let get_opt_u32 = |k: &str, fallback: Option<u32>| match scalars.get(k) {
        Some(Sql::Integer(n)) => Some(*n as u32),
        Some(Sql::Null) => None,
        _ => fallback,
    };
    let get_str = |k: &str, fallback: &str| match scalars.get(k) {
        Some(Sql::Text(s)) => s.clone(),
        _ => fallback.to_string(),
    };

    let p = &mut doc.prefs;
    p.source_engine = super::SourceEngineMode::from_str(&get_str("source_engine", p.source_engine.as_str()));
    p.color_scheme = get_str("color_scheme", "basalt");
    p.reader_color_filter = get_str("reader_color_filter", "none");
    p.app_lock_pin_hash = get_str("app_lock_pin_hash", "");
    p.novel_font_family = get_str("novel_font_family", "serif");
    p.novel_font_size = get_i64("novel_font_size", 18).clamp(12, 32) as u8;
    p.novel_line_height = get_i64("novel_line_height", 165).clamp(120, 220) as u8;
    p.novel_theme = get_str("novel_theme", "app");
    p.novel_bionic = get_i64("novel_bionic", 0) != 0;
    p.rust_sources_url = get_str("rust_sources_url", &p.rust_sources_url);
    p.host_heap_mb = get_opt_u32("host_heap_mb", p.host_heap_mb);
    p.preload_pages = match scalars.get("preload_pages") {
        Some(Sql::Integer(n)) => Some((*n).clamp(0, 16) as u8),
        Some(Sql::Null) => None,
        _ => p.preload_pages,
    };
    p.discord_app_id = get_str("discord_app_id", &p.discord_app_id);
    p.reader_bg = match get_str("reader_bg", "default").as_str() {
        "black" => super::ReaderBg::Black,
        "sepia" => super::ReaderBg::Sepia,
        "white" => super::ReaderBg::White,
        _ => super::ReaderBg::Default,
    };
    p.reader_dim_percent = get_i64("reader_dim_percent", p.reader_dim_percent as i64).clamp(0, 70) as u8;
    p.webtoon_zoom_out = get_i64("webtoon_zoom_out", p.webtoon_zoom_out as i64).clamp(0, 40) as u8;
    p.webtoon_scroll_speed = get_i64("webtoon_scroll_speed", p.webtoon_scroll_speed as i64).clamp(60, 180) as u8;
    p.gdrive_client_id = get_str("gdrive.client_id", &p.gdrive_client_id);
    p.gdrive_client_secret = get_str("gdrive.client_secret", &p.gdrive_client_secret);
    p.gdrive_email = get_str("gdrive.email", &p.gdrive_email);
    p.gdrive_device_id = get_str("gdrive.device_id", &p.gdrive_device_id);
    p.gdrive_auto_sync_mins = get_i64("gdrive.auto_sync_mins", p.gdrive_auto_sync_mins as i64).max(0) as u32;
    p.gdrive_last_sync = get_i64("gdrive.last_sync", p.gdrive_last_sync);
    p.gdrive_last_upload_hash = get_str("gdrive.last_upload_hash", &p.gdrive_last_upload_hash);
    if let Ok(map) = serde_json::from_str::<HashMap<String, String>>(&get_str("gdrive.merged_md5s", "{}")) {
        p.gdrive_merged_md5s = map;
    }
    if let Ok(list) = serde_json::from_str::<Vec<crate::data::gdrive_sync::RTombstone>>(&get_str("gdrive.tombstones", "[]")) {
        p.gdrive_tombstones = list;
    }
    p.last_update_check = get_i64("last_update_check", p.last_update_check);
    p.dismissed_update = get_str("dismissed_update", &p.dismissed_update);
    p.download_dir = get_str("download_dir", &p.download_dir);
    p.download_format = match scalars.get("download_format") {
        Some(Sql::Text(s)) if s == "cbz" => ArchiveFormat::Cbz,
        Some(Sql::Text(_)) => ArchiveFormat::Pages,
        _ => p.download_format,
    };
    load_bools!(
        get_bool,
        "vertical_reader" => p.scroll_vertical,
        "right_to_left" => p.rtl_layout,
        "sidebar_collapsed" => p.compact_rail,
        "auto_download" => p.auto_download,
        "reader_fullscreen" => p.auto_fullscreen,
        "chapters_oldest_first" => p.chapters_oldest_first,
        "updates_off" => p.updates_off,
        "webtoon_gaps" => p.webtoon_gaps,
        "hide_page_number" => p.hide_page_number,
        "invert_nav_keys" => p.invert_nav_keys,
        "hide_progress_badges" => p.hide_progress_badges,
        "light_theme" => p.light_theme,
        "auto_clear_read_downloads" => p.auto_clear_read_downloads,
        "discord_rpc" => p.discord_rpc,
        "discord_allow_nsfw" => p.discord_allow_nsfw,
        "surprise_nsfw" => p.surprise_nsfw,
        "incognito_mode" => p.incognito_mode,
        "reader_warm_tint" => p.reader_warm_tint,
        "gdrive.sync_favourites" => p.gdrive_sync_favourites,
        "gdrive.sync_history" => p.gdrive_sync_history,
        "gdrive.sync_categories" => p.gdrive_sync_categories,
        "gdrive.sync_bookmarks" => p.gdrive_sync_bookmarks,
        "gdrive.sync_tracking" => p.gdrive_sync_tracking,
        "gdrive.sync_sources" => p.gdrive_sync_sources,
        "nsfw.all" => p.nsfw.all,
        "nsfw.mixed" => p.nsfw.mixed,
        "nsfw.library" => p.nsfw.library,
        "nsfw.updates" => p.nsfw.updates,
        "nsfw.history" => p.nsfw.history,
        "nsfw.downloaded" => p.nsfw.downloaded,
        "nsfw.sources" => p.nsfw.sources,
        "nsfw.extensions" => p.nsfw.extensions,
        "nsfw.explore" => p.nsfw.explore,
        "categories_changed" => doc.shelves_dirty,
    );

    doc.ui_scale = match scalars.get("ui_scale") {
        Some(Sql::Real(z)) => Some(*z as f32),
        Some(Sql::Null) => None,
        _ => doc.ui_scale,
    };
    doc.active_solver_url = get_str("solver_url", &doc.active_solver_url);
    doc.page_cache_limit_mb = get_opt_u32("page_cache_mb", doc.page_cache_limit_mb);
    doc.sync.host = get_str("sync.host", &doc.sync.host);
    doc.sync.key = get_str("sync.key", &doc.sync.key);
    doc.sync.client_id = get_str("sync.device_id", &doc.sync.client_id);
    doc.sync.cursor = get_i64("sync.cursor", doc.sync.cursor);
    doc.sync.legacy_etag = get_str("sync.v1_etag", &doc.sync.legacy_etag);
    doc.prefs.fonts = fonts.into_iter().collect();

    let d = doc;

    for (key, sub, val) in lists {
        let txt = match val {
            Sql::Text(ref s) => Some(s.clone()),
            _ => None,
        };
        match key.as_str() {
            "source_order" => d.prefs.source_order.extend(txt),
            "nsfw_sources" => d.prefs.nsfw_sources.extend(txt),
            "mixed_sources" => d.prefs.mixed_sources.extend(txt),
            "dismissed_explore" => d.prefs.dismissed_explore.extend(txt),
            "deleted_categories" => d.deleted_categories.extend(txt),
            "enabled_rust_sources" => d.prefs.enabled_rust_sources.extend(txt),
            "nsfw_categories" => {
                if let Sql::Integer(c) = val {
                    d.prefs.nsfw_categories.push(c);
                }
            }
            "languages" => d.languages.entry(sub).or_default().extend(txt),
            "sites" => d.sites.entry(sub).or_default().extend(txt),
            _ => {}
        }
    }
}

struct SyncSliceRef<'a> {
    kind: i64,
    marks: &'a BTreeMap<String, bool>,
    saved_marks: &'a BTreeSet<String>,
    shelves: &'a [i64],
    track_links: &'a [TrackerLink],
    sent: Option<&'a SyncDigest>,
}

fn gather_slices(s: &LibraryEntry) -> Vec<SyncSliceRef<'_>> {
    let mut slices = vec![SyncSliceRef {
        kind: 0,
        marks: &s.marks,
        saved_marks: &s.saved_marks,
        shelves: &s.shelves,
        track_links: &s.track_links,
        sent: None,
    }];
    for (kind, meta) in [(1, &s.sync), (2, &s.sync1)] {
        if let Some(m) = meta {
            slices.push(SyncSliceRef {
                kind,
                marks: &m.sent.marks,
                saved_marks: &m.sent.saved_marks,
                shelves: &m.sent.shelves,
                track_links: &m.sent.track_links,
                sent: Some(&m.sent),
            });
        }
    }
    slices
}

struct SyncSliceMut<'a> {
    marks: &'a mut BTreeMap<String, bool>,
    saved_marks: &'a mut BTreeSet<String>,
    shelves: &'a mut Vec<i64>,
    track_links: &'a mut Vec<TrackerLink>,
}

fn slice_for_kind(s: &mut LibraryEntry, kind: i64) -> Option<SyncSliceMut<'_>> {
    match kind {
        0 => Some(SyncSliceMut {
            marks: &mut s.marks,
            saved_marks: &mut s.saved_marks,
            shelves: &mut s.shelves,
            track_links: &mut s.track_links,
        }),
        1 | 2 => {
            let meta = if kind == 1 {
                s.sync.as_mut()
            } else {
                s.sync1.as_mut()
            }?;
            Some(SyncSliceMut {
                marks: &mut meta.sent.marks,
                saved_marks: &mut meta.sent.saved_marks,
                shelves: &mut meta.sent.shelves,
                track_links: &mut meta.sent.track_links,
            })
        }
        _ => None,
    }
}

fn write_series_record(tx: &Transaction, key: &str, pos: usize, s: &LibraryEntry) -> DbResult<()> {
    let prog = s.progress.as_ref();
    tx.prepare_cached(
        "INSERT INTO library_entries(key, pos, source, source_name, manga, in_library, added_at, scanlators_chosen, independent_chapters, history_cleared_at, read_url, read_name, read_page, read_pages, read_at, read_scroll)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)
         ON CONFLICT(key) DO UPDATE SET pos = excluded.pos, source = excluded.source, source_name = excluded.source_name, manga = excluded.manga, in_library = excluded.in_library,
            added_at = excluded.added_at, scanlators_chosen = excluded.scanlators_chosen, independent_chapters = excluded.independent_chapters, history_cleared_at = excluded.history_cleared_at,
            read_url = excluded.read_url, read_name = excluded.read_name, read_page = excluded.read_page, read_pages = excluded.read_pages, read_at = excluded.read_at, read_scroll = excluded.read_scroll",
    )?
    .execute(params![
        key,
        pos as i64,
        s.source,
        s.origin_label,
        s.manga.to_string(),
        s.pinned,
        s.added_at,
        s.groups_locked,
        s.per_chapter_marks,
        s.cleared_ts,
        prog.map(|p| p.ep_url.as_str()),
        prog.map(|p| p.ep_title.as_str()),
        prog.map(|p| p.page as i64),
        prog.map(|p| p.pages as i64),
        prog.map(|p| p.at),
        prog.map(|p| p.scroll as f64).unwrap_or(0.0),
    ])?;

    for tbl in [
        "muted_groups",
        "sync_state",
        "ep_marks",
        "ep_bookmarks",
        "entry_shelves",
        "entry_trackers",
        "entry_overrides",
    ] {
        tx.prepare_cached(&format!("DELETE FROM {tbl} WHERE key = ?1"))?
            .execute([key])?;
    }

    if s.has_overrides() {
        tx.prepare_cached(
            "INSERT INTO entry_overrides(key, title, cover, author, description, content_rating) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .execute(params![
            key,
            s.title_override.as_deref(),
            s.cover_override.as_deref(),
            s.author_override.as_deref(),
            s.description_override.as_deref(),
            s.content_rating_override.as_deref(),
        ])?;
    }

    let mut hidden_stmt =
        tx.prepare_cached("INSERT INTO muted_groups(key, pos, name) VALUES(?1, ?2, ?3)")?;
    for (ix, name) in s.muted_groups.iter().enumerate() {
        hidden_stmt.execute(params![key, ix as i64, name])?;
    }

    let mut sent_stmt = tx.prepare_cached(
        "INSERT INTO sync_state(key, kind, in_library, read_url, read_page, read_at) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    let mut mark_stmt =
        tx.prepare_cached("INSERT INTO ep_marks(key, kind, chapter, read) VALUES(?1, ?2, ?3, ?4)")?;
    let mut bm_stmt =
        tx.prepare_cached("INSERT INTO ep_bookmarks(key, kind, chapter) VALUES(?1, ?2, ?3)")?;
    let mut cat_stmt = tx.prepare_cached(
        "INSERT INTO entry_shelves(key, kind, pos, category) VALUES(?1, ?2, ?3, ?4)",
    )?;
    let mut track_stmt = tx.prepare_cached(
        "INSERT INTO entry_trackers(key, kind, pos, tracker, library_id, media_id, url, title, last_read, total, score, status, started, finished, private)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
    )?;

    for sl in gather_slices(s) {
        if let Some(snap) = sl.sent {
            let p = snap.progress.as_ref();
            sent_stmt.execute(params![
                key,
                sl.kind,
                snap.pinned,
                p.map(|p| p.0.as_str()),
                p.map(|p| p.1 as i64),
                p.map(|p| p.2),
            ])?;
        }
        for (ch, read) in sl.marks {
            mark_stmt.execute(params![key, sl.kind, ch, read])?;
        }
        for ch in sl.saved_marks {
            bm_stmt.execute(params![key, sl.kind, ch])?;
        }
        for (ix, cat) in sl.shelves.iter().enumerate() {
            cat_stmt.execute(params![key, sl.kind, ix as i64, cat])?;
        }
        for (ix, tr) in sl.track_links.iter().enumerate() {
            track_stmt.execute(params![
                key,
                sl.kind,
                ix as i64,
                tr.tracker,
                tr.remote_id,
                tr.media_id,
                tr.url,
                tr.title,
                tr.last_read as f64,
                tr.total,
                tr.score as f64,
                tr.status,
                tr.started,
                tr.finished,
                tr.private,
            ])?;
        }
    }
    Ok(())
}

fn flush_section(tx: &Transaction, section: &str, d: &Data) -> DbResult<()> {
    match section {
        "prefs_kv" => {
            let snap = snapshot_settings(d);
            for tbl in ["prefs_kv", "prefs_list", "font_prefs"] {
                tx.execute(&format!("DELETE FROM {tbl}"), [])?;
            }
            let mut s_stmt = tx.prepare_cached("INSERT INTO prefs_kv(key, value) VALUES(?1, ?2)")?;
            for (key, val) in &snap.scalars {
                s_stmt.execute(params![key, val])?;
            }
            let mut l_stmt = tx.prepare_cached("INSERT INTO prefs_list(key, sub, pos, value) VALUES(?1, ?2, ?3, ?4)")?;
            for (key, sub, pos, val) in &snap.lists {
                l_stmt.execute(params![key, sub, pos, val])?;
            }
            let mut f_stmt = tx.prepare_cached("INSERT INTO font_prefs(key, value) VALUES(?1, ?2)")?;
            for (key, val) in &snap.fonts {
                f_stmt.execute(params![key, val])?;
            }
        }
        "ext_repos" => {
            tx.execute("DELETE FROM ext_repos", [])?;
            let mut stmt = tx.prepare_cached("INSERT INTO ext_repos(pos, url, name, key) VALUES(?1, ?2, ?3, ?4)")?;
            for (idx, repo) in d.repos.iter().enumerate() {
                stmt.execute(params![idx as i64, repo.url, repo.name, repo.key])?;
            }
        }
        "shelves" => {
            tx.execute("DELETE FROM shelves", [])?;
            let mut stmt = tx.prepare_cached(
                "INSERT INTO shelves(pos, name, sort, flags, uid, version, sync_uid) VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            )?;
            for (idx, shelf) in d.shelves.iter().enumerate() {
                stmt.execute(params![idx as i64, shelf.name, shelf.order, shelf.flags, shelf.uid, shelf.version, shelf.sync_uid])?;
            }
        }
        _ => {
            tx.execute("DELETE FROM trackers", [])?;
            let mut stmt = tx.prepare_cached(
                "INSERT INTO trackers(tracker, access, refresh, expires, user, user_id) VALUES(?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (svc_id, auth) in &d.trackers {
                stmt.execute(params![svc_id, auth.access, auth.refresh, auth.expires, auth.user, auth.user_id])?;
            }
        }
    }
    Ok(())
}

fn section_digests(data: &Data) -> [(&'static str, u64); 4] {
    [
        ("prefs_kv", digest_debug(&snapshot_settings(data))),
        ("ext_repos", digest_debug(&data.repos)),
        ("shelves", digest_debug(&data.shelves)),
        ("trackers", digest_debug(&data.trackers)),
    ]
}

impl SqliteStore {
    pub fn new(db_path: PathBuf) -> Self {
        Self {
            path: db_path,
            conn: None,
            cached_rows: HashMap::new(),
            cached_sections: HashMap::new(),
        }
    }

    pub fn exists(&self) -> bool {
        self.path.exists()
    }

    fn ensure_conn(&mut self) -> DbResult<&mut Connection> {
        if self.conn.is_none() {
            let db = Connection::open(&self.path)?;
            let _: String = db.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
            db.pragma_update(None, "synchronous", "NORMAL")?;
            db.pragma_update(None, "foreign_keys", "ON")?;
            let schema_ver: i64 = db.query_row("PRAGMA user_version", [], |row| row.get(0))?;
            let tbl_cnt: i64 =
                db.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table'", [], |row| row.get(0))?;
            if schema_ver != DB_LAYOUT_VERSION && tbl_cnt > 0 {
                return Err(format!("incompatible database layout {schema_ver}, expected {DB_LAYOUT_VERSION}").into());
            }
            db.execute_batch(DDL_SCRIPT)?;
            let has_read_scroll: bool = db
                .prepare("PRAGMA table_info(library_entries)")?
                .query_map([], |row| row.get::<_, String>(1))?
                .filter_map(Result::ok)
                .any(|col| col == "read_scroll");
            if !has_read_scroll {
                db.execute(
                    "ALTER TABLE library_entries ADD COLUMN read_scroll REAL NOT NULL DEFAULT 0.0",
                    [],
                )?;
            }
            let has_sync_uid: bool = db
                .prepare("PRAGMA table_info(shelves)")?
                .query_map([], |row| row.get::<_, String>(1))?
                .filter_map(Result::ok)
                .any(|col| col == "sync_uid");
            if !has_sync_uid {
                db.execute(
                    "ALTER TABLE shelves ADD COLUMN sync_uid CLR_TEXT NOT NULL DEFAULT ''",
                    [],
                )?;
            }
            db.pragma_update(None, "user_version", DB_LAYOUT_VERSION)?;
            self.conn = Some(db);
        }
        Ok(self.conn.as_mut().unwrap())
    }

    pub fn load(&mut self) -> DbResult<Option<Data>> {
        if !self.exists() {
            return Ok(None);
        }
        let conn = self.ensure_conn()?;
        let mut snapshot = Data::default();
        let mut sec_hashes = HashMap::new();

        {
            let scalar_rows: HashMap<String, Sql> = conn
                .prepare("SELECT key, value FROM prefs_kv")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?;
            let list_rows: Vec<(String, String, Sql)> = conn
                .prepare("SELECT key, sub, value FROM prefs_list ORDER BY key, sub, pos")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                .collect::<Result<_, _>>()?;
            let font_rows: Vec<(String, String)> = conn
                .prepare("SELECT key, value FROM font_prefs")?
                .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
                .collect::<Result<_, _>>()?;
            hydrate_settings(&mut snapshot, scalar_rows, list_rows, font_rows);

            snapshot.repos = conn
                .prepare("SELECT url, name, key FROM ext_repos ORDER BY pos")?
                .query_map([], |row| {
                    Ok(ExtRepo {
                        url: row.get(0)?,
                        name: row.get(1)?,
                        key: row.get(2)?,
                    })
                })?
                .collect::<Result<_, _>>()?;

            snapshot.shelves = conn
                .prepare("SELECT name, sort, flags, uid, version, sync_uid FROM shelves ORDER BY pos")?
                .query_map([], |row| {
                    Ok(ShelfCategory {
                        name: row.get(0)?,
                        order: row.get(1)?,
                        flags: row.get(2)?,
                        uid: row.get(3)?,
                        version: row.get(4)?,
                        sync_uid: row.get(5)?,
                    })
                })?
                .collect::<Result<_, _>>()?;

            for item in conn
                .prepare("SELECT tracker, access, refresh, expires, user, user_id FROM trackers")?
                .query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        AuthToken {
                            access: row.get(1)?,
                            refresh: row.get(2)?,
                            expires: row.get(3)?,
                            user: row.get(4)?,
                            user_id: row.get(5)?,
                        },
                    ))
                })?
            {
                let (svc_id, creds) = item?;
                snapshot.trackers.insert(svc_id, creds);
            }

            for (sec, h) in section_digests(&snapshot) {
                sec_hashes.insert(sec, h);
            }
        }

        let (mut data, section_map) = (snapshot, sec_hashes);
        let mut keys_in_order = Vec::new();
        {
            let mut stmt = conn.prepare(
                "SELECT s.key, s.source, s.source_name, s.manga, s.in_library, s.added_at, s.scanlators_chosen, s.independent_chapters, s.history_cleared_at,
                        s.read_url, s.read_name, s.read_page, s.read_pages, s.read_at, s.read_scroll, c.list
                 FROM library_entries s LEFT JOIN ep_cache c ON c.key = s.key ORDER BY s.pos",
            )?;
            let rows = stmt.query_map([], |row| {
                let mut entry = LibraryEntry::new(row.get(1)?, row.get(2)?, Value::Null);
                entry.pinned = row.get(4)?;
                entry.added_at = row.get(5)?;
                entry.groups_locked = row.get(6)?;
                entry.per_chapter_marks = row.get(7)?;
                entry.cleared_ts = row.get(8)?;
                if let Some(ch_url) = row.get::<_, Option<String>>(9)? {
                    entry.progress = Some(ReadCursor {
                        ep_url: ch_url,
                        ep_title: row.get(10)?,
                        page: row.get::<_, i64>(11)? as usize,
                        pages: row.get::<_, i64>(12)? as usize,
                        at: row.get(13)?,
                        scroll: row.get::<_, Option<f64>>(14)?.unwrap_or(0.0) as f32,
                    });
                }
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(3)?, row.get::<_, Option<String>>(15)?, entry))
            })?;

            for row in rows {
                let (key, manga_raw, ch_raw, mut s) = row?;
                s.manga = serde_json::from_str(&manga_raw)?;
                if let Some(list) = ch_raw {
                    s.chapters = Arc::new(serde_json::from_str(&list)?);
                }
                keys_in_order.push(key);
                data.series.push(s);
            }
        }

        let key_ix: HashMap<&str, usize> = keys_in_order
            .iter()
            .enumerate()
            .map(|(ix, k)| (k.as_str(), ix))
            .collect();

        let mut prep_hidden = conn.prepare("SELECT key, pos, name FROM muted_groups ORDER BY key, pos")?;
        for item in prep_hidden.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(2)?)))? {
            let (entry_key, group_name) = item?;
            if let Some(&idx) = key_ix.get(entry_key.as_str()) {
                data.series[idx].muted_groups.push(group_name);
            }
        }

        let mut prep_sent = conn.prepare("SELECT key, kind, in_library, read_url, read_page, read_at FROM sync_state")?;
        for item in prep_sent.query_map([], |row| {
            let cur = row.get::<_, Option<String>>(3)?.map(|url| {
                (url, row.get::<_, i64>(4).unwrap_or_default() as usize, row.get::<_, i64>(5).unwrap_or_default())
            });
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i64>(1)?,
                SyncDigest { pinned: row.get(2)?, progress: cur, ..Default::default() },
            ))
        })? {
            let (entry_key, kind, digest) = item?;
            if let Some(&idx) = key_ix.get(entry_key.as_str()) {
                let entry = &mut data.series[idx];
                match kind {
                    1 => entry.sync = Some(SyncMeta { sent: digest }),
                    2 => entry.sync1 = Some(SyncMeta { sent: digest }),
                    _ => {}
                }
            }
        }

        let mut prep_marks = conn.prepare("SELECT key, kind, chapter, read FROM ep_marks")?;
        for item in prep_marks.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?, row.get::<_, bool>(3)?))
        })? {
            let (entry_key, kind, ch_url, is_read) = item?;
            if let Some(slice) = key_ix.get(entry_key.as_str()).and_then(|&idx| slice_for_kind(&mut data.series[idx], kind)) {
                slice.marks.insert(ch_url, is_read);
            }
        }

        let mut prep_bm = conn.prepare("SELECT key, kind, chapter FROM ep_bookmarks")?;
        for item in prep_bm.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, String>(2)?))
        })? {
            let (entry_key, kind, ch_url) = item?;
            if let Some(slice) = key_ix.get(entry_key.as_str()).and_then(|&idx| slice_for_kind(&mut data.series[idx], kind)) {
                slice.saved_marks.insert(ch_url);
            }
        }

        if let Ok(mut prep_ov) = conn.prepare(
            "SELECT key, title, cover, author, description, content_rating FROM entry_overrides",
        ) {
            if let Ok(rows) = prep_ov.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, Option<String>>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, Option<String>>(5)?,
                ))
            }) {
                for item in rows.flatten() {
                    let (entry_key, title, cover, author, description, content_rating) = item;
                    if let Some(&idx) = key_ix.get(entry_key.as_str()) {
                        let entry = &mut data.series[idx];
                        entry.title_override = title;
                        entry.cover_override = cover;
                        entry.author_override = author;
                        entry.description_override = description;
                        entry.content_rating_override = content_rating;
                    }
                }
            }
        }

        let mut prep_cats = conn.prepare("SELECT key, kind, category FROM entry_shelves ORDER BY key, kind, pos")?;
        for item in prep_cats.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?))
        })? {
            let (entry_key, kind, cat_id) = item?;
            if let Some(slice) = key_ix.get(entry_key.as_str()).and_then(|&idx| slice_for_kind(&mut data.series[idx], kind)) {
                slice.shelves.push(cat_id);
            }
        }

        for row in conn
            .prepare("SELECT key, kind, tracker, library_id, media_id, url, title, last_read, total, score, status, started, finished, private FROM entry_trackers ORDER BY key, kind, pos")?
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, i64>(1)?,
                    TrackerLink {
                        tracker: r.get(2)?,
                        remote_id: r.get(3)?,
                        media_id: r.get(4)?,
                        url: r.get(5)?,
                        title: r.get(6)?,
                        last_read: r.get::<_, f64>(7)? as f32,
                        total: r.get(8)?,
                        score: r.get::<_, f64>(9)? as f32,
                        status: r.get(10)?,
                        started: r.get(11)?,
                        finished: r.get(12)?,
                        private: r.get(13)?,
                    },
                ))
            })?
        {
            let (key, kind, tr) = row?;
            if let Some(sl) = key_ix
                .get(key.as_str())
                .and_then(|&ix| slice_for_kind(&mut data.series[ix], kind))
            {
                sl.track_links.push(tr);
            }
        }

        let mut cached = HashMap::with_capacity(keys_in_order.len());
        for (pos, (key, s)) in keys_in_order.iter().zip(data.series.iter_mut()).enumerate() {
            cached.insert(
                key.clone(),
                CachedSeriesRow {
                    pos,
                    meta_digest: digest_series_meta(s)?,
                    chapters: s.chapters.clone(),
                },
            );
        }

        drop((prep_hidden, prep_sent, prep_marks, prep_bm, prep_cats));

        self.cached_sections = section_map;
        self.cached_rows = cached;
        Ok(Some(data))
    }

    pub fn save(&mut self, mut doc: Data) -> DbResult<usize> {
        let mut items = std::mem::take(&mut doc.series);
        let entry_keys = build_unique_keys(&items);
        let row_hashes: Vec<u64> = items.iter_mut().map(digest_series_meta).collect::<DbResult<_>>()?;
        let sec_hashes = section_digests(&doc);

        let old_rows = std::mem::take(&mut self.cached_rows);
        let old_secs = std::mem::take(&mut self.cached_sections);

        match self.apply_transaction(&doc, &sec_hashes, &items, &entry_keys, &row_hashes, &old_rows, &old_secs) {
            Ok((writes, updated_rows)) => {
                self.cached_rows = updated_rows;
                self.cached_sections = sec_hashes.into_iter().collect();
                Ok(writes)
            }
            Err(err) => {
                self.cached_rows = old_rows;
                self.cached_sections = old_secs;
                Err(err)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn apply_transaction(
        &mut self,
        doc: &Data,
        sec_hashes: &[(&'static str, u64); 4],
        items: &[LibraryEntry],
        entry_keys: &[String],
        row_hashes: &[u64],
        old_rows: &HashMap<String, CachedSeriesRow>,
        old_secs: &HashMap<&'static str, u64>,
    ) -> DbResult<(usize, HashMap<String, CachedSeriesRow>)> {
        let db = self.ensure_conn()?;
        let tx = db.transaction()?;
        let mut writes = 0;

        for (sec_name, digest) in sec_hashes {
            if old_secs.get(sec_name) != Some(digest) {
                flush_section(&tx, sec_name, doc)?;
                writes += 1;
            }
        }

        let mut next_rows = HashMap::with_capacity(items.len());
        {
            let mut reorder_stmt = tx.prepare_cached("UPDATE library_entries SET pos = ?2 WHERE key = ?1")?;
            let mut ep_stmt = tx.prepare_cached(
                "INSERT INTO ep_cache(key, list) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET list = excluded.list",
            )?;

            for (pos, ((rec, key), &meta_digest)) in items.iter().zip(entry_keys).zip(row_hashes).enumerate() {
                let prev = old_rows.get(key);
                if prev.is_some_and(|r| r.meta_digest == meta_digest) {
                    if prev.unwrap().pos != pos {
                        reorder_stmt.execute(params![key, pos as i64])?;
                        writes += 1;
                    }
                } else {
                    write_series_record(&tx, key, pos, rec)?;
                    writes += 1;
                }

                let ep_dirty = prev.map_or(!rec.chapters.is_empty(), |r| !Arc::ptr_eq(&r.chapters, &rec.chapters));
                if ep_dirty {
                    ep_stmt.execute(params![key, serde_json::to_string(&*rec.chapters)?])?;
                    writes += 1;
                }

                next_rows.insert(
                    key.clone(),
                    CachedSeriesRow {
                        pos,
                        meta_digest,
                        chapters: rec.chapters.clone(),
                    },
                );
            }
        }

        for key in old_rows.keys().filter(|k| !next_rows.contains_key(*k)) {
            tx.prepare_cached("DELETE FROM library_entries WHERE key = ?1")?.execute(params![key])?;
            writes += 1;
        }

        tx.commit()?;
        Ok((writes, next_rows))
    }
}

#[cfg(test)]
mod tests {
    use super::super::{ReadCursor, LibraryEntry};
    use super::*;
    use serde_json::json;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("kuroha-db-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn series(url: &str, chapters: usize) -> LibraryEntry {
        let mut s = LibraryEntry::new("1".into(), "S".into(), json!({ "url": url, "title": url }));
        s.chapters = Arc::new(
            (0..chapters)
                .rev()
                .map(|i| json!({ "url": format!("{url}/c{i}"), "name": format!("Ch.{i}") }))
                .collect(),
        );
        s
    }

    fn data() -> Data {
        let mut d = Data::default();
        let mut a = series("/a", 5);
        a.pinned = true;
        a.progress = Some(ReadCursor {
            ep_url: "/a/c1".into(),
            ep_title: "Ch.1".into(),
            page: 2,
            pages: 9,
            at: 100,
            scroll: 0.0,
        });
        a.marks.insert("/a/c0".into(), true);
        d.series = vec![a, series("/b", 3), series("", 0), series("", 2)];
        d.ui_scale = Some(1.5);
        d
    }

    fn full() -> Data {
        use crate::{
            downloads::ArchiveFormat,
            extensions::ExtRepo,
            store::{NsfwFilter, AppPrefs},
            sync::{SyncAccount, SyncMeta, SyncDigest},
            track::AuthToken,
        };
        let track = |n: i64| TrackerLink {
            tracker: n,
            remote_id: n + 1,
            media_id: n + 2,
            url: format!("/t{n}"),
            title: format!("T{n}"),
            last_read: 1.5,
            total: n + 3,
            score: 7.5,
            status: n + 4,
            started: n + 5,
            finished: n + 6,
            private: true,
        };
        let snapshot = |n: i64| SyncDigest {
            pinned: true,
            progress: Some((format!("/s{n}/c1"), n as usize + 2, n + 300)),
            marks: [
                (format!("/s{n}/c1"), true),
                (format!("/s{n}/c2"), false),
            ]
            .into(),
            saved_marks: [format!("/s{n}/c3")].into(),
            shelves: vec![n, n + 1],
            track_links: vec![track(n)],
        };
        let series = LibraryEntry {
            source: "9".into(),
            origin_label: "Source".into(),
            manga: json!({ "url": "/full", "title": "Full", "extra": { "nested": [1, 2] } }),
            pinned: true,
            added_at: 11,
            chapters: Arc::new(vec![
                json!({ "url": "/full/c1", "name": "Ch.1", "scanlator": "Group" }),
            ]),
            progress: Some(ReadCursor {
                ep_url: "/full/c1".into(),
                ep_title: "Ch.1".into(),
                page: 4,
                pages: 20,
                at: 12,
                scroll: 125.5,
            }),
            muted_groups: vec!["Group".into(), "Other".into()],
            groups_locked: true,
            sync: Some(SyncMeta { sent: snapshot(10) }),
            sync1: Some(SyncMeta { sent: snapshot(20) }),
            marks: [("/full/c1".to_string(), true), ("/full/c2".to_string(), false)].into(),
            saved_marks: ["/full/c1".to_string(), "/full/c2".to_string()].into(),
            shelves: vec![3, 1],
            track_links: vec![track(1), track(2)],
            per_chapter_marks: false,
            cleared_ts: 13,
            bookmarked: false,
            read_later: false,
            title_override: None,
            cover_override: None,
            author_override: None,
            description_override: None,
            content_rating_override: None,
        };
        Data {
            series: vec![series],
            languages: [
                ("1".to_string(), vec!["en".to_string(), "ja".to_string()]),
                ("2".to_string(), vec![]),
            ]
            .into(),
            sites: [
                ("3".to_string(), vec!["a.example".to_string()]),
                ("4".to_string(), vec![]),
            ]
            .into(),
            ui_scale: Some(1.25),
            active_solver_url: "http://solver".into(),
            page_cache_limit_mb: Some(512),
            prefs: AppPrefs {
                host_heap_mb: Some(2048),
                scroll_vertical: true,
                rtl_layout: true,
                compact_rail: true,
                auto_download: true,
                fonts: [("ui".to_string(), "Inter".to_string())].into(),
                auto_fullscreen: true,
                chapters_oldest_first: true,
                updates_off: true,
                last_update_check: 14,
                dismissed_update: "0.9.9".into(),
                source_order: vec!["2".into(), "1".into()],
                download_dir: "/dl".into(),
                download_format: ArchiveFormat::Cbz,
                nsfw: NsfwFilter {
                    all: true,
                    mixed: true,
                    library: true,
                    updates: true,
                    history: true,
                    downloaded: true,
                    sources: true,
                    extensions: true,
                    explore: true,
                },
                nsfw_sources: vec!["5".into(), "6".into()],
                mixed_sources: vec!["7".into()],
                nsfw_categories: vec![2, 1],
                dismissed_explore: vec!["a library_entries".into()],
                webtoon_gaps: true,
                hide_page_number: true,
                invert_nav_keys: true,
                preload_pages: Some(10),
                hide_progress_badges: true,
                auto_clear_read_downloads: true,
                discord_rpc: true,
                discord_app_id: "123456789".into(),
                discord_allow_nsfw: true,
                surprise_nsfw: true,
                detect_reader_mode: true,
                chapter_change_toast: true,
                download_slowdown: true,
                incognito_nsfw: true,
                ..Default::default()
            },
            sync: SyncAccount {
                host: "http://sync".into(),
                key: "k".into(),
                client_id: "d".into(),
                cursor: 15,
                legacy_etag: "e".into(),
            },
            repos: vec![ExtRepo {
                url: "https://r.example/index.json".into(),
                name: "R".into(),
                key: "ab".repeat(32),
            }],
            shelves: vec![ShelfCategory {
                name: "Reading".into(),
                order: 1,
                flags: 2,
                uid: 3,
                version: 4,
                sync_uid: "t:Reading".into(),
            }],
            shelves_dirty: true,
            deleted_categories: vec!["Old".into(), "Older".into()],
            trackers: [(
                1,
                AuthToken {
                    access: "a".into(),
                    refresh: "r".into(),
                    expires: 16,
                    user: "u".into(),
                    user_id: 17,
                },
            )]
            .into(),
        }
    }

    #[test]
    fn test_full_schema_roundtrip() {
        let db_file = dir("full").join("library.db");
        let expected = full();
        SqliteStore::new(db_file.clone()).save(expected.clone()).unwrap();
        let restored = SqliteStore::new(db_file.clone()).load().unwrap().unwrap();
        assert_eq!(as_json(&restored), as_json(&expected));
        let mut handle = SqliteStore::new(db_file);
        let current = handle.load().unwrap().unwrap();
        assert_eq!(handle.save(current).unwrap(), 0);
    }

    fn as_json(value: &Data) -> Value {
        serde_json::to_value(value).unwrap()
    }

    #[test]
    fn test_duplicate_keys_roundtrip() {
        let db_file = dir("round").join("library.db");
        let expected = data();
        SqliteStore::new(db_file.clone()).save(expected.clone()).unwrap();
        let restored = SqliteStore::new(db_file).load().unwrap().unwrap();
        assert_eq!(as_json(&restored), as_json(&expected));
        assert_eq!(restored.series.len(), 4);
        assert_eq!(restored.series[3].chapters.len(), 2);
    }

    #[test]
    fn test_incremental_delta_saves() {
        let db_file = dir("incremental").join("library.db");
        let mut handle = SqliteStore::new(db_file.clone());
        let initial = data();
        assert!(handle.save(initial.clone()).unwrap() > 0);
        assert_eq!(handle.save(initial.clone()).unwrap(), 0);

        let mut handle = SqliteStore::new(db_file);
        let mut state = handle.load().unwrap().unwrap();
        assert_eq!(handle.save(state.clone()).unwrap(), 0);

        state.series[0].progress.as_mut().unwrap().page = 3;
        assert_eq!(handle.save(state.clone()).unwrap(), 1);

        state.series[1].chapters = Arc::new(vec![json!({ "url": "/b/c9" })]);
        assert_eq!(handle.save(state.clone()).unwrap(), 1);

        state.ui_scale = Some(2.0);
        assert_eq!(handle.save(state.clone()).unwrap(), 1);

        state.series.remove(1);
        assert_eq!(handle.save(state.clone()).unwrap(), 3);
        let reloaded = SqliteStore::new(handle.path.clone()).load().unwrap().unwrap();
        assert_eq!(as_json(&reloaded), as_json(&state));
    }

    #[test]
    fn test_reorder_updates_positions_only() {
        let db_file = dir("order").join("library.db");
        let mut handle = SqliteStore::new(db_file.clone());
        let mut state = data();
        handle.save(state.clone()).unwrap();
        state.series.swap(0, 1);
        assert_eq!(handle.save(state.clone()).unwrap(), 2);
        let reloaded = SqliteStore::new(db_file).load().unwrap().unwrap();
        assert_eq!(reloaded.series[0].url(), "/b");
        assert_eq!(reloaded.series[1].url(), "/a");
    }

    #[test]
    fn test_backup_overwrites_cleanly() {
        let root = dir("backup");
        let (db_file, bak_file) = (root.join("library.db"), root.join("library.db.bak"));
        let mut handle = SqliteStore::new(db_file.clone());
        let mut state = data();
        handle.save(state.clone()).unwrap();
        backup(&db_file, &bak_file).unwrap();
        state.ui_scale = Some(3.0);
        handle.save(state.clone()).unwrap();
        backup(&db_file, &bak_file).unwrap();
        let reloaded = SqliteStore::new(bak_file).load().unwrap().unwrap();
        assert_eq!(as_json(&reloaded), as_json(&state));
        assert!(!root.join("library.db.bak.new").exists());
    }

    #[test]
    fn test_missing_db_loads_none() {
        assert!(SqliteStore::new(dir("none").join("library.db")).load().unwrap().is_none());
    }
}
