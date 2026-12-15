//! Manga reader screen supporting paged (LTR/RTL) and vertical strip modes,
//! decoupled disk byte prefetching, bounded texture decoding, and next-chapter preloading.

use crate::images::{self, TextureCache, TiledPicture, tiled_dimensions};
use crate::page_cache;
use crate::store::{ReadCursor, LibraryStore, epoch_ms};
use crate::{CLR_BG, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_SURFACE, SourceHandle, CLR_TEXT, purge_img_cache, pill};
use gpui::{
    AnimationExt as _,
    AnyElement, Bounds, Context, DispatchPhase, Entity, EventEmitter, FocusHandle,
    FontWeight, InteractiveElement, IntoElement, KeyDownEvent, ListAlignment, ListOffset,
    ListState, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels,
    Point, Render, RenderImage, ScrollWheelEvent, ScrollStrategy, SharedString, Size,
    StatefulInteractiveElement, Styled, UniformListScrollHandle, Window, canvas, div, img, list,
    prelude::FluentBuilder, px, relative, uniform_list,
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

pub struct ChapterReader {
    source: SourceHandle,
    cache: Entity<TextureCache>,
    store: Entity<LibraryStore>,
    manga: Value,
    chapters: Arc<Vec<Value>>,
    chapter_ix: usize,
    pages: Vec<Value>,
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
    settings_open: bool,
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
            settings_open: false,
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
        let ch_url = self.chapters[self.chapter_ix]["url"].as_str().unwrap_or_default();
        format!("page:{:?}:{ch_url}#{page_ix}", self.mode)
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
        self.pages = pages;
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
        if self.chapter_ix == 0 || self.pages.is_empty() || self.page_ix + 3 < self.pages.len() {
            return;
        }
        let next_ix = self.chapter_ix - 1;
        if self.preloaded_next.as_ref().is_some_and(|(ix, _)| *ix == next_ix)
            || self.preloading_next == Some(next_ix)
        {
            return;
        }
        self.preloading_next = Some(next_ix);
        let source = self.source.clone();
        let chapter = self.chapters[next_ix].clone();
        let title = self.manga["title"].as_str().unwrap_or_default().to_string();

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
            let head: Vec<Value> = pages.iter().take(2).cloned().collect();
            let _ = this.update(cx, |view, _| {
                if view.preloading_next == Some(next_ix) {
                    view.preloading_next = None;
                    view.preloaded_next = Some((next_ix, pages));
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
                let page = &self.pages[ix];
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
        let page = self.pages[page_ix].clone();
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
        let page = self.pages[page_ix].clone();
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
        let completed = !self.pages.is_empty() && self.page_ix + 1 >= self.pages.len();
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
            page: self.page_ix,
            pages: self.pages.len(),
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
        if target == self.page_ix {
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
            .shadow_lg()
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

    fn toggle_chapters_drawer(&mut self, cx: &mut Context<Self>) {
        self.chapters_open = !self.chapters_open;
        if self.chapters_open {
            self.chapters_scroll
                .scroll_to_item(self.chapter_ix, ScrollStrategy::Center);
        } else {
            self.reveal_chrome(Duration::from_secs(3), cx);
        }
        cx.notify();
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
                        div()
                            .id(("reader-ch", ix))
                            .w_full()
                            .h(crate::u(36.0))
                            .px(crate::u(14.0))
                            .flex()
                            .items_center()
                            .rounded(crate::u(crate::R_XS))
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
                            .child(div().truncate().child(title))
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
        div()
            .absolute()
            .bottom(crate::u(84.0))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("chapter-menu")
                    .occlude()
                    .w(crate::u(440.0))
                    .h(crate::u(420.0).min(self.viewport.height * 0.62))
                    .rounded(crate::u(crate::R_LG))
                    .bg(crate::rgba((CLR_SURFACE << 8) | 0xF8))
                    .border_1()
                    .border_color(crate::rgb(CLR_LINE))
                    .shadow_lg()
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(crate::u(16.0))
                            .py(crate::u(12.0))
                            .border_b_1()
                            .border_color(crate::rgb(crate::CLR_RULE))
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(crate::u(8.0))
                                    .child(
                                        div()
                                            .font_family(crate::fonts::mono())
                                            .text_size(crate::u(10.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(crate::rgb(crate::CLR_ACCENT_FG))
                                            .child("CHAPTERS"),
                                    )
                                    .child(
                                        div()
                                            .font_family(crate::fonts::mono())
                                            .text_size(crate::u(10.5))
                                            .text_color(crate::rgb(CLR_FAINT))
                                            .child(format!("{total_ch} total")),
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
                    .child(div().flex_1().min_h_0().p(crate::u(6.0)).child(list_el)),
            )
            .with_animation(
                "reader-ch-in",
                crate::modal_anim(),
                |d, t| d.bottom(crate::u(84.0 - 20.0 * (1.0 - t))).opacity(t),
            )
            .into_any_element()
    }

    fn handle_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let jump = f32::from(self.viewport.height) * 0.85;
        let inv = self.store.read(cx).prefs().invert_nav_keys;
        let nav_sign = if inv { -1 } else { 1 };
        match (self.mode, ev.keystroke.key.as_str()) {
            (_, "escape") if self.settings_open => { self.settings_open = false; cx.notify(); }
            (_, "escape") if self.chapters_open => self.toggle_chapters_drawer(cx),
            (_, "escape") => cx.emit(ReaderSignal::DismissSheet),
            (_, "v") => self.switch_mode(window, cx),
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

    fn render_strip_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let col_w = self.strip_width();
        if ix >= self.pages.len() {
            let next_label = if self.chapter_ix > 0 {
                "Next chapter →"
            } else {
                "Already at the newest chapter"
            };
            let has_prev = self.chapter_ix + 1 < self.chapters.len();
            return div()
                .w_full()
                .pt_12()
                .pb(crate::u(120.0))
                .flex()
                .justify_center()
                .gap(crate::u(12.0))
                .when(has_prev, |d| {
                    d.child(
                        pill("prev-chapter", "← Previous chapter", false).on_click(cx.listener(
                            |view, _, _, cx| {
                                cx.stop_propagation();
                                view.step_prev_episode(cx);
                            },
                        )),
                    )
                })
                .child(
                    pill("next-chapter", next_label, self.chapter_ix > 0).on_click(cx.listener(
                        |view, _, _, cx| {
                            cx.stop_propagation();
                            view.step_next_episode(cx);
                        },
                    )),
                )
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
                render_picture_el(&pic, col_w).into_any_element()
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
        let (show_gaps, webtoon_zoom_out) = {
            let p = self.store.read(cx).prefs();
            (p.webtoon_gaps, p.webtoon_zoom_out)
        };
        div()
            .w_full()
            .flex()
            .justify_center()
            .when(webtoon_zoom_out > 0, |d| {
                d.px(relative(webtoon_zoom_out as f32 / 200.0))
            })
            .when(show_gaps, |d| d.pb(crate::u(12.0)))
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
        let count = self.pages.len();
        let pct = if count > 0 {
            (((self.page_ix + 1) as f32 / count as f32) * 100.0).round() as usize
        } else {
            0
        };
        let show_page_num = !self.store.read(cx).prefs().hide_page_number && count > 0;
        let page_badge = format!("{:02} / {:02}", self.page_ix + 1, count);
        let subtitle_line = if count > 0 {
            format!("{ch_name}  ·  {pct}%")
        } else {
            ch_name.to_string()
        };
        let hover = |view: &mut Self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>| {
            if *hovered {
                view.prolong_chrome(cx);
            }
        };

        div()
            .absolute()
            .top(crate::u(16.0))
            .left(crate::u(24.0))
            .right(crate::u(24.0))
            .flex()
            .justify_center()
            .child(
                div()
                    .id("reader-top-hud")
                    .on_hover(cx.listener(hover))
                    .w_full()
                    .max_w(crate::u(1120.0))
                    .h(crate::u(52.0))
                    .px(crate::u(14.0))
                    .rounded(crate::u(crate::R_LG))
                    .bg(crate::rgba((CLR_BG << 8) | 0xE2))
                    .border_1()
                    .border_color(crate::rgb(CLR_LINE))
                    .shadow_lg()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(crate::u(16.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(crate::u(12.0))
                            .child(
                                dock_button(
                                    "reader-back",
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(crate::u(5.0))
                                        .child(crate::chevron(true, 15.0))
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
                                    .h(crate::u(18.0))
                                    .bg(crate::rgb(crate::CLR_RULE)),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .gap(crate::u(1.0))
                                    .child(
                                        div()
                                            .font_family(crate::fonts::display())
                                            .text_size(crate::u(14.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(crate::rgb(CLR_TEXT))
                                            .truncate()
                                            .child(series_title),
                                    )
                                    .child(
                                        div()
                                            .font_family(crate::fonts::mono())
                                            .text_size(crate::u(10.5))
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
                            .when(show_page_num, |d| {
                                d.child(
                                    div()
                                        .px(crate::u(10.0))
                                        .py(crate::u(4.0))
                                        .rounded_full()
                                        .bg(crate::rgb(CLR_SURFACE))
                                        .border_1()
                                        .border_color(crate::rgb(crate::CLR_RULE))
                                        .font_family(crate::fonts::mono())
                                        .text_size(crate::u(11.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(crate::rgb(crate::CLR_ACCENT_FG))
                                        .child(page_badge),
                                )
                            })
                            .child(
                                dock_button(
                                    "top-settings",
                                    "Display".into_any_element(),
                                    self.settings_open,
                                )
                                .on_click(cx.listener(|view, _, _, cx| {
                                    cx.stop_propagation();
                                    view.chapters_open = false;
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
                    ),
            )
            .with_animation(
                "reader-top-in",
                crate::modal_anim(),
                |d, t| d.top(crate::u(16.0 - 14.0 * (1.0 - t))).opacity(t),
            )
            .into_any_element()
    }

    fn render_settings_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.settings_open {
            return None;
        }
        use crate::pages::library_collection::smooth_toggle_row;

        let cfg = self.store.read(cx).prefs();
        let is_paged = self.mode == Mode::Paged;
        let mode_btn = |id: &'static str, label: &'static str, active: bool| {
            div()
                .id(id)
                .flex_1()
                .h(crate::u(32.0))
                .px(crate::u(10.0))
                .rounded(crate::u(crate::R_SM))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_size(crate::u(12.0))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .when(active, |d| {
                    d.bg(crate::rgb(crate::CLR_ACCENT))
                        .text_color(crate::rgb(CLR_BG))
                })
                .when(!active, |d| {
                    d.text_color(crate::rgb(CLR_MUTED))
                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                })
                .child(label)
        };

        Some(
            div()
                .id("reader-settings-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(crate::rgba((CLR_BG << 8) | 0x90))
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
                        .w(crate::u(440.0))
                        .max_w_full()
                        .p(crate::u(22.0))
                        .rounded(crate::u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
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
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(crate::u(2.0))
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(crate::u(10.5))
                                                .text_color(crate::rgb(crate::CLR_ACCENT_FG))
                                                .child("READER DISPLAY"),
                                        )
                                        .child(
                                            div()
                                                .text_size(crate::u(16.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .child("Reading Options"),
                                        ),
                                )
                                .child(
                                    dock_button(
                                        "reader-settings-done",
                                        "Done".into_any_element(),
                                        false,
                                    )
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        cx.stop_propagation();
                                        view.settings_open = false;
                                        cx.notify();
                                    })),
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
                                        .text_size(crate::u(10.5))
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .child("READING MODE"),
                                )
                                .child(
                                    div()
                                        .p(crate::u(4.0))
                                        .rounded(crate::u(crate::R_MD))
                                        .bg(crate::rgb(CLR_BG))
                                        .border_1()
                                        .border_color(crate::rgb(crate::CLR_RULE))
                                        .flex()
                                        .items_center()
                                        .gap(crate::u(4.0))
                                        .child(
                                            mode_btn("rm-ltr", "Left to right", is_paged && !self.rtl)
                                                .on_click(cx.listener(|view, _, window, cx| {
                                                    view.set_reading_direction(false, window, cx)
                                                })),
                                        )
                                        .child(
                                            mode_btn("rm-rtl", "Right to left", is_paged && self.rtl)
                                                .on_click(cx.listener(|view, _, window, cx| {
                                                    view.set_reading_direction(true, window, cx)
                                                })),
                                        )
                                        .child(
                                            mode_btn("rm-vert", "Webtoon", !is_paged).on_click(
                                                cx.listener(|view, _, window, cx| {
                                                    if view.mode != Mode::Vertical {
                                                        view.switch_mode(window, cx);
                                                    }
                                                }),
                                            ),
                                        ),
                                ),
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
                                        "rm-gaps",
                                        "Gaps in webtoon mode",
                                        "Insert breathing room between vertical strip pages",
                                        cfg.webtoon_gaps,
                                        false,
                                    )
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| p.webtoon_gaps = !p.webtoon_gaps);
                                        });
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    smooth_toggle_row(
                                        "rm-nums",
                                        "Show page numbers",
                                        "Display current page position in the reader HUD",
                                        !cfg.hide_page_number,
                                        true,
                                    )
                                    .on_click(cx.listener(|view, _, _, cx| {
                                        view.store.update(cx, |s, cx| {
                                            s.mutate_prefs(cx, |p| {
                                                p.hide_page_number = !p.hide_page_number;
                                            });
                                        });
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    smooth_toggle_row(
                                        "rm-invert",
                                        "Invert navigation controls",
                                        "Swap left/right and up/down page-turn keys",
                                        cfg.invert_nav_keys,
                                        true,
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
                .with_animation(
                    "reader-set-in",
                    crate::modal_anim(),
                    |d, t| d.pt(crate::u(24.0 + 18.0 * (1.0 - t))).opacity(t),
                )
                .into_any_element(),
        )
    }

    fn render_bottom_bar(&self, cx: &mut Context<Self>) -> AnyElement {
        let (has_prev, has_next) = (
            self.chapter_ix + 1 < self.chapters.len(),
            self.chapter_ix > 0,
        );
        let is_paged = self.mode == Mode::Paged;
        let hover = |view: &mut Self, hovered: &bool, _: &mut Window, cx: &mut Context<Self>| {
            if *hovered {
                view.prolong_chrome(cx);
            }
        };

        div()
            .absolute()
            .bottom(crate::u(22.0))
            .left_0()
            .right_0()
            .flex()
            .justify_center()
            .child(
                div()
                    .id("bar")
                    .on_hover(cx.listener(hover))
                    .flex()
                    .items_center()
                    .gap(crate::u(4.0))
                    .px(crate::u(8.0))
                    .py(crate::u(6.0))
                    .rounded_full()
                    .bg(crate::rgba((CLR_SURFACE << 8) | 0xF0))
                    .border_1()
                    .border_color(crate::rgb(CLR_LINE))
                    .shadow_lg()
                    .child(
                        dock_button(
                            "prev-ch",
                            crate::chevron(true, 15.0).into_any_element(),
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
                            "chapters",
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
                        dock_button(
                            "next-ch",
                            crate::chevron(false, 15.0).into_any_element(),
                            false,
                        )
                        .when(!has_next, |d| d.opacity(0.3))
                        .on_click(cx.listener(|view, _, _, cx| {
                            cx.stop_propagation();
                            if view.chapter_ix > 0 {
                                view.step_next_episode(cx);
                            }
                        })),
                    )
                    .child(
                        div()
                            .w(px(1.0))
                            .h(crate::u(18.0))
                            .mx(crate::u(4.0))
                            .bg(crate::rgb(crate::CLR_RULE)),
                    )
                    .child(
                        dock_button("ltr", "LTR".into_any_element(), is_paged && !self.rtl)
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.set_reading_direction(false, window, cx)
                            })),
                    )
                    .child(
                        dock_button("rtl", "RTL".into_any_element(), is_paged && self.rtl)
                            .on_click(cx.listener(|view, _, window, cx| {
                                view.set_reading_direction(true, window, cx)
                            })),
                    )
                    .child(
                        dock_button("vertical", "Webtoon".into_any_element(), !is_paged)
                            .on_click(cx.listener(|view, _, window, cx| {
                                if view.mode != Mode::Vertical {
                                    view.switch_mode(window, cx);
                                }
                            })),
                    ),
            )
            .with_animation(
                "reader-bot-in",
                crate::modal_anim(),
                |d, t| d.bottom(crate::u(22.0 - 16.0 * (1.0 - t))).opacity(t),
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
                .is_some_and(|b| b.bottom() <= self.strip_list.viewport_bounds().bottom() + px(1.0));
            let top = self.strip_list.logical_scroll_top();
            let visible_top = if at_bottom {
                count - 1
            } else {
                top.item_ix.min(count - 1)
            };
            if visible_top != self.page_ix {
                self.page_ix = visible_top;
                self.pending_scroll = None;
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

        let stage: AnyElement = match self.mode {
            Mode::Paged => {
                let pic = if count == 0 {
                    None
                } else {
                    self.cache.update(cx, |c, _| c.get(&self.cache_key(self.page_ix)))
                };
                match pic {
                    Some(picture) => {
                        let w = compute_fit_width(tiled_dimensions(&picture), self.viewport);
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(render_picture_el(&picture, w))
                            .into_any_element()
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
                                && !ev.delta.precise()
                                && bounds.contains(&ev.position)
                                && target
                                    .read_with(cx, |r, _| !r.chapters_open)
                                    .unwrap_or(false)
                            {
                                cx.stop_propagation();
                                let step_px = target
                                    .read_with(cx, |r, cx| {
                                        r.store.read(cx).prefs().webtoon_scroll_speed.clamp(60, 180) as f32
                                    })
                                    .unwrap_or(WHEEL_SCROLL_PX);
                                let dy = -f32::from(ev.delta.pixel_delta(px(step_px)).y);
                                let _ = target.update(cx, |r, cx| r.add_glide(dy, cx));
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

        let (reader_bg_rgb, dim_pct, warm_tint) = {
            let p = self.store.read(cx).prefs();
            (p.reader_bg.rgb(), p.reader_dim_percent, p.reader_warm_tint)
        };

        let mut root = div()
            .id("reader")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key))
            .size_full()
            .relative()
            .bg(crate::rgb(reader_bg_rgb))
            .text_color(crate::rgb(CLR_TEXT))
            .child(stage)
            .when(warm_tint, |r| {
                r.child(div().absolute().inset_0().bg(crate::rgba(0xFFC47824)))
            })
            .when(dim_pct > 0, |r| {
                let alpha = ((dim_pct.min(70) as u32) * 255 / 100) & 0xFF;
                r.child(div().absolute().inset_0().bg(crate::rgba(alpha)))
            });

        if self.mode == Mode::Paged {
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
        }

        let show_progress_line = count > 1 && !self.store.read(cx).prefs().hide_page_number;
        let progress_ratio = if count > 1 {
            (self.page_ix as f32 / (count - 1) as f32).clamp(0.0, 1.0)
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

        if !self.overlay.visible && !self.scrubbing && !self.chapters_open && !self.settings_open {
            return root;
        }

        let root = if self.chapters_open {
            root.child(self.render_chapters_drawer(cx))
        } else {
            root.when(count > 1, |r| r.child(self.render_scrubber(cx)))
        };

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
