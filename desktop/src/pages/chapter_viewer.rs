//! Manga reader screen supporting paged (LTR/RTL) and vertical strip modes,
//! decoupled disk byte prefetching, bounded texture decoding, and next-chapter preloading.

use crate::controls::SegmentControl;
use crate::data::library_model::ReaderBg;
use crate::images::{self, TextureCache, TiledPicture, tiled_dimensions};
use crate::page_cache;
use crate::store::{ReadCursor, LibraryStore, epoch_ms};
use crate::{CLR_BG, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_SURFACE, SourceHandle, CLR_TEXT, purge_img_cache, pill};
use gpui::{
    AnimationExt as _,
    AnyElement, Bounds, Context, DispatchPhase, Entity, EventEmitter, FocusHandle,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListOffset,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    PinchEvent, Pixels, Point, Render, RenderImage, ScrollWheelEvent, ScrollStrategy,
    SharedString, Size, StatefulInteractiveElement, Styled, UniformListScrollHandle, Window,
    canvas, div, img, list, prelude::FluentBuilder, px, relative, uniform_list,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

const STRIP_MAX_WIDTH: f32 = 900.0;
const KEY_SCROLL_PX: f32 = 120.0;
const WHEEL_SCROLL_PX: f32 = 100.0;
const MAX_ACTIVE_DECODES: usize = 1;
const MAX_BYTE_PREFETCHES: usize = 3;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Paged,
    Vertical,
}

impl Mode {
    fn decode_window(self) -> (usize, usize) {
        match self {
            Mode::Paged | Mode::Vertical => (1, 2),
        }
    }
}

pub enum ReaderSignal {
    DismissSheet,
}

struct ChromeOverlay {
    visible: bool,
    hide_at: Instant,
    seq: u64,
}

impl ChromeOverlay {
    fn new() -> Self {
        Self {
            visible: false,
            hide_at: Instant::now(),
            seq: 0,
        }
    }
}

#[derive(Clone)]
struct StripPage {
    chapter_ix: usize,
    local_ix: usize,
    chapter_len: usize,
    data: Value,
}

pub struct ChapterReader {
    source: SourceHandle,
    cache: Entity<TextureCache>,
    store: Entity<LibraryStore>,
    manga: Value,
    chapters: Arc<Vec<Value>>,
    chapter_ix: usize,
    pages: Vec<StripPage>,
    page_ix: usize,
    mode: Mode,
    rtl: bool,
    strip_list: ListState,
    active_decodes: HashSet<usize>,
    active_byte_fetches: HashSet<usize>,
    failed_pages: HashSet<usize>,
    epoch: u64,
    preloaded_next: Option<(usize, Vec<Value>)>,
    preloading_next: Option<usize>,
    viewport: Size<Pixels>,
    scale_factor: f32,
    status_text: SharedString,
    chapter_error: bool,
    focus: FocusHandle,
    overlay: ChromeOverlay,
    scrubbing: bool,
    chapters_open: bool,
    chapters_closing: bool,
    chapters_anim_epoch: usize,
    settings_open: bool,
    settings_tab: usize,
    zoom_level: f32,
    settings_tab_seg: SegmentControl,
    mode_seg: SegmentControl,
    scale_seg: SegmentControl,
    bg_seg: SegmentControl,
    filter_seg: SegmentControl,
    zoom_out_seg: SegmentControl,
    speed_seg: SegmentControl,
    preload_seg: SegmentControl,
    chapters_scroll: UniformListScrollHandle,
    glide_delta: f32,
    glide_stamp: Instant,
    auto_fullscreen: bool,
    needs_refit: bool,
    decoded_viewport: Size<Pixels>,
    deferred_drops: Vec<Arc<RenderImage>>,
    prefetch_throttled: bool,
    page_ratios: std::collections::HashMap<usize, f32>,
    pending_scroll: Option<(usize, f32)>,
    last_persisted_scroll: f32,
    scroll_save_seq: u64,
}

impl EventEmitter<ReaderSignal> for ChapterReader {}

impl ChapterReader {
    pub fn new(
        src: SourceHandle,
        img_cache: Entity<TextureCache>,
        st: Entity<LibraryStore>,
        item: Value,
        list: Arc<Vec<Value>>,
        index: usize,
        page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus_handle = cx.focus_handle();
        focus_handle.focus(window, cx);
        let cfg = st.read(cx).prefs();
        let is_vertical = crate::is_demo_active() == "vertical" || cfg.scroll_vertical;
        let reader_mode = if is_vertical { Mode::Vertical } else { Mode::Paged };
        let is_rtl = cfg.rtl_layout;
        let vp = crate::titlebar::viewport(window);
        let initial_scroll = {
            let m_url = item["url"].as_str().unwrap_or_default();
            let ch_url = list
                .get(index)
                .and_then(|c| c["url"].as_str())
                .unwrap_or_default();
            st.read(cx)
                .get(&src.id, m_url)
                .and_then(|e| e.progress.as_ref())
                .filter(|p| p.ep_url == ch_url && p.page == page && p.scroll > 0.5)
                .map(|p| (page, p.scroll))
        };

        let mode_idx = if is_vertical { 2 } else if is_rtl { 1 } else { 0 };
        let scale_idx = match cfg.reader_scale_mode.as_str() {
            "fit_width" => 1,
            "fit_height" => 2,
            "original" => 3,
            _ => 0,
        };
        let bg_idx = match cfg.reader_bg {
            ReaderBg::Default => 0,
            ReaderBg::Black => 1,
            ReaderBg::Sepia => 2,
            ReaderBg::White => 3,
        };
        let filter_idx = match cfg.reader_color_filter.as_str() {
            "sepia" => 1,
            "warm_amber" => 2,
            "cool_blue" => 3,
            "grayscale" => 4,
            "invert" => 5,
            _ => 0,
        };
        let zoom_out_idx = match cfg.webtoon_zoom_out {
            0..=4 => 0,
            5..=14 => 1,
            15..=24 => 2,
            _ => 3,
        };
        let speed_idx = match cfg.webtoon_scroll_speed {
            0..=85 => 0,
            86..=125 => 1,
            126..=160 => 2,
            _ => 3,
        };
        let preload_idx = match cfg.preload_pages {
            None => 0,
            Some(0..=2) => 1,
            Some(3..=4) => 2,
            Some(5..=7) => 3,
            Some(_) => 4,
        };

        let mut instance = Self {
            source: src,
            cache: img_cache,
            store: st,
            manga: item,
            chapters: list,
            chapter_ix: index,
            pages: Vec::new(),
            page_ix: 0,
            mode: reader_mode,
            rtl: is_rtl,
            strip_list: ListState::new(0, ListAlignment::Top, px(1500.0)),
            active_decodes: HashSet::new(),
            active_byte_fetches: HashSet::new(),
            failed_pages: HashSet::new(),
            epoch: 0,
            preloaded_next: None,
            preloading_next: None,
            viewport: vp,
            scale_factor: window.scale_factor(),
            status_text: SharedString::default(),
            chapter_error: false,
            focus: focus_handle,
            overlay: ChromeOverlay::new(),
            scrubbing: false,
            chapters_open: false,
            chapters_closing: false,
            chapters_anim_epoch: 0,
            settings_open: false,
            settings_tab: 0,
            zoom_level: 1.0,
            settings_tab_seg: SegmentControl::new(&["Layout & Zoom", "Display & Filters", "Controls"], 0),
            mode_seg: SegmentControl::new(&["LTR", "RTL", "Webtoon"], mode_idx),
            scale_seg: SegmentControl::new(&["Fit Screen", "Fit Width", "Fit Height", "Original"], scale_idx),
            bg_seg: SegmentControl::new(&["Default", "Black", "Sepia", "White"], bg_idx),
            filter_seg: SegmentControl::new(&["None", "Sepia", "Amber", "Blue", "Gray", "Invert"], filter_idx),
            zoom_out_seg: SegmentControl::new(&["0%", "10%", "20%", "30%"], zoom_out_idx),
            speed_seg: SegmentControl::new(&["Slow", "Normal", "Fast", "Turbo"], speed_idx),
            preload_seg: SegmentControl::new(&["Auto", "2", "4", "6", "10"], preload_idx),
            chapters_scroll: UniformListScrollHandle::new(),
            glide_delta: 0.0,
            glide_stamp: Instant::now(),
            auto_fullscreen: false,
            needs_refit: false,
            decoded_viewport: vp,
            deferred_drops: Vec::new(),
            prefetch_throttled: false,
            page_ratios: std::collections::HashMap::new(),
            pending_scroll: initial_scroll,
            last_persisted_scroll: initial_scroll.map_or(0.0, |(_, s)| s),
            scroll_save_seq: 0,
        };

        if instance.store.read(cx).prefs().auto_fullscreen && !window.is_fullscreen() {
            window.toggle_fullscreen();
            instance.auto_fullscreen = true;
            instance.needs_refit = true;
        }
        instance.reveal_chrome(Duration::from_secs(1), cx);
        instance.load_chapter(index, page, cx);
        if crate::demo().is_some() {
            instance.spawn_demo_walk(window, cx);
        }
        instance
    }

    pub fn exit_fullscreen(&mut self, window: &mut Window) {
        if self.auto_fullscreen && window.is_fullscreen() {
            window.toggle_fullscreen();
        }
        self.auto_fullscreen = false;
    }

    pub fn evict_all_pages(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        if !self.pages.is_empty() {
            self.persist_progress(cx);
        }
        let cache_keys: Vec<String> = (0..self.pages.len()).map(|idx| self.cache_key(idx)).collect();
        let mut evicted: Vec<_> = self.cache.update(cx, |img_cache, _| {
            cache_keys
                .iter()
                .filter_map(|key| img_cache.remove(key))
                .flat_map(|pic| pic.to_vec())
                .collect()
        });
        evicted.append(&mut self.deferred_drops);
        purge_img_cache(cx, window, evicted);
        crate::reclaim_memory();
    }

    fn cache_key(&self, page_ix: usize) -> String {
        let (ch_ix, local_ix) = self
            .pages
            .get(page_ix)
            .map_or((self.chapter_ix, page_ix), |p| (p.chapter_ix, p.local_ix));
        let ch_url = self.chapters[ch_ix]["url"].as_str().unwrap_or_default();
        format!("page:{:?}:{ch_url}#{local_ix}", self.mode)
    }

    fn tail_chapter_ix(&self) -> usize {
        self.pages.last().map_or(self.chapter_ix, |p| p.chapter_ix)
    }

    fn current_chapter_progress(&self) -> (usize, usize) {
        self.pages
            .get(self.page_ix)
            .map_or((0, 0), |p| (p.local_ix, p.chapter_len))
    }

    fn current_chapter_span(&self) -> (usize, usize) {
        let Some(cur) = self.pages.get(self.page_ix) else {
            return (0, 0);
        };
        let start = self.page_ix.saturating_sub(cur.local_ix);
        (start, cur.chapter_len)
    }

    fn strip_width(&self) -> f32 {
        f32::from(self.viewport.width).min(STRIP_MAX_WIDTH)
    }

    fn reveal_chrome(&mut self, duration: Duration, cx: &mut Context<Self>) {
        self.overlay.visible = true;
        self.overlay.hide_at = Instant::now() + duration;
        self.arm_hide_timer(cx);
    }

    fn prolong_chrome(&mut self, cx: &mut Context<Self>) {
        if self.overlay.visible {
            self.overlay.hide_at = self.overlay.hide_at.max(Instant::now()) + Duration::from_secs(5);
            self.arm_hide_timer(cx);
        }
    }

    fn toggle_hud(&mut self, cx: &mut Context<Self>) {
        if self.overlay.visible {
            self.overlay.visible = false;
            self.overlay.seq += 1;
            cx.notify();
        } else {
            self.reveal_chrome(Duration::from_secs(5), cx);
        }
    }

    fn arm_hide_timer(&mut self, cx: &mut Context<Self>) {
        self.overlay.seq += 1;
        let token = self.overlay.seq;
        let until = self.overlay.hide_at;
        cx.notify();
        cx.spawn(async move |weak, cx| {
            cx.background_executor()
                .timer(until.saturating_duration_since(Instant::now()))
                .await;
            let _ = weak.update(cx, |reader, cx| {
                if reader.overlay.seq == token {
                    reader.overlay.visible = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn add_glide(&mut self, dy: f32, cx: &mut Context<Self>) {
        let was_idle = self.glide_delta == 0.0;
        if was_idle {
            self.glide_stamp = Instant::now();
        }
        self.glide_delta += dy;
        cx.notify();
        if was_idle {
            cx.spawn(async move |weak, cx| {
                loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(16))
                        .await;
                    let keep_going = weak
                        .update(cx, |this, cx| {
                            if this.glide_delta.abs() < 1.0 {
                                this.glide_delta = 0.0;
                                false
                            } else {
                                cx.notify();
                                true
                            }
                        })
                        .unwrap_or(false);
                    if !keep_going {
                        break;
                    }
                }
            })
            .detach();
        }
    }

    fn load_chapter(&mut self, index: usize, start_page: usize, cx: &mut Context<Self>) {
        self.evict_all_pages(None, cx);
        self.chapter_ix = index;
        self.pages.clear();
        self.page_ix = 0;
        self.active_decodes.clear();
        self.active_byte_fetches.clear();
        self.prefetch_throttled = false;
        self.epoch += 1;
        self.glide_delta = 0.0;
        self.page_ratios.clear();
        self.strip_list.reset(0);

        let chapter_val = self.chapters[index].clone();
        let ch_url = chapter_val["url"].as_str().unwrap_or_default();
        let ch_title = chapter_val["name"].as_str().unwrap_or("Reading").to_string();
        let series_url = self.manga["url"].as_str().unwrap_or_default();
        let series_title = self.manga["title"].as_str().unwrap_or("Kuroha").to_string();

        {
            let st = self.store.read(cx);
            let p = st.prefs();
            if p.discord_rpc && !p.discord_app_id.trim().is_empty() {
                let is_nsfw_source = p.nsfw_sources.iter().any(|id| id == &self.source.id);
                if p.discord_allow_nsfw || !is_nsfw_source {
                    let app_id = p.discord_app_id.clone();
                    let details = series_title.clone();
                    let state_text = ch_title.clone();
                    cx.background_executor()
                        .spawn(async move {
                            let _ = crate::discord::connect(&app_id);
                            let _ = crate::discord::set_activity(&details, &state_text, "");
                        })
                        .detach();
                } else {
                    cx.background_executor()
                        .spawn(async move {
                            let _ = crate::discord::clear();
                        })
                        .detach();
                }
            }
        }

        let marked_unread = self
            .store
            .read(cx)
            .get(&self.source.id, series_url)
            .is_some_and(|entry| entry.marks.get(ch_url) == Some(&false));
        let initial_page = if marked_unread { 0 } else { start_page };

        if let Some((cached_idx, cached_pages)) = self.preloaded_next.take()
            && cached_idx == index
        {
            self.apply_chapter_pages(cached_pages, initial_page, cx);
            cx.notify();
            return;
        }

        self.preloading_next = None;
        self.chapter_error = false;
        self.status_text = "Loading chapter…".into();
        cx.notify();

        let req_epoch = self.epoch;
        let src = self.source.clone();
        let series_title = self.manga["title"].as_str().unwrap_or_default().to_string();
        cx.spawn(async move |weak, cx| {
            let offline = {
                let (s, ch) = (src.clone(), chapter_val.clone());
                cx.background_executor()
                    .spawn(async move { crate::downloads::collect_local_pages(&s, &series_title, &ch) })
                    .await
            };
            let reply = match offline {
                Some(items) => Ok(Value::Array(items)),
                None => src.call(cx, "pages", json!({ "chapter": chapter_val })).await,
            };
            let _ = weak.update(cx, |view, cx| {
                let (epoch, start_at, result) = (req_epoch, initial_page, reply);
                if view.epoch != epoch {
                    return;
                }
                match result {
                    Ok(val) => {
                        let pages = val.as_array().cloned().unwrap_or_default();
                        view.apply_chapter_pages(pages, start_at, cx);
                    }
                    Err(err) => {
                        view.chapter_error = true;
                        view.status_text = err.into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn apply_chapter_pages(&mut self, pages: Vec<Value>, start_at: usize, cx: &mut Context<Self>) {
        let ch_len = pages.len();
        let ch_ix = self.chapter_ix;
        self.pages = pages
            .into_iter()
            .enumerate()
            .map(|(local_ix, data)| StripPage {
                chapter_ix: ch_ix,
                local_ix,
                chapter_len: ch_len,
                data,
            })
            .collect();
        if self.pages.is_empty() {
            self.status_text = "Chapter returned zero pages".into();
            return;
        }
        self.page_ix = start_at.min(self.pages.len() - 1);
        self.strip_list.reset(self.pages.len() + 1);
        let init_offset = self
            .pending_scroll
            .filter(|(p, _)| *p == self.page_ix)
            .map_or(0.0, |(_, s)| s);
        if self.page_ix > 0 || init_offset > 0.0 {
            self.strip_list.scroll_to(ListOffset {
                item_ix: self.page_ix,
                offset_in_item: px(init_offset),
            });
        }
        self.status_text = "Loading page…".into();
        self.sync_window(None, cx);
    }

    fn append_chapter_pages(&mut self, next_ix: usize, pages: Vec<Value>, cx: &mut Context<Self>) {
        if pages.is_empty() || self.mode != Mode::Vertical || self.tail_chapter_ix() != next_ix + 1 {
            return;
        }
        let old_len = self.pages.len();
        let ch_len = pages.len();
        self.pages.extend(pages.into_iter().enumerate().map(|(local_ix, data)| StripPage {
            chapter_ix: next_ix,
            local_ix,
            chapter_len: ch_len,
            data,
        }));
        // Splice new chapter pages directly into the active strip without resetting scroll position.
        self.strip_list.splice(old_len..old_len, ch_len);
        self.schedule_loads(cx);
        self.preload_upcoming_chapter(cx);
        cx.notify();
    }

    fn step_prev_episode(&mut self, cx: &mut Context<Self>) {
        if self.chapter_ix + 1 < self.chapters.len() {
            self.load_chapter(self.chapter_ix + 1, 0, cx);
        }
    }

    fn step_next_episode(&mut self, cx: &mut Context<Self>) {
        if self.chapter_ix > 0 {
            self.load_chapter(self.chapter_ix - 1, 0, cx);
        } else {
            self.status_text = "Already at the newest chapter".into();
            cx.notify();
        }
    }

    fn step_page(&mut self, delta: isize, window: &mut Window, cx: &mut Context<Self>) {
        if self.pages.is_empty() {
            return;
        }
        let target = self.page_ix as isize + delta;
        if target < 0 {
            if self.chapter_ix + 1 < self.chapters.len() {
                self.load_chapter(self.chapter_ix + 1, usize::MAX, cx);
            }
        } else if target as usize >= self.pages.len() {
            self.step_next_episode(cx);
        } else {
            self.page_ix = target as usize;
            self.status_text = "Loading page…".into();
            self.sync_window(Some(window), cx);
            cx.notify();
        }
    }

    fn forward_dir(&self) -> isize {
        if self.rtl { -1 } else { 1 }
    }

    fn set_reading_direction(&mut self, rtl: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.mode == Mode::Vertical {
            self.switch_mode(window, cx);
        }
        self.rtl = rtl;
        self.store
            .update(cx, |s, cx| s.mutate_prefs(cx, |p| p.rtl_layout = rtl));
        cx.notify();
    }

    fn switch_mode(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.evict_all_pages(Some(window), cx);
        self.mode = match self.mode {
            Mode::Paged => Mode::Vertical,
            Mode::Vertical => Mode::Paged,
        };
        let vertical = self.mode == Mode::Vertical;
        self.store
            .update(cx, |s, cx| s.mutate_prefs(cx, |p| p.scroll_vertical = vertical));
        self.active_decodes.clear();
        self.active_byte_fetches.clear();
        self.epoch += 1;
        self.glide_delta = 0.0;
        if !vertical && !self.pages.is_empty() {
            // Trim concatenated webtoon strip back to the active chapter for paged mode.
            let active_ch = self.chapter_ix;
            let local_ix = self.current_chapter_progress().0;
            self.pages.retain(|p| p.chapter_ix == active_ch);
            self.page_ix = local_ix.min(self.pages.len().saturating_sub(1));
        }
        if !self.pages.is_empty() {
            self.strip_list.reset(self.pages.len() + 1);
            self.strip_list.scroll_to(ListOffset {
                item_ix: self.page_ix,
                offset_in_item: px(0.0),
            });
        }
        self.sync_window(Some(window), cx);
        cx.notify();
    }

    fn sync_window(&mut self, window: Option<&mut Window>, cx: &mut Context<Self>) {
        let len = self.pages.len();
        if len == 0 {
            return;
        }
        self.persist_progress(cx);
        let (behind, ahead) = self.mode.decode_window();
        let lo = self.page_ix.saturating_sub(behind);
        let hi = (self.page_ix + ahead).min(len - 1);
        let stale_keys: Vec<String> = (0..len)
            .filter(|i| *i < lo || *i > hi)
            .map(|i| self.cache_key(i))
            .collect();
        let evicted: Vec<_> = self.cache.update(cx, |cache, _| {
            stale_keys
                .iter()
                .filter_map(|k| cache.remove(k))
                .flat_map(|p| p.to_vec())
                .collect()
        });
        purge_img_cache(cx, window, evicted);

        self.failed_pages.clear();
        self.prefetch_throttled = false;
        self.schedule_loads(cx);
        self.preload_upcoming_chapter(cx);
    }

    fn preload_upcoming_chapter(&mut self, cx: &mut Context<Self>) {
        let tail_ch = self.tail_chapter_ix();
        if tail_ch == 0
            || self.pages.is_empty()
            || (self.pages.len() > 6 && self.page_ix + 6 < self.pages.len())
        {
            return;
        }
        let next_ix = tail_ch - 1;
        if self.mode == Mode::Vertical {
            if self.preloaded_next.as_ref().is_some_and(|(ix, _)| *ix == next_ix) {
                if let Some((_, cached_pages)) = self.preloaded_next.take() {
                    self.append_chapter_pages(next_ix, cached_pages, cx);
                }
                return;
            }
        }
        if self.preloaded_next.as_ref().is_some_and(|(ix, _)| *ix == next_ix)
            || self.preloading_next == Some(next_ix)
        {
            return;
        }
        self.preloading_next = Some(next_ix);
        let source = self.source.clone();
        let chapter = self.chapters[next_ix].clone();
        let title = self.manga["title"].as_str().unwrap_or_default().to_string();
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let collect_local_pages = {
                let (src, ch) = (source.clone(), chapter.clone());
                cx.background_executor()
                    .spawn(async move { crate::downloads::collect_local_pages(&src, &title, &ch) })
                    .await
            };
            let result = match collect_local_pages {
                Some(list) => Ok(Value::Array(list)),
                None => source.call(cx, "pages", json!({ "chapter": chapter })).await,
            };
            let Ok(val) = result else {
                let _ = this.update(cx, |view, _| {
                    if view.preloading_next == Some(next_ix) {
                        view.preloading_next = None;
                    }
                });
                return;
            };
            let pages = val.as_array().cloned().unwrap_or_default();
            let head: Vec<Value> = pages.iter().take(3).cloned().collect();
            let _ = this.update(cx, |view, cx| {
                if view.preloading_next == Some(next_ix) {
                    view.preloading_next = None;
                    if view.mode == Mode::Vertical
                        && view.epoch == epoch
                        && view.tail_chapter_ix() == next_ix + 1
                    {
                        view.append_chapter_pages(next_ix, pages, cx);
                    } else {
                        view.preloaded_next = Some((next_ix, pages));
                    }
                }
            });
            for page in head {
                warm_page_cache(&source, page, cx).await;
            }
        })
        .detach();
    }

    fn schedule_loads(&mut self, cx: &mut Context<Self>) {
        let len = self.pages.len();
        if len == 0 {
            return;
        }

        if !self.cache.read(cx).contains(&self.cache_key(self.page_ix)) {
            if !self.active_decodes.contains(&self.page_ix)
                && !self.failed_pages.contains(&self.page_ix)
            {
                self.active_decodes.insert(self.page_ix);
                self.spawn_page_decode(self.page_ix, cx);
            }
            return;
        }

        if self.active_decodes.len() < MAX_ACTIVE_DECODES {
            let (behind, ahead) = self.mode.decode_window();
            let lo = self.page_ix.saturating_sub(behind);
            let hi = (self.page_ix + ahead).min(len - 1);
            let cache_used_bytes = self.cache.read(cx).bytes_matching("page:");
            let watermark = (images::TEXTURE_BUDGET_BYTES * 85) / 100;

            let candidates = std::iter::once(self.page_ix)
                .chain(self.page_ix + 1..=hi)
                .chain(lo..self.page_ix);
            for ix in candidates {
                if self.active_decodes.len() >= MAX_ACTIVE_DECODES {
                    break;
                }
                let critical = ix == self.page_ix || ix == self.page_ix + 1;
                if (critical || (!self.prefetch_throttled && cache_used_bytes < watermark))
                    && !self.active_decodes.contains(&ix)
                    && !self.failed_pages.contains(&ix)
                    && !self.cache.read(cx).contains(&self.cache_key(ix))
                {
                    self.active_decodes.insert(ix);
                    self.spawn_page_decode(ix, cx);
                }
            }
        }

        let preload_count = self.store.read(cx).prefs().preload_pages.unwrap_or(6) as usize;
        if preload_count > 0 {
            let prefetch_hi = (self.page_ix + preload_count).min(len - 1);
            for ix in (self.page_ix + 1)..=prefetch_hi {
                if self.active_byte_fetches.len() >= MAX_BYTE_PREFETCHES {
                    break;
                }
                if self.active_decodes.contains(&ix)
                    || self.active_byte_fetches.contains(&ix)
                    || self.failed_pages.contains(&ix)
                    || self.cache.read(cx).contains(&self.cache_key(ix))
                {
                    continue;
                }
                let page = &self.pages[ix].data;
                if page["local"].as_str().is_some() || page["archive"].as_str().is_some() {
                    continue;
                }
                self.active_byte_fetches.insert(ix);
                self.spawn_byte_prefetch(ix, cx);
            }
        }
    }

    fn spawn_byte_prefetch(&mut self, page_ix: usize, cx: &mut Context<Self>) {
        let source = self.source.clone();
        let page = self.pages[page_ix].data.clone();
        let epoch = self.epoch;
        cx.spawn(async move |this, cx| {
            warm_page_cache(&source, page, cx).await;
            let _ = this.update(cx, |view, _| {
                if view.epoch == epoch {
                    view.active_byte_fetches.remove(&page_ix);
                }
            });
        })
        .detach();
    }

    fn spawn_page_decode(&mut self, page_ix: usize, cx: &mut Context<Self>) {
        let source = self.source.clone();
        let page = self.pages[page_ix].data.clone();
        let key = self.cache_key(page_ix);
        let mode = self.mode;
        let (target_w, target_h) = match mode {
            Mode::Paged => (
                f32::from(self.viewport.width) * self.scale_factor,
                f32::from(self.viewport.height) * self.scale_factor,
            ),
            Mode::Vertical => (
                (self.strip_width() * self.scale_factor.min(1.25)).min(1080.0),
                0.0,
            ),
        };
        let epoch = self.epoch;

        cx.spawn(async move |this, cx| {
            let outcome = decode_page_pipeline(&source, &page, mode, target_w, target_h, cx).await;
            if std::env::var_os("KUROHA_DEMO").is_some() {
                eprintln!(
                    "loaded page {page_ix}: {}",
                    if outcome.is_ok() { "ok" } else { "failed" }
                );
            }
            let _ = this.update(cx, |view, cx| {
                if view.epoch != epoch {
                    return;
                }
                view.active_decodes.remove(&page_ix);
                let (behind, ahead) = view.mode.decode_window();
                match outcome {
                    Ok(picture) if page_ix + behind >= view.page_ix && page_ix <= view.page_ix + ahead => {
                        let cur_key = view.cache_key(view.page_ix);
                        let next_key = (view.page_ix + 1 < view.pages.len())
                            .then(|| view.cache_key(view.page_ix + 1));
                        let mut keep = vec![cur_key.as_str()];
                        if let Some(ref nk) = next_key {
                            keep.push(nk.as_str());
                        }
                        let (evicted, evicted_keys) = view
                            .cache
                            .update(cx, |c, _| c.insert_keeping(key, picture, &keep));
                        let lo = view.page_ix.saturating_sub(behind);
                        let hi = (view.page_ix + ahead).min(view.pages.len().saturating_sub(1));
                        if evicted_keys
                            .iter()
                            .any(|k| (lo..=hi).any(|idx| view.cache_key(idx) == *k))
                        {
                            view.prefetch_throttled = true;
                        }
                        view.deferred_drops.extend(evicted);
                        if view.mode == Mode::Vertical {
                            view.strip_list.remeasure_items(page_ix..page_ix + 1);
                            if let Some((target_pg, scroll_px)) = view.pending_scroll {
                                if target_pg == page_ix {
                                    view.strip_list.scroll_to(ListOffset {
                                        item_ix: page_ix,
                                        offset_in_item: px(scroll_px),
                                    });
                                    view.pending_scroll = None;
                                }
                            }
                        }
                    }
                    Ok(_) => {}
                    Err(err) => {
                        view.failed_pages.insert(page_ix);
                        if page_ix == view.page_ix {
                            view.status_text = format!("Couldn't load this page: {err}").into();
                        } else {
                            eprintln!("page {page_ix}: {err}");
                        }
                    }
                }
                view.schedule_loads(cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn persist_progress(&mut self, cx: &mut Context<Self>) {
        if self.store.read(cx).prefs().incognito_mode {
            return;
        }
        let ch = &self.chapters[self.chapter_ix];
        let (local_ix, ch_len) = self.current_chapter_progress();
        let completed = ch_len > 0 && local_ix + 1 >= ch_len;
        let scroll_offset = if self.mode == Mode::Vertical {
            let live = f32::from(self.strip_list.logical_scroll_top().offset_in_item).max(0.0);
            if live == 0.0 {
                self.pending_scroll
                    .filter(|(p, _)| *p == self.page_ix)
                    .map_or(0.0, |(_, s)| s)
            } else {
                live
            }
        } else {
            0.0
        };
        self.last_persisted_scroll = scroll_offset;
        let progress = ReadCursor {
            ep_url: ch["url"].as_str().unwrap_or_default().to_string(),
            ep_title: ch["name"].as_str().unwrap_or("Chapter").to_string(),
            page: local_ix,
            pages: ch_len,
            at: epoch_ms(),
            scroll: scroll_offset,
        };
        let (source, manga, chapters) = (
            self.source.clone(),
            self.manga.clone(),
            self.chapters.clone(),
        );
        self.store.update(cx, |store, cx| {
            store.update(&source.id, &source.name, &manga, cx, |series| {
                if series.chapters.is_empty() {
                    series.chapters = chapters;
                }
                if completed && !progress.ep_url.is_empty() {
                    series.marks.insert(progress.ep_url.clone(), true);
                }
                series.progress = Some(progress);
            })
        });
    }

    fn scrub_to_point(
        &mut self,
        pos: Point<Pixels>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let count = self.pages.len();
        if count < 2 {
            return;
        }
        let ratio = match self.mode {
            Mode::Paged if self.rtl => {
                f32::from(bounds.origin.x + bounds.size.width - pos.x)
                    / f32::from(bounds.size.width)
            }
            Mode::Paged => f32::from(pos.x - bounds.origin.x) / f32::from(bounds.size.width),
            Mode::Vertical => f32::from(pos.y - bounds.origin.y) / f32::from(bounds.size.height),
        };
        let target = scrubber_slot(ratio, count);
        self.jump_to_page(target, window, cx);
    }

    fn jump_to_page(&mut self, target: usize, window: &mut Window, cx: &mut Context<Self>) {
        if target == self.page_ix || target >= self.pages.len() {
            return;
        }
        match self.mode {
            Mode::Paged => {
                self.page_ix = target;
                self.status_text = "Loading page…".into();
                self.sync_window(Some(window), cx);
            }
            Mode::Vertical => self.strip_list.scroll_to(ListOffset {
                item_ix: target,
                offset_in_item: px(0.0),
            }),
        }
        cx.notify();
    }

    fn render_scrubber(&self, cx: &mut Context<Self>) -> AnyElement {
        let count = self.pages.len();
        let is_vertical = self.mode == Mode::Vertical;
        let (vw, vh) = (
            f32::from(self.viewport.width),
            f32::from(self.viewport.height),
        );
        let track_len = if is_vertical {
            vh - f32::from(crate::u(72.0 + 112.0))
        } else {
            (vw * 0.6).min(f32::from(crate::u(640.0)))
        };
        let step = advance_spinner(track_len, count);
        let reverse_x = self.rtl && !is_vertical;
        let pos_ratio = |ix: usize| {
            let frac = ix as f32 / (count - 1) as f32;
            relative(if reverse_x { 1.0 - frac } else { frac })
        };
        let marker = |ix: usize, dia: f32, color: u32| {
            let d = div()
                .absolute()
                .size(crate::u(dia))
                .rounded_full()
                .bg(crate::rgb(color));
            let offset = crate::u(-dia / 2.0);
            if is_vertical {
                d.top(pos_ratio(ix)).mt(offset).left(relative(0.5)).ml(offset)
            } else {
                d.left(pos_ratio(ix)).ml(offset).top(relative(0.5)).mt(offset)
            }
        };

        let rail = div().absolute().bg(crate::rgb(CLR_LINE));
        let rail = if is_vertical {
            rail.top_0().bottom_0().left(relative(0.5)).w(px(2.0)).ml(px(-1.0))
        } else {
            rail.left_0().right_0().top(relative(0.5)).h(px(2.0)).mt(px(-1.0))
        };

        let ticks = (0..count)
            .filter(|i| i % step == 0 || *i == count - 1)
            .map(|i| marker(i, 5.0, if i <= self.page_ix { CLR_MUTED } else { CLR_LINE }));

        let badge = self.scrubbing.then(|| {
            let pill_el = div()
                .absolute()
                .font_family(crate::fonts::mono())
                .text_size(crate::u(12.0))
                .text_color(crate::rgb(CLR_TEXT))
                .bg(crate::rgb(CLR_SURFACE))
                .px_1()
                .rounded(crate::u(4.0))
                .whitespace_nowrap()
                .child(format!("{}", self.page_ix + 1));
            if is_vertical {
                pill_el
                    .right(crate::u(30.0))
                    .top(pos_ratio(self.page_ix))
                    .mt(crate::u(-9.0))
            } else {
                pill_el
                    .bottom(crate::u(22.0))
                    .left(pos_ratio(self.page_ix))
                    .ml(crate::u(-12.0))
            }
        });

        let weak = cx.entity().downgrade();
        let drag_surface = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let target = weak.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && ev.button == MouseButton::Left
                        && bounds.contains(&ev.position)
                    {
                        cx.stop_propagation();
                        let _ = target.update(cx, |r, cx| {
                            r.scrubbing = true;
                            r.scrub_to_point(ev.position, bounds, window, cx);
                        });
                    }
                });
                let target = weak.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = target.update(cx, |r, cx| {
                            if r.scrubbing && ev.pressed_button == Some(MouseButton::Left) {
                                r.scrub_to_point(ev.position, bounds, window, cx);
                            }
                        });
                    }
                });
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                        let _ = weak.update(cx, |r, cx| {
                            if r.scrubbing {
                                r.scrubbing = false;
                                cx.stop_propagation();
                                r.reveal_chrome(Duration::from_secs(3), cx);
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let track = div()
            .relative()
            .child(rail)
            .children(ticks)
            .child(marker(self.page_ix, 13.0, crate::CLR_ACCENT))
            .children(badge)
            .child(drag_surface);
        let track = if is_vertical {
            track.w(crate::u(20.0)).h_full()
        } else {
            track.h(crate::u(20.0)).w(px(track_len))
        };

        let pad = crate::u(10.0);
        let bar = div()
            .id("scrubber")
            .on_hover(cx.listener(|view, hovered: &bool, _, cx| {
                if *hovered {
                    view.prolong_chrome(cx);
                }
            }))
            .flex()
            .p(pad)
            .rounded_full()
            .bg(crate::rgba((CLR_BG << 8) | 0xE2))
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .shadow(crate::shadow_floating())
            .child(track);

        if is_vertical {
            bar.absolute()
                .right(crate::u(16.0))
                .top(crate::u(72.0) - pad)
                .bottom(crate::u(112.0) - pad)
                .into_any_element()
        } else {
            div()
                .absolute()
                .bottom(crate::u(84.0))
                .left_0()
                .right_0()
                .flex()
                .justify_center()
                .child(bar)
                .into_any_element()
        }
    }

    fn close_chapters_drawer(&mut self, cx: &mut Context<Self>) {
        if !self.chapters_open || self.chapters_closing {
            return;
        }
        self.chapters_open = false;
        self.chapters_closing = true;
        self.chapters_anim_epoch = self.chapters_anim_epoch.wrapping_add(1);
        let epoch = self.chapters_anim_epoch;
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(190))
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.chapters_anim_epoch == epoch && view.chapters_closing {
                    view.chapters_closing = false;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn toggle_chapters_drawer(&mut self, cx: &mut Context<Self>) {
        if self.chapters_open {
            self.close_chapters_drawer(cx);
            self.reveal_chrome(Duration::from_secs(3), cx);
        } else {
            self.chapters_open = true;
            self.chapters_closing = false;
            self.chapters_anim_epoch = self.chapters_anim_epoch.wrapping_add(1);
            self.chapters_scroll
                .scroll_to_item(self.chapter_ix, ScrollStrategy::Center);
            cx.notify();
        }
    }

    fn render_chapters_drawer(&self, cx: &mut Context<Self>) -> AnyElement {
        let active_ix = self.chapter_ix;
        let list_el = uniform_list(
            "reader-chapters",
            self.chapters.len(),
            cx.processor(move |view, range: std::ops::Range<usize>, _, cx| {
                range
                    .map(|ix| {
                        let title = view.chapters[ix]["name"]
                            .as_str()
                            .unwrap_or("Chapter")
                            .to_string();
                        let is_active = ix == active_ix;
                        let ch_num = view.chapters.len().saturating_sub(ix);
                        div()
                            .id(("reader-ch", ix))
                            .w_full()
                            .h(crate::u(40.0))
                            .px(crate::u(14.0))
                            .flex()
                            .items_center()
                            .gap(crate::u(10.0))
                            .rounded(crate::u(crate::R_SM))
                            .cursor_pointer()
                            .text_size(crate::u(13.0))
                            .when(is_active, |d| {
                                d.bg(crate::rgb(CLR_HOVER))
                                    .text_color(crate::rgb(CLR_TEXT))
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!is_active, |d| {
                                d.text_color(crate::rgb(CLR_MUTED))
                                    .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                            })
                            .child(
                                div()
                                    .w(crate::u(28.0))
                                    .font_family(crate::fonts::mono())
                                    .text_size(crate::u(10.5))
                                    .text_color(crate::rgb(if is_active {
                                        crate::CLR_ACCENT_FG
                                    } else {
                                        CLR_FAINT
                                    }))
                                    .child(format!("{ch_num:02}")),
                            )
                            .child(div().flex_1().min_w_0().truncate().child(title))
                            .when(is_active, |d| {
                                d.child(
                                    div()
                                        .size(crate::u(6.0))
                                        .rounded_full()
                                        .bg(crate::rgb(crate::CLR_ACCENT)),
                                )
                            })
                            .on_click(cx.listener(move |view, _, _, cx| {
                                cx.stop_propagation();
                                view.chapters_open = false;
                                view.load_chapter(ix, 0, cx);
                                view.reveal_chrome(Duration::from_secs(3), cx);
                            }))
                    })
                    .collect::<Vec<_>>()
            }),
        )
        .track_scroll(&self.chapters_scroll)
        .size_full();

        let total_ch = self.chapters.len();
        let drawer = div()
            .id("chapter-menu")
            .occlude()
            .absolute()
            .top(crate::u(58.0))
            .bottom_0()
            .right_0()
            .w(crate::u(360.0))
            .max_w_full()
            .bg(crate::rgba((CLR_SURFACE << 8) | 0xFA))
            .border_l_1()
            .border_color(crate::rgb(CLR_LINE))
            .shadow(crate::shadow_floating())
            .flex()
            .flex_col()
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .child(
                div()
                    .px(crate::u(20.0))
                    .py(crate::u(16.0))
                    .border_b_1()
                    .border_color(crate::rgb(crate::CLR_RULE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(crate::u(2.0))
                            .child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(crate::u(10.0))
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .child(format!("INDEX · {total_ch} CHAPTERS")),
                            )
                            .child(
                                div()
                                    .font_family(crate::fonts::display())
                                    .text_size(crate::u(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(crate::rgb(CLR_TEXT))
                                    .child("Chapters"),
                            ),
                    )
                    .child(
                        dock_button("ch-drawer-close", "Close".into_any_element(), false)
                            .on_click(cx.listener(|view, _, _, cx| {
                                cx.stop_propagation();
                                view.toggle_chapters_drawer(cx);
                            })),
                    ),
            )
            .child(div().flex_1().min_h_0().p(crate::u(10.0)).child(list_el));

        let anim_epoch = self.chapters_anim_epoch;
        if self.chapters_closing {
            drawer
                .with_animation(
                    ("reader-ch-out", anim_epoch),
                    crate::fast_anim(),
                    |d, t| d.right(crate::u(-36.0 * t)).opacity((1.0 - t).max(0.0)),
                )
                .into_any_element()
        } else {
            drawer
                .with_animation(
                    ("reader-ch-in", anim_epoch),
                    crate::sheet_anim(),
                    |d, t| d.right(crate::u(-36.0 * (1.0 - t))).opacity(t),
                )
                .into_any_element()
        }
    }

    fn refresh_strip_layout(&mut self) {
        if self.mode == Mode::Vertical && !self.pages.is_empty() {
            let top = self.strip_list.logical_scroll_top();
            self.strip_list.reset(self.pages.len() + 1);
            self.strip_list.scroll_to(top);
        }
    }

    fn arbitrary_zoom_enabled(&self, cx: &gpui::App) -> bool {
        self.store.read(cx).prefs().reader_arbitrary_zoom
    }

    fn effective_zoom(&self, cx: &gpui::App) -> f32 {
        if self.arbitrary_zoom_enabled(cx) {
            self.zoom_level.clamp(0.5, 4.0)
        } else {
            1.0
        }
    }

    fn set_zoom(&mut self, next: f32, cx: &mut Context<Self>) {
        if !self.arbitrary_zoom_enabled(cx) {
            self.zoom_level = 1.0;
            self.refresh_strip_layout();
            cx.notify();
            return;
        }
        let clamped = next.clamp(0.5, 4.0);
        self.zoom_level = if (clamped - 1.0).abs() < 0.03 { 1.0 } else { clamped };
        self.refresh_strip_layout();
        cx.notify();
    }

    fn step_zoom(&mut self, factor: f32, cx: &mut Context<Self>) {
        let next = self.zoom_level * factor;
        self.set_zoom(next, cx);
    }

    fn handle_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ctrl_or_cmd = ev.keystroke.modifiers.control || ev.keystroke.modifiers.platform;
        if ctrl_or_cmd && self.arbitrary_zoom_enabled(cx) {
            match ev.keystroke.key.as_str() {
                "=" | "+" => {
                    cx.stop_propagation();
                    self.step_zoom(1.15, cx);
                    return;
                }
                "-" | "_" => {
                    cx.stop_propagation();
                    self.step_zoom(1.0 / 1.15, cx);
                    return;
                }
                "0" => {
                    cx.stop_propagation();
                    self.set_zoom(1.0, cx);
                    return;
                }
                _ => {}
            }
        }
        let jump = f32::from(self.viewport.height) * 0.85;
        let inv = self.store.read(cx).prefs().invert_nav_keys;
        let nav_sign = if inv { -1 } else { 1 };
        match (self.mode, ev.keystroke.key.as_str()) {
            (_, "escape") if self.settings_open => { self.settings_open = false; cx.notify(); }
            (_, "escape") if self.chapters_open => self.toggle_chapters_drawer(cx),
            (_, "escape") => cx.emit(ReaderSignal::DismissSheet),
            (_, ",") => {
                self.close_chapters_drawer(cx);
                self.settings_open = !self.settings_open;
                cx.notify();
            }
            (_, "g") => self.toggle_chapters_drawer(cx),
            (_, "s") => self.save_current_page(cx),
            (_, "v") => {
                self.switch_mode(window, cx);
                let idx = if self.mode == Mode::Vertical { 2 } else if self.rtl { 1 } else { 0 };
                self.mode_seg.pick(idx);
            }
            (_, "f") => window.toggle_fullscreen(),
            (Mode::Paged, "right") => self.step_page(self.forward_dir() * nav_sign, window, cx),
            (Mode::Paged, "left") => self.step_page(-self.forward_dir() * nav_sign, window, cx),
            (Mode::Paged, "space" | "pagedown" | "down") => self.step_page(nav_sign, window, cx),
            (Mode::Paged, "pageup" | "up") => self.step_page(-nav_sign, window, cx),
            (Mode::Vertical, "left") => {
                if inv { self.step_next_episode(cx) } else { self.step_prev_episode(cx) }
            }
            (Mode::Vertical, "right") => {
                if inv { self.step_prev_episode(cx) } else { self.step_next_episode(cx) }
            }
            (Mode::Vertical, "down") => self.add_glide(KEY_SCROLL_PX, cx),
            (Mode::Vertical, "up") => self.add_glide(-KEY_SCROLL_PX, cx),
            (Mode::Vertical, "space" | "pagedown") => self.add_glide(jump, cx),
            (Mode::Vertical, "pageup") => self.add_glide(-jump, cx),
            _ => {}
        }
    }

    fn save_current_page(&mut self, cx: &mut Context<Self>) {
        let Some(page) = self.pages.get(self.page_ix).map(|p| p.data.clone()) else {
            return;
        };
        let title = self
            .manga
            .get("title")
            .and_then(Value::as_str)
            .unwrap_or("kuroha")
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect::<String>();
        let ch_name = self
            .chapters
            .get(self.chapter_ix)
            .and_then(|c| c.get("name").and_then(Value::as_str))
            .unwrap_or("ch")
            .chars()
            .map(|c| if c.is_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
            .collect::<String>();
        let page_num = self.page_ix + 1;
        let source = self.source.clone();
        self.status_text = "Saving page…".into();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let page_bytes: Option<(Vec<u8>, String)> = if let Some(local) = page["local"].as_str() {
                let p = PathBuf::from(local);
                let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("png").to_string();
                cx.background_executor()
                    .spawn(async move { std::fs::read(&p).ok().map(|b| (b, ext)) })
                    .await
            } else {
                let key = page.to_string();
                let cached = cx
                    .background_executor()
                    .spawn(async move { page_cache::get(&key) })
                    .await;
                if let Some(bytes) = cached {
                    Some((bytes, "png".into()))
                } else if let Ok(path_val) = source.call(cx, "download", json!({ "page": page })).await
                    && let Some(p_str) = path_val.as_str()
                {
                    let p = PathBuf::from(p_str);
                    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("png").to_string();
                    cx.background_executor()
                        .spawn(async move { std::fs::read(&p).ok().map(|b| (b, ext)) })
                        .await
                } else {
                    None
                }
            };

            let result = cx
                .background_executor()
                .spawn(async move {
                    let (bytes, ext) = page_bytes.ok_or_else(|| "Page file unavailable".to_string())?;
                    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
                    let pics = std::env::var_os("XDG_PICTURES_DIR")
                        .map(PathBuf::from)
                        .unwrap_or_else(|| home.join("Pictures"))
                        .join("Kuroha");
                    std::fs::create_dir_all(&pics).map_err(|e| e.to_string())?;
                    let fname = format!(
                        "{}_{}_p{:03}.{}",
                        title.chars().take(36).collect::<String>(),
                        ch_name.chars().take(24).collect::<String>(),
                        page_num,
                        ext
                    );
                    let dest = pics.join(fname);
                    std::fs::write(&dest, &bytes).map_err(|e| e.to_string())?;
                    Ok::<PathBuf, String>(dest)
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                match result {
                    Ok(dest) => {
                        view.status_text = format!(
                            "Saved to {}",
                            dest.file_name().and_then(|f| f.to_str()).unwrap_or("Pictures/Kuroha")
                        )
                        .into();
                    }
                    Err(e) => {
                        view.status_text = format!("Save failed: {e}").into();
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_strip_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let zoom = self.effective_zoom(cx);
        let (show_gaps, webtoon_zoom_out, scale_mode) = {
            let p = self.store.read(cx).prefs();
            (p.webtoon_gaps, p.webtoon_zoom_out, p.reader_scale_mode.clone())
        };
        let vw = f32::from(self.viewport.width).max(320.0);
        let base_w = match scale_mode.as_str() {
            "fit_width" => vw,
            "fit_height" => vw.min(640.0),
            _ => self.strip_width(),
        };
        let margin_factor = 1.0 - (webtoon_zoom_out.min(40) as f32 / 100.0);
        let col_w = (base_w * margin_factor * zoom).max(160.0);
        if ix >= self.pages.len() {
            if self.tail_chapter_ix() > 0 {
                // Seamless continuous webtoon strip: next chapter splices right here with zero gap.
                return div().w_full().h(px(1.0)).into_any_element();
            }
            return div()
                .w_full()
                .py(crate::u(28.0))
                .flex()
                .justify_center()
                .font_family(crate::fonts::mono())
                .text_size(crate::u(11.0))
                .text_color(crate::rgb(CLR_MUTED))
                .child("END OF SERIES · LATEST CHAPTER")
                .into_any_element();
        }

        let content = match self.cache.update(cx, |c, _| c.get(&self.cache_key(ix))) {
            Some(pic) => {
                let ratio: f32 = pic
                    .iter()
                    .map(|tile| {
                        let s = tile.size(0);
                        s.height.0 as f32 / s.width.0.max(1) as f32
                    })
                    .sum();
                if ratio > 0.1 {
                    self.page_ratios.insert(ix, ratio.clamp(0.25, 12.0));
                }
                let final_w = if scale_mode == "original" {
                    let nat_w = tiled_dimensions(&pic).0 as f32 / self.scale_factor.max(1.0);
                    (nat_w * margin_factor * zoom).max(160.0)
                } else {
                    col_w
                };
                render_picture_el(&pic, final_w).into_any_element()
            }
            None => {
                let ratio = self.page_ratios.get(&ix).copied().unwrap_or(1.42);
                div()
                    .w(px(col_w))
                    .h(px(col_w * ratio))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_color(crate::rgb(CLR_MUTED))
                    .child(format!("Page {}", ix + 1))
                    .into_any_element()
            }
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .when(show_gaps, |d| d.pb(crate::u(14.0)))
            .child(content)
            .into_any_element()
    }

    fn render_status_placeholder(&self, suffix: &'static str, cx: &mut Context<Self>) -> AnyElement {
        let show_actions =
            self.chapter_error || (self.mode == Mode::Paged && self.failed_pages.contains(&self.page_ix));
        let web_url = self
            .chapters
            .get(self.chapter_ix)
            .and_then(|c| c["url"].as_str())
            .filter(|u| u.starts_with("http"))
            .map(str::to_string)
            .unwrap_or_else(|| self.source.base_url.clone());

        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_3()
            .text_color(crate::rgb(CLR_MUTED))
            .child(self.status_text.clone())
            .when(show_actions, |d| {
                let retry_id = if suffix.is_empty() {
                    "reader-retry"
                } else {
                    "reader-retry-v"
                };
                let webview_id = if suffix.is_empty() {
                    "reader-webview"
                } else {
                    "reader-webview-v"
                };
                d.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(pill(retry_id, "Try again", false).on_click(cx.listener(
                            |view, _, window, cx| {
                                cx.stop_propagation();
                                if view.pages.is_empty() {
                                    view.load_chapter(view.chapter_ix, view.page_ix, cx);
                                } else {
                                    view.sync_window(Some(window), cx);
                                }
                            },
                        )))
                        .when(!web_url.is_empty(), |d| {
                            d.child(pill(webview_id, "Open in WebView", false).on_click(
                                cx.listener(move |view, _, _, cx| {
                                    cx.stop_propagation();
                                    crate::challenge::browse(
                                        cx,
                                        view.source.host.clone(),
                                        web_url.clone(),
                                        crate::challenge::resolve_browser_ua(String::new()),
                                    );
                                }),
                            ))
                        }),
                )
            })
            .into_any_element()
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let series_title: SharedString = self.manga["title"]
            .as_str()
            .unwrap_or("Reading")
            .to_string()
            .into();
        let ch_name: SharedString = self.chapters[self.chapter_ix]["name"]
            .as_str()
            .unwrap_or("Chapter")
            .to_string()
            .into();
        let (local_ix, count) = self.current_chapter_progress();
        let prefs = self.store.read(cx).prefs();
        let show_page_num = !prefs.hide_page_number && count > 0;
        let zoom_enabled = prefs.reader_arbitrary_zoom;
        let zoom_pct = (self.effective_zoom(cx) * 100.0).round() as i32;
        let is_zoomed = zoom_enabled && (self.zoom_level - 1.0).abs() >= 0.02;
        let mode_tag = match self.mode {
            Mode::Vertical => "WEBTOON",
            Mode::Paged if self.rtl => "RTL",
            Mode::Paged => "LTR",
        };
        let subtitle_line = if show_page_num {
            format!(
                "{ch_name}  ·  PAGE {:02} OF {:02}  ·  {mode_tag}",
                local_ix + 1,
                count
            )
        } else {
            format!("{ch_name}  ·  {mode_tag}")
        };
        let hover = |view: &mut Self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>| {
            if *hovered {
                view.prolong_chrome(cx);
            }
        };

        div()
            .id("reader-top-hud")
            .on_hover(cx.listener(hover))
            .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .h(crate::u(58.0))
            .px(crate::u(24.0))
            .bg(crate::rgba((CLR_BG << 8) | 0xEC))
            .border_b_1()
            .border_color(crate::rgb(crate::CLR_RULE))
            .flex()
            .items_center()
            .justify_between()
            .gap(crate::u(18.0))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(crate::u(14.0))
                    .child(
                        dock_button(
                            "reader-back",
                            div()
                                .flex()
                                .items_center()
                                .gap(crate::u(5.0))
                                .child(crate::chevron(true, 14.0))
                                .child("Back")
                                .into_any_element(),
                            false,
                        )
                        .on_click(cx.listener(|_, _, _, cx| {
                            cx.stop_propagation();
                            cx.emit(ReaderSignal::DismissSheet);
                        })),
                    )
                    .child(
                        div()
                            .w(px(1.0))
                            .h(crate::u(22.0))
                            .bg(crate::rgb(crate::CLR_RULE)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(crate::u(2.0))
                            .child(
                                div()
                                    .font_family(crate::fonts::display())
                                    .text_size(crate::u(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(crate::rgb(CLR_TEXT))
                                    .truncate()
                                    .child(series_title),
                            )
                            .child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(crate::u(10.0))
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .truncate()
                                    .child(subtitle_line),
                            ),
                    ),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(crate::u(6.0))
                    .when(zoom_enabled, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(crate::u(2.0))
                                .px(crate::u(4.0))
                                .py(crate::u(3.0))
                                .rounded_full()
                                .bg(crate::rgb(CLR_SURFACE))
                                .border_1()
                                .border_color(crate::rgb(crate::CLR_RULE))
                                .child(
                                    div()
                                        .id("top-zoom-out")
                                        .size(crate::u(24.0))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .font_family(crate::fonts::mono())
                                        .text_size(crate::u(12.5))
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                        .child("−")
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            cx.stop_propagation();
                                            view.step_zoom(1.0 / 1.15, cx);
                                            view.prolong_chrome(cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id("top-zoom-reset")
                                        .h(crate::u(24.0))
                                        .px(crate::u(7.0))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .font_family(crate::fonts::mono())
                                        .text_size(crate::u(11.0))
                                        .font_weight(if is_zoomed { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                                        .text_color(crate::rgb(if is_zoomed { crate::CLR_ACCENT_FG } else { CLR_MUTED }))
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                        .child(format!("{zoom_pct}%"))
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            cx.stop_propagation();
                                            view.set_zoom(1.0, cx);
                                            view.prolong_chrome(cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id("top-zoom-in")
                                        .size(crate::u(24.0))
                                        .rounded_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .font_family(crate::fonts::mono())
                                        .text_size(crate::u(12.5))
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                        .child("+")
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            cx.stop_propagation();
                                            view.step_zoom(1.15, cx);
                                            view.prolong_chrome(cx);
                                        })),
                                ),
                        )
                        .child(
                            div()
                                .w(px(1.0))
                                .h(crate::u(18.0))
                                .mx(crate::u(4.0))
                                .bg(crate::rgb(crate::CLR_RULE)),
                        )
                    })
                    .child(
                        dock_button(
                            "top-chapters",
                            "Chapters".into_any_element(),
                            self.chapters_open,
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            cx.stop_propagation();
                            view.settings_open = false;
                            view.toggle_chapters_drawer(cx);
                        })),
                    )
                    .child(
                        dock_button("top-save-page", "Save".into_any_element(), false)
                            .on_click(cx.listener(|view, _, _, cx| {
                                cx.stop_propagation();
                                view.save_current_page(cx);
                            })),
                    )
                    .child(
                        dock_button(
                            "top-settings",
                            "Settings".into_any_element(),
                            self.settings_open,
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            cx.stop_propagation();
                            view.close_chapters_drawer(cx);
                            view.settings_open = !view.settings_open;
                            view.prolong_chrome(cx);
                            cx.notify();
                        })),
                    )
                    .child(
                        dock_button("top-fullscreen", "Fullscreen".into_any_element(), false)
                            .on_click(cx.listener(|_, _, window, cx| {
                                cx.stop_propagation();
                                window.toggle_fullscreen();
                            })),
                    ),
            )
            .with_animation(
                "reader-top-in",
                crate::fast_anim(),
                |d, t| d.top(crate::u(-12.0 * (1.0 - t))).opacity(0.2 + 0.8 * t),
            )
            .into_any_element()
    }

    fn render_settings_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.settings_open {
            return None;
        }
        use crate::pages::library_collection::smooth_toggle_row;

        let cfg = self.store.read(cx).prefs();
        let tab = self.settings_tab;
        let zoom_pct = (self.effective_zoom(cx) * 100.0).round() as i32;
        let dim_pct = cfg.reader_dim_percent.min(70);

        let setting_row = |title: &'static str, desc: &'static str, control: AnyElement, divider: bool| {
            div()
                .px(crate::u(14.0))
                .py(crate::u(11.0))
                .when(divider, |d| d.border_t_1().border_color(crate::rgb(crate::CLR_RULE)))
                .flex()
                .items_center()
                .justify_between()
                .gap(crate::u(12.0))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .gap(crate::u(1.0))
                        .child(
                            div()
                                .text_size(crate::u(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(crate::rgb(CLR_TEXT))
                                .child(title),
                        )
                        .child(
                            div()
                                .text_size(crate::u(11.5))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child(desc),
                        ),
                )
                .child(control)
        };

        let shortcut_row = |keys: &'static str, label: &'static str| {
            div()
                .px(crate::u(12.0))
                .py(crate::u(8.0))
                .rounded(crate::u(crate::R_SM))
                .bg(crate::rgb(CLR_BG))
                .border_1()
                .border_color(crate::rgb(crate::CLR_RULE))
                .flex()
                .items_center()
                .justify_between()
                .gap(crate::u(8.0))
                .child(
                    div()
                        .text_size(crate::u(12.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(label),
                )
                .child(
                    div()
                        .font_family(crate::fonts::mono())
                        .text_size(crate::u(10.5))
                        .text_color(crate::rgb(CLR_TEXT))
                        .child(keys),
                )
        };

        let body: AnyElement = match tab {
            0 => div()
                .flex()
                .flex_col()
                .gap(crate::u(12.0))
                .child(
                    div()
                        .rounded(crate::u(crate::R_MD))
                        .bg(crate::rgb(CLR_BG))
                        .border_1()
                        .border_color(crate::rgb(crate::CLR_RULE))
                        .flex()
                        .flex_col()
                        .child(setting_row(
                            "Reading mode",
                            "Page direction or continuous vertical webtoon strip",
                            self.mode_seg
                                .render_compact(
                                    "rm-mode-seg",
                                    cx.listener(|view, idx: &usize, window, cx| {
                                        view.mode_seg.pick(*idx);
                                        match *idx {
                                            0 => view.set_reading_direction(false, window, cx),
                                            1 => view.set_reading_direction(true, window, cx),
                                            _ => {
                                                if view.mode != Mode::Vertical {
                                                    view.switch_mode(window, cx);
                                                }
                                            }
                                        }
                                    }),
                                )
                                .into_any_element(),
                            false,
                        ))
                        .child(setting_row(
                            "Scale & fit mode",
                            "How paged manga fits inside the reader viewport",
                            self.scale_seg
                                .render_compact(
                                    "rm-scale-seg",
                                    cx.listener(|view, idx: &usize, _, cx| {
                                        view.scale_seg.pick(*idx);
                                        let mode = match *idx {
                                            1 => "fit_width",
                                            2 => "fit_height",
                                            3 => "original",
                                            _ => "fit_screen",
                                        };
                                        view.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.reader_scale_mode = mode.into());
                                        });
                                        view.refresh_strip_layout();
                                        cx.notify();
                                    }),
                                )
                                .into_any_element(),
                            true,
                        ))
                        .child(setting_row(
                            "Zoom level",
                            if cfg.reader_arbitrary_zoom {
                                "Pinch on touchpad, Ctrl+Scroll, or Ctrl + / − / 0"
                            } else {
                                "Enable arbitrary zoom below to zoom freely"
                            },
                            div()
                                .flex()
                                .items_center()
                                .gap(crate::u(6.0))
                                .when(!cfg.reader_arbitrary_zoom, |d| d.opacity(0.45))
                                .child(
                                    div()
                                        .id("rm-zoom-dec")
                                        .size(crate::u(26.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(crate::rgb(CLR_LINE))
                                        .bg(crate::rgb(CLR_SURFACE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_size(crate::u(13.0))
                                        .text_color(crate::rgb(CLR_TEXT))
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                                        .child("−")
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.step_zoom(1.0 / 1.15, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id("rm-zoom-val")
                                        .min_w(crate::u(48.0))
                                        .h(crate::u(26.0))
                                        .px(crate::u(8.0))
                                        .rounded_full()
                                        .bg(crate::rgb(CLR_SURFACE))
                                        .border_1()
                                        .border_color(crate::rgb(crate::CLR_RULE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .font_family(crate::fonts::mono())
                                        .text_size(crate::u(11.5))
                                        .text_color(crate::rgb(CLR_TEXT))
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                                        .child(format!("{zoom_pct}%"))
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.set_zoom(1.0, cx);
                                        })),
                                )
                                .child(
                                    div()
                                        .id("rm-zoom-inc")
                                        .size(crate::u(26.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(crate::rgb(CLR_LINE))
                                        .bg(crate::rgb(CLR_SURFACE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_size(crate::u(13.0))
                                        .text_color(crate::rgb(CLR_TEXT))
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                                        .child("+")
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.step_zoom(1.15, cx);
                                        })),
                                )
                                .into_any_element(),
                            true,
                        ))
                        .child(setting_row(
                            "Webtoon side margins",
                            "Shrink vertical strip width for easier scanning",
                            self.zoom_out_seg
                                .render_compact(
                                    "rm-wmargin-seg",
                                    cx.listener(|view, idx: &usize, _, cx| {
                                        view.zoom_out_seg.pick(*idx);
                                        let pct = (*idx as u8) * 10;
                                        view.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.webtoon_zoom_out = pct);
                                        });
                                        view.refresh_strip_layout();
                                        cx.notify();
                                    }),
                                )
                                .into_any_element(),
                            true,
                        ))
                        .child(setting_row(
                            "Webtoon scroll speed",
                            "Wheel step distance in continuous strip mode",
                            self.speed_seg
                                .render_compact(
                                    "rm-speed-seg",
                                    cx.listener(|view, idx: &usize, _, cx| {
                                        view.speed_seg.pick(*idx);
                                        let sp = match *idx {
                                            0 => 70,
                                            1 => 110,
                                            2 => 145,
                                            _ => 180,
                                        };
                                        view.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.webtoon_scroll_speed = sp);
                                        });
                                        cx.notify();
                                    }),
                                )
                                .into_any_element(),
                            true,
                        )),
                )
                .child(
                    div()
                        .rounded(crate::u(crate::R_MD))
                        .bg(crate::rgb(CLR_BG))
                        .border_1()
                        .border_color(crate::rgb(crate::CLR_RULE))
                        .px(crate::u(4.0))
                        .py(crate::u(4.0))
                        .flex()
                        .flex_col()
                        .child(
                            smooth_toggle_row(
                                "rm-arb-zoom",
                                "Arbitrary zoom",
                                "Allow pinch gestures, Ctrl+Scroll, and Ctrl + / − zoom on manga & webtoon",
                                cfg.reader_arbitrary_zoom,
                                false,
                            )
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.store.update(cx, |s, cx| {
                                    s.mutate_prefs(cx, |p| {
                                        p.reader_arbitrary_zoom = !p.reader_arbitrary_zoom;
                                    });
                                });
                                if !view.store.read(cx).prefs().reader_arbitrary_zoom {
                                    view.zoom_level = 1.0;
                                    view.refresh_strip_layout();
                                }
                                cx.notify();
                            })),
                        )
                        .child(
                            smooth_toggle_row(
                                "rm-gaps",
                                "Gaps in webtoon mode",
                                "Insert subtle breathing room between vertical strip pages",
                                cfg.webtoon_gaps,
                                true,
                            )
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.store.update(cx, |s, cx| {
                                    s.mutate_prefs(cx, |p| p.webtoon_gaps = !p.webtoon_gaps);
                                });
                                view.refresh_strip_layout();
                                cx.notify();
                            })),
                        )
                        .child(
                            smooth_toggle_row(
                                "rm-autodetect",
                                "Auto-detect webtoon",
                                "Switch automatically to vertical strip for tall-panel series",
                                cfg.detect_reader_mode,
                                true,
                            )
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.store.update(cx, |s, cx| {
                                    s.mutate_prefs(cx, |p| p.detect_reader_mode = !p.detect_reader_mode);
                                });
                                cx.notify();
                            })),
                        ),
                )
                .into_any_element(),
            1 => div()
                .flex()
                .flex_col()
                .gap(crate::u(12.0))
                .child(
                    div()
                        .rounded(crate::u(crate::R_MD))
                        .bg(crate::rgb(CLR_BG))
                        .border_1()
                        .border_color(crate::rgb(crate::CLR_RULE))
                        .flex()
                        .flex_col()
                        .child(setting_row(
                            "Canvas background",
                            "Backdrop color behind manga pages",
                            self.bg_seg
                                .render_compact(
                                    "rm-bg-seg",
                                    cx.listener(|view, idx: &usize, _, cx| {
                                        view.bg_seg.pick(*idx);
                                        let bg = match *idx {
                                            1 => ReaderBg::Black,
                                            2 => ReaderBg::Sepia,
                                            3 => ReaderBg::White,
                                            _ => ReaderBg::Default,
                                        };
                                        view.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.reader_bg = bg);
                                        });
                                        cx.notify();
                                    }),
                                )
                                .into_any_element(),
                            false,
                        ))
                        .child(setting_row(
                            "Color filter",
                            "Optical tint overlay for low-light reading",
                            self.filter_seg
                                .render_compact(
                                    "rm-filter-seg",
                                    cx.listener(|view, idx: &usize, _, cx| {
                                        view.filter_seg.pick(*idx);
                                        let f = match *idx {
                                            1 => "sepia",
                                            2 => "warm_amber",
                                            3 => "cool_blue",
                                            4 => "grayscale",
                                            5 => "invert",
                                            _ => "none",
                                        };
                                        view.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.reader_color_filter = f.into());
                                        });
                                        cx.notify();
                                    }),
                                )
                                .into_any_element(),
                            true,
                        ))
                        .child(setting_row(
                            "Screen dimmer",
                            "Darken bright white manga pages at night (0%–70%)",
                            div()
                                .flex()
                                .items_center()
                                .gap(crate::u(6.0))
                                .child(
                                    div()
                                        .id("rm-dim-dec")
                                        .size(crate::u(26.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(crate::rgb(CLR_LINE))
                                        .bg(crate::rgb(CLR_SURFACE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_size(crate::u(13.0))
                                        .text_color(crate::rgb(CLR_TEXT))
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                                        .child("−")
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.store.update(cx, |s, cx| {
                                                s.mutate_prefs(cx, |p| {
                                                    p.reader_dim_percent = p.reader_dim_percent.saturating_sub(10);
                                                });
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .id("rm-dim-val")
                                        .min_w(crate::u(46.0))
                                        .h(crate::u(26.0))
                                        .px(crate::u(8.0))
                                        .rounded_full()
                                        .bg(crate::rgb(CLR_SURFACE))
                                        .border_1()
                                        .border_color(crate::rgb(crate::CLR_RULE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .font_family(crate::fonts::mono())
                                        .text_size(crate::u(11.5))
                                        .text_color(crate::rgb(CLR_TEXT))
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                                        .child(format!("{dim_pct}%"))
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.store.update(cx, |s, cx| {
                                                s.mutate_prefs(cx, |p| p.reader_dim_percent = 0);
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .id("rm-dim-inc")
                                        .size(crate::u(26.0))
                                        .rounded_full()
                                        .border_1()
                                        .border_color(crate::rgb(CLR_LINE))
                                        .bg(crate::rgb(CLR_SURFACE))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_size(crate::u(13.0))
                                        .text_color(crate::rgb(CLR_TEXT))
                                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                                        .child("+")
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            view.store.update(cx, |s, cx| {
                                                s.mutate_prefs(cx, |p| {
                                                    p.reader_dim_percent = (p.reader_dim_percent + 10).min(70);
                                                });
                                            });
                                            cx.notify();
                                        })),
                                )
                                .into_any_element(),
                            true,
                        )),
                )
                .child(
                    div()
                        .rounded(crate::u(crate::R_MD))
                        .bg(crate::rgb(CLR_BG))
                        .border_1()
                        .border_color(crate::rgb(crate::CLR_RULE))
                        .px(crate::u(4.0))
                        .py(crate::u(4.0))
                        .flex()
                        .flex_col()
                        .child(
                            smooth_toggle_row(
                                "rm-warm-tint",
                                "Warm reading tint",
                                "Soften blue light with a subtle paper-warm glaze",
                                cfg.reader_warm_tint,
                                false,
                            )
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.store.update(cx, |s, cx| {
                                    s.mutate_prefs(cx, |p| p.reader_warm_tint = !p.reader_warm_tint);
                                });
                                cx.notify();
                            })),
                        )
                        .child(
                            smooth_toggle_row(
                                "rm-nums",
                                "Show page counter & progress line",
                                "Display current page badge and hairline progress bar",
                                !cfg.hide_page_number,
                                true,
                            )
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.store.update(cx, |s, cx| {
                                    s.mutate_prefs(cx, |p| p.hide_page_number = !p.hide_page_number);
                                });
                                cx.notify();
                            })),
                        )
                        .child(
                            smooth_toggle_row(
                                "rm-toast",
                                "Chapter transition notice",
                                "Show a subtle notice when moving between chapters",
                                cfg.chapter_change_toast,
                                true,
                            )
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.store.update(cx, |s, cx| {
                                    s.mutate_prefs(cx, |p| {
                                        p.chapter_change_toast = !p.chapter_change_toast;
                                    });
                                });
                                cx.notify();
                            })),
                        ),
                )
                .into_any_element(),
            _ => div()
                .flex()
                .flex_col()
                .gap(crate::u(12.0))
                .child(
                    div()
                        .rounded(crate::u(crate::R_MD))
                        .bg(crate::rgb(CLR_BG))
                        .border_1()
                        .border_color(crate::rgb(crate::CLR_RULE))
                        .flex()
                        .flex_col()
                        .child(setting_row(
                            "Preload ahead",
                            "Number of upcoming pages prefetched in background",
                            self.preload_seg
                                .render_compact(
                                    "rm-preload-seg",
                                    cx.listener(|view, idx: &usize, _, cx| {
                                        view.preload_seg.pick(*idx);
                                        let val = match *idx {
                                            1 => Some(2),
                                            2 => Some(4),
                                            3 => Some(6),
                                            4 => Some(10),
                                            _ => None,
                                        };
                                        view.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.preload_pages = val);
                                        });
                                        cx.notify();
                                    }),
                                )
                                .into_any_element(),
                            false,
                        ))
                        .child(
                            div()
                                .px(crate::u(4.0))
                                .py(crate::u(4.0))
                                .border_t_1()
                                .border_color(crate::rgb(crate::CLR_RULE))
                                .child(
                                    smooth_toggle_row(
                                        "rm-invert",
                                        "Invert navigation controls",
                                        "Swap left/right and up/down page-turn keys",
                                        cfg.invert_nav_keys,
                                        false,
                                    )
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| {
                                                p.invert_nav_keys = !p.invert_nav_keys;
                                            });
                                        });
                                        cx.notify();
                                    })),
                                ),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(crate::u(8.0))
                        .child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(crate::u(10.0))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child("SHORTCUTS & GESTURES"),
                        )
                        .child(
                            div()
                                .grid()
                                .grid_cols(2)
                                .gap(crate::u(6.0))
                                .child(shortcut_row("← / →", "Turn page / chapter"))
                                .child(shortcut_row("Ctrl + / − / 0", "Zoom in / out / reset"))
                                .child(shortcut_row("Pinch / Ctrl+Wheel", "Arbitrary zoom"))
                                .child(shortcut_row("V", "Toggle Webtoon / Paged"))
                                .child(shortcut_row("G", "Chapters drawer"))
                                .child(shortcut_row("S / F / ,", "Save / Fullscreen / Settings")),
                        ),
                )
                .into_any_element(),
        };

        Some(
            div()
                .id("reader-settings-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(crate::rgba((CLR_BG << 8) | 0xB4))
                .flex()
                .items_center()
                .justify_center()
                .p(crate::u(24.0))
                .on_click(cx.listener(|view, _, _, cx| {
                    cx.stop_propagation();
                    view.settings_open = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("reader-settings-card")
                        .occlude()
                        .w(crate::u(580.0))
                        .max_w_full()
                        .p(crate::u(22.0))
                        .rounded(crate::u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .shadow(crate::shadow_floating())
                        .flex()
                        .flex_col()
                        .gap(crate::u(14.0))
                        .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                        .child(
                            div()
                                .pb(crate::u(12.0))
                                .border_b_1()
                                .border_color(crate::rgb(crate::CLR_RULE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(crate::u(12.0))
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(crate::u(2.0))
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(crate::u(10.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("MANGA READER"),
                                        )
                                        .child(
                                            div()
                                                .text_size(crate::u(16.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .child("Reading Settings"),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(crate::u(6.0))
                                        .child(
                                            dock_button(
                                                "reader-settings-reset",
                                                "Reset".into_any_element(),
                                                false,
                                            )
                                            .on_click(cx.listener(|view, _, _, cx| {
                                                cx.stop_propagation();
                                                view.zoom_level = 1.0;
                                                view.scale_seg.pick(0);
                                                view.bg_seg.pick(0);
                                                view.filter_seg.pick(0);
                                                view.zoom_out_seg.pick(0);
                                                view.speed_seg.pick(1);
                                                view.preload_seg.pick(0);
                                                view.store.update(cx, |s, cx| {
                                                    s.mutate_prefs(cx, |p| {
                                                        p.reader_scale_mode = "fit_screen".into();
                                                        p.reader_arbitrary_zoom = true;
                                                        p.reader_bg = ReaderBg::Default;
                                                        p.reader_color_filter = "none".into();
                                                        p.reader_dim_percent = 0;
                                                        p.reader_warm_tint = false;
                                                        p.webtoon_gaps = false;
                                                        p.webtoon_zoom_out = 0;
                                                        p.webtoon_scroll_speed = 110;
                                                        p.hide_page_number = false;
                                                        p.invert_nav_keys = false;
                                                        p.preload_pages = None;
                                                    });
                                                });
                                                view.refresh_strip_layout();
                                                cx.notify();
                                            })),
                                        )
                                        .child(
                                            dock_button(
                                                "reader-settings-done",
                                                "Done".into_any_element(),
                                                true,
                                            )
                                            .on_click(cx.listener(|view, _, _, cx| {
                                                cx.stop_propagation();
                                                view.settings_open = false;
                                                cx.notify();
                                            })),
                                        ),
                                ),
                        )
                        .child(self.settings_tab_seg.render_fill(
                            "rm-tabs-seg",
                            cx.listener(|view, idx: &usize, _, cx| {
                                view.settings_tab_seg.pick(*idx);
                                view.settings_tab = *idx;
                                cx.notify();
                            }),
                        ))
                        .child(body),
                )
                .with_animation(
                    "reader-set-in",
                    crate::modal_anim(),
                    |d, t| d.pt(crate::u(24.0 + 16.0 * (1.0 - t))).opacity(t),
                )
                .into_any_element(),
        )
    }

    fn render_bottom_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let (has_prev, has_next) = (
            self.chapter_ix + 1 < self.chapters.len(),
            self.chapter_ix > 0,
        );
        let (local_ix, count) = self.current_chapter_progress();
        let pct = if count > 0 {
            (((local_ix + 1) as f32 / count as f32) * 100.0).round() as usize
        } else {
            0
        };
        let is_rtl_paged = self.mode == Mode::Paged && self.rtl;
        let progress = if count > 1 {
            (local_ix as f32 / (count - 1) as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let thumb_pos = if is_rtl_paged { 1.0 - progress } else { progress };

        let hover = |view: &mut Self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>| {
            if *hovered {
                view.prolong_chrome(cx);
            }
        };

        let weak = cx.entity().downgrade();
        let drag_surface = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let target = weak.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture
                        && ev.button == MouseButton::Left
                        && bounds.contains(&ev.position)
                    {
                        cx.stop_propagation();
                        let _ = target.update(cx, |r, cx| {
                            r.scrubbing = true;
                            let t = ((f32::from(ev.position.x - bounds.origin.x))
                                / f32::from(bounds.size.width).max(1.0))
                            .clamp(0.0, 1.0);
                            let t = if r.mode == Mode::Paged && r.rtl { 1.0 - t } else { t };
                            let (span_start, span_len) = r.current_chapter_span();
                            if span_len > 0 {
                                let ix = span_start + scrubber_slot(t, span_len);
                                r.jump_to_page(ix, window, cx);
                            }
                        });
                    }
                });
                let target = weak.clone();
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Capture {
                        let _ = target.update(cx, |r, cx| {
                            if r.scrubbing && ev.pressed_button == Some(MouseButton::Left) {
                                let t = ((f32::from(ev.position.x - bounds.origin.x))
                                    / f32::from(bounds.size.width).max(1.0))
                                .clamp(0.0, 1.0);
                                let t = if r.mode == Mode::Paged && r.rtl { 1.0 - t } else { t };
                                let (span_start, span_len) = r.current_chapter_span();
                                if span_len > 0 {
                                    let ix = span_start + scrubber_slot(t, span_len);
                                    r.jump_to_page(ix, window, cx);
                                }
                            }
                        });
                    }
                });
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture && ev.button == MouseButton::Left {
                        let _ = weak.update(cx, |r, cx| {
                            if r.scrubbing {
                                r.scrubbing = false;
                                cx.stop_propagation();
                                r.reveal_chrome(Duration::from_secs(3), cx);
                            }
                        });
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let scrubber_row = (count > 1).then(|| {
            let (left_lbl, right_lbl) = if is_rtl_paged {
                (format!("{:02}", count), format!("{:02}", local_ix + 1))
            } else {
                (format!("{:02}", local_ix + 1), format!("{:02}", count))
            };
            div()
                .w_full()
                .flex()
                .items_center()
                .gap(crate::u(12.0))
                .child(
                    div()
                        .min_w(crate::u(24.0))
                        .font_family(crate::fonts::mono())
                        .text_size(crate::u(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(crate::rgb(CLR_TEXT))
                        .child(left_lbl),
                )
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .h(crate::u(22.0))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .child(
                            div()
                                .w_full()
                                .h(px(3.0))
                                .rounded_full()
                                .bg(crate::rgb(crate::CLR_RULE))
                                .overflow_hidden()
                                .child(
                                    div()
                                        .h_full()
                                        .w(relative(progress))
                                        .when(is_rtl_paged, |d| d.ml_auto())
                                        .bg(crate::rgb(crate::CLR_ACCENT)),
                                ),
                        )
                        .child(
                            div()
                                .absolute()
                                .left(relative(thumb_pos))
                                .ml(crate::u(-6.0))
                                .size(crate::u(12.0))
                                .rounded_full()
                                .bg(crate::rgb(CLR_TEXT))
                                .border_2()
                                .border_color(crate::rgb(CLR_BG)),
                        )
                        .child(drag_surface),
                )
                .child(
                    div()
                        .min_w(crate::u(24.0))
                        .flex()
                        .justify_end()
                        .font_family(crate::fonts::mono())
                        .text_size(crate::u(11.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(right_lbl),
                )
        });

        div()
            .absolute()
            .bottom(crate::u(22.0))
            .left(crate::u(24.0))
            .right(crate::u(24.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .id("bar")
                    .on_hover(cx.listener(hover))
                    .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                    .w(crate::u(660.0))
                    .max_w_full()
                    .px(crate::u(18.0))
                    .py(crate::u(12.0))
                    .rounded(crate::u(crate::R_LG))
                    .bg(crate::rgba((CLR_SURFACE << 8) | 0xF2))
                    .border_1()
                    .border_color(crate::rgb(CLR_LINE))
                    .shadow(crate::shadow_floating())
                    .flex()
                    .flex_col()
                    .gap(crate::u(10.0))
                    .children(scrubber_row)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(crate::u(12.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(crate::u(4.0))
                                    .child(
                                        dock_button(
                                            "prev-ch",
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(crate::u(4.0))
                                                .child(crate::chevron(true, 13.0))
                                                .child("Prev")
                                                .into_any_element(),
                                            false,
                                        )
                                        .when(!has_prev, |d| d.opacity(0.3))
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            cx.stop_propagation();
                                            view.step_prev_episode(cx);
                                        })),
                                    )
                                    .child(
                                        dock_button(
                                            "next-ch",
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(crate::u(4.0))
                                                .child("Next")
                                                .child(crate::chevron(false, 13.0))
                                                .into_any_element(),
                                            false,
                                        )
                                        .when(!has_next, |d| d.opacity(0.3))
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            cx.stop_propagation();
                                            if view.chapter_ix > 0 {
                                                view.step_next_episode(cx);
                                            }
                                        })),
                                    ),
                            )
                            .child(self.mode_seg.render_compact(
                                "dock-mode-seg",
                                cx.listener(|view, idx: &usize, window, cx| {
                                    cx.stop_propagation();
                                    view.mode_seg.pick(*idx);
                                    match *idx {
                                        0 => view.set_reading_direction(false, window, cx),
                                        1 => view.set_reading_direction(true, window, cx),
                                        _ => {
                                            if view.mode != Mode::Vertical {
                                                view.switch_mode(window, cx);
                                            }
                                        }
                                    }
                                }),
                            ))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(crate::u(8.0))
                                    .child(
                                        div()
                                            .font_family(crate::fonts::mono())
                                            .text_size(crate::u(11.0))
                                            .text_color(crate::rgb(CLR_MUTED))
                                            .child(format!("{pct}%")),
                                    )
                                    .child(
                                        dock_button(
                                            "chapters",
                                            "Chapters".into_any_element(),
                                            self.chapters_open,
                                        )
                                        .on_click(cx.listener(|view, _, _, cx| {
                                            cx.stop_propagation();
                                            view.settings_open = false;
                                            view.toggle_chapters_drawer(cx);
                                        })),
                                    ),
                            ),
                    ),
            )
            .with_animation(
                "reader-bot-in",
                crate::fast_anim(),
                |d, t| d.bottom(crate::u(22.0 - 12.0 * (1.0 - t))).opacity(0.2 + 0.8 * t),
            )
            .into_any_element()
    }

    fn spawn_demo_walk(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            for step in 0..60 {
                cx.background_executor()
                    .timer(Duration::from_millis(700))
                    .await;
                let Ok(()) = this.update_in(cx, |view, window, cx| {
                    let mb = view.cache.read(cx).cache_used_bytes() as f64 / 1_048_576.0;
                    eprintln!(
                        "smoke[{step:2}] {:?} ch={} pg={}/{} rss_cache={mb:.1}MB",
                        view.mode,
                        view.chapter_ix,
                        view.page_ix + 1,
                        view.pages.len()
                    );
                    match view.mode {
                        Mode::Paged => view.step_page(1, window, cx),
                        Mode::Vertical => {
                            view.strip_list
                                .scroll_by(px(f32::from(view.viewport.height) * 0.85));
                            cx.notify();
                        }
                    }
                }) else {
                    return;
                };
            }
            eprintln!("demo done");
        })
        .detach();
    }
}

impl Render for ChapterReader {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.deferred_drops.is_empty() {
            let drops = std::mem::take(&mut self.deferred_drops);
            purge_img_cache(cx, Some(window), drops);
        }
        self.viewport = crate::titlebar::viewport(window);
        self.scale_factor = window.scale_factor();
        let count = self.pages.len();

        if self.glide_delta != 0.0 {
            let now = Instant::now();
            let step = step_glide_scroll(
                self.glide_delta,
                now.duration_since(self.glide_stamp).as_secs_f32(),
            );
            self.glide_stamp = now;
            self.strip_list.scroll_by(px(step));
            self.glide_delta -= step;
            if self.glide_delta.abs() < 1.0 {
                self.glide_delta = 0.0;
            }
        }

        if self.needs_refit && window.is_fullscreen() && self.viewport != self.decoded_viewport {
            self.needs_refit = false;
            self.decoded_viewport = self.viewport;
            if count > 0 {
                self.evict_all_pages(Some(window), cx);
                self.active_decodes.clear();
                self.epoch += 1;
                self.sync_window(Some(window), cx);
            }
        }

        if self.mode == Mode::Vertical && count > 0 {
            let at_bottom = self
                .strip_list
                .bounds_for_item(count)
                .is_some_and(|b| b.bottom() <= self.strip_list.viewport_bounds().bottom() + px(2.0));
            let top = self.strip_list.logical_scroll_top();
            let visible_top = if at_bottom {
                count - 1
            } else {
                top.item_ix.min(count - 1)
            };
            if visible_top != self.page_ix {
                let prev_ch = self.chapter_ix;
                self.page_ix = visible_top;
                self.pending_scroll = None;
                if let Some(sp) = self.pages.get(visible_top) {
                    let new_ch = sp.chapter_ix;
                    if new_ch != prev_ch {
                        // Moving seamlessly into an appended next chapter: mark previous chapter read.
                        if new_ch < prev_ch && !self.store.read(cx).prefs().incognito_mode {
                            let prev_url = self.chapters[prev_ch]["url"]
                                .as_str()
                                .unwrap_or_default()
                                .to_string();
                            if !prev_url.is_empty() {
                                let (source, manga) = (self.source.clone(), self.manga.clone());
                                self.store.update(cx, |store, cx| {
                                    store.update(&source.id, &source.name, &manga, cx, |series| {
                                        series.marks.insert(prev_url, true);
                                    });
                                });
                            }
                        }
                        self.chapter_ix = new_ch;
                    }
                }
                self.sync_window(Some(window), cx);
            } else if self.pending_scroll.is_none() {
                let cur_scroll = f32::from(top.offset_in_item).max(0.0);
                if (cur_scroll - self.last_persisted_scroll).abs() >= 12.0 {
                    self.scroll_save_seq = self.scroll_save_seq.wrapping_add(1);
                    let seq = self.scroll_save_seq;
                    cx.spawn(async move |this, cx| {
                        cx.background_executor()
                            .timer(Duration::from_millis(1200))
                            .await;
                        let _ = this.update(cx, |view, cx| {
                            if view.scroll_save_seq == seq && !view.pages.is_empty() {
                                view.persist_progress(cx);
                            }
                        });
                    })
                    .detach();
                }
            }
        }

        let zoom = self.effective_zoom(cx);
        let scale_mode = self.store.read(cx).prefs().reader_scale_mode.clone();
        let is_zoomed_paged = self.mode == Mode::Paged && (zoom > 1.01 || scale_mode != "fit_screen");

        let stage: AnyElement = match self.mode {
            Mode::Paged => {
                let pic = if count == 0 {
                    None
                } else {
                    self.cache.update(cx, |c, _| c.get(&self.cache_key(self.page_ix)))
                };
                match pic {
                    Some(picture) => {
                        let base_w = compute_fit_width_mode(
                            tiled_dimensions(&picture),
                            self.viewport,
                            self.scale_factor,
                            &scale_mode,
                        );
                        let w = (base_w * zoom).max(160.0);
                        if is_zoomed_paged {
                            div()
                                .id("paged-zoom-scroll")
                                .size_full()
                                .overflow_scroll()
                                .child(
                                    div()
                                        .min_w_full()
                                        .min_h_full()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .child(render_picture_el(&picture, w)),
                                )
                                .into_any_element()
                        } else {
                            div()
                                .size_full()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(render_picture_el(&picture, w))
                                .into_any_element()
                        }
                    }
                    None => self.render_status_placeholder("", cx),
                }
            }
            Mode::Vertical if count == 0 => self.render_status_placeholder("-v", cx),
            Mode::Vertical => {
                let entity = cx.entity();
                let weak = entity.downgrade();
                let wheel_trap = canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let target = weak.clone();
                        window.on_mouse_event(move |ev: &ScrollWheelEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture
                                && !ev.modifiers.control
                                && !ev.modifiers.platform
                                && bounds.contains(&ev.position)
                                && target
                                    .read_with(cx, |r, _| !r.chapters_open && !r.settings_open)
                                    .unwrap_or(false)
                            {
                                let step_px = target
                                    .read_with(cx, |r, cx| {
                                        r.store.read(cx).prefs().webtoon_scroll_speed.clamp(60, 180) as f32
                                    })
                                    .unwrap_or(WHEEL_SCROLL_PX);
                                if !ev.delta.precise() {
                                    cx.stop_propagation();
                                    let dy = -f32::from(ev.delta.pixel_delta(px(step_px)).y);
                                    let _ = target.update(cx, |r, cx| r.add_glide(dy, cx));
                                } else if (step_px - 110.0).abs() > 10.0 {
                                    cx.stop_propagation();
                                    let scale = step_px / 110.0;
                                    let dy = -f32::from(ev.delta.pixel_delta(px(40.0)).y) * scale;
                                    let _ = target.update(cx, |r, cx| {
                                        r.strip_list.scroll_by(px(dy));
                                        cx.notify();
                                    });
                                }
                            }
                        });
                    },
                )
                .absolute()
                .size_full();

                div()
                    .id("strip")
                    .size_full()
                    .on_click(cx.listener(|view, _, _, cx| view.toggle_hud(cx)))
                    .child(
                        list(self.strip_list.clone(), move |ix, _win, cx| {
                            entity.update(cx, |view, cx| view.render_strip_row(ix, cx))
                        })
                        .size_full(),
                    )
                    .child(wheel_trap)
                    .into_any_element()
            }
        };

        let weak_zoom = cx.entity().downgrade();
        let zoom_wheel_trap = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                let target = weak_zoom.clone();
                window.on_mouse_event(move |ev: &ScrollWheelEvent, phase, _, cx| {
                    if phase == DispatchPhase::Capture
                        && (ev.modifiers.control || ev.modifiers.platform)
                        && bounds.contains(&ev.position)
                        && target
                            .read_with(cx, |r, cx| {
                                r.arbitrary_zoom_enabled(cx) && !r.chapters_open && !r.settings_open
                            })
                            .unwrap_or(false)
                    {
                        cx.stop_propagation();
                        let dy = f32::from(ev.delta.pixel_delta(px(40.0)).y);
                        if dy.abs() > 0.01 {
                            let factor = (1.0 + (dy / 260.0)).clamp(0.82, 1.22);
                            let _ = target.update(cx, |r, cx| r.step_zoom(factor, cx));
                        }
                    }
                });
            },
        )
        .absolute()
        .size_full();

        let (reader_bg_rgb, dim_pct, warm_tint, color_filter) = {
            let p = self.store.read(cx).prefs();
            (
                p.reader_bg.rgb(),
                p.reader_dim_percent,
                p.reader_warm_tint,
                p.reader_color_filter.clone(),
            )
        };
        let filter_overlay_rgba: Option<u32> = match color_filter.as_str() {
            "sepia" => Some(0xC89B6434),
            "warm_amber" => Some(0xFFA84C36),
            "cool_blue" => Some(0x5898FF2C),
            "grayscale" => Some(0x80808030),
            "invert" => Some(0x18182240),
            _ => None,
        };

        let mut root = div()
            .id("reader")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key))
            .on_pinch(cx.listener(|view, ev: &PinchEvent, _, cx| {
                if view.arbitrary_zoom_enabled(cx) && !view.settings_open && !view.chapters_open {
                    cx.stop_propagation();
                    let factor = (1.0 + ev.delta).clamp(0.75, 1.35);
                    view.step_zoom(factor, cx);
                }
            }))
            .size_full()
            .relative()
            .bg(crate::rgb(reader_bg_rgb))
            .text_color(crate::rgb(CLR_TEXT))
            .child(stage)
            .child(zoom_wheel_trap)
            .when(warm_tint, |r| {
                r.child(div().absolute().inset_0().bg(crate::rgba(0xFFC47824)))
            })
            .when_some(filter_overlay_rgba, |r, clr| {
                r.child(div().absolute().inset_0().bg(crate::rgba(clr)))
            })
            .when(dim_pct > 0, |r| {
                let alpha = ((dim_pct.min(70) as u32) * 255 / 100) & 0xFF;
                r.child(div().absolute().inset_0().bg(crate::rgba(alpha)))
            });

        if self.mode == Mode::Paged && !is_zoomed_paged {
            root = root
                .child(
                    div()
                        .id("middle")
                        .absolute()
                        .top_0()
                        .left(relative(1.0 / 3.0))
                        .w(relative(1.0 / 3.0))
                        .h_full()
                        .on_click(cx.listener(|view, _, _, cx| view.toggle_hud(cx))),
                )
                .child(
                    div()
                        .id("prev")
                        .absolute()
                        .top_0()
                        .left_0()
                        .w(relative(1.0 / 3.0))
                        .h_full()
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.step_page(-view.forward_dir(), window, cx)
                        })),
                )
                .child(
                    div()
                        .id("next")
                        .absolute()
                        .top_0()
                        .right_0()
                        .w(relative(1.0 / 3.0))
                        .h_full()
                        .on_click(cx.listener(|view, _, window, cx| {
                            view.step_page(view.forward_dir(), window, cx)
                        })),
                );
        } else if is_zoomed_paged {
            root = root.on_click(cx.listener(|view, _, _, cx| view.toggle_hud(cx)));
        }

        let (ch_local_ix, ch_len) = self.current_chapter_progress();
        let show_progress_line = ch_len > 1 && !self.store.read(cx).prefs().hide_page_number;
        let progress_ratio = if ch_len > 1 {
            (ch_local_ix as f32 / (ch_len - 1) as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let root = root.when(show_progress_line, |r| {
            r.child(
                div()
                    .absolute()
                    .bottom_0()
                    .left_0()
                    .right_0()
                    .h(px(2.0))
                    .bg(crate::rgba((CLR_LINE << 8) | 0x45))
                    .child(
                        div()
                            .h_full()
                            .w(relative(progress_ratio))
                            .bg(crate::rgb(crate::CLR_ACCENT)),
                    ),
            )
        });

        let show_zoom_pill =
            self.arbitrary_zoom_enabled(cx) && (self.zoom_level - 1.0).abs() >= 0.02;
        let zoom_pct_quiet = (zoom * 100.0).round() as i32;

        if !self.overlay.visible && !self.scrubbing && !self.chapters_open && !self.settings_open {
            return root.when(show_zoom_pill, |r| {
                r.child(
                    div()
                        .id("quiet-zoom-pill")
                        .absolute()
                        .bottom(crate::u(18.0))
                        .right(crate::u(20.0))
                        .h(crate::u(28.0))
                        .px(crate::u(11.0))
                        .rounded_full()
                        .bg(crate::rgba((CLR_SURFACE << 8) | 0xE6))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .shadow(crate::shadow_floating())
                        .flex()
                        .items_center()
                        .gap(crate::u(6.0))
                        .cursor_pointer()
                        .font_family(crate::fonts::mono())
                        .text_size(crate::u(11.0))
                        .text_color(crate::rgb(CLR_TEXT))
                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                        .child(format!("{zoom_pct_quiet}%"))
                        .child(
                            div()
                                .text_color(crate::rgb(CLR_MUTED))
                                .child("· Reset"),
                        )
                        .on_click(cx.listener(|view, _, _, cx| {
                            cx.stop_propagation();
                            view.set_zoom(1.0, cx);
                        })),
                )
            });
        }

        let root = root.when(self.chapters_open || self.chapters_closing, |r| {
            r.child(self.render_chapters_drawer(cx))
        });

        let settings_modal = self.render_settings_modal(cx);
        root.child(self.render_top_bar(cx))
            .child(self.render_bottom_bar(cx))
            .children(settings_modal)
    }
}

async fn warm_page_cache(source: &SourceHandle, page: Value, cx: &mut gpui::AsyncApp) {
    if page["local"].as_str().is_some() || page["archive"].as_str().is_some() {
        return;
    }
    let key = page.to_string();
    let k = key.clone();
    let exists = cx
        .background_executor()
        .spawn(async move { page_cache::get(&k).is_some() })
        .await;
    if exists {
        return;
    }
    if let Ok(path_val) = source.call(cx, "download", json!({ "page": page })).await
        && let Some(path_str) = path_val.as_str()
    {
        let temp_path = PathBuf::from(path_str);
        cx.background_executor()
            .spawn(async move {
                let stored = page_cache::put(&key, temp_path.clone());
                if stored == temp_path {
                    let _ = std::fs::remove_file(&temp_path);
                }
            })
            .await;
    }
}

async fn decode_page_pipeline(
    source: &SourceHandle,
    page: &Value,
    mode: Mode,
    target_w: f32,
    target_h: f32,
    cx: &mut gpui::AsyncApp,
) -> Result<TiledPicture, String> {
    let cache_key = page.to_string();
    let lookup_key = cache_key.clone();
    let local_path = page["local"].as_str().map(PathBuf::from);
    let archive_ref = page["archive"]
        .as_str()
        .map(PathBuf::from)
        .zip(page["entry"].as_str().map(str::to_owned));

    let cached_bytes = cx
        .background_executor()
        .spawn(async move {
            if let Some(path) = local_path {
                std::fs::read(path).ok()
            } else if let Some((archive, entry)) = archive_ref {
                crate::archive::MappedArchive::open(&archive)
                    .and_then(|mapped| mapped.read_entry(&entry))
                    .ok()
            } else {
                page_cache::get(&lookup_key)
            }
        })
        .await;

    let bytes = match cached_bytes {
        Some(raw) => raw,
        None => {
            let path_val = source
                .call(cx, "download", json!({ "page": page }))
                .await?;
            let path = PathBuf::from(path_val.as_str().ok_or("no file from host")?);
            let put_key = cache_key.clone();
            cx.background_executor()
                .spawn(async move {
                    let stored = page_cache::put(&put_key, path.clone());
                    let data =
                        std::fs::read(&stored).map_err(|e| format!("{}: {e}", stored.display()));
                    if stored == path {
                        let _ = std::fs::remove_file(&path);
                    }
                    data
                })
                .await?
        }
    };

    cx.background_executor()
        .spawn(async move {
            let decoded = match mode {
                Mode::Paged => {
                    images::decode_img_bytes(bytes, images::fit(target_w as u32, target_h as u32)).await
                }
                Mode::Vertical => {
                    images::decode_img_bytes(bytes, images::compute_fit_width(target_w as u32)).await
                }
            };
            if decoded.is_err() {
                page_cache::remove(&cache_key);
            }
            decoded
        })
        .await
}

fn dock_button(id: &'static str, content: AnyElement, active: bool) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(crate::u(30.0))
        .px(crate::u(12.0))
        .rounded_full()
        .flex()
        .items_center()
        .text_size(crate::u(12.5))
        .cursor_pointer()
        .when(active, |d| {
            d.bg(crate::rgb(crate::CLR_ACCENT))
                .text_color(crate::rgb(CLR_BG))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!active, |d| {
            d.text_color(crate::rgb(CLR_MUTED))
                .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
        })
        .child(content)
}

fn step_glide_scroll(remaining: f32, dt: f32) -> f32 {
    remaining * (1.0 - (-dt.min(0.05) / 0.065).exp())
}

fn scrubber_slot(t: f32, n: usize) -> usize {
    (t.clamp(0.0, 1.0) * (n - 1) as f32).round() as usize
}

fn advance_spinner(length: f32, n: usize) -> usize {
    let spacing = length / (n.max(2) - 1) as f32;
    [1, 2, 5, 10, 20, 50, 100]
        .into_iter()
        .find(|k| *k as f32 * spacing >= 7.0)
        .unwrap_or(100)
}

fn compute_fit_width((w, h): (u32, u32), viewport: Size<Pixels>) -> f32 {
    let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
    w as f32 * (vw / w.max(1) as f32).min(vh / h.max(1) as f32)
}

fn compute_fit_width_mode(
    (w, h): (u32, u32),
    viewport: Size<Pixels>,
    scale_factor: f32,
    mode: &str,
) -> f32 {
    let (vw, vh) = (f32::from(viewport.width), f32::from(viewport.height));
    let sf = scale_factor.max(1.0);
    let wf = w.max(1) as f32 / sf;
    let hf = h.max(1) as f32 / sf;
    match mode {
        "fit_width" => vw,
        "fit_height" => wf * (vh / hf),
        "original" => wf,
        _ => compute_fit_width((w, h), viewport),
    }
}

fn render_picture_el(picture: &TiledPicture, width: f32) -> impl IntoElement {
    div().flex().flex_col().children(picture.iter().map(|tile| {
        let size = tile.size(0);
        img(tile.clone())
            .w(px(width))
            .h(px(width * size.height.0 as f32 / size.width.0.max(1) as f32))
    }))
}

#[cfg(test)]
mod tests {
    use gpui::{px, size};

    #[test]
    fn test_glide_scroll_decay() {
        assert_eq!(super::step_glide_scroll(100.0, 0.0), 0.0);
        let (mut left, mut frames) = (-100.0f32, 0);
        while left.abs() >= 0.5 {
            left -= super::step_glide_scroll(left, 1.0 / 60.0);
            frames += 1;
        }
        assert!(left <= 0.0 && frames < 60);
    }

    #[test]
    fn test_scrubber_page_mapping() {
        assert_eq!(super::scrubber_slot(-1.0, 10), 0);
        assert_eq!(super::scrubber_slot(0.5, 11), 5);
        assert_eq!(super::scrubber_slot(2.0, 10), 9);
        assert_eq!(super::advance_spinner(600.0, 30), 1);
        assert_eq!(super::advance_spinner(600.0, 200), 5);
    }

    #[test]
    fn test_page_fit_dimensions() {
        let window = size(px(1280.0), px(800.0));
        let w = super::compute_fit_width((1000, 3000), window);
        assert!((w - 266.666).abs() < 0.01 && w * 3.0 <= 800.01);
        assert_eq!(super::compute_fit_width((3000, 1000), window), 1280.0);
        assert!((super::compute_fit_width((400, 600), window) * 1.5 - 800.0).abs() < 0.01);
    }
}
