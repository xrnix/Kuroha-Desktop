//! Concurrent chapter download queue grouped by manga, persistent status history, real mid-chapter pause, and range parsing.

use crate::SourceHandle;
use crate::archive::{MappedArchive, is_image_name, natural_cmp};
use crate::covers::{CoverSource, CoverStore, cover};
use crate::images::TextureCache;
use gpui::{App, AppContext, AsyncApp, Context, Entity, Global};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{OnceLock, RwLock};

static BASE_DOWNLOAD_DIR: OnceLock<PathBuf> = OnceLock::new();
static CURRENT_DOWNLOAD_DIR: RwLock<Option<PathBuf>> = RwLock::new(None);
static USE_CBZ: AtomicBool = AtomicBool::new(false);

const TEMP_DIR_TAG: &str = "_tmp";
const SIDECAR_JSON: &str = "kuroha.json";
const STATUS_LOG_JSON: &str = ".kuroha_downloads.json";
const ENTRY_BYTE_CAP: usize = 229;
const PAGE_MAX_RETRIES: usize = 2;

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ArchiveFormat {
    #[default]
    Pages,
    Cbz,
}

#[derive(Clone, Copy, Default)]
pub struct EnqueueOptions {
    pub high_priority: bool,
    pub start_paused: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DlTab {
    Status,
    Saved,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusFilter {
    All,
    Active,
    Paused,
    Failed,
    Cancelled,
    Completed,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub enum QueueStatus {
    Queued,
    Running(usize, usize),
    Done,
    Cancelled,
    Failed(String),
}

#[derive(Clone)]
struct MangaGroup {
    source: SourceHandle,
    title: String,
    manga: Value,
    paused: bool,
    cancelled: bool,
    expanded: bool,
    chapter_urls: Vec<String>,
    chapters: HashMap<String, Value>,
    formats: HashMap<String, Option<ArchiveFormat>>,
    statuses: HashMap<String, QueueStatus>,
}

#[derive(Serialize, Deserialize)]
struct PersistedGroup {
    source_id: String,
    source_name: String,
    source_lang: String,
    title: String,
    manga: Value,
    paused: bool,
    #[serde(default)]
    cancelled: bool,
    chapter_urls: Vec<String>,
    chapters: HashMap<String, Value>,
    formats: HashMap<String, Option<ArchiveFormat>>,
    statuses: HashMap<String, QueueStatus>,
}

impl MangaGroup {
    fn counts(&self) -> (usize, usize, usize, usize, usize) {
        let mut done = 0;
        let mut active = 0;
        let mut failed = 0;
        let mut cancelled = 0;
        let mut queued = 0;
        for url in &self.chapter_urls {
            match self.statuses.get(url) {
                Some(QueueStatus::Done) => done += 1,
                Some(QueueStatus::Running(_, _)) => active += 1,
                Some(QueueStatus::Failed(_)) => failed += 1,
                Some(QueueStatus::Cancelled) => cancelled += 1,
                Some(QueueStatus::Queued) | None => queued += 1,
            }
        }
        (done, active, failed, cancelled, queued)
    }

    fn is_completed(&self) -> bool {
        let (done, active, failed, cancelled, queued) = self.counts();
        !self.chapter_urls.is_empty()
            && done == self.chapter_urls.len()
            && active == 0
            && failed == 0
            && cancelled == 0
            && queued == 0
    }

    fn is_cancelled(&self) -> bool {
        let (_, active, _, cancelled, queued) = self.counts();
        (self.cancelled || cancelled > 0) && active == 0 && queued == 0
    }

    fn matches_filter(&self, filter: StatusFilter) -> bool {
        let (done, active, failed, cancelled, queued) = self.counts();
        let total = self.chapter_urls.len();
        match filter {
            StatusFilter::All => true,
            StatusFilter::Active => !self.paused && !self.cancelled && (active > 0 || queued > 0),
            StatusFilter::Paused => self.paused && !self.cancelled && (active > 0 || queued > 0),
            StatusFilter::Failed => failed > 0,
            StatusFilter::Cancelled => self.is_cancelled() || cancelled > 0,
            StatusFilter::Completed => total > 0 && done == total,
        }
    }

    fn to_persisted(&self) -> PersistedGroup {
        let mut statuses = self.statuses.clone();
        for st in statuses.values_mut() {
            if matches!(st, QueueStatus::Running(_, _)) {
                *st = QueueStatus::Queued;
            }
        }
        PersistedGroup {
            source_id: self.source.id.clone(),
            source_name: self.source.name.clone(),
            source_lang: self.source.lang.clone(),
            title: self.title.clone(),
            manga: self.manga.clone(),
            paused: self.paused || self.counts().1 > 0,
            cancelled: self.cancelled,
            chapter_urls: self.chapter_urls.clone(),
            chapters: self.chapters.clone(),
            formats: self.formats.clone(),
            statuses,
        }
    }

    fn from_persisted(p: PersistedGroup, reg: &crate::registry::ExtensionRegistry) -> Self {
        let source = reg.resolve_source_or_stub(&p.source_id, &p.source_name);
        Self {
            source,
            title: p.title,
            manga: p.manga,
            paused: p.paused,
            cancelled: p.cancelled,
            expanded: false,
            chapter_urls: p.chapter_urls,
            chapters: p.chapters,
            formats: p.formats,
            statuses: p.statuses,
        }
    }
}

fn status_file_path() -> Option<PathBuf> {
    Some(dir()?.join(STATUS_LOG_JSON))
}

fn save_groups_to_disk(groups: &[MangaGroup]) {
    let Some(path) = status_file_path() else {
        return;
    };
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let payload: Vec<PersistedGroup> = groups.iter().take(120).map(MangaGroup::to_persisted).collect();
    if let Ok(raw) = serde_json::to_vec(&payload) {
        let tmp = path.with_extension("json.tmp");
        if std::fs::write(&tmp, raw).is_ok() {
            let _ = std::fs::rename(tmp, path);
        }
    }
}

fn load_groups_from_disk(reg: &crate::registry::ExtensionRegistry) -> Vec<MangaGroup> {
    let Some(path) = status_file_path() else {
        return Vec::new();
    };
    let Ok(raw) = std::fs::read(path) else {
        return Vec::new();
    };
    serde_json::from_slice::<Vec<PersistedGroup>>(&raw)
        .unwrap_or_default()
        .into_iter()
        .map(|p| MangaGroup::from_persisted(p, reg))
        .collect()
}

pub fn set_dir(path: PathBuf) {
    let _ = BASE_DOWNLOAD_DIR.set(path.clone());
    *CURRENT_DOWNLOAD_DIR.write().unwrap() = Some(path);
}

pub fn fallback_dl_dir() -> Option<PathBuf> {
    BASE_DOWNLOAD_DIR.get().cloned()
}

pub fn apply(folder: &str, format: ArchiveFormat) {
    let resolved = if folder.is_empty() {
        fallback_dl_dir()
    } else {
        Some(PathBuf::from(folder))
    };
    *CURRENT_DOWNLOAD_DIR.write().unwrap() = resolved;
    USE_CBZ.store(format == ArchiveFormat::Cbz, Ordering::Relaxed);
}

pub fn dir() -> Option<PathBuf> {
    CURRENT_DOWNLOAD_DIR.read().unwrap().clone()
}

pub fn default_format() -> ArchiveFormat {
    if USE_CBZ.load(Ordering::Relaxed) {
        ArchiveFormat::Cbz
    } else {
        ArchiveFormat::Pages
    }
}

pub fn sanitize_filename(raw: &str, byte_cap: usize) -> String {
    let clean = raw.trim_matches(|ch| ch == '.' || ch == ' ');
    if clean.is_empty() {
        return String::from("(invalid)");
    }
    let mut buf = String::with_capacity(clean.len());
    for ch in clean.chars() {
        let disallowed = ch <= '\u{1f}'
            || ch == '\u{7f}'
            || matches!(ch, '"' | '*' | '/' | ':' | '<' | '>' | '?' | '\\' | '|');
        let mapped = if disallowed { '_' } else { ch };
        if buf.len() + mapped.len_utf8() > byte_cap {
            break;
        }
        buf.push(mapped);
    }
    buf
}

fn resolve_source_dir(src: &SourceHandle) -> Option<PathBuf> {
    let root = dir()?;
    if !src.lang.is_empty() {
        let folder = format!("{} ({})", src.name, src.lang.to_uppercase());
        return Some(root.join(sanitize_filename(&folder, 240)));
    }
    let needle = format!("{} (", sanitize_filename(&src.name, 240));
    std::fs::read_dir(&root)
        .ok()?
        .flatten()
        .map(|item| item.path())
        .find(|p| p.file_name().and_then(|s| s.to_str()).is_some_and(|s| s.starts_with(&needle)))
}

pub fn series_dl_dir(src: &SourceHandle, title: &str) -> Option<PathBuf> {
    Some(resolve_source_dir(src)?.join(sanitize_filename(title, 240)))
}

pub fn episode_dir_name(ep: &Value) -> String {
    let ep_name = ep["name"]
        .as_str()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Chapter");
    match ep["scanlator"].as_str().filter(|s| !s.trim().is_empty()) {
        Some(group) => sanitize_filename(&format!("{group}_{ep_name}"), ENTRY_BYTE_CAP),
        None => sanitize_filename(ep_name, ENTRY_BYTE_CAP),
    }
}

/// Parses chapter range expressions like `"1, 3, 5-10, 12.5"` or `"all"` against `chapters`
/// (ordered newest-first as returned by extensions).
pub fn parse_chapter_range(expr: &str, chapters: &[Value]) -> Vec<usize> {
    let trimmed = expr.trim();
    if trimmed.is_empty() || chapters.is_empty() {
        return Vec::new();
    }
    if trimmed.eq_ignore_ascii_case("all") || trimmed == "*" {
        return (0..chapters.len()).rev().collect();
    }

    let mut ranges: Vec<(f64, f64)> = Vec::new();
    for raw_part in trimmed.split([',', ';']) {
        let part = raw_part.trim();
        if part.is_empty() {
            continue;
        }
        if let Some((a, b)) = part.split_once('-') {
            let Ok(lo) = a.trim().parse::<f64>() else {
                continue;
            };
            let Ok(hi) = b.trim().parse::<f64>() else {
                continue;
            };
            ranges.push((lo.min(hi), lo.max(hi)));
        } else if let Ok(v) = part.parse::<f64>() {
            ranges.push((v, v));
        }
    }
    if ranges.is_empty() {
        return Vec::new();
    }

    let len = chapters.len();
    let mut matched = Vec::new();
    for idx in (0..len).rev() {
        let num = chapters[idx]["chapterNumber"]
            .as_f64()
            .filter(|n| *n >= 0.0)
            .unwrap_or((len - idx) as f64);
        if ranges.iter().any(|&(lo, hi)| num >= lo - 1e-6 && num <= hi + 1e-6) {
            matched.push(idx);
        }
    }
    matched
}

fn has_zip_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "cbz" | "zip"))
}

fn list_completed_chapters(series_root: &Path) -> HashSet<String> {
    let Ok(rd) = std::fs::read_dir(series_root) else {
        return HashSet::new();
    };
    rd.flatten()
        .filter_map(|entry| {
            let p = entry.path();
            let fname = entry.file_name().into_string().ok()?;
            if p.is_dir() {
                return (!fname.ends_with(TEMP_DIR_TAG)).then_some(fname);
            }
            has_zip_ext(&p)
                .then(|| p.file_stem()?.to_str().map(str::to_string))
                .flatten()
        })
        .collect()
}

pub fn downloaded(source: &SourceHandle, title: &str) -> HashSet<String> {
    series_dl_dir(source, title)
        .map(|root| list_completed_chapters(&root))
        .unwrap_or_default()
}

fn is_supported_image(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(|ext| {
        matches!(
            ext.to_ascii_lowercase().as_str(),
            "jpg" | "jpeg" | "png" | "webp" | "gif" | "avif" | "jxl" | "heif"
        )
    })
}

fn collect_sorted_images(folder: &Path) -> Option<Vec<PathBuf>> {
    let mut paths: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_supported_image(p))
        .collect();
    paths.sort();
    (!paths.is_empty()).then_some(paths)
}

fn extract_archive_pages(archive_file: &Path) -> Option<Vec<Value>> {
    let archive = MappedArchive::open(archive_file).ok()?;
    let mut names: Vec<&str> = archive
        .list_entries()
        .iter()
        .map(String::as_str)
        .filter(|entry| is_image_name(entry))
        .collect();
    names.sort_by(|lhs, rhs| natural_cmp(lhs, rhs));
    let items: Vec<Value> = names
        .into_iter()
        .map(|entry| json!({ "archive": archive.path(), "entry": entry }))
        .collect();
    (!items.is_empty()).then_some(items)
}

pub fn collect_local_pages(source: &SourceHandle, title: &str, chapter: &Value) -> Option<Vec<Value>> {
    let root = series_dl_dir(source, title)?;
    let ch_dir_name = episode_dir_name(chapter);
    let pages_dir = root.join(&ch_dir_name);
    if pages_dir.is_dir() {
        let items: Vec<Value> = collect_sorted_images(&pages_dir)?
            .into_iter()
            .map(|p| json!({ "local": p }))
            .collect();
        return (!items.is_empty()).then_some(items);
    }
    let archive_file = ["cbz", "zip"]
        .into_iter()
        .map(|ext| root.join(format!("{ch_dir_name}.{ext}")))
        .find(|p| p.is_file())?;
    extract_archive_pages(&archive_file)
}

fn pack_directory_to_cbz(src_dir: &Path, dest_cbz: &Path) -> Result<(), String> {
    let images = collect_sorted_images(src_dir).ok_or("no pages to pack")?;
    let out_file = std::fs::File::create(dest_cbz).map_err(|e| e.to_string())?;
    let mut writer = zip::ZipWriter::new(out_file);
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);

    for img_path in images {
        let label = img_path.file_name().and_then(|n| n.to_str()).unwrap_or("page");
        writer.start_file(label, options).map_err(|e| e.to_string())?;
        let mut reader = std::fs::File::open(&img_path).map_err(|e| e.to_string())?;
        std::io::copy(&mut reader, &mut writer).map_err(|e| e.to_string())?;
    }
    writer.finish().map(drop).map_err(|e| e.to_string())
}

pub fn delete(source: &SourceHandle, title: &str, chapter: &Value) {
    let Some(root) = series_dl_dir(source, title) else {
        return;
    };
    let name = episode_dir_name(chapter);
    let _ = std::fs::remove_dir_all(root.join(&name));
    let _ = std::fs::remove_dir_all(root.join(format!("{name}{TEMP_DIR_TAG}")));
    let _ = std::fs::remove_file(root.join(format!("{name}.cbz")));
    let _ = std::fs::remove_file(root.join(format!("{name}.zip")));
}

pub struct SearchHit {
    pub source_dir: String,
    pub title: String,
    pub path: PathBuf,
    pub names: HashSet<String>,
    pub saved: Value,
}

pub fn scan() -> Vec<SearchHit> {
    let Some(base) = dir() else {
        return Vec::new();
    };
    let subdirs = |root: &Path| -> Vec<PathBuf> {
        std::fs::read_dir(root)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_dir())
            .collect()
    };
    let leaf_name = |p: &Path| p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();

    let mut discovered: Vec<SearchHit> = subdirs(&base)
        .into_iter()
        .flat_map(|src| subdirs(&src).into_iter().map(move |series| (src.clone(), series)))
        .filter_map(|(src, series)| {
            let names = list_completed_chapters(&series);
            if names.is_empty() {
                return None;
            }
            let saved: Value = std::fs::read(series.join(SIDECAR_JSON))
                .ok()
                .and_then(|raw| serde_json::from_slice(&raw).ok())
                .unwrap_or_default();
            let title = saved["manga"]["title"]
                .as_str()
                .map_or_else(|| leaf_name(&series), str::to_string);
            Some(SearchHit {
                source_dir: leaf_name(&src),
                title,
                path: series,
                names,
                saved,
            })
        })
        .collect();

    discovered.sort_by_key(|item| item.title.to_lowercase());
    discovered
}

fn update_sidecar_json(job: &QueueItem) {
    let Some(root) = series_dl_dir(&job.source, &job.title) else {
        return;
    };
    let path = root.join(SIDECAR_JSON);
    let mut doc: Value = std::fs::read(&path)
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_else(|| json!({}));

    doc["manga"] = job.manga.clone();
    let mut chapters: Vec<Value> = doc["chapters"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|entry| entry["url"] != job.chapter["url"])
        .cloned()
        .collect();
    chapters.push(job.chapter.clone());
    doc["chapters"] = Value::Array(chapters);
    let _ = std::fs::write(path, doc.to_string());
}

#[derive(Clone)]
pub struct QueueItem {
    pub source: SourceHandle,
    pub title: String,
    pub manga: Value,
    pub chapter: Value,
    pub format: Option<ArchiveFormat>,
}

impl QueueItem {
    pub fn url(&self) -> String {
        self.chapter["url"].as_str().unwrap_or_default().to_string()
    }
}

pub struct DownloadManager {
    pub queue: VecDeque<QueueItem>,
    pub states: HashMap<String, QueueStatus>,
    pub completed_gen: u64,
    pub last_completed: Option<(String, String, String)>,
    active_urls: HashSet<String>,
    max_concurrent: usize,
    cancelled: HashSet<String>,
    groups: Vec<MangaGroup>,
    active_tab: DlTab,
    status_filter: StatusFilter,
    saved_cache: Vec<SearchHit>,
    saved_gen: u64,
    covers: CoverStore,
    cache: Option<Entity<TextureCache>>,
    registry: Option<Entity<crate::registry::ExtensionRegistry>>,
    loaded_history: bool,
}

struct QueueHolder(Entity<DownloadManager>);
impl Global for QueueHolder {}

pub fn init(cx: &mut App) {
    let entity = cx.new(|_| DownloadManager {
        queue: VecDeque::new(),
        states: HashMap::new(),
        completed_gen: 0,
        last_completed: None,
        active_urls: HashSet::new(),
        max_concurrent: 2,
        cancelled: HashSet::new(),
        groups: Vec::new(),
        active_tab: DlTab::Status,
        status_filter: StatusFilter::All,
        saved_cache: Vec::new(),
        saved_gen: u64::MAX,
        covers: CoverStore::default(),
        cache: None,
        registry: None,
        loaded_history: false,
    });
    cx.set_global(QueueHolder(entity));
}

pub fn get(cx: &App) -> Entity<DownloadManager> {
    cx.global::<QueueHolder>().0.clone()
}

impl DownloadManager {
    pub fn set_context(
        &mut self,
        cache: Entity<TextureCache>,
        registry: Entity<crate::registry::ExtensionRegistry>,
        cx: &mut Context<Self>,
    ) {
        self.cache = Some(cache);
        self.registry = Some(registry);
        self.ensure_history_loaded(cx);
    }

    fn ensure_history_loaded(&mut self, cx: &App) {
        if self.loaded_history {
            return;
        }
        let Some(reg_entity) = self.registry.as_ref() else {
            return;
        };
        self.loaded_history = true;
        let restored = load_groups_from_disk(reg_entity.read(cx));
        for grp in restored {
            if !self
                .groups
                .iter()
                .any(|g| g.source.id == grp.source.id && g.title == grp.title)
            {
                self.groups.push(grp);
            }
        }
    }

    fn persist_groups(&self) {
        save_groups_to_disk(&self.groups);
    }

    pub fn has_pending_for(&self, source_id: &str, title: &str) -> bool {
        self.queue.iter().any(|item| item.source.id == source_id && item.title == title)
    }

    fn is_group_paused(&self, source_id: &str, title: &str) -> bool {
        self.groups
            .iter()
            .find(|g| g.source.id == source_id && g.title == title)
            .is_some_and(|g| g.paused)
    }

    pub fn enqueue(&mut self, jobs: Vec<QueueItem>, cx: &mut Context<Self>) {
        self.enqueue_with(jobs, EnqueueOptions::default(), cx);
    }

    pub fn enqueue_with(&mut self, jobs: Vec<QueueItem>, opts: EnqueueOptions, cx: &mut Context<Self>) {
        self.ensure_history_loaded(cx);
        let mut insert_at = self.active_urls.len();
        for job in jobs {
            let key = job.url();
            let grp_idx = if let Some(i) = self
                .groups
                .iter()
                .position(|g| g.source.id == job.source.id && g.title == job.title)
            {
                i
            } else {
                self.groups.insert(
                    0,
                    MangaGroup {
                        source: job.source.clone(),
                        title: job.title.clone(),
                        manga: job.manga.clone(),
                        paused: opts.start_paused,
                        cancelled: false,
                        expanded: false,
                        chapter_urls: Vec::new(),
                        chapters: HashMap::new(),
                        formats: HashMap::new(),
                        statuses: HashMap::new(),
                    },
                );
                0
            };

            let grp = &mut self.groups[grp_idx];
            grp.source = job.source.clone();
            grp.cancelled = false;
            if opts.start_paused {
                grp.paused = true;
            }
            if !grp.chapters.contains_key(&key) {
                grp.chapter_urls.push(key.clone());
            }
            grp.chapters.insert(key.clone(), job.chapter.clone());
            grp.formats.insert(key.clone(), job.format);
            grp.statuses.insert(key.clone(), QueueStatus::Queued);

            if self.queue.iter().any(|item| item.url() == key) {
                continue;
            }
            self.states.insert(key, QueueStatus::Queued);
            if opts.high_priority {
                let pos = insert_at.min(self.queue.len());
                self.queue.insert(pos, job);
                insert_at += 1;
            } else {
                self.queue.push_back(job);
            }
        }
        self.persist_groups();
        cx.notify();
        self.schedule_next(cx);
    }

    pub fn toggle_group_pause(&mut self, source_id: &str, title: &str, cx: &mut Context<Self>) {
        let Some(grp) = self
            .groups
            .iter_mut()
            .find(|g| g.source.id == source_id && g.title == title)
        else {
            return;
        };
        grp.paused = !grp.paused;
        let resumed = !grp.paused;
        self.persist_groups();
        cx.notify();
        if resumed {
            self.schedule_next(cx);
        }
    }

    pub fn retry_group(&mut self, source_id: &str, title: &str, cx: &mut Context<Self>) {
        let Some(grp) = self
            .groups
            .iter_mut()
            .find(|g| g.source.id == source_id && g.title == title)
        else {
            return;
        };
        if !grp.source.installed {
            return;
        }
        grp.paused = false;
        grp.cancelled = false;
        let mut jobs_to_requeue = Vec::new();
        for url in &grp.chapter_urls {
            if matches!(
                grp.statuses.get(url),
                Some(QueueStatus::Failed(_) | QueueStatus::Cancelled)
            ) {
                grp.statuses.insert(url.clone(), QueueStatus::Queued);
                self.states.insert(url.clone(), QueueStatus::Queued);
                if !self.queue.iter().any(|item| item.url() == *url) {
                    if let Some(ch) = grp.chapters.get(url) {
                        jobs_to_requeue.push(QueueItem {
                            source: grp.source.clone(),
                            title: grp.title.clone(),
                            manga: grp.manga.clone(),
                            chapter: ch.clone(),
                            format: grp.formats.get(url).copied().flatten(),
                        });
                    }
                }
            }
        }
        for job in jobs_to_requeue {
            self.queue.push_back(job);
        }
        self.persist_groups();
        cx.notify();
        self.schedule_next(cx);
    }

    /// Cancels active/queued chapters in a manga group while preserving the entry under Cancelled.
    pub fn cancel_group(&mut self, source_id: &str, title: &str, cx: &mut Context<Self>) {
        let Some(grp) = self
            .groups
            .iter_mut()
            .find(|g| g.source.id == source_id && g.title == title)
        else {
            return;
        };
        grp.paused = false;
        grp.cancelled = true;
        let urls = grp.chapter_urls.clone();
        for url in urls {
            if !matches!(grp.statuses.get(&url), Some(QueueStatus::Done)) {
                grp.statuses.insert(url.clone(), QueueStatus::Cancelled);
                if self.active_urls.contains(&url) {
                    self.cancelled.insert(url.clone());
                } else {
                    self.queue.retain(|item| item.url() != url);
                }
                self.states.remove(&url);
            }
        }
        self.persist_groups();
        cx.notify();
    }

    /// Permanently removes a finished or cancelled group card from the Status list.
    pub fn dismiss_group(&mut self, source_id: &str, title: &str, cx: &mut Context<Self>) {
        self.groups
            .retain(|g| !(g.source.id == source_id && g.title == title));
        self.persist_groups();
        cx.notify();
    }

    pub fn clear_completed(&mut self, cx: &mut Context<Self>) {
        self.groups.retain(|g| !g.is_completed());
        self.persist_groups();
        cx.notify();
    }

    pub fn cancel(&mut self, url: &str, cx: &mut Context<Self>) {
        if self.active_urls.contains(url) {
            self.cancelled.insert(url.to_string());
        } else if let Some(idx) = self.queue.iter().position(|item| item.url() == url) {
            self.queue.remove(idx);
        }
        self.states.remove(url);
        for grp in &mut self.groups {
            if grp.statuses.contains_key(url) {
                grp.statuses.insert(url.to_string(), QueueStatus::Cancelled);
            }
        }
        self.persist_groups();
        cx.notify();
    }

    pub fn set_concurrency(&mut self, n: usize, cx: &mut Context<Self>) {
        self.max_concurrent = n.clamp(1, 4);
        cx.notify();
        self.schedule_next(cx);
    }

    fn set_group_chapter_status(&mut self, source_id: &str, title: &str, url: &str, status: QueueStatus) {
        if let Some(grp) = self
            .groups
            .iter_mut()
            .find(|g| g.source.id == source_id && g.title == title)
        {
            grp.statuses.insert(url.to_string(), status);
        }
    }

    fn schedule_next(&mut self, cx: &mut Context<Self>) {
        while self.active_urls.len() < self.max_concurrent {
            let Some(pos) = self.queue.iter().position(|item| {
                let k = item.url();
                !self.active_urls.contains(&k)
                    && self.states.get(&k) == Some(&QueueStatus::Queued)
                    && !self.is_group_paused(&item.source.id, &item.title)
            }) else {
                break;
            };
            let current = self.queue[pos].clone();
            let key = current.url();
            self.active_urls.insert(key.clone());
            self.states.insert(key.clone(), QueueStatus::Running(0, 0));
            self.set_group_chapter_status(
                &current.source.id,
                &current.title,
                &key,
                QueueStatus::Running(0, 0),
            );

            cx.spawn(async move |weak, cx| {
                let outcome = run_job(&current, &weak, cx).await;
                let _ = weak.update(cx, |dl, cx| {
                    dl.active_urls.remove(&key);
                    let aborted = dl.cancelled.remove(&key);
                    match outcome {
                        Ok(()) => {
                            dl.queue.retain(|item| item.url() != key);
                            dl.states.remove(&key);
                            dl.completed_gen += 1;
                            let ch_dir = episode_dir_name(&current.chapter);
                            dl.last_completed = Some((
                                current.source.id.clone(),
                                current.title.clone(),
                                ch_dir,
                            ));
                            dl.set_group_chapter_status(
                                &current.source.id,
                                &current.title,
                                &key,
                                QueueStatus::Done,
                            );
                        }
                        Err(_) if aborted => {
                            dl.queue.retain(|item| item.url() != key);
                            delete(&current.source, &current.title, &current.chapter);
                            dl.set_group_chapter_status(
                                &current.source.id,
                                &current.title,
                                &key,
                                QueueStatus::Cancelled,
                            );
                        }
                        Err(err) => {
                            if let Some(idx) = dl.queue.iter().position(|item| item.url() == key) {
                                let failed = dl.queue.remove(idx).unwrap();
                                dl.queue.push_back(failed);
                            }
                            dl.states.insert(key.clone(), QueueStatus::Failed(err.clone()));
                            dl.set_group_chapter_status(
                                &current.source.id,
                                &current.title,
                                &key,
                                QueueStatus::Failed(err),
                            );
                        }
                    }
                    dl.persist_groups();
                    cx.notify();
                    dl.schedule_next(cx);
                });
            })
            .detach();
        }
    }

    pub fn notify_saved_changed(&mut self, cx: &mut Context<Self>) {
        self.completed_gen += 1;
        self.saved_gen = u64::MAX;
        self.refresh_saved();
        cx.notify();
    }

    fn refresh_saved(&mut self) {
        if self.saved_gen != self.completed_gen {
            self.saved_cache = scan();
            self.saved_gen = self.completed_gen;
        }
    }
}

async fn wait_if_paused(
    source_id: &str,
    title: &str,
    key: &str,
    weak: &gpui::WeakEntity<DownloadManager>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    loop {
        let (cancelled, paused) = weak
            .read_with(cx, |dl, _| {
                (dl.cancelled.contains(key), dl.is_group_paused(source_id, title))
            })
            .unwrap_or((true, false));
        if cancelled {
            return Err("Cancelled".into());
        }
        if !paused {
            return Ok(());
        }
        cx.background_executor()
            .timer(std::time::Duration::from_millis(250))
            .await;
    }
}

async fn download_page_with_retry(
    source: &SourceHandle,
    page: &Value,
    cx: &mut AsyncApp,
) -> Result<Vec<u8>, String> {
    if let Some(hit) = crate::page_cache::get(&page.to_string()) {
        return Ok(hit);
    }
    let mut last_err = String::new();
    for attempt in 0..=PAGE_MAX_RETRIES {
        if attempt > 0 {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(450 * attempt as u64))
                .await;
        }
        match source.call(cx, "download", json!({ "page": page })).await {
            Ok(reply) => {
                let Some(path_str) = reply.as_str() else {
                    last_err = "no file from host".into();
                    continue;
                };
                let tmp_file = PathBuf::from(path_str);
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        let content = std::fs::read(&tmp_file).map_err(|e| e.to_string());
                        let _ = std::fs::remove_file(&tmp_file);
                        content
                    })
                    .await;
                match res {
                    Ok(bytes) if !bytes.is_empty() => return Ok(bytes),
                    Ok(_) => last_err = "empty page file".into(),
                    Err(e) => last_err = e,
                }
            }
            Err(e) => last_err = e,
        }
    }
    Err(last_err)
}

async fn run_job(
    job: &QueueItem,
    weak: &gpui::WeakEntity<DownloadManager>,
    cx: &mut AsyncApp,
) -> Result<(), String> {
    let key = job.url();
    wait_if_paused(&job.source.id, &job.title, &key, weak, cx).await?;

    let use_cbz = job.format.unwrap_or_else(default_format) == ArchiveFormat::Cbz;
    let series_root = series_dl_dir(&job.source, &job.title).ok_or("No downloads folder")?;
    let ch_name = episode_dir_name(&job.chapter);
    let dest_dir = series_root.join(&ch_name);
    if dest_dir.is_dir() || list_completed_chapters(&series_root).contains(&ch_name) {
        return Ok(());
    }

    let tmp_dir = series_root.join(format!("{ch_name}{TEMP_DIR_TAG}"));
    std::fs::create_dir_all(&tmp_dir).map_err(|e| format!("{}: {e}", tmp_dir.display()))?;

    let pages_reply = job.source.call(cx, "pages", json!({ "chapter": job.chapter })).await?;
    let page_list = pages_reply.as_array().cloned().unwrap_or_default();
    if page_list.is_empty() {
        return Err("Chapter returned zero pages".into());
    }

    let pad_w = page_list.len().to_string().len().max(3);

    for (pos, page) in page_list.iter().enumerate() {
        wait_if_paused(&job.source.id, &job.title, &key, weak, cx).await?;

        let file_stem = format!("{:0pad_w$}", pos + 1);
        let exists = std::fs::read_dir(&tmp_dir)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .any(|e| e.path().file_stem().is_some_and(|s| s == file_stem.as_str()));

        if !exists {
            let raw_bytes = download_page_with_retry(&job.source, page, cx).await?;
            let ext = image::guess_format(&raw_bytes)
                .ok()
                .and_then(|fmt| fmt.extensions_str().first().copied())
                .ok_or("Decoded page is not a valid image")?;
            let target_file = tmp_dir.join(format!("{file_stem}.{ext}"));
            cx.background_executor()
                .spawn(async move { std::fs::write(target_file, raw_bytes) })
                .await
                .map_err(|e| e.to_string())?;
        }

        let total = page_list.len();
        let done = pos + 1;
        let _ = weak.update(cx, |dl, cx| {
            let st = QueueStatus::Running(done, total);
            dl.states.insert(key.clone(), st.clone());
            dl.set_group_chapter_status(&job.source.id, &job.title, &key, st);
            cx.notify();
        });
    }

    wait_if_paused(&job.source.id, &job.title, &key, weak, cx).await?;

    if use_cbz {
        let part_file = series_root.join(format!("{ch_name}.cbz.part"));
        let final_cbz = series_root.join(format!("{ch_name}.cbz"));
        let staging = tmp_dir.clone();
        cx.background_executor()
            .spawn(async move {
                pack_directory_to_cbz(&staging, &part_file)?;
                std::fs::rename(&part_file, &final_cbz).map_err(|e| e.to_string())?;
                let _ = std::fs::remove_dir_all(&staging);
                Ok::<_, String>(())
            })
            .await?;
    } else {
        std::fs::rename(&tmp_dir, &dest_dir).map_err(|e| e.to_string())?;
    }

    update_sidecar_json(job);
    Ok(())
}

impl gpui::Render for DownloadManager {
    fn render(&mut self, _: &mut gpui::Window, cx: &mut Context<Self>) -> impl gpui::IntoElement {
        use crate::catalog::{chip, chip_button};
        use crate::{
            CLR_ACCENT, CLR_ACCENT_FG, CLR_BG, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED,
            CLR_RULE, CLR_SURFACE, CLR_TEXT, DANGER, R_LG, R_MD, R_SM, R_XS, SUB_RAIL_GAP, SUB_RAIL_W, u,
        };
        use gpui::{
            AnyElement, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
            StatefulInteractiveElement, Styled, div, prelude::FluentBuilder, relative,
        };

        self.ensure_history_loaded(cx);
        if self.active_tab == DlTab::Saved {
            self.refresh_saved();
        }

        let total_groups = self.groups.len();
        let active_groups = self.groups.iter().filter(|g| g.matches_filter(StatusFilter::Active)).count();
        let paused_groups = self.groups.iter().filter(|g| g.matches_filter(StatusFilter::Paused)).count();
        let failed_groups = self.groups.iter().filter(|g| g.matches_filter(StatusFilter::Failed)).count();
        let cancelled_groups = self.groups.iter().filter(|g| g.matches_filter(StatusFilter::Cancelled)).count();
        let done_groups = self.groups.iter().filter(|g| g.matches_filter(StatusFilter::Completed)).count();

        let subtitle = match (total_groups, self.active_urls.len(), failed_groups) {
            (0, _, _) => format!("Idle · {}× parallel chapters", self.max_concurrent),
            (n, active, 0) => format!(
                "{n} series · {active} active chapter{} · {}× parallel",
                if active == 1 { "" } else { "s" },
                self.max_concurrent
            ),
            (n, _, failed) => format!("{n} series · {failed} with failed chapters"),
        };

        let mut actions: Vec<AnyElement> = Vec::new();
        if done_groups > 0 && self.active_tab == DlTab::Status {
            actions.push(
                chip_button("dl-clear-done", "Clear completed", false)
                    .on_click(cx.listener(|dl, _, _, cx| dl.clear_completed(cx)))
                    .into_any_element(),
            );
        }
        actions.push(
            chip_button("dl-open-folder", "Open folder", false)
                .on_click(|_, _, cx| {
                    if let Some(root) = dir() {
                        let _ = std::fs::create_dir_all(&root);
                        cx.open_with_system(&root);
                    }
                })
                .into_any_element(),
        );

        let rail_items: [(DlTab, &'static str, &'static str, usize); 2] = [
            (DlTab::Status, "icons/download.svg", "Status", total_groups),
            (DlTab::Saved, "icons/folder-check.svg", "Saved Offline", self.saved_cache.len()),
        ];

        let max_c = self.max_concurrent;
        let nav_rail = div()
            .w(u(SUB_RAIL_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(u(4.0))
            .children(rail_items.into_iter().map(|(tab, icon, label, count)| {
                let active = self.active_tab == tab;
                div()
                    .id(SharedString::from(format!("dl-tab-{label}")))
                    .relative()
                    .h(u(40.0))
                    .px(u(12.0))
                    .rounded(u(R_MD))
                    .flex()
                    .items_center()
                    .gap(u(11.0))
                    .cursor_pointer()
                    .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED }))
                    .when(active, |d| {
                        d.bg(crate::rgb(CLR_HOVER))
                            .font_weight(FontWeight::MEDIUM)
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top(u(8.0))
                                    .bottom(u(8.0))
                                    .w(u(2.5))
                                    .rounded_r(u(1.0))
                                    .bg(crate::rgb(CLR_ACCENT)),
                            )
                    })
                    .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                    .child(
                        gpui::svg()
                            .path(icon)
                            .flex_none()
                            .size(u(17.0))
                            .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED })),
                    )
                    .child(div().flex_1().text_size(u(14.5)).child(label))
                    .when(count > 0, |d| {
                        d.child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(u(11.5))
                                .text_color(crate::rgb(if active { CLR_ACCENT_FG } else { CLR_FAINT }))
                                .child(format!("{count}")),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = tab;
                        if tab == DlTab::Saved {
                            this.saved_gen = u64::MAX;
                            this.refresh_saved();
                        }
                        cx.notify();
                    }))
            }))
            .child(
                div()
                    .mt(u(12.0))
                    .p(u(14.0))
                    .rounded(u(R_LG))
                    .bg(crate::rgb(CLR_SURFACE))
                    .flex()
                    .flex_col()
                    .gap(u(10.0))
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(crate::rgb(CLR_MUTED))
                            .child("PARALLEL CHAPTERS"),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(u(4.0))
                            .children([1usize, 2, 3, 4].into_iter().map(|n| {
                                let selected = max_c == n;
                                div()
                                    .id(("dl-conc", n))
                                    .flex_1()
                                    .h(u(30.0))
                                    .rounded(u(R_MD))
                                    .bg(crate::rgb(if selected { CLR_HOVER } else { CLR_BG }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(12.0))
                                    .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                    .text_color(crate::rgb(if selected { CLR_ACCENT_FG } else { CLR_MUTED }))
                                    .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                    .child(format!("{n}×"))
                                    .on_click(cx.listener(move |dl, _, _, cx| dl.set_concurrency(n, cx)))
                            })),
                    ),
            );

        let main_pane: AnyElement = match self.active_tab {
            DlTab::Status => {
                let current_filter = self.status_filter;
                let filter_specs: [(StatusFilter, &'static str, usize); 6] = [
                    (StatusFilter::All, "All", total_groups),
                    (StatusFilter::Active, "Downloading", active_groups),
                    (StatusFilter::Paused, "Paused", paused_groups),
                    (StatusFilter::Failed, "Failed", failed_groups),
                    (StatusFilter::Cancelled, "Cancelled", cancelled_groups),
                    (StatusFilter::Completed, "Completed", done_groups),
                ];

                let filter_bar = div()
                    .mb(u(12.0))
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(u(6.0))
                    .children(filter_specs.into_iter().map(|(flt, label, count)| {
                        let text = if count > 0 {
                            format!("{label} · {count}")
                        } else {
                            label.to_string()
                        };
                        chip(SharedString::from(format!("dl-flt-{label}")), text, current_filter == flt)
                            .on_click(cx.listener(move |dl, _, _, cx| {
                                dl.status_filter = flt;
                                cx.notify();
                            }))
                    }));

                let visible_indices: Vec<usize> = self
                    .groups
                    .iter()
                    .enumerate()
                    .filter(|(_, g)| g.matches_filter(current_filter))
                    .map(|(i, _)| i)
                    .collect();

                let body: AnyElement = if visible_indices.is_empty() {
                    let msg = if self.groups.is_empty() {
                        "No downloads yet. Open any manga and click Download to pick chapters or ranges."
                    } else {
                        "No series match this status filter."
                    };
                    div()
                        .p(u(28.0))
                        .rounded(u(R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .text_size(u(13.5))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(msg)
                        .into_any_element()
                } else {
                    let mut cards = Vec::with_capacity(visible_indices.len());
                    for g_idx in visible_indices {
                        let (
                            source,
                            title,
                            manga,
                            paused,
                            is_cancelled,
                            expanded,
                            chapter_urls,
                            chapters_map,
                            statuses,
                            counts,
                            completed,
                        ) = {
                            let g = &self.groups[g_idx];
                            (
                                g.source.clone(),
                                g.title.clone(),
                                g.manga.clone(),
                                g.paused,
                                g.is_cancelled(),
                                g.expanded,
                                g.chapter_urls.clone(),
                                g.chapters.clone(),
                                g.statuses.clone(),
                                g.counts(),
                                g.is_completed(),
                            )
                        };

                        let (done_n, active_n, failed_n, cancelled_n, queued_n) = counts;
                        let total_n = chapter_urls.len().max(1);
                        let progress = done_n as f32 / total_n as f32;
                        let pct = (progress * 100.0).round() as u32;

                        let thumb = manga["thumbnailUrl"].as_str().map(str::to_string);
                        let poster_img = self.cache.clone().and_then(|tex| {
                            self.covers.get(
                                &tex,
                                Some(CoverSource::Cover(source.clone())),
                                thumb.as_deref(),
                                |dl: &mut DownloadManager| &mut dl.covers,
                                cx,
                            )
                        });

                        let (tag_label, tag_color, status_line) = if completed {
                            (
                                "COMPLETED",
                                CLR_ACCENT_FG,
                                format!("{done_n} of {total_n} chapters saved"),
                            )
                        } else if is_cancelled {
                            (
                                "CANCELLED",
                                CLR_MUTED,
                                format!("{done_n}/{total_n} saved · {cancelled_n} cancelled"),
                            )
                        } else if paused {
                            (
                                "PAUSED",
                                CLR_MUTED,
                                format!("{done_n}/{total_n} chapters · paused"),
                            )
                        } else if failed_n > 0 && active_n == 0 {
                            (
                                "FAILED",
                                DANGER,
                                format!("{done_n}/{total_n} chapters · {failed_n} failed"),
                            )
                        } else if active_n > 0 {
                            let active_detail = chapter_urls
                                .iter()
                                .find_map(|u| match statuses.get(u) {
                                    Some(QueueStatus::Running(p_done, p_tot)) => {
                                        let ch_name = chapters_map
                                            .get(u)
                                            .and_then(|c| c["name"].as_str())
                                            .unwrap_or("Chapter");
                                        Some(if *p_tot == 0 {
                                            format!("{ch_name} · loading pages")
                                        } else {
                                            format!("{ch_name} · {p_done}/{p_tot} pages")
                                        })
                                    }
                                    _ => None,
                                })
                                .unwrap_or_default();
                            (
                                "DOWNLOADING",
                                CLR_ACCENT_FG,
                                format!("{done_n}/{total_n} chapters · {active_detail}"),
                            )
                        } else {
                            (
                                "QUEUED",
                                CLR_MUTED,
                                format!("{done_n}/{total_n} chapters · {queued_n} waiting"),
                            )
                        };

                        let sid_pause = source.id.clone();
                        let title_pause = title.clone();
                        let sid_retry = source.id.clone();
                        let title_retry = title.clone();
                        let sid_cancel = source.id.clone();
                        let title_cancel = title.clone();
                        let sid_dismiss = source.id.clone();
                        let title_dismiss = title.clone();
                        let open_folder = series_dl_dir(&source, &title);
                        let can_retry = (failed_n > 0 || is_cancelled) && source.installed;

                        let chapter_dropdown = expanded.then(|| {
                            let ch_rows = chapter_urls.iter().enumerate().map(|(c_idx, url)| {
                                let ch_name = chapters_map
                                    .get(url)
                                    .and_then(|c| c["name"].as_str())
                                    .unwrap_or("Chapter")
                                    .to_string();
                                let st = statuses.get(url).cloned().unwrap_or(QueueStatus::Queued);
                                let is_done = matches!(st, QueueStatus::Done);
                                let (badge_text, badge_color) = match &st {
                                    QueueStatus::Done => ("Saved".to_string(), CLR_ACCENT_FG),
                                    QueueStatus::Running(d, t) if paused => {
                                        (format!("Paused {d}/{t}"), CLR_MUTED)
                                    }
                                    QueueStatus::Running(d, t) => (
                                        if *t == 0 {
                                            "Loading…".to_string()
                                        } else {
                                            format!("{d}/{t}")
                                        },
                                        CLR_ACCENT_FG,
                                    ),
                                    QueueStatus::Cancelled => ("Cancelled".to_string(), CLR_FAINT),
                                    QueueStatus::Failed(_) => ("Failed".to_string(), DANGER),
                                    QueueStatus::Queued if paused => ("Paused".to_string(), CLR_MUTED),
                                    QueueStatus::Queued => ("Queued".to_string(), CLR_FAINT),
                                };

                                div()
                                    .id(("dl-ch-row", g_idx * 10_000 + c_idx))
                                    .px(u(10.0))
                                    .py(u(7.0))
                                    .rounded(u(R_SM))
                                    .bg(crate::rgb(if is_done { CLR_HOVER } else { CLR_SURFACE }))
                                    .flex()
                                    .items_center()
                                    .gap(u(10.0))
                                    .child(
                                        div()
                                            .size(u(18.0))
                                            .rounded(u(R_XS))
                                            .bg(crate::rgb(CLR_BG))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .child(if is_done {
                                                gpui::svg()
                                                    .path("icons/check.svg")
                                                    .size(u(12.0))
                                                    .text_color(crate::rgb(CLR_ACCENT_FG))
                                                    .into_any_element()
                                            } else {
                                                div()
                                                    .font_family(crate::fonts::mono())
                                                    .text_size(u(10.0))
                                                    .text_color(crate::rgb(CLR_FAINT))
                                                    .child(format!("{}", c_idx + 1))
                                                    .into_any_element()
                                            }),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(u(13.0))
                                            .font_weight(if is_done { FontWeight::MEDIUM } else { FontWeight::NORMAL })
                                            .text_color(crate::rgb(if is_done { CLR_TEXT } else { CLR_MUTED }))
                                            .child(ch_name),
                                    )
                                    .child(
                                        div()
                                            .flex_none()
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(11.0))
                                            .text_color(crate::rgb(badge_color))
                                            .child(badge_text),
                                    )
                            });

                            div()
                                .mt(u(12.0))
                                .p(u(8.0))
                                .rounded(u(R_MD))
                                .bg(crate::rgb(CLR_BG))
                                .flex()
                                .flex_col()
                                .gap(u(4.0))
                                .children(ch_rows)
                        });

                        cards.push(
                            div()
                                .id(("dl-manga", g_idx))
                                .p(u(16.0))
                                .rounded(u(R_LG))
                                .border_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .bg(crate::surface_sheen())
                                .shadow(crate::shadow_card())
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(u(14.0))
                                        .child(
                                            div()
                                                .flex_none()
                                                .rounded(u(R_MD))
                                                .overflow_hidden()
                                                .child(cover(poster_img, &title, 54.0, 78.0, 0)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .flex()
                                                .flex_col()
                                                .gap(u(6.0))
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(u(8.0))
                                                        .child(
                                                            div()
                                                                .flex_1()
                                                                .min_w_0()
                                                                .truncate()
                                                                .text_size(u(15.5))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(crate::rgb(CLR_TEXT))
                                                                .child(title.clone()),
                                                        )
                                                        .child(
                                                            div()
                                                                .flex_none()
                                                                .px(u(8.0))
                                                                .py(u(3.0))
                                                                .rounded(u(R_XS))
                                                                .bg(crate::rgb(CLR_BG))
                                                                .font_family(crate::fonts::mono())
                                                                .text_size(u(10.5))
                                                                .font_weight(FontWeight::SEMIBOLD)
                                                                .text_color(crate::rgb(tag_color))
                                                                .child(tag_label),
                                                        ),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .justify_between()
                                                        .gap(u(8.0))
                                                        .font_family(crate::fonts::mono())
                                                        .text_size(u(11.5))
                                                        .text_color(crate::rgb(CLR_MUTED))
                                                        .child(div().min_w_0().truncate().child(format!("{} · {}", source.name, status_line)))
                                                        .child(div().flex_none().child(format!("{pct}%"))),
                                                )
                                                .child(
                                                    div()
                                                        .h(u(4.0))
                                                        .rounded(u(2.0))
                                                        .bg(crate::rgb(CLR_LINE))
                                                        .child(
                                                            div()
                                                                .h_full()
                                                                .rounded(u(2.0))
                                                                .w(relative(progress))
                                                                .bg(crate::rgb(CLR_ACCENT)),
                                                        ),
                                                ),
                                        ),
                                )
                                .child(
                                    div()
                                        .mt(u(12.0))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(u(8.0))
                                        .child(
                                            div()
                                                .id(("dl-expand", g_idx))
                                                .h(u(30.0))
                                                .px(u(10.0))
                                                .rounded(u(R_MD))
                                                .bg(crate::rgb(CLR_BG))
                                                .flex()
                                                .items_center()
                                                .gap(u(6.0))
                                                .cursor_pointer()
                                                .text_size(u(12.5))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                                .child(
                                                    gpui::svg()
                                                        .path("icons/chevron.svg")
                                                        .size(u(13.0))
                                                        .text_color(crate::rgb(CLR_MUTED))
                                                        .when(!expanded, |d| {
                                                            d.with_transformation(gpui::Transformation::rotate(
                                                                gpui::Radians(-std::f32::consts::FRAC_PI_2),
                                                            ))
                                                        }),
                                                )
                                                .child(format!(
                                                    "{total_n} chapter{}",
                                                    if total_n == 1 { "" } else { "s" }
                                                ))
                                                .on_click(cx.listener(move |dl, _, _, cx| {
                                                    if let Some(g) = dl.groups.get_mut(g_idx) {
                                                        g.expanded = !g.expanded;
                                                    }
                                                    cx.notify();
                                                })),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(u(6.0))
                                                .when(!completed && !is_cancelled, |d| {
                                                    d.child(
                                                        chip_button(
                                                            ("dl-grp-pause", g_idx),
                                                            if paused { "Resume" } else { "Pause" },
                                                            paused,
                                                        )
                                                        .on_click(cx.listener(move |dl, _, _, cx| {
                                                            dl.toggle_group_pause(&sid_pause, &title_pause, cx);
                                                        })),
                                                    )
                                                })
                                                .when(can_retry, |d| {
                                                    d.child(
                                                        chip_button(
                                                            ("dl-grp-retry", g_idx),
                                                            if is_cancelled { "Re-download" } else { "Retry" },
                                                            false,
                                                        )
                                                        .on_click(cx.listener(move |dl, _, _, cx| {
                                                            dl.retry_group(&sid_retry, &title_retry, cx);
                                                        })),
                                                    )
                                                })
                                                .when(completed, |d| {
                                                    d.when_some(open_folder, |d, p| {
                                                        d.child(
                                                            chip_button(("dl-grp-open", g_idx), "Show", false)
                                                                .on_click(move |_, _, cx| cx.open_with_system(&p)),
                                                        )
                                                    })
                                                })
                                                .when(!completed && !is_cancelled, |d| {
                                                    d.child(
                                                        chip_button(("dl-grp-cancel", g_idx), "Cancel", false)
                                                            .on_click(cx.listener(move |dl, _, _, cx| {
                                                                dl.cancel_group(&sid_cancel, &title_cancel, cx);
                                                            })),
                                                    )
                                                })
                                                .when(completed || is_cancelled, |d| {
                                                    d.child(
                                                        chip_button(("dl-grp-dismiss", g_idx), "Dismiss", false)
                                                            .on_click(cx.listener(move |dl, _, _, cx| {
                                                                dl.dismiss_group(&sid_dismiss, &title_dismiss, cx);
                                                            })),
                                                    )
                                                }),
                                        ),
                                )
                                .children(chapter_dropdown),
                        );
                    }

                    div()
                        .flex()
                        .flex_col()
                        .gap(u(10.0))
                        .children(cards)
                        .into_any_element()
                };

                div()
                    .flex()
                    .flex_col()
                    .child(filter_bar)
                    .child(body)
                    .into_any_element()
            }
            DlTab::Saved => {
                if self.saved_cache.is_empty() {
                    div()
                        .p(u(28.0))
                        .rounded(u(R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .text_size(u(13.5))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child("No downloaded chapters found in your downloads folder yet.")
                        .into_any_element()
                } else {
                    let mut rows = Vec::with_capacity(self.saved_cache.len());
                    for i in 0..self.saved_cache.len() {
                        let (title, source_dir, open_path, del_path, count, thumb) = {
                            let hit = &self.saved_cache[i];
                            (
                                hit.title.clone(),
                                hit.source_dir.clone(),
                                hit.path.clone(),
                                hit.path.clone(),
                                hit.names.len(),
                                hit.saved["manga"]["thumbnailUrl"].as_str().map(str::to_string),
                            )
                        };
                        let poster_img = self.cache.clone().and_then(|tex| {
                            self.covers.get(
                                &tex,
                                None,
                                thumb.as_deref(),
                                |dl: &mut DownloadManager| &mut dl.covers,
                                cx,
                            )
                        });
                        rows.push(
                            div()
                                .p(u(14.0))
                                .rounded(u(R_LG))
                                .border_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .bg(crate::surface_sheen())
                                .shadow(crate::shadow_card())
                                .flex()
                                .items_center()
                                .gap(u(14.0))
                                .child(
                                    div()
                                        .flex_none()
                                        .rounded(u(R_MD))
                                        .overflow_hidden()
                                        .child(cover(poster_img, &title, 46.0, 66.0, 0)),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(u(3.0))
                                        .child(
                                            div()
                                                .text_size(u(14.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .truncate()
                                                .child(title),
                                        )
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(11.5))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child(format!(
                                                    "{source_dir} · {count} chapter{}",
                                                    if count == 1 { "" } else { "s" }
                                                )),
                                        ),
                                )
                                .child(
                                    chip_button(("saved-open", i), "Open folder", false)
                                        .on_click(move |_, _, cx| cx.open_with_system(&open_path)),
                                )
                                .child(
                                    chip_button(("saved-del", i), "Delete", false).on_click(
                                        cx.listener(move |dl, _, _, cx| {
                                            let _ = std::fs::remove_dir_all(&del_path);
                                            dl.notify_saved_changed(cx);
                                        }),
                                    ),
                                ),
                        );
                    }
                    div()
                        .flex()
                        .flex_col()
                        .gap(u(8.0))
                        .children(rows)
                        .into_any_element()
                }
            }
        };

        crate::screen_frame("downloads")
            .child(crate::screen_banner("Downloads", subtitle, actions))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .gap(u(SUB_RAIL_GAP))
                    .child(nav_rail)
                    .child(div().flex_1().min_w_0().child(main_pane)),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_sanitized_chapter_names() {
        assert_eq!(sanitize_filename(" ..Kuroha: Vol.1 / Ch.2?.. ", 240), "Kuroha_ Vol.1 _ Ch.2_");
        assert_eq!(sanitize_filename("...", 240), "(invalid)");
        assert_eq!(sanitize_filename("ééé", 4), "éé");
        assert_eq!(episode_dir_name(&json!({ "name": "Ch. 1", "scanlator": "Team" })), "Team_Ch. 1");
        assert_eq!(episode_dir_name(&json!({ "name": "Ch. 1", "scanlator": "" })), "Ch. 1");
        assert_eq!(episode_dir_name(&json!({ "name": " " })), "Chapter");
    }

    #[test]
    fn test_chapter_range_parser() {
        let chaps = vec![
            json!({ "chapterNumber": 5.0 }),
            json!({ "chapterNumber": 4.0 }),
            json!({ "chapterNumber": 3.0 }),
            json!({ "chapterNumber": 2.0 }),
            json!({ "chapterNumber": 1.0 }),
        ];
        assert_eq!(parse_chapter_range("1, 3-4", &chaps), vec![4, 2, 1]);
        assert_eq!(parse_chapter_range("all", &chaps), vec![4, 3, 2, 1, 0]);
        assert_eq!(parse_chapter_range("5-2", &chaps), vec![3, 2, 1, 0]);
        assert_eq!(parse_chapter_range("", &chaps), Vec::<usize>::new());
    }

    #[test]
    fn test_cbz_archive_roundtrip() {
        let root = std::env::temp_dir().join(format!("kuroha-test-{}", std::process::id()));
        let pages_dir = root.join("pages");
        std::fs::create_dir_all(&pages_dir).unwrap();
        std::fs::write(pages_dir.join("002.jpg"), b"two").unwrap();
        std::fs::write(pages_dir.join("001.png"), b"one").unwrap();
        let cbz_file = root.join("Ch. 1.cbz");
        pack_directory_to_cbz(&pages_dir, &cbz_file).unwrap();
        assert_eq!(
            list_completed_chapters(&root),
            HashSet::from(["Ch. 1".to_string(), "pages".to_string()])
        );
        let descriptors = extract_archive_pages(&cbz_file).unwrap();
        let archive = MappedArchive::open(&cbz_file).unwrap();
        let extracted: Vec<_> = descriptors
            .iter()
            .map(|entry| archive.read_entry(entry["entry"].as_str().unwrap()).unwrap())
            .collect();
        assert_eq!(extracted, vec![b"one".to_vec(), b"two".to_vec()]);
        let _ = std::fs::remove_dir_all(&root);
    }
}
