//! LibraryEntry detail drawer: metadata hero, scanlator/category pickers, and virtualized chapter list.

use crate::covers::{CoverStore, CoverSource};
use crate::images::TextureCache;
use crate::controls::{InputSignal, InputField, SegmentControl};
use crate::store::{LibraryStore, initial_hidden_groups, epoch_ms, group_chapter_counts, filter_visible_chapters};
use crate::{
    CLR_ACCENT, CLR_ACCENT_FG, CLR_BG, CLR_BODY, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_RULE, CLR_SURFACE, SourceHandle, CLR_TEXT, pill, u,
};
use gpui::{
    AnimationExt as _,
    AnyElement, App, AppContext, Bounds, Context, Corners, Entity, EventEmitter, FocusHandle,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListState,
    ObjectFit, ParentElement, Point, Render, ScrollHandle, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Window, canvas, div, fill, img,
    list, point, prelude::FluentBuilder, px, relative, size,
};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

const DRAWER_PAD: f32 = 24.0;
pub const DRAWER_PANEL_W: f32 = 468.0;

pub enum DrawerSignal {
    Back,
    Read {
        chapters: Arc<Vec<Value>>,
        index: usize,
        page: usize,
    },
    MigrationView,
}

#[derive(Clone, Copy)]
enum ListRow {
    Hero,
    Toolbar,
    Chapter(usize),
    Empty,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ChapterFilter {
    All,
    Unread,
    Bookmarked,
    Offline,
}

struct CategoryPopover {
    open: bool,
    closed_at: Option<Instant>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    prev_focus: Option<FocusHandle>,
    typeahead: String,
    typed_at: Option<Instant>,
}

impl CategoryPopover {
    fn new(cx: &mut Context<SeriesDrawer>) -> Self {
        Self {
            open: false,
            closed_at: None,
            scroll: ScrollHandle::new(),
            focus: cx.focus_handle(),
            prev_focus: None,
            typeahead: String::new(),
            typed_at: None,
        }
    }
}

struct ChapterIndex {
    filtered: Arc<Vec<Value>>,
    row_indices: Vec<usize>,
    completion_mask: Vec<bool>,
    saved_marks: BTreeSet<String>,
    revision: u64,
    built_revision: Option<u64>,
}

impl Default for ChapterIndex {
    fn default() -> Self {
        Self {
            filtered: Arc::default(),
            row_indices: Vec::new(),
            completion_mask: Vec::new(),
            saved_marks: BTreeSet::new(),
            revision: 0,
            built_revision: None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DlSelectMode {
    Unread,
    NextUnread,
    FirstN,
    CustomRange,
    All,
}

struct DownloadModalState {
    open: bool,
    mode: DlSelectMode,
    mode_seg: SegmentControl,
    count: usize,
    range_input: Entity<InputField>,
    format: Option<crate::downloads::ArchiveFormat>,
    fmt_seg: SegmentControl,
    skip_existing: bool,
    high_priority: bool,
    start_paused: bool,
}

impl DownloadModalState {
    fn new(cx: &mut Context<SeriesDrawer>) -> Self {
        let range_input = cx.new(|cx| {
            let mut f = InputField::new("e.g. 1, 3, 5-10, 12.5 or all", cx);
            f.icon = false;
            f
        });
        cx.observe(&range_input, |_, _, cx| cx.notify()).detach();
        Self {
            open: false,
            mode: DlSelectMode::Unread,
            mode_seg: SegmentControl::new(&["Unread", "Next N", "First N", "Range", "All"], 0),
            count: 10,
            range_input,
            format: None,
            fmt_seg: SegmentControl::new(&["Default", "CBZ", "Folder"], 0),
            skip_existing: true,
            high_priority: false,
            start_paused: false,
        }
    }
}

pub struct SeriesDrawer {
    pub source: SourceHandle,
    cache: Entity<TextureCache>,
    store: Entity<LibraryStore>,
    covers: CoverStore,
    pub manga: Value,
    all_chapters: Arc<Vec<Value>>,
    offline_only: bool,
    hidden_groups: Vec<String>,
    groups_picked: bool,
    group_menu_open: bool,
    group_menu_closed_at: Option<Instant>,
    index: ChapterIndex,
    search: Entity<InputField>,
    list_state: ListState,
    last_zoom: f32,
    row_plan: Vec<ListRow>,
    status_note: SharedString,
    errored: bool,
    refreshing: bool,
    downloaded_names: HashSet<String>,
    cat_popover: CategoryPopover,
    dl_modal: DownloadModalState,
    save_modal_open: bool,
    edit_meta_open: bool,
    meta_title_input: Entity<InputField>,
    meta_author_input: Entity<InputField>,
    meta_cover_input: Entity<InputField>,
    meta_desc_input: Entity<InputField>,
    context_menu: Option<(usize, Point<gpui::Pixels>)>,
    tracking_drawer: Option<Entity<crate::tracking::TrackerPanel>>,
    query: String,
    chapter_filter: ChapterFilter,
    desc_expanded: bool,
    group_counts: Vec<(String, usize)>,
    desc_blocks: Vec<crate::rich::RichBlock>,
    dl_completed_gen: u64,
    had_active_dl: bool,
    unread_dl_count: usize,
    unread_dl_dirty: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DrawerSignal> for SeriesDrawer {}

impl SeriesDrawer {
    pub fn new(src: SourceHandle, img_cache: Entity<TextureCache>, st: Entity<LibraryStore>, item: Value, cx: &mut Context<Self>) -> Self {
        Self::init(src, img_cache, st, item, None, cx)
    }

    pub fn local(
        src: SourceHandle,
        img_cache: Entity<TextureCache>,
        st: Entity<LibraryStore>,
        item: Value,
        list: Vec<Value>,
        cx: &mut Context<Self>,
    ) -> Self {
        Self::init(src, img_cache, st, item, Some(list), cx)
    }

    fn init(
        src: SourceHandle,
        img_cache: Entity<TextureCache>,
        st: Entity<LibraryStore>,
        item: Value,
        local_list: Option<Vec<Value>>,
        cx: &mut Context<Self>,
    ) -> Self {
        let is_local = local_list.is_some();
        let url_str = item["url"].as_str().unwrap_or_default();
        let title_str = item["title"].as_str().unwrap_or_default();
        let existing = st.read(cx).get(&src.id, url_str).cloned();
        let filter_box = cx.new(|cx| InputField::new("Search chapters…", cx));

        let dl_entity = crate::downloads::get(cx);
        let (done_gen, active_dl) = {
            let guard = dl_entity.read(cx);
            (guard.completed_gen, guard.has_pending_for(&src.id, title_str))
        };

        let subs = vec![
            cx.observe(&st, |view, _, cx| view.mark_dirty(cx)),
            cx.subscribe(&filter_box, |_, _, _: &InputSignal, cx| cx.notify()),
            cx.observe(&filter_box, |view, inp, cx| {
                let needle = inp.read(cx).text.trim().to_lowercase();
                if needle != view.query {
                    view.query = needle;
                    view.mark_dirty(cx);
                }
            }),
            cx.observe(&dl_entity, |view, dl, cx| view.sync_downloads(dl, cx)),
        ];

        let note = match (is_local, src.installed) {
            (true, _) | (_, true) => String::new(),
            (false, false) => format!("{} is not installed — displaying cached metadata.", src.name),
        };

        let cached_dl = crate::downloads::downloaded(&src, title_str);
        let chapters_arc = local_list
            .map(Arc::new)
            .or_else(|| existing.as_ref().map(|entry| entry.chapters.clone()))
            .unwrap_or_default();
        let counts = group_chapter_counts(&chapters_arc);
        let parsed_desc = item["description"]
            .as_str()
            .map(strip_alternate_titles)
            .filter(|txt| !txt.trim().is_empty())
            .map(|txt| crate::rich::parse(&txt))
            .unwrap_or_default();

        let mut view = Self {
            source: src,
            cache: img_cache,
            store: st,
            covers: CoverStore::default(),
            manga: item,
            all_chapters: chapters_arc,
            offline_only: is_local,
            hidden_groups: if is_local {
                Vec::new()
            } else {
                existing.as_ref().map(|entry| entry.hidden()).unwrap_or_default()
            },
            groups_picked: is_local || existing.as_ref().is_some_and(|entry| entry.groups_locked),
            group_menu_open: crate::is_demo_active() == "series-menu",
            group_menu_closed_at: None,
            index: ChapterIndex::default(),
            search: filter_box,
            list_state: ListState::new(0, ListAlignment::Top, u(800.0)),
            last_zoom: 0.0,
            row_plan: Vec::new(),
            status_note: note.into(),
            errored: false,
            refreshing: false,
            downloaded_names: cached_dl,
            cat_popover: CategoryPopover::new(cx),
            dl_modal: DownloadModalState::new(cx),
            save_modal_open: false,
            edit_meta_open: false,
            meta_title_input: cx.new(|cx| { let mut f = InputField::new("Custom title override…", cx); f.icon = false; f }),
            meta_author_input: cx.new(|cx| { let mut f = InputField::new("Custom author override…", cx); f.icon = false; f }),
            meta_cover_input: cx.new(|cx| { let mut f = InputField::new("Custom cover image URL…", cx); f.icon = false; f }),
            meta_desc_input: cx.new(|cx| { let mut f = InputField::new("Custom synopsis override…", cx); f.icon = false; f }),
            context_menu: None,
            tracking_drawer: None,
            query: String::new(),
            chapter_filter: ChapterFilter::All,
            desc_expanded: false,
            group_counts: counts,
            desc_blocks: parsed_desc,
            dl_completed_gen: done_gen,
            had_active_dl: active_dl,
            unread_dl_count: 0,
            unread_dl_dirty: true,
            _subs: subs,
        };
        view.refresh_from_source(cx);
        view
    }

    fn is_novel(&self) -> bool {
        self.source.id.starts_with(crate::store::NOVEL_SOURCE_PREFIX)
    }

    fn refresh_from_source(&mut self, cx: &mut Context<Self>) {
        if self.refreshing || self.offline_only || !self.source.installed {
            return;
        }
        if self.is_novel() {
            let plugin_id = self
                .source
                .id
                .strip_prefix(crate::store::NOVEL_SOURCE_PREFIX)
                .unwrap_or_default()
                .to_string();
            let novel_path = self.manga_url().to_string();
            let existing = self.manga.clone();
            self.refreshing = true;
            self.errored = false;
            self.status_note = if self.all_chapters.is_empty() {
                "loading chapters…".into()
            } else {
                "".into()
            };
            cx.notify();

            cx.spawn(async move |weak, cx| {
                let res = cx
                    .background_executor()
                    .spawn(async move {
                        if plugin_id == "__local_epub__" {
                            let book = crate::services::novel_addon::parse_epub(
                                std::path::Path::new(&novel_path),
                            )?;
                            let title = if book.title.is_empty() {
                                existing["title"].as_str().unwrap_or("EPUB").to_string()
                            } else {
                                book.title
                            };
                            let manga_val = json!({
                                "title": title,
                                "url": novel_path,
                                "thumbnailUrl": existing["thumbnailUrl"].as_str().unwrap_or(""),
                                "author": book.author.unwrap_or_default(),
                                "description": book.description.unwrap_or_default(),
                                "genre": [],
                                "status": 2,
                                "_is_novel": true,
                            });
                            let chapters: Vec<Value> = book
                                .chapters
                                .into_iter()
                                .enumerate()
                                .rev()
                                .map(|(i, c)| {
                                    json!({
                                        "url": c.href,
                                        "name": c.title,
                                        "chapterNumber": (i + 1) as f32,
                                        "dateUpload": 0,
                                    })
                                })
                                .collect();
                            Ok::<(Value, Vec<Value>), String>((manga_val, chapters))
                        } else {
                            let details = crate::services::novel_addon::get_details(
                                &plugin_id,
                                &novel_path,
                            )?;
                            let title = if details.name.is_empty() {
                                existing["title"].as_str().unwrap_or("Untitled").to_string()
                            } else {
                                details.name
                            };
                            let cover = if details.cover.is_empty() {
                                existing["thumbnailUrl"].as_str().unwrap_or("").to_string()
                            } else {
                                details.cover
                            };
                            let status_code = match details
                                .status
                                .as_deref()
                                .unwrap_or("")
                                .to_ascii_lowercase()
                                .as_str()
                            {
                                s if s.contains("ongoing") || s.contains("publishing") => 1,
                                s if s.contains("complete") || s.contains("finished") => 2,
                                s if s.contains("hiatus") => 6,
                                s if s.contains("cancel") || s.contains("dropped") => 5,
                                _ => 0,
                            };
                            let manga_val = json!({
                                "title": title,
                                "url": novel_path,
                                "thumbnailUrl": cover,
                                "author": details.author.unwrap_or_default(),
                                "description": details.summary.unwrap_or_default(),
                                "genre": details.genres,
                                "status": status_code,
                                "_is_novel": true,
                            });
                            // Reverse so newest chapter is at index 0 and Chapter 1 is at the end,
                            // matching SeriesDrawer's newest-first convention.
                            let chapters: Vec<Value> = details
                                .chapters
                                .into_iter()
                                .enumerate()
                                .rev()
                                .map(|(i, c)| {
                                    json!({
                                        "url": c.path,
                                        "name": c.name,
                                        "chapterNumber": c.chapter_number.unwrap_or((i + 1) as f32),
                                        "dateUpload": 0,
                                    })
                                })
                                .collect();
                            Ok((manga_val, chapters))
                        }
                    })
                    .await;

                let _ = weak.update(cx, |view, cx| {
                    view.refreshing = false;
                    match res {
                        Ok((manga_val, chapters)) => {
                            view.manga = manga_val;
                            view.desc_blocks = view.manga["description"]
                                .as_str()
                                .map(strip_alternate_titles)
                                .filter(|txt| !txt.trim().is_empty())
                                .map(|txt| crate::rich::parse(&txt))
                                .unwrap_or_default();
                            view.all_chapters = Arc::new(chapters);
                            view.group_counts = group_chapter_counts(&view.all_chapters);
                            view.mark_dirty(cx);
                            view.status_note = "".into();
                            view.persist_if_saved(cx, |_| {});
                        }
                        Err(err) => {
                            view.errored = true;
                            view.status_note = err.into();
                        }
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let stored = self
            .store
            .read(cx)
            .get(&self.source.id, self.manga_url())
            .map(|entry| entry.manga.clone());
        let req_body = json!({
            "manga": stored.as_ref().unwrap_or(&self.manga),
            "chapters": &*self.all_chapters,
        });

        let src = self.source.clone();
        self.refreshing = true;
        self.errored = false;
        self.status_note = if self.all_chapters.is_empty() {
            "loading chapters…".into()
        } else {
            "".into()
        };
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let reply = src.call(cx, "update", req_body).await;
            let _ = weak.update(cx, |view, cx| {
                view.refreshing = false;
                match reply {
                    Ok(payload) => {
                        view.manga = payload["manga"].clone();
                        view.desc_blocks = view.manga["description"]
                            .as_str()
                            .map(strip_alternate_titles)
                            .filter(|txt| !txt.trim().is_empty())
                            .map(|txt| crate::rich::parse(&txt))
                            .unwrap_or_default();
                        view.all_chapters = Arc::new(payload["chapters"].as_array().cloned().unwrap_or_default());
                        view.group_counts = group_chapter_counts(&view.all_chapters);

                        if !view.groups_picked {
                            let active_ch = view
                                .store
                                .read(cx)
                                .get(&view.source.id, view.manga_url())
                                .and_then(|entry| entry.progress.as_ref().map(|p| p.ep_url.clone()));
                            view.hidden_groups = initial_hidden_groups(&view.all_chapters, active_ch.as_deref());
                        }

                        view.mark_dirty(cx);
                        view.status_note = "".into();
                        view.persist_if_saved(cx, |_| {});

                        if crate::demo().is_some()
                            && !view.all_chapters.is_empty()
                            && !crate::is_demo_active().starts_with("series")
                        {
                            cx.emit(DrawerSignal::Read {
                                chapters: view.all_chapters.clone(),
                                index: view.all_chapters.len() - 1,
                                page: 0,
                            });
                        }
                    }
                    Err(err) => {
                        view.errored = true;
                        view.status_note = err.into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn persist_if_saved(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::store::LibraryEntry)) {
        let source = self.source.clone();
        let manga = self.manga.clone();
        let chapters = self.all_chapters.clone();
        let hidden = self.hidden_groups.clone();
        let chosen = self.groups_picked;

        self.store.update(cx, |store, cx| {
            let url = manga["url"].as_str().unwrap_or_default();
            if store.get(&source.id, url).is_some() {
                store.update(&source.id, &source.name, &manga, cx, |s| {
                    let mut merged_manga = manga.clone();
                    if let (Some(old_obj), Some(new_obj)) =
                        (s.manga.as_object(), merged_manga.as_object_mut())
                    {
                        for (k, v) in old_obj {
                            if k.starts_with("_gd_") && !new_obj.contains_key(k) {
                                new_obj.insert(k.clone(), v.clone());
                            }
                        }
                    }
                    s.manga = merged_manga;
                    s.chapters = chapters;
                    s.muted_groups = hidden;
                    s.groups_locked = chosen;
                    crate::data::gdrive_sync::resolve_synced_chapter_progress(s);
                    f(s);
                });
            }
        });
    }

    fn toggle_pinned(&mut self, cx: &mut Context<Self>) {
        let src = self.source.clone();
        let entry_json = self.manga.clone();
        let currently_pinned = self
            .store
            .read(cx)
            .get(&self.source.id, self.manga_url())
            .is_some_and(|rec| rec.pinned);

        self.store.update(cx, |store, cx| {
            store.update(&src.id, &src.name, &entry_json, cx, |rec| rec.pinned = true);
        });
        self.persist_if_saved(cx, |rec| {
            rec.pinned = !currently_pinned;
            rec.added_at = epoch_ms();
        });
    }

    fn toggle_group_filter(&mut self, group_opt: Option<String>, cx: &mut Context<Self>) {
        match group_opt {
            None if self.hidden_groups.is_empty() => {
                self.hidden_groups = group_chapter_counts(&self.all_chapters).into_iter().map(|(grp, _)| grp).collect();
            }
            None => self.hidden_groups.clear(),
            Some(grp) => match self.hidden_groups.iter().position(|item| *item == grp) {
                Some(idx) => {
                    self.hidden_groups.remove(idx);
                }
                None => self.hidden_groups.push(grp),
            },
        }
        self.groups_picked = true;
        self.persist_if_saved(cx, |_| {});
        self.mark_dirty(cx);
    }

    fn title_str(&self) -> String {
        self.manga["title"].as_str().unwrap_or_default().to_owned()
    }

    fn reload_downloaded(&mut self, cx: &mut Context<Self>) {
        self.downloaded_names = crate::downloads::downloaded(&self.source, &self.title_str());
        self.unread_dl_dirty = true;
        self.mark_dirty(cx);
    }

    fn sync_downloads(
        &mut self,
        dl_mgr: Entity<crate::downloads::DownloadManager>,
        cx: &mut Context<Self>,
    ) {
        let series_title = self.title_str();
        let (done_seq, latest_done, active_here) = {
            let mgr = dl_mgr.read(cx);
            (mgr.completed_gen, mgr.last_completed.clone(), mgr.has_pending_for(&self.source.id, &series_title))
        };

        let mut dirty = false;
        if done_seq != self.dl_completed_gen {
            self.dl_completed_gen = done_seq;
            if let Some((src_id, done_title, ep_dir)) = latest_done
                && src_id == self.source.id
                && done_title == series_title
            {
                self.downloaded_names.insert(ep_dir);
                self.unread_dl_dirty = true;
                if self.offline_only {
                    self.index.revision += 1;
                }
                dirty = true;
            }
        }

        if active_here || self.had_active_dl {
            self.had_active_dl = active_here;
            self.unread_dl_dirty = true;
            dirty = true;
        }

        if dirty {
            cx.notify();
        }
    }

    fn mark_dirty(&mut self, cx: &mut Context<Self>) {
        self.index.revision += 1;
        self.unread_dl_dirty = true;
        cx.notify();
    }

    fn make_job(&self, idx: usize, format: Option<crate::downloads::ArchiveFormat>) -> crate::downloads::QueueItem {
        crate::downloads::QueueItem {
            source: self.source.clone(),
            title: self.title_str(),
            manga: self.manga.clone(),
            chapter: self.index.filtered[idx].clone(),
            format,
        }
    }

    fn is_chapter_downloaded(&self, idx: usize) -> bool {
        self.downloaded_names
            .contains(&crate::downloads::episode_dir_name(&self.index.filtered[idx]))
    }

    fn enqueue_downloads(&mut self, rows: Vec<usize>, cx: &mut Context<Self>) {
        let jobs = rows.into_iter().map(|i| self.make_job(i, None)).collect();
        crate::downloads::get(cx).update(cx, |d, cx| d.enqueue(jobs, cx));
        self.context_menu = None;
        cx.notify();
    }

    fn resolve_modal_chapters(&self, cx: &App) -> (Vec<usize>, usize) {
        let len = self.index.filtered.len();
        if len == 0 {
            return (Vec::new(), 0);
        }
        let raw_indices: Vec<usize> = match self.dl_modal.mode {
            DlSelectMode::Unread => (0..len)
                .rev()
                .filter(|&i| !self.index.completion_mask.get(i).copied().unwrap_or(false))
                .collect(),
            DlSelectMode::NextUnread => (0..len)
                .rev()
                .filter(|&i| !self.index.completion_mask.get(i).copied().unwrap_or(false))
                .take(self.dl_modal.count)
                .collect(),
            DlSelectMode::FirstN => (0..len).rev().take(self.dl_modal.count).collect(),
            DlSelectMode::CustomRange => {
                let expr = self.dl_modal.range_input.read(cx).text.clone();
                crate::downloads::parse_chapter_range(&expr, &self.index.filtered)
            }
            DlSelectMode::All => (0..len).rev().collect(),
        };

        if !self.dl_modal.skip_existing {
            return (raw_indices, 0);
        }
        let states = &crate::downloads::get(cx).read(cx).states;
        let mut to_queue = Vec::with_capacity(raw_indices.len());
        let mut skipped = 0usize;
        for i in raw_indices {
            let url = self.index.filtered[i]["url"].as_str().unwrap_or_default();
            if self.is_chapter_downloaded(i) || states.contains_key(url) {
                skipped += 1;
            } else {
                to_queue.push(i);
            }
        }
        (to_queue, skipped)
    }

    fn render_download_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.dl_modal.open {
            return None;
        }
        use crate::downloads::{ArchiveFormat, EnqueueOptions};
        use crate::pages::library_collection::smooth_toggle_row;

        let (selected_rows, skipped) = self.resolve_modal_chapters(cx);
        let ready_count = selected_rows.len();
        let mode = self.dl_modal.mode;
        let count = self.dl_modal.count;
        let skip_existing = self.dl_modal.skip_existing;
        let high_priority = self.dl_modal.high_priority;
        let start_paused = self.dl_modal.start_paused;

        let stepper_section = matches!(mode, DlSelectMode::NextUnread | DlSelectMode::FirstN).then(|| {
            let presets = [5usize, 10, 25, 50];
            div()
                .px(u(14.0))
                .py(u(11.0))
                .rounded(u(crate::R_MD))
                .bg(crate::rgb(CLR_BG))
                .border_1()
                .border_color(crate::rgb(CLR_RULE))
                .flex()
                .items_center()
                .justify_between()
                .gap(u(12.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(8.0))
                        .child(
                            div()
                                .id("dl-step-dec")
                                .size(u(28.0))
                                .rounded_full()
                                .border_1()
                                .border_color(crate::rgb(CLR_LINE))
                                .bg(crate::rgb(CLR_SURFACE))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(u(14.0))
                                .text_color(crate::rgb(CLR_TEXT))
                                .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                                .child("−")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dl_modal.count = this.dl_modal.count.saturating_sub(1).max(1);
                                    cx.notify();
                                })),
                        )
                        .child(
                            div()
                                .min_w(u(48.0))
                                .flex()
                                .justify_center()
                                .font_family(crate::fonts::mono())
                                .text_size(u(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::rgb(CLR_TEXT))
                                .child(format!("{count}")),
                        )
                        .child(
                            div()
                                .id("dl-step-inc")
                                .size(u(28.0))
                                .rounded_full()
                                .border_1()
                                .border_color(crate::rgb(CLR_LINE))
                                .bg(crate::rgb(CLR_SURFACE))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(u(14.0))
                                .text_color(crate::rgb(CLR_TEXT))
                                .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                                .child("+")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.dl_modal.count = (this.dl_modal.count + 1).min(500);
                                    cx.notify();
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(5.0))
                        .children(presets.into_iter().map(|n| {
                            let active = count == n;
                            div()
                                .id(("dl-preset", n))
                                .h(u(26.0))
                                .px(u(10.0))
                                .rounded_full()
                                .border_1()
                                .border_color(crate::rgb(if active { CLR_LINE } else { CLR_RULE }))
                                .bg(crate::rgb(if active { CLR_SURFACE } else { CLR_BG }))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .font_family(crate::fonts::mono())
                                .text_size(u(11.5))
                                .font_weight(if active { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED }))
                                .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                .child(format!("{n}"))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.dl_modal.count = n;
                                    cx.notify();
                                }))
                        })),
                )
        });

        let range_section = (mode == DlSelectMode::CustomRange).then(|| {
            div()
                .p(u(14.0))
                .rounded(u(crate::R_MD))
                .bg(crate::rgb(CLR_BG))
                .border_1()
                .border_color(crate::rgb(CLR_RULE))
                .flex()
                .flex_col()
                .gap(u(8.0))
                .child(self.dl_modal.range_input.clone())
                .child(
                    div()
                        .font_family(crate::fonts::mono())
                        .text_size(u(11.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child("Examples: 1, 3, 5-10, 12.5 or all"),
                )
        });

        let summary_text = if ready_count == 0 && skipped > 0 {
            format!("All {skipped} matching chapters already saved or queued")
        } else if skipped > 0 {
            format!(
                "{ready_count} ready · {skipped} already saved skipped"
            )
        } else {
            format!(
                "{ready_count} chapter{} ready to queue",
                if ready_count == 1 { "" } else { "s" }
            )
        };

        let confirm_label = if ready_count == 0 {
            "Download".to_string()
        } else if start_paused {
            format!("Queue {ready_count} paused")
        } else {
            format!("Download {ready_count}")
        };

        Some(
            div()
                .id("dl-modal-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(crate::rgba((CLR_BG << 8) | 0xB4))
                .flex()
                .items_center()
                .justify_center()
                .p(u(24.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.dl_modal.open = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("dl-modal-card")
                        .occlude()
                        .w(u(540.0))
                        .max_w_full()
                        .p(u(22.0))
                        .rounded(u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .shadow(crate::shadow_floating())
                        .flex()
                        .flex_col()
                        .gap(u(14.0))
                        .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                        .child(
                            div()
                                .pb(u(12.0))
                                .border_b_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(u(12.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(u(2.0))
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(10.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("OFFLINE ARCHIVE"),
                                        )
                                        .child(
                                            div()
                                                .text_size(u(16.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .child("Download Chapters"),
                                        )
                                        .child(
                                            div()
                                                .text_size(u(12.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .truncate()
                                                .child(self.title_str()),
                                        ),
                                )
                                .child(
                                    div()
                                        .id("dl-modal-close")
                                        .h(u(28.0))
                                        .px(u(11.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(crate::rgb(CLR_RULE))
                                        .bg(crate::rgb(CLR_BG))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_size(u(12.0))
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                        .child("Close")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.dl_modal.open = false;
                                            cx.notify();
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(u(8.0))
                                .child(
                                    div()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.0))
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .child("CHAPTER SCOPE"),
                                )
                                .child(self.dl_modal.mode_seg.render_compact(
                                    "dl-mode-seg",
                                    cx.listener(|this, idx: &usize, _, cx| {
                                        this.dl_modal.mode_seg.pick(*idx);
                                        this.dl_modal.mode = match *idx {
                                            0 => DlSelectMode::Unread,
                                            1 => DlSelectMode::NextUnread,
                                            2 => DlSelectMode::FirstN,
                                            3 => DlSelectMode::CustomRange,
                                            _ => DlSelectMode::All,
                                        };
                                        cx.notify();
                                    }),
                                )),
                        )
                        .children(stepper_section)
                        .children(range_section)
                        .child(
                            div()
                                .rounded(u(crate::R_MD))
                                .bg(crate::rgb(CLR_BG))
                                .border_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .flex_col()
                                .child(
                                    div()
                                        .px(u(14.0))
                                        .py(u(11.0))
                                        .border_b_1()
                                        .border_color(crate::rgb(CLR_RULE))
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(u(10.0))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .gap(u(1.0))
                                                .child(
                                                    div()
                                                        .text_size(u(13.0))
                                                        .font_weight(FontWeight::MEDIUM)
                                                        .text_color(crate::rgb(CLR_TEXT))
                                                        .child("Archive format"),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(u(11.5))
                                                        .text_color(crate::rgb(CLR_MUTED))
                                                        .child("Choose how downloaded chapters are stored"),
                                                ),
                                        )
                                        .child(self.dl_modal.fmt_seg.render_compact(
                                            "dl-fmt-seg",
                                            cx.listener(|this, idx: &usize, _, cx| {
                                                this.dl_modal.fmt_seg.pick(*idx);
                                                this.dl_modal.format = match *idx {
                                                    1 => Some(ArchiveFormat::Cbz),
                                                    2 => Some(ArchiveFormat::Pages),
                                                    _ => None,
                                                };
                                                cx.notify();
                                            }),
                                        )),
                                )
                                .child(
                                    div()
                                        .px(u(4.0))
                                        .py(u(4.0))
                                        .flex()
                                        .flex_col()
                                        .child(
                                            smooth_toggle_row(
                                                "dl-opt-skip",
                                                "Skip already downloaded",
                                                "Ignore chapters already saved on this device",
                                                skip_existing,
                                                false,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.dl_modal.skip_existing =
                                                    !this.dl_modal.skip_existing;
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            smooth_toggle_row(
                                                "dl-opt-prio",
                                                "High priority",
                                                "Place these chapters at the front of the download queue",
                                                high_priority,
                                                true,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.dl_modal.high_priority =
                                                    !this.dl_modal.high_priority;
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            smooth_toggle_row(
                                                "dl-opt-paused",
                                                "Add paused",
                                                "Add chapters to the queue without starting immediately",
                                                start_paused,
                                                true,
                                            )
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.dl_modal.start_paused =
                                                    !this.dl_modal.start_paused;
                                                cx.notify();
                                            })),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .pt(u(12.0))
                                .border_t_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(u(12.0))
                                .child(
                                    div()
                                        .flex_1()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(11.5))
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .child(summary_text),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap(u(8.0))
                                        .child(
                                            pill("dl-modal-cancel", "Cancel", false).on_click(
                                                cx.listener(|this, _, _, cx| {
                                                    this.dl_modal.open = false;
                                                    cx.notify();
                                                }),
                                            ),
                                        )
                                        .child(
                                            pill("dl-modal-confirm", confirm_label, ready_count > 0)
                                                .when(ready_count == 0, |d| d.opacity(0.45))
                                                .when(ready_count > 0, |d| {
                                                    let rows_to_q = selected_rows.clone();
                                                    d.on_click(cx.listener(move |this, _, _, cx| {
                                                        let fmt_override = this.dl_modal.format;
                                                        let jobs = rows_to_q
                                                            .iter()
                                                            .map(|&i| this.make_job(i, fmt_override))
                                                            .collect();
                                                        let opts = EnqueueOptions {
                                                            high_priority: this.dl_modal.high_priority,
                                                            start_paused: this.dl_modal.start_paused,
                                                        };
                                                        crate::downloads::get(cx).update(cx, |d, cx| {
                                                            d.enqueue_with(jobs, opts, cx)
                                                        });
                                                        this.dl_modal.open = false;
                                                        cx.notify();
                                                    }))
                                                }),
                                        ),
                                ),
                        ),
                )
                .with_animation("dl-modal-in", crate::modal_anim(), |d, t| d.pt(u(24.0 + 18.0 * (1.0 - t))).opacity(t))
                .into_any_element(),
        )
    }

    fn open_save_modal(&mut self, cx: &mut Context<Self>) {
        let existing = self
            .store
            .read(cx)
            .get(&self.source.id, self.manga_url())
            .cloned();
        let already_saved = existing
            .as_ref()
            .is_some_and(|e| e.pinned || e.bookmarked || e.read_later);
        if !already_saved {
            let src = self.source.clone();
            let entry_json = self.manga.clone();
            self.store.update(cx, |store, cx| {
                store.update(&src.id, &src.name, &entry_json, cx, |rec| {
                    rec.pinned = true;
                    rec.added_at = epoch_ms();
                });
            });
            self.persist_if_saved(cx, |_| {});
        }
        self.save_modal_open = true;
        cx.notify();
    }

    fn render_save_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.save_modal_open {
            return None;
        }
        use crate::catalog::chip_button;
        use crate::pages::library_collection::smooth_toggle_row;

        let saved = self.store.read(cx).get(&self.source.id, self.manga_url()).cloned();
        let in_lib = saved.as_ref().is_some_and(|e| e.pinned);
        let is_bookmarked = saved.as_ref().is_some_and(|e| e.bookmarked);
        let is_read_later = saved.as_ref().is_some_and(|e| e.read_later);
        let assigned = saved.as_ref().map(|e| e.shelves.clone()).unwrap_or_default();
        let shelves = self.store.read(cx).shelves();

        let cat_chips: Vec<AnyElement> = shelves
            .iter()
            .map(|cat| {
                let order = cat.order;
                let active = assigned.contains(&order);
                chip_button(("save-cat-chip", order as usize), cat.name.clone(), active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let src = this.source.clone();
                        let entry_json = this.manga.clone();
                        this.store.update(cx, |store, cx| {
                            store.update(&src.id, &src.name, &entry_json, cx, |rec| {
                                rec.pinned = true;
                                if rec.added_at == 0 {
                                    rec.added_at = epoch_ms();
                                }
                                if let Some(pos) = rec.shelves.iter().position(|o| *o == order) {
                                    rec.shelves.remove(pos);
                                } else {
                                    rec.shelves.push(order);
                                }
                            });
                        });
                        this.persist_if_saved(cx, |_| {});
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();

        Some(
            div()
                .id("save-modal-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(crate::rgba((CLR_BG << 8) | 0xB4))
                .flex()
                .items_center()
                .justify_center()
                .p(u(24.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.save_modal_open = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("save-modal-card")
                        .occlude()
                        .w(u(480.0))
                        .max_w_full()
                        .p(u(22.0))
                        .rounded(u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .shadow(crate::shadow_floating())
                        .flex()
                        .flex_col()
                        .gap(u(14.0))
                        .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                        .child(
                            div()
                                .pb(u(12.0))
                                .border_b_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(u(10.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(u(2.0))
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(10.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("SAVE & ORGANIZE"),
                                        )
                                        .child(
                                            div()
                                                .text_size(u(16.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .truncate()
                                                .child(self.title_str()),
                                        ),
                                )
                                .child(
                                    pill("save-modal-done", "Done", true).on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.save_modal_open = false;
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .rounded(u(crate::R_MD))
                                .bg(crate::rgb(CLR_BG))
                                .border_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .px(u(4.0))
                                .py(u(4.0))
                                .flex()
                                .flex_col()
                                .child(
                                    smooth_toggle_row(
                                        "save-opt-lib",
                                        "In Library",
                                        "Keep this series saved in your main Library collection",
                                        in_lib,
                                        false,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.toggle_pinned(cx);
                                    })),
                                )
                                .child(
                                    smooth_toggle_row(
                                        "save-opt-bm",
                                        "Bookmark",
                                        "Pin this series in Library -> Bookmarks for quick access",
                                        is_bookmarked,
                                        true,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let src = this.source.clone();
                                        let entry_json = this.manga.clone();
                                        this.store.update(cx, |store, cx| {
                                            store.update(&src.id, &src.name, &entry_json, cx, |rec| {
                                                rec.bookmarked = !rec.bookmarked;
                                                if rec.added_at == 0 {
                                                    rec.added_at = epoch_ms();
                                                }
                                            });
                                        });
                                        this.persist_if_saved(cx, |_| {});
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    smooth_toggle_row(
                                        "save-opt-later",
                                        "Read Later",
                                        "Queue this series in Library -> Read Later",
                                        is_read_later,
                                        true,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        let src = this.source.clone();
                                        let entry_json = this.manga.clone();
                                        this.store.update(cx, |store, cx| {
                                            store.update(&src.id, &src.name, &entry_json, cx, |rec| {
                                                rec.read_later = !rec.read_later;
                                                if rec.added_at == 0 {
                                                    rec.added_at = epoch_ms();
                                                }
                                            });
                                        });
                                        this.persist_if_saved(cx, |_| {});
                                        cx.notify();
                                    })),
                                ),
                        )
                        .child(
                            div()
                                .p(u(14.0))
                                .rounded(u(crate::R_MD))
                                .bg(crate::rgb(CLR_BG))
                                .border_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .flex_col()
                                .gap(u(10.0))
                                .child(
                                    div()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.5))
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .child("CATEGORIES"),
                                )
                                .map(|d| {
                                    if cat_chips.is_empty() {
                                        d.child(
                                            div()
                                                .text_size(u(12.5))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("No custom categories yet — create them in Library."),
                                        )
                                    } else {
                                        d.child(div().flex().flex_wrap().gap(u(6.0)).children(cat_chips))
                                    }
                                }),
                        ),
                )
                .into_any_element(),
        )
    }

    fn mutate_saved(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut crate::store::LibraryEntry)) {
        let source = self.source.clone();
        let manga = self.manga.clone();
        self.store.update(cx, |store, cx| {
            store.update(&source.id, &source.name, &manga, cx, |_| {});
        });
        self.persist_if_saved(cx, f);
        self.context_menu = None;
        crate::sync::run(self.store.clone(), cx);
        cx.notify();
    }

    fn show_track_sheet(&mut self, cx: &mut Context<Self>) {
        let key = (self.source.id.clone(), self.manga_url().to_string());
        let store = self.store.clone();
        let title = self.title_str();
        let view = cx.new(|cx| crate::tracking::TrackerPanel::new(store, key, title, cx));
        self._subs
            .push(cx.subscribe(&view, |this, _, _: &crate::tracking::DismissSheet, cx| {
                this.tracking_drawer = None;
                cx.notify();
            }));
        self.tracking_drawer = Some(view);
        cx.notify();
    }

    fn ep_url(&self, idx: usize) -> String {
        self.index.filtered[idx]["url"]
            .as_str()
            .unwrap_or_default()
            .to_string()
    }

    fn open_categories(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cat_popover.open = true;
        self.cat_popover.prev_focus = window.focused(cx);
        self.cat_popover.typeahead.clear();
        self.cat_popover.scroll.set_offset(Point::default());
        window.focus(&self.cat_popover.focus, cx);
        cx.notify();
    }

    fn close_categories(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.cat_popover.open {
            return;
        }
        self.cat_popover.open = false;
        match self.cat_popover.prev_focus.take() {
            Some(prev) => window.focus(&prev, cx),
            None => window.blur(cx),
        }
        cx.notify();
    }

    fn handle_category_key(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ks = &ev.keystroke;
        if ks.key == "escape" {
            self.close_categories(window, cx);
            cx.stop_propagation();
            return;
        }
        if ks.modifiers.platform || ks.modifiers.control || ks.modifiers.alt {
            return;
        }
        if self
            .cat_popover
            .typed_at
            .is_none_or(|t| t.elapsed() > Duration::from_millis(1500))
        {
            self.cat_popover.typeahead.clear();
        }
        match (ks.key.as_str(), &ks.key_char) {
            ("backspace", _) => {
                self.cat_popover.typeahead.pop();
            }
            (_, Some(ch)) if !ch.chars().any(char::is_control) => {
                self.cat_popover.typeahead.push_str(&ch.to_lowercase());
            }
            _ => return,
        }
        self.cat_popover.typed_at = Some(Instant::now());
        if !self.cat_popover.typeahead.is_empty() {
            let match_idx = self
                .store
                .read(cx)
                .shelves()
                .iter()
                .position(|c| c.name.to_lowercase().starts_with(&self.cat_popover.typeahead));
            if let Some(i) = match_idx {
                self.cat_popover.scroll.scroll_to_top_of_item(i);
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn render_categories_control(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let all_cats = self.store.read(cx).shelves();
        let assigned = self
            .store
            .read(cx)
            .get(&self.source.id, self.manga_url())
            .map(|s| s.shelves.clone())
            .unwrap_or_default();

        let matched_names: Vec<String> = all_cats
            .iter()
            .filter(|c| assigned.contains(&c.order))
            .map(|c| c.name.clone())
            .collect();

        let btn_label = match matched_names.len() {
            0 => "No category".to_string(),
            1 => matched_names[0].clone(),
            n => format!("{} + {}", matched_names[0], n - 1),
        };

        let trigger = pill("categories", btn_label, false).on_click(cx.listener(
            |this, _, window, cx| {
                let recently_closed = this
                    .cat_popover
                    .closed_at
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(300));
                if !this.cat_popover.open && !recently_closed {
                    this.open_categories(window, cx);
                } else {
                    this.close_categories(window, cx);
                }
            },
        ));

        let cat_rows = all_cats.into_iter().map(|cat| {
            let checked = assigned.contains(&cat.order);
            let order = cat.order;
            div()
                .id(("category", order as usize))
                .px(u(12.0))
                .py(u(8.0))
                .flex()
                .items_center()
                .gap(u(10.0))
                .rounded(u(crate::R_SM))
                .cursor_pointer()
                .hover(|s| s.bg(crate::rgb(crate::CLR_HOVER)))
                .child(
                    div()
                        .flex_none()
                        .size(u(16.0))
                        .rounded(u(4.0))
                        .border_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(checked, |d| {
                            d.bg(crate::rgb(CLR_ACCENT))
                                .border_color(crate::rgb(CLR_ACCENT))
                                .child(crate::check(12.0, crate::CLR_BG))
                        })
                        .when(!checked, |d| d.border_color(crate::rgb(CLR_LINE))),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(u(13.0))
                        .child(cat.name),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.mutate_saved(cx, |s| {
                        if let Some(pos) = s.shelves.iter().position(|o| *o == order) {
                            s.shelves.remove(pos);
                        } else {
                            s.shelves.push(order);
                        }
                    });
                }))
        });

        let no_cats = self.store.read(cx).shelves().is_empty();
        let scroll = self.cat_popover.scroll.clone();
        let thumb_color = crate::hsla(CLR_FAINT, 0.6);
        let scrollbar = canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let bounds = scroll.bounds();
                let max_y = scroll.max_offset().y;
                if max_y <= px(0.0) {
                    return;
                }
                let track = bounds.size.height - u(12.0);
                let len = (track * (bounds.size.height / (bounds.size.height + max_y))).max(u(24.0));
                let top = bounds.top()
                    + u(6.0)
                    + (track - len) * (-scroll.offset().y / max_y).clamp(0.0, 1.0);
                let mut quad = fill(
                    Bounds::new(point(bounds.right() - u(4.0), top), size(u(3.0), len)),
                    thumb_color,
                );
                quad.corner_radii = Corners::all(u(1.5));
                window.paint_quad(quad);
            },
        )
        .absolute()
        .size_full();

        let panel = div()
            .id("categories-menu")
            .track_focus(&self.cat_popover.focus)
            .on_key_down(cx.listener(Self::handle_category_key))
            .occlude()
            .w(u(240.0))
            .rounded(u(crate::R_MD))
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .bg(crate::surface_elevated())
            .shadow(crate::shadow_floating())
            .child(
                div()
                    .px(u(12.0))
                    .pt(u(4.0))
                    .pb(u(6.0))
                    .mb(u(4.0))
                    .border_b_1()
                    .border_color(crate::rgb(CLR_RULE))
                    .font_family(crate::fonts::mono())
                    .text_size(u(9.5))
                    .text_color(crate::rgb(CLR_FAINT))
                    .child("CATEGORIES"),
            )
            .child(
                div()
                    .id("categories-scroll")
                    .track_scroll(&self.cat_popover.scroll)
                    .max_h(u(360.0))
                    .overflow_y_scroll()
                    .p(u(5.0))
                    .children(cat_rows)
                    .when(no_cats, |d| {
                        d.child(
                            div()
                                .p(u(10.0))
                                .text_size(u(13.0))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child("No categories yet — create them in Library."),
                        )
                    }),
            )
            .child(scrollbar)
            .on_mouse_down_out(cx.listener(|this, _, window, cx| {
                this.cat_popover.closed_at = Some(Instant::now());
                this.close_categories(window, cx);
            }));

        div()
            .relative()
            .child(trigger)
            .when(self.cat_popover.open, |d| {
                d.child(gpui::deferred(panel.absolute().top(u(50.0)).left_0()).with_priority(2))
            })
            .into_any_element()
    }

    fn pending_unread_downloads(&self, cx: &App) -> Vec<usize> {
        let states = &crate::downloads::get(cx).read(cx).states;
        (0..self.index.filtered.len())
            .rev()
            .filter(|&i| {
                !self.index.completion_mask.get(i).copied().unwrap_or(false)
                    && !self.is_chapter_downloaded(i)
                    && !states.contains_key(
                        self.index.filtered[i]["url"]
                            .as_str()
                            .unwrap_or_default(),
                    )
            })
            .collect()
    }

    fn render_download_badge(&self, idx: usize, cx: &App) -> Option<AnyElement> {
        use crate::downloads::QueueStatus;
        let state = crate::downloads::get(cx)
            .read(cx)
            .states
            .get(&self.ep_url(idx))
            .cloned();

        let mono_badge = |txt: String, color: u32| {
            mono_div()
                .flex_none()
                .text_size(u(12.0))
                .text_color(crate::rgb(color))
                .child(txt)
                .into_any_element()
        };

        match state {
            Some(QueueStatus::Running(done, total)) => {
                Some(mono_badge(format!("{done}/{total}"), CLR_ACCENT_FG))
            }
            Some(QueueStatus::Queued) => Some(mono_badge("queued".into(), CLR_FAINT)),
            Some(QueueStatus::Failed(_)) => Some(mono_badge("failed".into(), CLR_ACCENT_FG)),
            Some(QueueStatus::Done | QueueStatus::Cancelled) | None if self.is_chapter_downloaded(idx) => Some(
                gpui::svg()
                    .path("icons/downloaded.svg")
                    .flex_none()
                    .size(u(13.0))
                    .text_color(crate::rgb(CLR_FAINT))
                    .into_any_element(),
            ),
            Some(QueueStatus::Done | QueueStatus::Cancelled) | None => None,
        }
    }

    fn render_context_menu(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let (idx, anchor) = self.context_menu?;
        let is_read = self.index.completion_mask.get(idx).copied().unwrap_or(false);
        let is_bookmarked = self.index.saved_marks.contains(&self.ep_url(idx));
        let older_count = self.index.filtered.len().saturating_sub(idx + 1);

        let menu_item = |id: &'static str, label: String| {
            div()
                .id(id)
                .px(u(10.0))
                .py(u(7.0))
                .rounded(u(crate::R_XS))
                .text_size(u(13.0))
                .cursor_pointer()
                .hover(|s| s.bg(crate::rgb(crate::CLR_HOVER)))
                .child(label)
        };

        let ch_url = self.ep_url(idx);
        let dl_active = crate::downloads::get(cx)
            .read(cx)
            .states
            .contains_key(&ch_url);

        let menu = div()
            .id("chapter-actions")
            .occlude()
            .w(u(230.0))
            .p(u(5.0))
            .rounded(u(crate::R_MD))
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .bg(crate::surface_elevated())
            .shadow(crate::shadow_floating())
            .child(
                div()
                    .px(u(12.0))
                    .pt(u(4.0))
                    .pb(u(6.0))
                    .mb(u(4.0))
                    .border_b_1()
                    .border_color(crate::rgb(CLR_RULE))
                    .font_family(crate::fonts::mono())
                    .text_size(u(9.5))
                    .text_color(crate::rgb(CLR_FAINT))
                    .child("CHAPTER"),
            )
            .child(
                menu_item(
                    "mark",
                    if is_read {
                        "Mark as unread".into()
                    } else {
                        "Mark as read".into()
                    },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    let url = this.ep_url(idx);
                    this.mutate_saved(cx, |s| s.mark(&[url], !is_read));
                })),
            )
            .when(older_count > 0, |d| {
                d.child(
                    menu_item(
                        "mark-older",
                        format!("Mark the {older_count} before it as read"),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let urls: Vec<String> = (idx + 1..this.index.filtered.len())
                            .map(|j| this.ep_url(j))
                            .collect();
                        this.mutate_saved(cx, |s| s.mark(&urls, true));
                    })),
                )
            })
            .child({
                let bm_label = if is_bookmarked { "Remove bookmark" } else { "Bookmark" };
                menu_item("bookmark", bm_label.into()).on_click(cx.listener(move |this, _, _, cx| {
                    let ep = this.ep_url(idx);
                    this.mutate_saved(cx, |rec| rec.flip_bookmark(&ep));
                }))
            })
            .map(|popup| {
                if dl_active {
                    popup.child(menu_item("cancel-download", "Cancel download".into()).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let ep = this.ep_url(idx);
                            crate::downloads::get(cx).update(cx, |mgr, cx| mgr.cancel(&ep, cx));
                            this.context_menu = None;
                        }),
                    ))
                } else if self.is_chapter_downloaded(idx) {
                    popup.child(menu_item("delete-download", "Delete download".into()).on_click(
                        cx.listener(move |this, _, _, cx| {
                            let item = this.make_job(idx, None);
                            crate::downloads::delete(&item.source, &item.title, &item.chapter);
                            this.context_menu = None;
                            this.reload_downloaded(cx);
                        }),
                    ))
                } else if self.source.installed {
                    popup.child(menu_item("download", "Download".into()).on_click(
                        cx.listener(move |this, _, _, cx| this.enqueue_downloads(vec![idx], cx)),
                    ))
                } else {
                    popup
                }
            })
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                this.context_menu = None;
                cx.notify();
            }));

        Some(
            gpui::deferred(
                gpui::anchored()
                    .position(anchor)
                    .snap_to_window_with_margin(u(8.0))
                    .child(menu),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }

    fn launch_episode(&mut self, ep_idx: usize, start_page: usize, cx: &mut Context<Self>) {
        cx.emit(DrawerSignal::Read {
            chapters: self.index.filtered.clone(),
            index: ep_idx,
            page: start_page,
        });
    }

    fn manga_url(&self) -> &str {
        self.manga["url"].as_str().unwrap_or_default()
    }

    fn field_text(&self, field: &str) -> Option<SharedString> {
        self.manga[field]
            .as_str()
            .filter(|val| !val.is_empty())
            .map(|val| SharedString::from(val.to_owned()))
    }

    fn render_list_row(&mut self, idx: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.row_plan.get(idx).copied() {
            Some(ListRow::Hero) => self.render_hero(cx),
            Some(ListRow::Toolbar) => self.render_toolbar(cx),
            Some(ListRow::Chapter(r)) => {
                let ch_idx = self.index.row_indices[r];
                let ch = &self.index.filtered[ch_idx];
                let ch_name: SharedString =
                    ch["name"].as_str().unwrap_or("Chapter").to_string().into();
                let date_str = ch["dateUpload"]
                    .as_i64()
                    .filter(|ms| *ms > 0)
                    .map(format_iso_date)
                    .unwrap_or_default();
                let group = ch["scanlator"].as_str().unwrap_or("").trim().to_string();
                let is_read = self.index.completion_mask.get(ch_idx).copied().unwrap_or(false);
                let is_bookmarked = ch["url"]
                    .as_str()
                    .is_some_and(|u| self.index.saved_marks.contains(u));
                let menu_active = self.context_menu.is_some_and(|(m, _)| m == ch_idx);

                let meta_line: String = match (!group.is_empty(), !date_str.is_empty()) {
                    (true, true) => format!("{group} · {date_str}"),
                    (true, false) => group,
                    (false, true) => date_str,
                    (false, false) => String::new(),
                };

                div()
                    .w_full()
                    .px(u(DRAWER_PAD))
                    .pb(u(6.0))
                    .child(
                        div()
                            .id(("chapter", ch_idx))
                            .group("chapter-row")
                            .w_full()
                            .px(u(14.0))
                            .py(u(11.0))
                            .rounded(u(crate::R_LG))
                            .border_1()
                            .border_color(crate::rgb(if menu_active {
                                CLR_ACCENT
                            } else if is_read {
                                CLR_BG
                            } else {
                                CLR_RULE
                            }))
                            .bg(crate::rgb(if menu_active {
                                CLR_HOVER
                            } else if is_read {
                                CLR_BG
                            } else {
                                CLR_SURFACE
                            }))
                            .hover(|s| {
                                s.bg(crate::rgb(CLR_HOVER))
                                    .border_color(crate::rgb(CLR_LINE))
                            })
                            .cursor_pointer()
                            .flex()
                            .items_center()
                            .gap(u(12.0))
                            .child(if is_bookmarked {
                                div()
                                    .flex_none()
                                    .size(u(24.0))
                                    .rounded(u(crate::R_SM))
                                    .bg(crate::rgb(CLR_BG))
                                    .border_1()
                                    .border_color(crate::rgb(CLR_ACCENT))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        gpui::svg()
                                            .path("icons/bookmark.svg")
                                            .size(u(12.0))
                                            .text_color(crate::rgb(CLR_ACCENT_FG)),
                                    )
                                    .into_any_element()
                            } else if !is_read {
                                div()
                                    .flex_none()
                                    .w(u(3.0))
                                    .h(u(22.0))
                                    .rounded_full()
                                    .bg(crate::rgb(CLR_ACCENT))
                                    .into_any_element()
                            } else {
                                div()
                                    .flex_none()
                                    .w(u(16.0))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(crate::check(12.0, CLR_FAINT))
                                    .into_any_element()
                            })
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(u(2.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(u(13.5))
                                            .font_weight(if is_read {
                                                FontWeight::NORMAL
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(crate::rgb(if is_read {
                                                CLR_MUTED
                                            } else {
                                                CLR_TEXT
                                            }))
                                            .child(ch_name),
                                    )
                                    .when(!meta_line.is_empty(), |d| {
                                        d.child(
                                            div()
                                                .truncate()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(11.0))
                                                .text_color(crate::rgb(CLR_FAINT))
                                                .child(meta_line),
                                        )
                                    }),
                            )
                            .children(self.render_download_badge(ch_idx, cx))
                            .child(
                                div()
                                    .id(("more", ch_idx))
                                    .flex_none()
                                    .w(u(26.0))
                                    .h(u(26.0))
                                    .rounded(u(crate::R_SM))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .invisible()
                                    .when(menu_active, |d| d.visible())
                                    .group_hover("chapter-row", |s| s.visible())
                                    .hover(|s| {
                                        s.bg(crate::rgb(CLR_BG))
                                            .text_color(crate::rgb(CLR_TEXT))
                                    })
                                    .child(crate::icon("icons/more.svg", 16.0))
                                    .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, _, cx| {
                                        cx.stop_propagation();
                                        this.context_menu =
                                            if this.context_menu.is_some_and(|(m, _)| m == ch_idx) {
                                                None
                                            } else {
                                                Some((ch_idx, ev.position()))
                                            };
                                        cx.notify();
                                    })),
                            )
                            .on_mouse_down(
                                gpui::MouseButton::Right,
                                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                                    this.context_menu = Some((ch_idx, ev.position));
                                    cx.notify();
                                }),
                            )
                            .on_click(
                                cx.listener(move |this, _, _, cx| this.launch_episode(ch_idx, 0, cx)),
                            ),
                    )
                    .into_any_element()
            }
            Some(ListRow::Empty) => div()
                .px(u(DRAWER_PAD))
                .py_6()
                .text_color(crate::rgb(CLR_MUTED))
                .child(if self.status_note.is_empty() {
                    "No chapters match."
                } else {
                    ""
                })
                .into_any_element(),
            None => div().into_any_element(),
        }
    }

    fn render_toolbar(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let count_label = if self.index.row_indices.len() == self.all_chapters.len() {
            format!("{}", self.all_chapters.len())
        } else {
            format!(
                "{} / {}",
                self.index.row_indices.len(),
                self.all_chapters.len()
            )
        };

        let group_picker = (self.group_counts.len() > 1)
            .then(|| self.render_scanlator_picker(&self.group_counts.clone(), cx));

        let oldest_first = self.store.read(cx).prefs().chapters_oldest_first;
        let sort_btn = div()
            .id("sort-chapters")
            .h(u(32.0))
            .px(u(11.0))
            .rounded(u(8.0))
            .bg(crate::rgb(CLR_SURFACE))
            .border_1()
            .border_color(crate::rgb(CLR_RULE))
            .flex()
            .items_center()
            .text_size(u(12.5))
            .text_color(crate::rgb(CLR_BODY))
            .cursor_pointer()
            .hover(|s| s.bg(crate::rgb(CLR_HOVER)).border_color(crate::rgb(CLR_LINE)).text_color(crate::rgb(CLR_TEXT)))
            .child(if oldest_first {
                "↑ Oldest"
            } else {
                "↓ Newest"
            })
            .on_click(cx.listener(move |this, _, _, cx| {
                this.store.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| p.chapters_oldest_first = !oldest_first);
                });
                this.index.revision = this.index.revision.wrapping_add(1);
                this.list_state.remeasure();
            }));

        let active_filter = self.chapter_filter;
        let has_bookmarks = !self.index.saved_marks.is_empty();
        let has_offline = !self.downloaded_names.is_empty();
        let mut filter_tabs: Vec<(ChapterFilter, &'static str)> = vec![
            (ChapterFilter::All, "All"),
            (ChapterFilter::Unread, "Unread"),
        ];
        if has_bookmarks {
            filter_tabs.push((ChapterFilter::Bookmarked, "Bookmarked"));
        }
        if has_offline {
            filter_tabs.push((ChapterFilter::Offline, "Offline"));
        }

        let filter_bar = div()
            .p(u(3.0))
            .rounded(u(8.0))
            .bg(crate::rgb(CLR_SURFACE))
            .border_1()
            .border_color(crate::rgb(CLR_RULE))
            .flex()
            .items_center()
            .gap(u(2.0))
            .children(filter_tabs.into_iter().map(|(kind, label)| {
                let is_on = active_filter == kind;
                div()
                    .id(("ch-filter", kind as usize))
                    .px(u(9.0))
                    .py(u(4.0))
                    .rounded(u(5.0))
                    .cursor_pointer()
                    .text_size(u(12.0))
                    .font_weight(if is_on {
                        FontWeight::SEMIBOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .when(is_on, |d| {
                        d.bg(crate::rgb(CLR_HOVER))
                            .text_color(crate::rgb(CLR_ACCENT_FG))
                    })
                    .when(!is_on, |d| {
                        d.text_color(crate::rgb(CLR_MUTED))
                            .hover(|s| s.text_color(crate::rgb(CLR_TEXT)))
                    })
                    .child(label)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.chapter_filter = kind;
                        this.index.revision = this.index.revision.wrapping_add(1);
                        cx.notify();
                    }))
            }));

        div()
            .w_full()
            .px(u(DRAWER_PAD))
            .pt(u(18.0))
            .pb(u(12.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(u(10.0))
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .justify_between()
                            .gap(u(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(u(10.0))
                                    .child(
                                        div()
                                            .font_family(crate::fonts::display())
                                            .font_weight(FontWeight::BOLD)
                                            .text_size(u(19.0))
                                            .text_color(crate::rgb(CLR_TEXT))
                                            .child("Chapters"),
                                    )
                                    .child(
                                        div()
                                            .px(u(8.0))
                                            .py(u(2.0))
                                            .rounded_full()
                                            .bg(crate::rgb(CLR_SURFACE))
                                            .border_1()
                                            .border_color(crate::rgb(CLR_RULE))
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(11.0))
                                            .text_color(crate::rgb(CLR_MUTED))
                                            .child(count_label),
                                    )
                                    .child(filter_bar),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(u(8.0))
                                    .child(sort_btn)
                                    .children(group_picker),
                            ),
                    )
                    .when(self.errored, |d| {
                        let web_url = if self.manga_url().starts_with("http") {
                            self.manga_url().to_string()
                        } else {
                            self.source.base_url.clone()
                        };
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(u(13.0))
                                        .text_color(crate::rgb(CLR_ACCENT_FG))
                                        .child(self.status_note.clone()),
                                )
                                .child(
                                    div()
                                        .id("manga-retry")
                                        .h(u(30.0))
                                        .px(u(11.0))
                                        .rounded(u(crate::R_SM))
                                        .border_1()
                                        .border_color(crate::rgb(CLR_LINE))
                                        .flex()
                                        .items_center()
                                        .text_size(u(13.0))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(crate::rgb(CLR_SURFACE)))
                                        .child("Try again")
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.refresh_from_source(cx);
                                        })),
                                )
                                .when(!web_url.is_empty() && !self.is_novel(), |d| {
                                    d.child(
                                        div()
                                            .id("manga-webview")
                                            .h(u(30.0))
                                            .px(u(11.0))
                                            .rounded(u(crate::R_SM))
                                            .border_1()
                                            .border_color(crate::rgb(CLR_LINE))
                                            .flex()
                                            .items_center()
                                            .text_size(u(13.0))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(crate::rgb(CLR_SURFACE)))
                                            .child("Open in WebView")
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                let target = if this.status_note.contains("/@waf/challenge") {
                                                    if let Some(rest) = web_url.split("://").nth(1) {
                                                        let host = rest.split('/').next().unwrap_or("");
                                                        format!("https://{host}/@waf/challenge")
                                                    } else {
                                                        web_url.clone()
                                                    }
                                                } else {
                                                    web_url.clone()
                                                };
                                                let weak = cx.weak_entity();
                                                crate::challenge::browse_with_retry(
                                                    cx,
                                                    this.source.host.clone(),
                                                    target,
                                                    crate::challenge::resolve_browser_ua(
                                                        String::new(),
                                                    ),
                                                    move |cx| {
                                                        let _ = weak.update(cx, |this, cx| {
                                                            this.refresh_from_source(cx);
                                                        });
                                                    },
                                                );
                                            })),
                                    )
                                }),
                        )
                    })
                    .child(self.search.clone()),
            )
            .into_any_element()
    }

    fn render_scanlator_picker(&mut self, groups: &[(String, usize)], cx: &mut Context<Self>) -> AnyElement {
        let shown: Vec<&String> = groups
            .iter()
            .map(|(name, _)| name)
            .filter(|name| !self.hidden_groups.contains(name))
            .collect();

        let button_text = match shown.len() {
            n if n == groups.len() => "All groups".to_string(),
            0 => "No groups selected".to_string(),
            1 => shown[0].clone(),
            n => format!("{} + {}", shown[0], n - 1),
        };

        let trigger_btn = div()
            .id("scanlators")
            .h(u(34.0))
            .max_w(u(280.0))
            .px(u(12.0))
            .rounded(u(crate::R_SM))
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .flex()
            .items_center()
            .gap(u(8.0))
            .cursor_pointer()
            .hover(|style| style.bg(crate::rgb(CLR_SURFACE)))
            .child(div().min_w_0().truncate().text_size(u(13.0)).child(button_text))
            .child(
                gpui::svg()
                    .path("icons/chevron.svg")
                    .flex_none()
                    .size(u(13.0))
                    .text_color(crate::rgb(CLR_FAINT))
                    .with_transformation(gpui::Transformation::rotate(gpui::Radians(
                        std::f32::consts::FRAC_PI_2,
                    ))),
            )
            .on_click(cx.listener(|view, _, _, cx| {
                let cooled_down = view
                    .group_menu_closed_at
                    .is_some_and(|ts| ts.elapsed() < Duration::from_millis(300));
                view.group_menu_open = !view.group_menu_open && !cooled_down;
                cx.notify();
            }));

        let option_row = |id: SharedString, active: bool, label: String, tally: Option<usize>| {
            div()
                .id(id)
                .px(u(14.0))
                .py(u(8.0))
                .flex()
                .items_center()
                .gap(u(10.0))
                .cursor_pointer()
                .hover(|style| style.bg(crate::rgb(crate::CLR_HOVER)))
                .child(
                    div()
                        .flex_none()
                        .size(u(16.0))
                        .rounded(u(4.0))
                        .border_1()
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_size(u(12.0))
                        .when(active, |box_el| {
                            box_el
                                .bg(crate::rgb(CLR_ACCENT))
                                .border_color(crate::rgb(CLR_ACCENT))
                                .child(crate::check(12.0, crate::CLR_BG))
                        })
                        .when(!active, |box_el| box_el.border_color(crate::rgb(CLR_LINE))),
                )
                .child(div().flex_1().min_w_0().truncate().text_size(u(13.0)).child(label))
                .children(tally.map(|num| mono_div().text_color(crate::rgb(CLR_FAINT)).child(num.to_string())))
        };

        let all_enabled = groups.len() == shown.len();
        let mut rows = vec![
            option_row("sc-all".into(), all_enabled, "All groups".into(), None)
                .on_click(cx.listener(|view, _, _, cx| view.toggle_group_filter(None, cx)))
                .into_any_element(),
        ];
        for (idx, (grp, count)) in groups.iter().enumerate() {
            let grp_name = grp.clone();
            rows.push(
                option_row(
                    format!("sc-{idx}").into(),
                    !self.hidden_groups.contains(grp),
                    grp.clone(),
                    Some(*count),
                )
                .on_click(cx.listener(move |view, _, _, cx| view.toggle_group_filter(Some(grp_name.clone()), cx)))
                .into_any_element(),
            );
        }

        let menu = div()
            .id("scanlator-list")
            .mt(u(6.0))
            .w(u(280.0))
            .max_h(u(360.0))
            .overflow_y_scroll()
            .py(u(6.0))
            .rounded(u(crate::R_LG))
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .bg(crate::surface_elevated())
            .shadow(crate::shadow_floating())
            .occlude()
            .children(rows)
            .on_mouse_down_out(cx.listener(|view, _, _, cx| {
                view.group_menu_open = false;
                view.group_menu_closed_at = Some(Instant::now());
                cx.notify();
            }));

        div()
            .flex_none()
            .flex()
            .flex_col()
            .child(trigger_btn)
            .when(self.group_menu_open, |el| {
                el.child(gpui::deferred(
                    gpui::anchored().snap_to_window_with_margin(u(8.0)).child(menu),
                ))
            })
            .into_any_element()
    }

    fn render_monograph_rail(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let is_novel = self.is_novel();
        let art_url = self.manga["thumbnailUrl"].as_str().map(str::to_string);
        let fetcher = if is_novel {
            Some(CoverSource::RemoteCover)
        } else {
            self.source.installed.then(|| CoverSource::Cover(self.source.clone()))
        };
        let poster = self
            .covers
            .get(&self.cache, fetcher, art_url.as_deref(), |v: &mut SeriesDrawer| &mut v.covers, cx);

        let (is_saved, in_lib, has_tracks, resume_target) = {
            let st = self.store.read(cx);
            match st.get(&self.source.id, self.manga_url()) {
                Some(entry) => {
                    let resume = entry.progress.as_ref().and_then(|prog| {
                        let idx = self
                            .index
                            .filtered
                            .iter()
                            .position(|ch| ch["url"] == prog.ep_url.as_str())?;
                        Some((idx, prog.page, prog.ep_title.clone()))
                    });
                    (true, entry.pinned, !entry.track_links.is_empty(), resume)
                }
                None => (false, false, false, None),
            }
        };

        let installed = self.source.installed || self.offline_only;
        let pub_label = match self.manga["status"].as_i64() {
            Some(1) => "Ongoing",
            Some(2) => "Completed",
            Some(3) => "Licensed",
            Some(4) => "Completed",
            Some(5) => "Cancelled",
            Some(6) => "On Hiatus",
            _ => "Unknown",
        };

        let is_refreshing = self.refreshing;
        let mut staff = Vec::new();
        for item in [self.field_text("author"), self.field_text("artist")].into_iter().flatten() {
            let name = item.to_string();
            if !staff.contains(&name) {
                staff.push(name);
            }
        }
        let creators: SharedString = staff.join(", ").into();

        let genres: Vec<SharedString> = self
            .field_text("genre")
            .map(|raw| {
                raw.split(',')
                    .map(|tag| SharedString::from(tag.trim().to_string()))
                    .filter(|tag| !tag.is_empty())
                    .collect()
            })
            .unwrap_or_default();

        let has_chapters = !self.index.filtered.is_empty();
        let total_chaps = self.index.filtered.len();
        let read_chaps = self.index.completion_mask.iter().filter(|&&done| done).count();
        let read_ratio = if total_chaps == 0 {
            0.0
        } else {
            (read_chaps as f32 / total_chaps as f32).clamp(0.0, 1.0)
        };
        let offline_chaps = self.downloaded_names.len();

        if self.unread_dl_dirty {
            self.unread_dl_count = self.pending_unread_downloads(cx).len();
            self.unread_dl_dirty = false;
        }

        let ledger_row = |k: &'static str, v: String| {
            div()
                .w_full()
                .py(u(7.0))
                .border_b_1()
                .border_color(crate::rgb(CLR_RULE))
                .flex()
                .items_baseline()
                .justify_between()
                .gap(u(10.0))
                .child(
                    mono_div()
                        .flex_none()
                        .text_size(u(10.0))
                        .text_color(crate::rgb(CLR_FAINT))
                        .child(k),
                )
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(u(12.0))
                        .text_color(crate::rgb(CLR_BODY))
                        .child(v),
                )
        };

        let mut utility_links: Vec<AnyElement> = Vec::new();
        if in_lib {
            utility_links.push(
                div()
                    .id("tracking")
                    .cursor_pointer()
                    .font_family(crate::fonts::mono())
                    .text_size(u(11.0))
                    .text_color(crate::rgb(if has_tracks { CLR_ACCENT_FG } else { CLR_MUTED }))
                    .hover(|s| s.text_color(crate::rgb(CLR_TEXT)))
                    .child(if has_tracks { "Tracked ✓" } else { "Track" })
                    .on_click(cx.listener(|this, _, _, cx| this.show_track_sheet(cx)))
                    .into_any_element(),
            );
        }
        if installed && has_chapters {
            utility_links.push(
                div()
                    .id("newest")
                    .cursor_pointer()
                    .font_family(crate::fonts::mono())
                    .text_size(u(11.0))
                    .text_color(crate::rgb(CLR_MUTED))
                    .hover(|s| s.text_color(crate::rgb(CLR_TEXT)))
                    .child("Latest Ch.")
                    .on_click(cx.listener(|this, _, _, cx| this.launch_episode(0, 0, cx)))
                    .into_any_element(),
            );
        }
        if installed && is_saved && !is_novel {
            utility_links.push(
                div()
                    .id("migrate")
                    .cursor_pointer()
                    .font_family(crate::fonts::mono())
                    .text_size(u(11.0))
                    .text_color(crate::rgb(CLR_MUTED))
                    .hover(|s| s.text_color(crate::rgb(CLR_TEXT)))
                    .child("Migrate")
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(DrawerSignal::MigrationView)))
                    .into_any_element(),
            );
        }
        if is_saved {
            utility_links.push(
                div()
                    .id("edit-meta")
                    .cursor_pointer()
                    .font_family(crate::fonts::mono())
                    .text_size(u(11.0))
                    .text_color(crate::rgb(CLR_MUTED))
                    .hover(|s| s.text_color(crate::rgb(CLR_TEXT)))
                    .child("Edit Info")
                    .on_click(cx.listener(|this, _, _, cx| this.open_edit_meta_modal(cx)))
                    .into_any_element(),
            );
        }

        div()
            .id("monograph-rail")
            .relative()
            .flex_none()
            .w(u(312.0))
            .h_full()
            .overflow_y_scroll()
            .bg(crate::rgb(CLR_SURFACE))
            .border_r_1()
            .border_color(crate::rgb(CLR_RULE))
            .px(u(20.0))
            .pt(u(18.0))
            .pb(u(28.0))
            .flex()
            .flex_col()
            .gap(u(16.0))
            .when(is_refreshing, |el| {
                el.child(div().absolute().top_0().left_0().w_full().h(u(2.0)).bg(crate::rgb(CLR_ACCENT)))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(u(8.0))
                    .child(
                        div()
                            .id("close")
                            .h(u(28.0))
                            .px(u(8.0))
                            .rounded(u(crate::R_SM))
                            .flex()
                            .items_center()
                            .gap(u(6.0))
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.5))
                            .text_color(crate::rgb(CLR_MUTED))
                            .cursor_pointer()
                            .hover(|style| {
                                style
                                    .bg(crate::rgb(CLR_HOVER))
                                    .text_color(crate::rgb(CLR_TEXT))
                            })
                            .child(crate::chevron(true, 12.0))
                            .child("Back")
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DrawerSignal::Back))),
                    )
                    .child(
                        mono_div()
                            .min_w_0()
                            .truncate()
                            .text_size(u(10.5))
                            .text_color(crate::rgb(CLR_ACCENT_FG))
                            .child(if is_refreshing {
                                format!("{} · SYNCING", self.source.name.to_uppercase())
                            } else {
                                self.source.name.to_uppercase()
                            }),
                    ),
            )
            .child(
                div()
                    .w(u(272.0))
                    .h(u(396.0))
                    .rounded(u(crate::R_LG))
                    .shadow(crate::shadow_floating())
                    .child(
                        div()
                            .relative()
                            .size_full()
                            .rounded(u(crate::R_LG))
                            .overflow_hidden()
                            .border_1()
                            .border_color(crate::rgb(CLR_LINE))
                            .bg(crate::rgb(CLR_BG))
                            .when_some(poster, |d, image| {
                                d.child(img(image).size_full().object_fit(ObjectFit::Cover))
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .bg(crate::vignette_bottom(0.28)),
                                    )
                            })
                            .when(read_chaps > 0, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .bottom_0()
                                        .left_0()
                                        .right_0()
                                        .h(u(3.5))
                                        .bg(crate::rgba((CLR_BG << 8) | 0xB8))
                                        .child(
                                            div()
                                                .h_full()
                                                .shadow(crate::shadow_accent_dot())
                                        .w(relative(read_ratio))
                                        .bg(crate::rgb(CLR_ACCENT)),
                                ),
                        )
                    }),
                    ),
            )
            .child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap(u(10.0))
                    .when(!installed, |d| {
                        d.child(
                            div()
                                .id("migrate")
                                .w_full()
                                .h(u(40.0))
                                .rounded(u(crate::R_SM))
                                .bg(crate::rgb(CLR_ACCENT))
                                .shadow(crate::shadow_accent_glow())
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(u(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::rgb(CLR_BG))
                                .hover(|s| {
                                    s.bg(crate::rgb(crate::CLR_ACCENT_FG))
                                        .shadow(crate::shadow_accent_glow_hover())
                                })
                                .active(|s| s.opacity(0.88))
                                .child("Migrate to another source")
                                .on_click(cx.listener(|_, _, _, cx| cx.emit(DrawerSignal::MigrationView))),
                        )
                    })
                    .when(installed, |d| match resume_target {
                        Some((index, page, name)) => d.child(
                            div()
                                .id("continue")
                                .w_full()
                                .h(u(40.0))
                                .px(u(14.0))
                                .rounded(u(crate::R_SM))
                                .bg(crate::rgb(CLR_ACCENT))
                                .shadow(crate::shadow_accent_glow())
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(u(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::rgb(CLR_BG))
                                .hover(|s| {
                                    s.bg(crate::rgb(crate::CLR_ACCENT_FG))
                                        .shadow(crate::shadow_accent_glow_hover())
                                })
                                .active(|s| s.opacity(0.88))
                                .child(div().truncate().child(format!("Continue · {name}")))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.launch_episode(index, page, cx);
                                })),
                        ),
                        None if has_chapters => d.child(
                            div()
                                .id("first")
                                .w_full()
                                .h(u(40.0))
                                .rounded(u(crate::R_SM))
                                .bg(crate::rgb(CLR_ACCENT))
                                .shadow(crate::shadow_accent_glow())
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_size(u(13.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::rgb(CLR_BG))
                                .hover(|s| {
                                    s.bg(crate::rgb(crate::CLR_ACCENT_FG))
                                        .shadow(crate::shadow_accent_glow_hover())
                                })
                                .active(|s| s.opacity(0.88))
                                .child("Start Reading")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    let last = this.index.filtered.len() - 1;
                                    this.launch_episode(last, 0, cx);
                                })),
                        ),
                        None => d,
                    })
                    .child(
                        // Unified 3-cell hairline toolbar: Save | Download | Refresh
                        div()
                            .w_full()
                            .h(u(36.0))
                            .rounded(u(crate::R_SM))
                            .border_1()
                            .border_color(crate::rgb(CLR_RULE))
                            .bg(crate::rgb(CLR_BG))
                            .overflow_hidden()
                            .flex()
                            .items_center()
                            .child(
                                div()
                                    .id("library")
                                    .flex_1()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .gap(u(5.0))
                                    .cursor_pointer()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(11.0))
                                    .text_color(crate::rgb(if in_lib { CLR_ACCENT_FG } else { CLR_BODY }))
                                    .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                    .when(in_lib, |d| d.child(crate::check(12.0, CLR_ACCENT)))
                                    .when(!in_lib, |d| d.child(crate::icon("icons/plus.svg", 12.0)))
                                    .child(if in_lib { "Saved" } else { "Save" })
                                    .on_click(cx.listener(|this, _, _, cx| this.open_save_modal(cx))),
                            )
                            .when(installed && has_chapters && !is_novel, |d| {
                                let dl_label = "Download";
                                d.child(div().w(px(1.0)).h(u(18.0)).bg(crate::rgb(CLR_RULE)))
                                    .child(
                                        div()
                                            .id("download-options")
                                            .flex_1()
                                            .h_full()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .gap(u(5.0))
                                            .cursor_pointer()
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(11.0))
                                            .text_color(crate::rgb(CLR_BODY))
                                            .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                            .child(dl_label)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.dl_modal.open = true;
                                                if this.unread_dl_count == 0 {
                                                    this.dl_modal.mode = DlSelectMode::All;
                                                } else {
                                                    this.dl_modal.mode = DlSelectMode::Unread;
                                                }
                                                cx.notify();
                                            })),
                                    )
                            })
                            .when(self.source.installed && !self.offline_only, |d| {
                                let btn = div()
                                    .id("refresh")
                                    .flex_1()
                                    .h_full()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(11.0))
                                    .text_color(crate::rgb(CLR_BODY))
                                    .when(!is_refreshing, |b| {
                                        b.cursor_pointer()
                                            .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                            .on_click(cx.listener(|this, _, _, cx| this.refresh_from_source(cx)))
                                    })
                                    .child(if is_refreshing { "Sync…" } else { "Refresh" });
                                d.child(div().w(px(1.0)).h(u(18.0)).bg(crate::rgb(CLR_RULE)))
                                    .child(if is_refreshing {
                                        dimmed(btn)
                                    } else {
                                        btn.into_any_element()
                                    })
                            }),
                    )
                    .when(in_lib, |d| d.child(self.render_categories_control(cx)))
                    .when(!utility_links.is_empty(), |d| {
                        let mut row = div()
                            .pt(u(2.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap(u(12.0));
                        for (i, link) in utility_links.into_iter().enumerate() {
                            if i > 0 {
                                row = row.child(
                                    div()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.0))
                                        .text_color(crate::rgb(CLR_FAINT))
                                        .child("·"),
                                );
                            }
                            row = row.child(link);
                        }
                        d.child(row)
                    }),
            )
            .child(
                div()
                    .w_full()
                    .pt(u(4.0))
                    .flex()
                    .flex_col()
                    .child(ledger_row("STATUS", pub_label.to_string()))
                    .child(ledger_row("CHAPTERS", total_chaps.to_string()))
                    .when(read_chaps > 0, |d| {
                        let pct = (read_ratio * 100.0).round() as usize;
                        d.child(ledger_row(
                            "PROGRESS",
                            format!("{read_chaps}/{total_chaps} ({pct}%)"),
                        ))
                    })
                    .when(offline_chaps > 0, |d| {
                        d.child(ledger_row("OFFLINE", format!("{offline_chaps} saved")))
                    })
                    .when(!creators.is_empty(), |d| {
                        d.child(ledger_row("CREATOR", creators.to_string()))
                    }),
            )
            .when(!genres.is_empty(), |d| {
                let overflow = genres.len().saturating_sub(12);
                let mut chips: Vec<AnyElement> = genres
                    .into_iter()
                    .take(12)
                    .map(|tag| {
                        div()
                            .px(u(7.0))
                            .py(u(3.0))
                            .rounded(u(crate::R_XS))
                            .border_1()
                            .border_color(crate::rgb(CLR_RULE))
                            .bg(crate::rgb(CLR_BG))
                            .font_family(crate::fonts::mono())
                            .text_size(u(10.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(tag)
                            .into_any_element()
                    })
                    .collect();
                if overflow > 0 {
                    chips.push(
                        div()
                            .px(u(7.0))
                            .py(u(3.0))
                            .rounded(u(crate::R_XS))
                            .border_1()
                            .border_color(crate::rgb(CLR_RULE))
                            .bg(crate::rgb(CLR_BG))
                            .font_family(crate::fonts::mono())
                            .text_size(u(10.0))
                            .text_color(crate::rgb(CLR_FAINT))
                            .child(format!("+{overflow}"))
                            .into_any_element(),
                    );
                }
                d.child(div().flex().flex_wrap().gap(u(5.0)).children(chips))
            })
            .into_any_element()
    }

    fn render_hero(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let title = self.field_text("title").unwrap_or_default();
        let mut staff = Vec::new();
        for item in [self.field_text("author"), self.field_text("artist")].into_iter().flatten() {
            let name = item.to_string();
            if !staff.contains(&name) {
                staff.push(name);
            }
        }
        let creators: SharedString = staff.join(" · ").into();
        let pub_status = match self.manga["status"].as_i64() {
            Some(1) => Some(("Ongoing", true)),
            Some(2) | Some(4) => Some(("Completed", false)),
            Some(3) => Some(("Licensed", false)),
            Some(5) => Some(("Cancelled", false)),
            Some(6) => Some(("On Hiatus", false)),
            _ => None,
        };
        let total_chaps = self.index.filtered.len();
        let read_chaps = self.index.completion_mask.iter().filter(|&&done| done).count();
        let unread_chaps = total_chaps.saturating_sub(read_chaps);
        let read_ratio = if total_chaps == 0 {
            0.0
        } else {
            (read_chaps as f32 / total_chaps as f32).clamp(0.0, 1.0)
        };
        let offline_chaps = self.downloaded_names.len();
        let source_badge = if self.offline_only {
            "Local".to_string()
        } else if self.source.lang.is_empty() {
            self.source.name.clone()
        } else {
            format!("{} · {}", self.source.name, self.source.lang.to_uppercase())
        };

        let resume_target = self
            .store
            .read(cx)
            .get(&self.source.id, self.manga_url())
            .and_then(|entry| entry.progress.as_ref())
            .and_then(|prog| {
                let idx = self
                    .index
                    .filtered
                    .iter()
                    .position(|ch| ch["url"] == prog.ep_url.as_str())?;
                Some((idx, prog.page, prog.ep_title.clone()))
            });

        let desc_total = self.desc_blocks.len();
        let desc_collapsible = desc_total > 2;
        let desc_expanded = self.desc_expanded;
        let visible_blocks = if desc_collapsible && !desc_expanded {
            &self.desc_blocks[..2]
        } else {
            &self.desc_blocks[..]
        };

        div()
            .w_full()
            .flex()
            .flex_col()
            .gap(u(14.0))
            .px(u(DRAWER_PAD))
            .pt(u(28.0))
            .pb(u(20.0))
            .pr(u(crate::titlebar::controls_reserve() + 64.0))
            .border_b_1()
            .border_color(crate::rgb(CLR_RULE))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(u(8.0))
                    .when_some(pub_status, |d, (label, is_ongoing)| {
                        d.child(
                            div()
                                .px(u(9.0))
                                .py(u(3.0))
                                .rounded_full()
                                .bg(crate::rgb(CLR_SURFACE))
                                .border_1()
                                .border_color(crate::rgb(if is_ongoing {
                                    CLR_ACCENT
                                } else {
                                    CLR_RULE
                                }))
                                .flex()
                                .items_center()
                                .gap(u(6.0))
                                .child(
                                    div()
                                        .size(u(6.0))
                                        .rounded_full()
                                        .bg(crate::rgb(if is_ongoing {
                                            CLR_ACCENT
                                        } else {
                                            CLR_MUTED
                                        })),
                                )
                                .child(
                                    div()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(crate::rgb(if is_ongoing {
                                            CLR_ACCENT_FG
                                        } else {
                                            CLR_BODY
                                        }))
                                        .child(label),
                                ),
                        )
                    })
                    .child(
                        div()
                            .px(u(9.0))
                            .py(u(3.0))
                            .rounded_full()
                            .bg(crate::rgb(CLR_SURFACE))
                            .border_1()
                            .border_color(crate::rgb(CLR_RULE))
                            .font_family(crate::fonts::mono())
                            .text_size(u(10.5))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(source_badge),
                    )
                    .when(offline_chaps > 0, |d| {
                        d.child(
                            div()
                                .px(u(9.0))
                                .py(u(3.0))
                                .rounded_full()
                                .bg(crate::rgb(CLR_SURFACE))
                                .border_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                .child(format!("{offline_chaps} offline")),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(4.0))
                    .child(
                        div()
                            .font_family(crate::fonts::display())
                            .font_weight(FontWeight::BOLD)
                            .text_size(u(32.0))
                            .line_height(relative(1.1))
                            .text_color(crate::rgb(CLR_TEXT))
                            .child(title),
                    )
                    .when(!creators.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(u(13.0))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child(creators),
                        )
                    }),
            )
            .when(total_chaps > 0 && (read_chaps > 0 || resume_target.is_some()), |d| {
                let pct = (read_ratio * 100.0).round() as usize;
                d.child(
                    div()
                        .max_w(u(760.0))
                        .px(u(14.0))
                        .py(u(11.0))
                        .rounded(u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .border_1()
                        .border_color(crate::rgb(CLR_RULE))
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap(u(16.0))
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
                                        .items_baseline()
                                        .justify_between()
                                        .gap(u(10.0))
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(11.0))
                                                .text_color(crate::rgb(CLR_BODY))
                                                .child(format!(
                                                    "{read_chaps} of {total_chaps} read · {unread_chaps} left"
                                                )),
                                        )
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(11.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                                .child(format!("{pct}%")),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .h(u(4.0))
                                        .rounded_full()
                                        .bg(crate::rgb(CLR_BG))
                                        .overflow_hidden()
                                        .child(
                                            div()
                                                .h_full()
                                                .w(relative(read_ratio))
                                                .rounded_full()
                                                .bg(crate::rgb(CLR_ACCENT)),
                                        ),
                                ),
                        )
                        .when_some(resume_target, |card, (idx, page, ep_title)| {
                            let short = if ep_title.chars().count() > 22 {
                                let t: String = ep_title.chars().take(21).collect();
                                format!("Resume · {t}…")
                            } else {
                                format!("Resume · {ep_title}")
                            };
                            card.child(
                                div()
                                    .id("hero-resume")
                                    .flex_none()
                                    .h(u(32.0))
                                    .px(u(12.0))
                                    .rounded(u(8.0))
                                    .bg(crate::rgb(CLR_ACCENT))
                                    .flex()
                                    .items_center()
                                    .cursor_pointer()
                                    .text_size(u(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(crate::rgb(CLR_BG))
                                    .hover(|s| s.opacity(0.9))
                                    .child(short)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.launch_episode(idx, page, cx);
                                    })),
                            )
                        }),
                )
            })
            .when(!self.desc_blocks.is_empty(), |d| {
                d.child(
                    div()
                        .max_w(u(760.0))
                        .px(u(16.0))
                        .py(u(13.0))
                        .rounded(u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .border_1()
                        .border_color(crate::rgb(CLR_RULE))
                        .flex()
                        .flex_col()
                        .gap(u(8.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(crate::rgb(CLR_FAINT))
                                        .child("SYNOPSIS"),
                                )
                                .when(desc_collapsible, |hdr| {
                                    hdr.child(
                                        div()
                                            .id("toggle-synopsis")
                                            .cursor_pointer()
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(11.0))
                                            .text_color(crate::rgb(CLR_ACCENT_FG))
                                            .hover(|s| s.opacity(0.8))
                                            .child(if desc_expanded {
                                                "Show less"
                                            } else {
                                                "Show more"
                                            })
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.desc_expanded = !this.desc_expanded;
                                                this.list_state.remeasure_items(0..1);
                                                cx.notify();
                                            })),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .text_size(u(13.5))
                                .line_height(relative(1.6))
                                .text_color(crate::rgb(CLR_BODY))
                                .child(crate::rich::paint_blocks(visible_blocks)),
                        ),
                )
            })
            .into_any_element()
    }
}

fn dimmed<E: Styled + IntoElement + 'static>(el: E) -> AnyElement {
    el.opacity(0.55).into_any_element()
}

fn mono_div() -> gpui::Div {
    div().font_family(crate::fonts::mono()).text_size(u(12.0))
}

impl Render for SeriesDrawer {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.last_zoom != crate::ui_scale() {
            self.last_zoom = crate::ui_scale();
            self.list_state.remeasure();
        }

        if self.index.built_revision != Some(self.index.revision) {
            let mut filtered = filter_visible_chapters(&self.all_chapters, &self.hidden_groups);
            if self.offline_only {
                filtered.retain(|c| {
                    self.downloaded_names
                        .contains(&crate::downloads::episode_dir_name(c))
                });
            }
            self.index.filtered = Arc::new(filtered);

            let saved = self.store.read(cx).get(&self.source.id, self.manga_url());
            self.index.completion_mask = saved.map_or_else(
                || vec![false; self.index.filtered.len()],
                |s| s.completion_mask(&self.index.filtered),
            );
            self.index.saved_marks = saved.map(|s| s.saved_marks.clone()).unwrap_or_default();

            let mut row_indices: Vec<usize> = (0..self.index.filtered.len())
                .filter(|&i| {
                    let ch = &self.index.filtered[i];
                    let matches_query = self.query.is_empty()
                        || ch["name"]
                            .as_str()
                            .unwrap_or("")
                            .to_lowercase()
                            .contains(&self.query);
                    if !matches_query {
                        return false;
                    }
                    match self.chapter_filter {
                        ChapterFilter::All => true,
                        ChapterFilter::Unread => {
                            !self.index.completion_mask.get(i).copied().unwrap_or(false)
                        }
                        ChapterFilter::Bookmarked => ch["url"]
                            .as_str()
                            .is_some_and(|u| self.index.saved_marks.contains(u)),
                        ChapterFilter::Offline => self
                            .downloaded_names
                            .contains(&crate::downloads::episode_dir_name(ch)),
                    }
                })
                .collect();
            if self.store.read(cx).prefs().chapters_oldest_first {
                row_indices.reverse();
            }
            self.index.row_indices = row_indices;
            self.unread_dl_dirty = true;
            self.index.built_revision = Some(self.index.revision);
        }

        let mut plan = vec![ListRow::Hero, ListRow::Toolbar];
        if self.index.row_indices.is_empty() {
            plan.push(ListRow::Empty);
        }
        plan.extend((0..self.index.row_indices.len()).map(ListRow::Chapter));

        let prev_count = self.list_state.item_count();
        if prev_count == 0 {
            self.list_state.reset(plan.len());
        } else if plan.len() != prev_count {
            self.list_state.splice(2..prev_count, plan.len() - 2);
        }
        self.list_state.remeasure_items(0..2.min(plan.len()));
        self.row_plan = plan;

        let entity = cx.entity();
        let monograph_rail = self.render_monograph_rail(cx);
        let ctx_menu = self.render_context_menu(cx);
        let dl_modal = self.render_download_modal(cx);
        let save_modal = self.render_save_modal(cx);
        let edit_meta_modal = self.render_edit_meta_modal(cx);

        div()
            .relative()
            .size_full()
            .flex()
            .bg(crate::rgb(CLR_BG))
            .child(monograph_rail)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .pb(u(24.0))
                    .child(
                        list(self.list_state.clone(), move |ix, _, cx| {
                            entity.update(cx, |this, cx| this.render_list_row(ix, cx))
                        })
                        .size_full(),
                    ),
            )
            .children(ctx_menu)
            .children(dl_modal)
            .children(save_modal)
            .children(edit_meta_modal)
            .children(self.tracking_drawer.clone())
    }
}

impl SeriesDrawer {
    fn open_edit_meta_modal(&mut self, cx: &mut Context<Self>) {
        let entry = self.store.read(cx).get(&self.source.id, self.manga_url()).cloned();
        let t = entry
            .as_ref()
            .and_then(|e| e.title_override.clone())
            .unwrap_or_else(|| self.manga["title"].as_str().unwrap_or("").to_string());
        let a = entry
            .as_ref()
            .and_then(|e| e.author_override.clone())
            .unwrap_or_else(|| self.manga["author"].as_str().unwrap_or("").to_string());
        let c = entry
            .as_ref()
            .and_then(|e| e.cover_override.clone())
            .unwrap_or_else(|| self.manga["thumbnail_url"].as_str().unwrap_or("").to_string());
        let d = entry
            .as_ref()
            .and_then(|e| e.description_override.clone())
            .unwrap_or_else(|| self.manga["description"].as_str().unwrap_or("").to_string());

        self.meta_title_input.update(cx, |f, cx| { f.text = t; cx.notify(); });
        self.meta_author_input.update(cx, |f, cx| { f.text = a; cx.notify(); });
        self.meta_cover_input.update(cx, |f, cx| { f.text = c; cx.notify(); });
        self.meta_desc_input.update(cx, |f, cx| { f.text = d; cx.notify(); });
        self.edit_meta_open = true;
        cx.notify();
    }

    fn render_edit_meta_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.edit_meta_open {
            return None;
        }
        let field_block = |label: &'static str, field: Entity<InputField>| {
            div()
                .flex()
                .flex_col()
                .gap(u(4.0))
                .child(
                    div()
                        .font_family(crate::fonts::mono())
                        .text_size(u(11.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(label),
                )
                .child(field)
        };
        Some(
            div()
                .id("edit-meta-backdrop")
                .absolute()
                .inset_0()
                .bg(crate::rgba(0x00000088))
                .occlude()
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| {
                    this.edit_meta_open = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("edit-meta-card")
                        .w(u(480.0))
                        .p(u(22.0))
                        .rounded(u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .flex()
                        .flex_col()
                        .gap(u(14.0))
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .text_size(u(17.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(crate::rgb(CLR_TEXT))
                                .child("Edit Series Metadata"),
                        )
                        .child(field_block("TITLE OVERRIDE", self.meta_title_input.clone()))
                        .child(field_block("AUTHOR OVERRIDE", self.meta_author_input.clone()))
                        .child(field_block("COVER IMAGE URL", self.meta_cover_input.clone()))
                        .child(field_block("DESCRIPTION OVERRIDE", self.meta_desc_input.clone()))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .pt(u(6.0))
                                .child(
                                    div()
                                        .id("meta-reset-btn")
                                        .px(u(12.0))
                                        .py(u(7.0))
                                        .rounded(u(crate::R_SM))
                                        .border_1()
                                        .border_color(crate::rgb(CLR_LINE))
                                        .text_size(u(12.5))
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .cursor_pointer()
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            let src = this.source.id.clone();
                                            let url = this.manga_url().to_string();
                                            this.store.update(cx, |s, cx| {
                                                s.set_entry_overrides(&src, &url, None, None, None, None, None, cx);
                                            });
                                            this.edit_meta_open = false;
                                            cx.notify();
                                        }))
                                        .child("Reset Overrides"),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .gap(u(8.0))
                                        .child(
                                            div()
                                                .id("meta-cancel-btn")
                                                .px(u(12.0))
                                                .py(u(7.0))
                                                .rounded(u(crate::R_SM))
                                                .border_1()
                                                .border_color(crate::rgb(CLR_LINE))
                                                .text_size(u(12.5))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    this.edit_meta_open = false;
                                                    cx.notify();
                                                }))
                                                .child("Cancel"),
                                        )
                                        .child(
                                            div()
                                                .id("meta-save-btn")
                                                .px(u(14.0))
                                                .py(u(7.0))
                                                .rounded(u(crate::R_SM))
                                                .bg(crate::rgb(CLR_ACCENT))
                                                .text_size(u(12.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(crate::ON_ACCENT))
                                                .cursor_pointer()
                                                .on_click(cx.listener(|this, _, _, cx| {
                                                    let t = this.meta_title_input.read(cx).text.clone();
                                                    let a = this.meta_author_input.read(cx).text.clone();
                                                    let c = this.meta_cover_input.read(cx).text.clone();
                                                    let d = this.meta_desc_input.read(cx).text.clone();
                                                    let src = this.source.id.clone();
                                                    let url = this.manga_url().to_string();
                                                    if let Some(obj) = this.manga.as_object_mut() {
                                                        if !t.trim().is_empty() {
                                                            obj.insert("title".into(), Value::String(t.trim().into()));
                                                        }
                                                        if !a.trim().is_empty() {
                                                            obj.insert("author".into(), Value::String(a.trim().into()));
                                                        }
                                                        if !c.trim().is_empty() {
                                                            obj.insert("thumbnail_url".into(), Value::String(c.trim().into()));
                                                        }
                                                        if !d.trim().is_empty() {
                                                            obj.insert("description".into(), Value::String(d.trim().into()));
                                                        }
                                                    }
                                                    this.store.update(cx, |s, cx| {
                                                        s.set_entry_overrides(
                                                            &src,
                                                            &url,
                                                            Some(t),
                                                            Some(c),
                                                            Some(a),
                                                            Some(d),
                                                            None,
                                                            cx,
                                                        );
                                                    });
                                                    this.edit_meta_open = false;
                                                    cx.notify();
                                                }))
                                                .child("Save"),
                                        ),
                                ),
                        ),
                )
                .into_any_element(),
        )
    }
}

pub fn format_iso_date(ms: i64) -> String {
    let z = ms.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}")
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_ymd_formatting() {
        assert_eq!(super::format_iso_date(0), "1970-01-01");
        assert_eq!(super::format_iso_date(951_782_400_000), "2000-02-29");
        assert_eq!(super::format_iso_date(1_763_337_600_000), "2025-11-17");
    }
}

fn is_alt_title_header(line: &str) -> bool {
    let cleaned = line
        .trim()
        .trim_start_matches(|c: char| matches!(c, '#' | '*' | '_' | '-' | '•' | '>' | ' '))
        .trim_end_matches(|c: char| matches!(c, '*' | '_' | ' '))
        .to_ascii_lowercase();
    const PREFIXES: &[&str] = &[
        "alternative title",
        "alternative titles",
        "alternative name",
        "alternative names",
        "alternative:",
        "alt title",
        "alt titles",
        "alt. title",
        "alt. titles",
        "alt name",
        "alt names",
        "other name",
        "other names",
        "other title",
        "other titles",
        "associated name",
        "associated names",
        "synonyms",
        "synonym:",
        "also known as",
        "aka:",
        "native title",
    ];
    PREFIXES.iter().any(|p| cleaned.starts_with(p))
}

fn strip_alternate_titles(raw: &str) -> String {
    let mut out: Vec<&str> = Vec::new();
    let mut skipping_block = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if is_alt_title_header(trimmed) {
            // If this line is a heading (e.g. "Alternative Titles:" or "**Alternative Titles**")
            // without inline prose after the colon, skip the following lines until a blank line.
            let after_colon = trimmed
                .split_once(':')
                .map(|(_, rest)| rest.trim().trim_matches(|c| c == '*' || c == '_'))
                .unwrap_or("");
            skipping_block = after_colon.is_empty();
            continue;
        }
        if skipping_block {
            if trimmed.is_empty() {
                skipping_block = false;
            }
            continue;
        }
        out.push(line);
    }
    out.join("\n").trim().to_string()
}
