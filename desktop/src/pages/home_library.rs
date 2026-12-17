//! Home & Feed screen: continue-reading shelf, grouped reading history, and library updates.

use crate::browse::OpenSeries;
use crate::covers::{CARD_COVER_H, CoverSource, CoverStore, TILE_W, cover};
use crate::images::TextureCache;
use crate::registry::ExtensionRegistry;
use crate::store::{ContentArea, LibraryEntry, LibraryStore, ago, epoch_ms};
use crate::{CLR_ACCENT, CLR_BG, CLR_FAINT, CLR_LINE, CLR_MUTED, CLR_RULE, CLR_SURFACE, CLR_TEXT, R_MD, R_XS, SourceHandle, pill, u};
use gpui::{
    AnimationExt, AnyElement, Context, Entity, EventEmitter, FontWeight,
    InteractiveElement, IntoElement, ListAlignment, ListState, ParentElement, PathBuilder,
    Render, RenderImage, StatefulInteractiveElement, Styled, Subscription,
    Window, canvas, div, list, point, prelude::FluentBuilder, px, relative,
};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::sync::Arc;

const EDGE_PAD: f32 = crate::PAGE_PAD;
const CARD_GAP: f32 = 18.0;
const FEED_LIMIT: usize = 100;
const DESK_LIMIT: usize = 5;
const DAY_MS: i64 = 86_400_000;

pub struct ResumeReading {
    pub source: SourceHandle,
    pub manga: Value,
    pub chapters: Arc<Vec<Value>>,
    pub index: usize,
    pub page: usize,
}

pub struct OpenBrowseTab;

#[derive(Clone, Copy)]
enum RowKind {
    PageHeader,
    ReadingDesk,
    UndoBanner,
    OnDeckSection,
    RecentlyAddedSection,
    OfflineReadySection,
    HistoryHeader,
    EmptyHome,
    EmptyFeed,
    HistoryBucketHeading(usize),
    HistoryCardRow(usize, usize, usize),
    FeedDayHeading(usize),
    FeedDropRow(usize, usize),
}

struct HistoryRecord {
    series: LibraryEntry,
    completion_pct: usize,
    downloaded: bool,
    touched_at: i64,
}

struct HistoryBucket {
    heading: String,
    indices: Vec<usize>,
}

struct FeedDrop {
    timestamp: i64,
    day_key: String,
    series_ix: usize,
    chapter_indices: Vec<usize>,
}

pub struct LibraryView {
    pub updates_page: bool,
    last_page_mode: bool,
    store: Entity<LibraryStore>,
    registry: Entity<ExtensionRegistry>,
    cache: Entity<TextureCache>,
    covers: CoverStore,
    list_state: ListState,
    cached_zoom: f32,
    rows: Vec<RowKind>,
    grid_cols: usize,
    tile_w: f32,
    viewport_w: f32,
    series_pool: Vec<LibraryEntry>,
    feed_drops: Vec<FeedDrop>,
    drop_card_w: f32,
    sync_progress: Option<(usize, usize)>,
    sync_triggered: bool,
    force_relayout: bool,
    preserved_prefix: usize,
    history_records: Vec<HistoryRecord>,
    history_buckets: Vec<HistoryBucket>,
    shelf_indices: Vec<usize>,
    on_deck_indices: Vec<(usize, usize, usize)>,
    recently_added_indices: Vec<usize>,
    offline_indices: Vec<(usize, usize)>,
    random_seed: usize,
    undo_len: usize,
    store_rev: u64,
    built_rev: Option<(u64, bool)>,
    fresh_count: usize,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<OpenSeries> for LibraryView {}
impl EventEmitter<ResumeReading> for LibraryView {}
impl EventEmitter<OpenBrowseTab> for LibraryView {}

impl LibraryView {
    pub fn new(
        store: Entity<LibraryStore>,
        registry: Entity<ExtensionRegistry>,
        cache: Entity<TextureCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&store, |view, _, cx| {
                view.store_rev += 1;
                cx.notify();
            }),
            cx.observe(&registry, |view, reg, cx| {
                if reg.read(cx).ready && !view.sync_triggered {
                    view.sync_triggered = true;
                    view.run_update_sweep(cx);
                }
                cx.notify();
            }),
        ];

        Self {
            updates_page: false,
            last_page_mode: false,
            store,
            registry,
            cache,
            covers: CoverStore::default(),
            list_state: ListState::new(0, ListAlignment::Top, u(800.0)),
            cached_zoom: 0.0,
            rows: Vec::new(),
            grid_cols: 1,
            tile_w: TILE_W,
            viewport_w: 0.0,
            series_pool: Vec::new(),
            feed_drops: Vec::new(),
            drop_card_w: 0.0,
            sync_progress: None,
            sync_triggered: false,
            force_relayout: false,
            preserved_prefix: 0,
            history_records: Vec::new(),
            history_buckets: Vec::new(),
            shelf_indices: Vec::new(),
            on_deck_indices: Vec::new(),
            recently_added_indices: Vec::new(),
            offline_indices: Vec::new(),
            random_seed: 0,
            undo_len: 0,
            store_rev: 0,
            built_rev: None,
            fresh_count: 0,
            _subscriptions: subscriptions,
        }
    }

    fn run_update_sweep(&mut self, cx: &mut Context<Self>) {
        let queue: Vec<(SourceHandle, Value, Arc<Vec<Value>>)> = {
            let reg = self.registry.read(cx);
            let st = self.store.read(cx);
            st.library()
                .iter()
                .filter(|entry| !st.entry_skips_feed_updates(entry))
                .filter_map(|entry| {
                    Some((
                        reg.source(&entry.source)?,
                        entry.manga.clone(),
                        entry.chapters.clone(),
                    ))
                })
                .collect()
        };
        if queue.is_empty() {
            return;
        }
        let total = queue.len();

        cx.spawn(async move |this, cx| {
            for (done, (source, manga, prior_chapters)) in queue.into_iter().enumerate() {
                let _ = this.update(cx, |view, cx| {
                    view.sync_progress = Some((done, total));
                    cx.notify();
                });

                let Ok(payload) = source
                    .call(
                        cx,
                        "update",
                        json!({
                            "manga": manga,
                            "chapters": prior_chapters.as_slice(),
                            "needsDetails": false
                        }),
                    )
                    .await
                else {
                    continue;
                };

                let fetched = payload["chapters"].as_array().cloned().unwrap_or_default();
                let _ = this.update(cx, |view, cx| {
                    let newly_added = view.store.update(cx, |store, cx| {
                        let url = manga["url"].as_str().unwrap_or_default();
                        if store.get(&source.id, url).is_none() {
                            return Vec::new();
                        }
                        let auto_dl = store.prefs().auto_download;
                        store.update(&source.id, &source.name, &manga, cx, |series| {
                            let existing_urls: HashSet<String> = series
                                .chapters
                                .iter()
                                .filter_map(|ch| ch["url"].as_str().map(str::to_string))
                                .collect();
                            let added: Vec<Value> = if auto_dl && series.pinned && !existing_urls.is_empty() {
                                fetched
                                    .iter()
                                    .filter(|ch| {
                                        ch["url"]
                                            .as_str()
                                            .is_some_and(|u| !existing_urls.contains(u))
                                    })
                                    .cloned()
                                    .collect()
                            } else {
                                Vec::new()
                            };
                            series.chapters = Arc::new(fetched);
                            let visible = series.visible();
                            added
                                .into_iter()
                                .filter(|ch| visible.iter().any(|v| v["url"] == ch["url"]))
                                .rev()
                                .collect()
                        })
                    });

                    if !newly_added.is_empty() {
                        let title = manga["title"].as_str().unwrap_or_default().to_string();
                        let jobs = newly_added
                            .into_iter()
                            .map(|chapter| crate::downloads::QueueItem {
                                source: source.clone(),
                                title: title.clone(),
                                manga: manga.clone(),
                                chapter,
                                format: None,
                            })
                            .collect();
                        crate::downloads::get(cx).update(cx, |dl, cx| dl.enqueue(jobs, cx));
                    }
                });
            }

            let _ = this.update(cx, |view, cx| {
                view.sync_progress = None;
                cx.notify();
            });
        })
        .detach();
    }

    fn resume_series(&mut self, pool_ix: usize, chapter_ix: Option<usize>, cx: &mut Context<Self>) {
        let series = &self.series_pool[pool_ix];
        let source = self
            .registry
            .read(cx)
            .resolve_source_or_stub(&series.source, &series.origin_label);
        let (index, page) = match (chapter_ix, series.active_chapter_idx()) {
            (Some(c), _) => (c, 0),
            (None, Some(c)) => (c, series.progress.as_ref().map_or(0, |p| p.page)),
            (None, None) => (series.chapters.len().saturating_sub(1), 0),
        };
        if series.chapters.is_empty() || !source.installed {
            return cx.emit(OpenSeries {
                source,
                manga: series.manga.clone(),
            });
        }
        cx.emit(ResumeReading {
            source,
            manga: series.manga.clone(),
            chapters: series.chapters.clone(),
            index,
            page,
        });
    }

    fn open_series(&mut self, pool_ix: usize, cx: &mut Context<Self>) {
        let series = &self.series_pool[pool_ix];
        let source = self
            .registry
            .read(cx)
            .resolve_source_or_stub(&series.source, &series.origin_label);
        cx.emit(OpenSeries {
            source,
            manga: series.manga.clone(),
        });
    }

    fn resolve_cover(&mut self, pool_ix: usize, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let series = &self.series_pool[pool_ix];
        let is_novel = series.is_novel();
        let source = self.registry.read(cx).source(&series.source);
        let thumb = series.manga["thumbnailUrl"].as_str().map(str::to_string);
        let cover_src = if is_novel {
            Some(CoverSource::RemoteCover)
        } else {
            source.map(CoverSource::Cover)
        };
        self.covers.get(
            &self.cache,
            cover_src,
            thumb.as_deref(),
            |view: &mut LibraryView| &mut view.covers,
            cx,
        )
    }

    fn pick_random_series(&mut self, cx: &mut Context<Self>) {
        let mut pool: Vec<usize> = self
            .on_deck_indices
            .iter()
            .map(|(ix, _, _)| *ix)
            .chain(self.recently_added_indices.iter().copied())
            .chain(self.offline_indices.iter().map(|(ix, _)| *ix))
            .collect();
        if pool.is_empty() {
            pool = (0..self.series_pool.len()).collect();
        }
        if pool.is_empty() {
            return;
        }
        let now = epoch_ms().unsigned_abs() as usize;
        self.random_seed = self.random_seed.wrapping_add(13).wrapping_add(now);
        let chosen = pool[self.random_seed % pool.len()];
        self.open_series(chosen, cx);
    }

    fn rebuild_dataset(&mut self, cx: &Context<Self>) {
        let store = self.store.read(cx);
        let area = if self.updates_page {
            ContentArea::Updates
        } else {
            ContentArea::LibraryView
        };

        self.series_pool = store
            .library()
            .into_iter()
            .filter(|s| !store.is_entry_hidden(area, s))
            .cloned()
            .map(with_visible_chapters)
            .collect();

        let continue_list: Vec<LibraryEntry> = store
            .history()
            .into_iter()
            .filter(|s| !store.is_entry_hidden(ContentArea::ReadingLog, s))
            .take(DESK_LIMIT)
            .cloned()
            .map(with_visible_chapters)
            .collect();

        self.shelf_indices = continue_list
            .into_iter()
            .map(|entry| {
                match self
                    .series_pool
                    .iter()
                    .position(|s| s.source == entry.source && s.url() == entry.url())
                {
                    Some(existing) => existing,
                    None => {
                        self.series_pool.push(entry);
                        self.series_pool.len() - 1
                    }
                }
            })
            .collect();

        // Track every (source, url) already displayed on Home so NO series duplicates across sections.
        let mut claimed: HashSet<(String, String)> = HashSet::new();
        for &pool_ix in &self.shelf_indices {
            let s = &self.series_pool[pool_ix];
            claimed.insert((s.source.clone(), s.url().to_string()));
        }

        let reg = self.registry.read(cx);

        if self.updates_page {
            self.on_deck_indices.clear();
            self.recently_added_indices.clear();
            self.offline_indices.clear();
            self.history_records.clear();
            self.history_buckets.clear();

            let mut ranked: Vec<(usize, usize, i64)> = self
                .series_pool
                .iter()
                .enumerate()
                .filter(|(_, s)| !store.entry_skips_feed_updates(s))
                .filter_map(|(si, s)| {
                    // Only list new chapters released *after* the user added or started reading this series.
                    let read_at = s.progress.as_ref().map(|p| p.at).unwrap_or(0);
                    let started_at = match (s.added_at, read_at) {
                        (a, p) if a > 0 && p > 0 => a.min(p),
                        (a, _) if a > 0 => a,
                        (_, p) if p > 0 => p,
                        _ => return None,
                    };
                    Some((si, s, started_at))
                })
                .flat_map(|(si, s, started_at)| {
                    s.chapters
                        .iter()
                        .take(FEED_LIMIT)
                        .enumerate()
                        .filter_map(move |(ci, ch)| {
                            let raw = ch["dateUpload"].as_i64().filter(|d| *d > 0)?;
                            let ts_ms = if raw < 10_000_000_000 { raw * 1000 } else { raw };
                            if ts_ms <= started_at {
                                return None;
                            }
                            Some((si, ci, ts_ms))
                        })
                })
                .collect();
            ranked.sort_by_key(|entry| -entry.2);
            ranked.truncate(FEED_LIMIT);

            self.fresh_count = ranked
                .iter()
                .filter(|(si, ci, _)| {
                    !self.series_pool[*si].completion_mask(&self.series_pool[*si].chapters)[*ci]
                })
                .count();

            let mut drops: Vec<FeedDrop> = Vec::new();
            for (si, ci, ts) in ranked {
                let day_key = crate::manga::format_iso_date(ts);
                match drops
                    .iter_mut()
                    .find(|d| d.day_key == day_key && d.series_ix == si)
                {
                    Some(existing) => existing.chapter_indices.push(ci),
                    None => drops.push(FeedDrop {
                        timestamp: ts,
                        day_key,
                        series_ix: si,
                        chapter_indices: vec![ci],
                    }),
                }
            }
            for drop in &mut drops {
                drop.chapter_indices.sort();
            }
            self.feed_drops = drops;
            return;
        }

        self.feed_drops.clear();
        self.fresh_count = 0;

        // 1. On Deck: pinned library series with unread chapters waiting (excluding Desk)
        let mut on_deck: Vec<(usize, usize, usize, i64)> = self
            .series_pool
            .iter()
            .enumerate()
            .filter_map(|(ix, s)| {
                if !s.pinned || claimed.contains(&(s.source.clone(), s.url().to_string())) {
                    return None;
                }
                let mask = s.unread_mask(&s.chapters);
                let unread_cnt = mask.iter().filter(|&&u| u).count();
                if unread_cnt == 0 {
                    return None;
                }
                // Chapters are newest-first, so the oldest unread is the last `true`
                let next_ix = mask
                    .iter()
                    .rposition(|&u| u)
                    .unwrap_or_else(|| s.chapters.len().saturating_sub(1));
                let latest_ts = s
                    .chapters
                    .first()
                    .and_then(|c| c["dateUpload"].as_i64())
                    .unwrap_or(0);
                Some((ix, unread_cnt, next_ix, latest_ts))
            })
            .collect();
        on_deck.sort_by(|a, b| b.3.cmp(&a.3).then_with(|| b.1.cmp(&a.1)));
        on_deck.truncate(6);
        self.on_deck_indices = on_deck
            .into_iter()
            .map(|(ix, unread, next_ix, _)| {
                let s = &self.series_pool[ix];
                claimed.insert((s.source.clone(), s.url().to_string()));
                (ix, unread, next_ix)
            })
            .collect();

        // 2. Recently Added: pinned library series not started yet (excluding Desk & On Deck)
        let mut added: Vec<(usize, i64)> = self
            .series_pool
            .iter()
            .enumerate()
            .filter_map(|(ix, s)| {
                if !s.pinned
                    || s.progress.is_some()
                    || !s.marks.is_empty()
                    || claimed.contains(&(s.source.clone(), s.url().to_string()))
                {
                    return None;
                }
                Some((ix, s.added_at))
            })
            .collect();
        added.sort_by_key(|(_, ts)| -ts);
        added.truncate(6);
        self.recently_added_indices = added
            .into_iter()
            .map(|(ix, _)| {
                let s = &self.series_pool[ix];
                claimed.insert((s.source.clone(), s.url().to_string()));
                ix
            })
            .collect();

        // 3. Offline Ready: series with downloaded chapters (excluding already claimed)
        let mut offline: Vec<(usize, usize)> = self
            .series_pool
            .iter()
            .enumerate()
            .filter_map(|(ix, s)| {
                if claimed.contains(&(s.source.clone(), s.url().to_string())) {
                    return None;
                }
                let src = reg.resolve_source_or_stub(&s.source, &s.origin_label);
                let dl_count = crate::downloads::downloaded(&src, s.title()).len();
                (dl_count > 0).then_some((ix, dl_count))
            })
            .collect();
        offline.sort_by(|a, b| b.1.cmp(&a.1));
        offline.truncate(6);
        self.offline_indices = offline
            .into_iter()
            .map(|(ix, cnt)| {
                let s = &self.series_pool[ix];
                claimed.insert((s.source.clone(), s.url().to_string()));
                (ix, cnt)
            })
            .collect();

        // 4. Earlier Reading Log: strictly deduplicated history (excludes anything shown above)
        self.history_records = store
            .history()
            .into_iter()
            .filter(|s| !store.is_entry_hidden(ContentArea::ReadingLog, s))
            .filter(|s| !claimed.contains(&(s.source.clone(), s.url().to_string())))
            .filter_map(|s| {
                let touched_at = s.progress.as_ref().map(|p| p.at)?;
                let scoped = with_visible_chapters(s.clone());
                let stats = scoped.compute_stats(&scoped.chapters);
                let completion_pct = (stats.progress_ratio.unwrap_or(0.0) * 100.0)
                    .round()
                    .clamp(0.0, 100.0) as usize;
                let src = reg.resolve_source_or_stub(&scoped.source, &scoped.origin_label);
                let downloaded = !crate::downloads::downloaded(&src, scoped.title()).is_empty();
                Some(HistoryRecord {
                    series: scoped,
                    completion_pct,
                    downloaded,
                    touched_at,
                })
            })
            .collect();

        let now = epoch_ms();
        let mut buckets: Vec<HistoryBucket> = Vec::new();
        for (idx, rec) in self.history_records.iter().enumerate() {
            let heading = format_history_bucket(rec.touched_at, now);
            if let Some(last) = buckets.last_mut()
                && last.heading == heading
            {
                last.indices.push(idx);
            } else {
                buckets.push(HistoryBucket {
                    heading,
                    indices: vec![idx],
                });
            }
        }
        self.history_buckets = buckets;
    }

    fn build_row_plan(&mut self) -> Vec<RowKind> {
        let mut plan = vec![RowKind::PageHeader];
        if self.updates_page {
            if self.feed_drops.is_empty() {
                plan.push(RowKind::EmptyFeed);
                return plan;
            }
            let avail = self.viewport_w / crate::ui_scale() - 2.0 * EDGE_PAD;
            let cols = ((avail + 12.0) / 472.0).floor().max(1.0) as usize;
            self.drop_card_w = (avail - 12.0 * (cols - 1) as f32) / cols as f32;
            let mut pos = 0;
            while pos < self.feed_drops.len() {
                let day = &self.feed_drops[pos].day_key;
                let end = pos
                    + self.feed_drops[pos..]
                        .iter()
                        .take_while(|d| &d.day_key == day)
                        .count();
                plan.push(RowKind::FeedDayHeading(pos));
                let mut row = pos;
                while row < end {
                    plan.push(RowKind::FeedDropRow(row, (row + cols).min(end)));
                    row += cols;
                }
                pos = end;
            }
            return plan;
        }

        if self.undo_len > 0 {
            plan.push(RowKind::UndoBanner);
        }
        if !self.shelf_indices.is_empty() {
            plan.push(RowKind::ReadingDesk);
        }
        if !self.on_deck_indices.is_empty() {
            plan.push(RowKind::OnDeckSection);
        }
        if !self.recently_added_indices.is_empty() {
            plan.push(RowKind::RecentlyAddedSection);
        }
        if !self.offline_indices.is_empty() {
            plan.push(RowKind::OfflineReadySection);
        }
        if !self.history_records.is_empty() {
            plan.push(RowKind::HistoryHeader);
            let cols = self.grid_cols.max(1);
            for (g_ix, bucket) in self.history_buckets.iter().enumerate() {
                plan.push(RowKind::HistoryBucketHeading(g_ix));
                let mut start = 0;
                while start < bucket.indices.len() {
                    let end = (start + cols).min(bucket.indices.len());
                    plan.push(RowKind::HistoryCardRow(g_ix, start, end));
                    start = end;
                }
            }
        }
        if self.shelf_indices.is_empty()
            && self.on_deck_indices.is_empty()
            && self.recently_added_indices.is_empty()
            && self.offline_indices.is_empty()
            && self.history_records.is_empty()
        {
            plan.push(RowKind::EmptyHome);
        }
        plan
    }

    fn render_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        match self.rows.get(ix).copied() {
            Some(RowKind::PageHeader) => self.render_page_header(cx),
            Some(RowKind::ReadingDesk) => self.render_reading_desk(cx),
            Some(RowKind::UndoBanner) => div()
                .w_full()
                .px(u(EDGE_PAD))
                .pt(u(14.0))
                .child(crate::undo_toast_banner(
                    "lib",
                    self.store.clone(),
                    self.undo_len,
                ))
                .into_any_element(),
            Some(RowKind::OnDeckSection) => self.render_on_deck_section(cx),
            Some(RowKind::RecentlyAddedSection) => self.render_recently_added_section(cx),
            Some(RowKind::OfflineReadySection) => self.render_offline_ready_section(cx),
            Some(RowKind::HistoryHeader) => div()
                .w_full()
                .px(u(EDGE_PAD))
                .pt(u(24.0))
                .pb(u(4.0))
                .child(section_bar("EARLIER HISTORY", Some(self.history_records.len()), false))
                .into_any_element(),
            Some(RowKind::EmptyFeed) => div()
                .mx(u(EDGE_PAD))
                .mt(u(24.0))
                .p(u(32.0))
                .rounded(u(crate::R_LG))
                .border_1()
                .border_color(crate::rgb(CLR_RULE))
                .flex()
                .justify_center()
                .text_size(u(13.0))
                .text_color(crate::rgb(CLR_MUTED))
                .child("No unread updates yet; newly updated library entries appear here.")
                .into_any_element(),
            Some(RowKind::EmptyHome) => div()
                .px(u(EDGE_PAD))
                .pt(u(16.0))
                .child(
                    div()
                        .w_full()
                        .p(u(32.0))
                        .rounded(u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(u(12.0))
                        .child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(u(11.5))
                                .text_color(crate::rgb(crate::CLR_ACCENT_FG))
                                .child("QUIET DESK"),
                        )
                        .child(
                            div()
                                .text_size(u(16.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::rgb(CLR_TEXT))
                                .child("No reading history yet"),
                        )
                        .child(
                            div()
                                .text_size(u(13.5))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child("Open a series from Explore or your installed sources to begin tracking chapters and progress."),
                        )
                        .child(
                            div()
                                .pt(u(4.0))
                                .child(
                                    pill("go-browse", "Browse sources", true)
                                        .on_click(cx.listener(|_, _, _, cx| cx.emit(OpenBrowseTab))),
                                ),
                        ),
                )
                .into_any_element(),
            Some(RowKind::HistoryBucketHeading(g_ix)) => {
                let heading = self
                    .history_buckets
                    .get(g_ix)
                    .map_or_else(String::new, |b| b.heading.clone());
                div()
                    .px(u(EDGE_PAD))
                    .pt(u(14.0))
                    .pb(u(6.0))
                    .font_family(crate::fonts::mono())
                    .text_size(u(12.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(crate::rgb(CLR_MUTED))
                    .child(heading.to_uppercase())
                    .into_any_element()
            }
            Some(RowKind::HistoryCardRow(g_ix, start, end)) => {
                let indices = self
                    .history_buckets
                    .get(g_ix)
                    .map(|b| b.indices[start..end].to_vec())
                    .unwrap_or_default();
                let cards: Vec<AnyElement> = indices
                    .into_iter()
                    .map(|rec_ix| self.render_history_tile(rec_ix, cx))
                    .collect();
                div()
                    .flex()
                    .gap(u(CARD_GAP))
                    .px(u(EDGE_PAD))
                    .pt(u(8.0))
                    .children(cards)
                    .into_any_element()
            }
            Some(RowKind::FeedDayHeading(drop_ix)) => {
                let now = epoch_ms();
                let drop_ref = &self.feed_drops[drop_ix];
                let label = if drop_ref.day_key == crate::manga::format_iso_date(now) {
                    "TODAY".to_string()
                } else if drop_ref.day_key == crate::manga::format_iso_date(now - DAY_MS) {
                    "YESTERDAY".to_string()
                } else {
                    format_day_heading(drop_ref.timestamp).to_uppercase()
                };
                div()
                    .px(u(EDGE_PAD))
                    .pt(u(22.0))
                    .pb(u(10.0))
                    .flex()
                    .items_center()
                    .gap(u(10.0))
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(label),
                    )
                    .child(div().flex_1().h(px(1.0)).bg(crate::rgb(CLR_RULE)))
                    .into_any_element()
            }
            Some(RowKind::FeedDropRow(start, end)) => {
                let card_w = self.drop_card_w;
                let cards: Vec<AnyElement> = (start..end)
                    .map(|i| {
                        div()
                            .w(u(card_w))
                            .flex_none()
                            .child(self.render_feed_card(i, cx))
                            .into_any_element()
                    })
                    .collect();
                div()
                    .w_full()
                    .px(u(EDGE_PAD))
                    .pb(u(12.0))
                    .flex()
                    .gap(u(12.0))
                    .children(cards)
                    .into_any_element()
            }
            None => div().into_any_element(),
        }
    }

    fn render_page_header(&self, cx: &Context<Self>) -> AnyElement {
        if self.updates_page {
            let subtitle = match self.sync_progress {
                Some((done, total)) => format!("Checking {done}/{total}…"),
                None if self.fresh_count > 0 => format!("{} new chapters since you started reading", self.fresh_count),
                None => "All caught up · only new releases appear here".to_string(),
            };
            let is_syncing = self.sync_progress.is_some();
            let trailing = vec![
                crate::catalog::chip_button(
                    "feed-sync",
                    if is_syncing { "Checking…" } else { "Check Updates" },
                    false,
                )
                .when(is_syncing, |d| d.opacity(0.55))
                .when(!is_syncing, |d| {
                    d.on_click(cx.listener(|view, _, _, cx| view.run_update_sweep(cx)))
                })
                .into_any_element(),
            ];
            return div()
                .px(u(EDGE_PAD))
                .pt(u(crate::PAGE_TOP))
                .child(crate::screen_banner("Feed", subtitle, trailing))
                .into_any_element();
        }
        let store = self.store.read(cx);
        let all = store.entries();
        let saved_count = all.iter().filter(|e| e.pinned).count();
        let unread_total: usize = all.iter().filter(|e| e.pinned).map(|e| e.unread()).sum();
        let subtitle = match self.sync_progress {
            Some((done, total)) => format!("Syncing library ({done}/{total})…"),
            None if unread_total > 0 => {
                format!("{saved_count} saved · {unread_total} unread chapters")
            }
            None => format!("{saved_count} saved · All caught up"),
        };

        let is_syncing = self.sync_progress.is_some();
        let has_any = !self.series_pool.is_empty();
        let trailing = vec![
            crate::catalog::chip_button("home-random", "Random", false)
                .when(!has_any, |d| d.opacity(0.45))
                .when(has_any, |d| {
                    d.on_click(cx.listener(|view, _, _, cx| view.pick_random_series(cx)))
                })
                .into_any_element(),
            crate::catalog::chip_button(
                "home-sync",
                if is_syncing { "Syncing…" } else { "Check Updates" },
                false,
            )
            .when(is_syncing, |d| d.opacity(0.55))
            .when(!is_syncing, |d| {
                d.on_click(cx.listener(|view, _, _, cx| view.run_update_sweep(cx)))
            })
            .into_any_element(),
        ];

        div()
            .px(u(EDGE_PAD))
            .pt(u(crate::PAGE_TOP))
            .child(crate::screen_banner("Home", subtitle, trailing))
            .into_any_element()
    }

    fn render_reading_desk(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let Some(&hero_ix) = self.shelf_indices.first() else {
            return div().into_any_element();
        };
        let recent_indices: Vec<usize> = self
            .shelf_indices
            .iter()
            .copied()
            .skip(1)
            .take(4)
            .collect();

        let hero_card = self.render_desk_hero(hero_ix, cx);
        let recent_rows: Vec<AnyElement> = recent_indices
            .into_iter()
            .map(|ix| self.render_desk_queue_row(ix, cx))
            .collect();

        let wide = self.viewport_w / crate::ui_scale() >= 960.0;
        let has_recent = !recent_rows.is_empty();

        div()
            .w_full()
            .px(u(EDGE_PAD))
            .pt(u(20.0))
            .child(
                div()
                    .w_full()
                    .flex()
                    .when(!wide, |d| d.flex_col().gap(u(16.0)))
                    .when(wide, |d| d.items_stretch().gap(u(16.0)))
                    .child(div().flex_1().min_w_0().child(hero_card))
                    .when(has_recent, |d| {
                        d.child(
                            div()
                                .when(wide, |q| q.w(u(360.0)).flex_none())
                                .when(!wide, |q| q.w_full())
                                .p(u(16.0))
                                .rounded(u(crate::R_LG))
                                .border_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .bg(crate::rgb(CLR_SURFACE))
                                .flex()
                                .flex_col()
                                .gap(u(6.0))
                                .child(
                                    div()
                                        .px(u(6.0))
                                        .pb(u(6.0))
                                        .mb(u(2.0))
                                        .border_b_1()
                                        .border_color(crate::rgb(CLR_RULE))
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .child("RECENTLY READ"),
                                )
                                .children(recent_rows),
                        )
                    }),
            )
            .into_any_element()
    }

    fn render_desk_hero(&mut self, pool_ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let image = self.resolve_cover(pool_ix, cx);
        let (title, origin, progress, unread_left, next_ch_ix, total_ch) = {
            let s = &self.series_pool[pool_ix];
            let prog = s.progress.clone().unwrap_or_else(|| unreachable!());
            let active_ci = s.active_chapter_idx();
            let next_ci = active_ci.and_then(|ci| (ci > 0).then_some(ci - 1));
            (
                s.title().to_string(),
                s.origin_label.clone(),
                prog,
                s.unread(),
                next_ci,
                s.chapters.len(),
            )
        };
        let ratio = if progress.pages == 0 {
            0.0
        } else {
            ((progress.page + 1) as f32 / progress.pages as f32).min(1.0)
        };
        let pct_label = format!("{}%", (ratio * 100.0).round() as u32);
        let touched = ago(progress.at, epoch_ms());

        div()
            .id(("desk-hero", pool_ix))
            .w_full()
            .h_full()
            .p(u(24.0))
            .rounded(u(crate::R_LG))
            .border_1()
            .border_color(crate::rgb(CLR_RULE))
            .bg(crate::surface_sheen())
            .shadow(crate::shadow_card())
            .flex()
            .items_center()
            .gap(u(26.0))
            .child(
                div()
                    .id(("desk-hero-cover", pool_ix))
                    .flex_none()
                    .rounded(u(10.0))
                    .shadow(crate::shadow_floating())
                    .hover(|s| s.shadow(crate::shadow_card_hover()))
                    .cursor_pointer()
                    .child(cover(image, &title, 140.0, 204.0, 0))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.open_series(pool_ix, cx);
                    })),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(9.0))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(u(8.0))
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .child(crate::eyebrow_pill("CONTINUE READING"))
                            .child(div().text_color(crate::rgb(CLR_FAINT)).child("·"))
                            .child(div().text_color(crate::rgb(CLR_MUTED)).child(origin))
                            .child(div().text_color(crate::rgb(CLR_FAINT)).child("·"))
                            .child(div().text_color(crate::rgb(CLR_FAINT)).child(touched)),
                    )
                    .child(
                        div()
                            .font_family(crate::fonts::display())
                            .text_size(u(26.0))
                            .font_weight(FontWeight::BOLD)
                            .line_height(relative(1.12))
                            .text_color(crate::rgb(CLR_TEXT))
                            .line_clamp(2)
                            .child(title),
                    )
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(12.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .truncate()
                            .child(format!(
                                "{}  ·  Page {} / {}  ·  {}",
                                progress.ep_title,
                                progress.page + 1,
                                progress.pages,
                                if unread_left > 0 {
                                    format!("{unread_left} unread")
                                } else {
                                    format!("{total_ch} chapters")
                                }
                            )),
                    )
                    .child(
                        div()
                            .pt(u(2.0))
                            .flex()
                            .items_center()
                            .gap(u(10.0))
                            .child(
                                div()
                                    .flex_1()
                                    .max_w(u(280.0))
                                    .h(u(4.0))
                                    .rounded_full()
                                    .bg(crate::rgb(CLR_BG))
                                    .overflow_hidden()
                                    .child(
                                        div()
                                            .h_full()
                                            .rounded_full()
                                            .w(relative(ratio))
                                            .bg(crate::rgb(CLR_ACCENT))
                                            .shadow(crate::shadow_accent_dot()),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(11.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(crate::rgb(crate::CLR_ACCENT_FG))
                                    .child(pct_label),
                            ),
                    )
                    .child(
                        div()
                            .pt(u(6.0))
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(u(8.0))
                            .child(
                                pill("desk-hero-resume", "Resume", true).on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.resume_series(pool_ix, None, cx);
                                    },
                                )),
                            )
                            .when_some(next_ch_ix, |d, next_ci| {
                                d.child(
                                    pill("desk-hero-next", "Next Chapter", false).on_click(
                                        cx.listener(move |view, _, _, cx| {
                                            view.resume_series(pool_ix, Some(next_ci), cx);
                                        }),
                                    ),
                                )
                            })
                            .child(
                                pill("desk-hero-info", "Overview", false).on_click(cx.listener(
                                    move |view, _, _, cx| {
                                        view.open_series(pool_ix, cx);
                                    },
                                )),
                            ),
                    ),
            )
            .with_animation(
                ("desk-hero-in", pool_ix),
                crate::reveal_anim(),
                |d, t| d.mt(u(6.0 * (1.0 - t))).opacity(0.35 + 0.65 * t),
            )
            .into_any_element()
    }

    fn render_desk_queue_row(&mut self, pool_ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let image = self.resolve_cover(pool_ix, cx);
        let (title, progress) = {
            let s = &self.series_pool[pool_ix];
            (
                s.title().to_string(),
                s.progress.clone().unwrap_or_else(|| unreachable!()),
            )
        };
        let ratio = if progress.pages == 0 {
            0.0
        } else {
            ((progress.page + 1) as f32 / progress.pages as f32).min(1.0)
        };

        div()
            .id(("desk-q", pool_ix))
            .group("desk-q-row")
            .w_full()
            .px(u(8.0))
            .py(u(7.0))
            .rounded(u(R_MD))
            .cursor_pointer()
            .hover(|s| s.bg(crate::rgb(crate::CLR_HOVER)))
            .flex()
            .items_center()
            .gap(u(10.0))
            .on_click(cx.listener(move |view, _, _, cx| view.resume_series(pool_ix, None, cx)))
            .child(
                div()
                    .id(("desk-q-cov", pool_ix))
                    .flex_none()
                    .rounded(u(R_XS))
                    .overflow_hidden()
                    .border_1()
                    .border_color(crate::rgb(CLR_LINE))
                    .child(cover(image, &title, 34.0, 48.0, 0))
                    .on_click(cx.listener(move |view, _, _, cx| {
                        view.open_series(pool_ix, cx);
                        cx.stop_propagation();
                    })),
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
                            .flex()
                            .items_center()
                            .gap(u(6.0))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .text_size(u(13.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(crate::rgb(CLR_TEXT))
                                    .truncate()
                                    .child(title),
                            )
                            .child(
                                crate::history_trash_btn(("desk-rm", pool_ix), "desk-q-row", false)
                                    .on_click(cx.listener(move |view, _, _, cx| {
                                        cx.stop_propagation();
                                        let (source_id, url) = {
                                            let s = &view.series_pool[pool_ix];
                                            (s.source.clone(), s.url().to_string())
                                        };
                                        view.store.update(cx, |store, cx| {
                                            store.drop_history_entry(&source_id, &url, cx);
                                        });
                                    })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(u(8.0))
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(div().truncate().child(progress.ep_title))
                            .child(
                                div()
                                    .flex_none()
                                    .text_color(crate::rgb(CLR_FAINT))
                                    .child(format!("{}/{}", progress.page + 1, progress.pages)),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .h(u(3.0))
                            .rounded(u(1.5))
                            .bg(crate::rgb(CLR_BG))
                            .child(
                                div()
                                    .h_full()
                                    .rounded(u(1.5))
                                    .w(relative(ratio))
                                    .bg(crate::rgb(CLR_ACCENT)),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_shelf_poster(
        &mut self,
        ns: &'static str,
        pool_ix: usize,
        accent_meta: Option<String>,
        sub_label: String,
        jump_chapter: Option<usize>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let image = self.resolve_cover(pool_ix, cx);
        let title = self.series_pool[pool_ix].title().to_string();
        let tile_w = self.tile_w;
        let tile_h = tile_w * (CARD_COVER_H / TILE_W);

        let poster = div()
            .relative()
            .w(u(tile_w))
            .h(u(tile_h))
            .rounded(u(R_MD))
            .overflow_hidden()
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .child(cover(image, &title, tile_w, tile_h, 0))
            .when(jump_chapter.is_some(), |d| {
                d.child(
                    div()
                        .id((ns, pool_ix + 10_000))
                        .absolute()
                        .top(u(8.0))
                        .right(u(8.0))
                        .px(u(7.0))
                        .py(u(3.0))
                        .rounded(u(R_XS))
                        .bg(crate::rgba((CLR_BG << 8) | 0xE6))
                        .font_family(crate::fonts::mono())
                        .text_size(u(10.0))
                        .text_color(crate::rgb(CLR_TEXT))
                        .opacity(0.0)
                        .group_hover("home-shelf-card", |s| s.opacity(1.0))
                        .hover(|s| s.bg(crate::rgb(CLR_SURFACE)))
                        .child("Overview")
                        .on_click(cx.listener(move |view, _, _, cx| {
                            cx.stop_propagation();
                            view.open_series(pool_ix, cx);
                        })),
                )
            });

        div()
            .id((ns, pool_ix))
            .group("home-shelf-card")
            .w(u(tile_w))
            .flex_none()
            .flex()
            .flex_col()
            .gap(u(8.0))
            .cursor_pointer()
            .on_click(cx.listener(move |view, _, _, cx| {
                if let Some(ci) = jump_chapter {
                    view.resume_series(pool_ix, Some(ci), cx);
                } else {
                    view.open_series(pool_ix, cx);
                }
            }))
            .child(poster)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(3.0))
                    .child(
                        div()
                            .text_size(u(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .line_height(relative(1.28))
                            .line_clamp(2)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child(title),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(u(6.0))
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .when_some(accent_meta, |d, m| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .text_color(crate::rgb(crate::CLR_ACCENT_FG))
                                        .child(m),
                                )
                                .child(div().text_color(crate::rgb(CLR_FAINT)).child("·"))
                            })
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .child(sub_label),
                            ),
                    ),
            )
            .into_any_element()
    }

    fn render_on_deck_section(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let items = self.on_deck_indices.clone();
        let cols = self.grid_cols.max(1);
        let cards: Vec<AnyElement> = items
            .iter()
            .take(cols)
            .map(|&(pool_ix, unread, next_ix)| {
                let origin = self.series_pool[pool_ix].origin_label.clone();
                self.render_shelf_poster(
                    "on-deck",
                    pool_ix,
                    Some(format!("+{unread} new")),
                    origin,
                    Some(next_ix),
                    cx,
                )
            })
            .collect();
        div()
            .w_full()
            .px(u(EDGE_PAD))
            .pt(u(32.0))
            .flex()
            .flex_col()
            .gap(u(14.0))
            .child(section_bar("ON DECK", Some(items.len()), false))
            .child(div().w_full().flex().gap(u(CARD_GAP)).children(cards))
            .into_any_element()
    }

    fn render_recently_added_section(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let items = self.recently_added_indices.clone();
        let cols = self.grid_cols.max(1);
        let now = epoch_ms();
        let cards: Vec<AnyElement> = items
            .iter()
            .take(cols)
            .map(|&pool_ix| {
                let added_at = self.series_pool[pool_ix].added_at;
                let sub = if added_at > 0 {
                    format!("Added {}", ago(added_at, now))
                } else {
                    self.series_pool[pool_ix].origin_label.clone()
                };
                self.render_shelf_poster("recent-add", pool_ix, None, sub, None, cx)
            })
            .collect();
        div()
            .w_full()
            .px(u(EDGE_PAD))
            .pt(u(32.0))
            .flex()
            .flex_col()
            .gap(u(14.0))
            .child(section_bar("RECENTLY ADDED", Some(items.len()), false))
            .child(div().w_full().flex().gap(u(CARD_GAP)).children(cards))
            .into_any_element()
    }

    fn render_offline_ready_section(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let items = self.offline_indices.clone();
        let cols = self.grid_cols.max(1);
        let cards: Vec<AnyElement> = items
            .iter()
            .take(cols)
            .map(|&(pool_ix, dl_cnt)| {
                let origin = self.series_pool[pool_ix].origin_label.clone();
                self.render_shelf_poster(
                    "offline-ready",
                    pool_ix,
                    Some(format!("{dl_cnt} offline")),
                    origin,
                    None,
                    cx,
                )
            })
            .collect();
        div()
            .w_full()
            .px(u(EDGE_PAD))
            .pt(u(32.0))
            .flex()
            .flex_col()
            .gap(u(14.0))
            .child(section_bar("OFFLINE READY", Some(items.len()), false))
            .child(div().w_full().flex().gap(u(CARD_GAP)).children(cards))
            .into_any_element()
    }

    fn render_history_tile(&mut self, rec_ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let (title, thumb, source_id, origin_label, pct, downloaded, manga) = {
            let rec = &self.history_records[rec_ix];
            (
                rec.series.title().to_string(),
                rec.series.manga["thumbnailUrl"].as_str().map(str::to_string),
                rec.series.source.clone(),
                rec.series.origin_label.clone(),
                rec.completion_pct,
                rec.downloaded,
                rec.series.manga.clone(),
            )
        };
        let is_novel = source_id.starts_with(crate::store::NOVEL_SOURCE_PREFIX);
        let source = self.registry.read(cx).source(&source_id);
        let cover_src = if is_novel {
            Some(CoverSource::RemoteCover)
        } else {
            source.map(CoverSource::Cover)
        };
        let image = self.covers.get(
            &self.cache,
            cover_src,
            thumb.as_deref(),
            |view: &mut LibraryView| &mut view.covers,
            cx,
        );

        let tile_w = self.tile_w;
        let tile_h = tile_w * (CARD_COVER_H / TILE_W);
        let progress_ring = progress_arc_canvas(pct);

        let poster = div()
            .relative()
            .rounded(u(10.0))
            .group_hover("hist-tile", |s| s.shadow(crate::shadow_card_hover()))
            .child(cover(image, &title, tile_w, tile_h, 0))
            .when(downloaded, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(u(8.0))
                        .left(u(8.0))
                        .size(u(26.0))
                        .rounded(u(13.0))
                        .bg(crate::rgba((crate::CLR_BG << 8) | 0xDC))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(crate::rgb(CLR_TEXT))
                        .child(crate::icon("icons/downloaded.svg", 13.0)),
                )
            })
            .when(!self.store.read(cx).prefs().hide_progress_badges, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(u(8.0))
                        .right(u(8.0))
                        .size(u(28.0))
                        .rounded(u(14.0))
                        .bg(crate::rgba((crate::CLR_BG << 8) | 0xDC))
                        .border_2()
                        .border_color(crate::rgb(CLR_LINE))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(progress_ring)
                        .child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::rgb(if pct > 0 { CLR_TEXT } else { CLR_MUTED }))
                                .child(pct.to_string()),
                        ),
                )
            });

        let origin_caption = origin_label.clone();
        div()
            .id(("hist-card", rec_ix))
            .group("hist-tile")
            .w(u(tile_w))
            .flex_none()
            .flex()
            .flex_col()
            .gap(u(6.0))
            .cursor_pointer()
            .on_click(cx.listener(move |view, _, _, cx| {
                let source = view
                    .registry
                    .read(cx)
                    .resolve_source_or_stub(&source_id, &origin_label);
                cx.emit(OpenSeries {
                    source,
                    manga: manga.clone(),
                });
            }))
            .child(poster)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(2.0))
                    .child(
                        div()
                            .text_size(u(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .line_clamp(2)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child(title),
                    )
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .truncate()
                            .child(origin_caption),
                    ),
            )
            .into_any_element()
    }

    fn render_feed_card(&mut self, drop_ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let series_ix = self.feed_drops[drop_ix].series_ix;
        let chapter_indices = self.feed_drops[drop_ix].chapter_indices.clone();
        let drop_ts = self.feed_drops[drop_ix].timestamp;
        let image = self.resolve_cover(series_ix, cx);
        let series = &self.series_pool[series_ix];
        let completion_mask = series.completion_mask(&series.chapters);
        let unread_chapters: Vec<usize> = chapter_indices
            .iter()
            .copied()
            .filter(|&ci| !completion_mask[ci])
            .collect();
        let target_chapter = unread_chapters
            .iter()
            .max()
            .or(chapter_indices.iter().max())
            .copied();

        let preview_limit = 3;
        let chapter_lines: Vec<AnyElement> = chapter_indices
            .iter()
            .take(preview_limit)
            .map(|&ci| {
                let is_fresh = !completion_mask[ci];
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.0))
                    .text_size(u(13.5))
                    .text_color(crate::rgb(if is_fresh { crate::CLR_BODY } else { CLR_FAINT }))
                    .child(
                        div()
                            .flex_none()
                            .size(u(4.0))
                            .rounded(u(1.0))
                            .bg(crate::rgb(if is_fresh { CLR_ACCENT } else { CLR_LINE })),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .child(
                                series.chapters[ci]["name"]
                                    .as_str()
                                    .unwrap_or("Chapter")
                                    .to_string(),
                            ),
                    )
                    .into_any_element()
            })
            .collect();
        let overflow = chapter_indices.len().saturating_sub(preview_limit);

        let status_badge = if unread_chapters.is_empty() {
            div()
                .font_family(crate::fonts::mono())
                .text_size(u(11.5))
                .text_color(crate::rgb(CLR_FAINT))
                .child("Read")
        } else {
            div()
                .h(u(24.0))
                .px(u(9.0))
                .rounded_full()
                .flex()
                .items_center()
                .bg(crate::rgb(crate::CLR_HOVER))
                .font_family(crate::fonts::mono())
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(u(11.0))
                .text_color(crate::rgb(crate::CLR_ACCENT_FG))
                .child(format!("{} new", unread_chapters.len()))
        };

        let has_unread = !unread_chapters.is_empty();
        div()
            .id(("drop", drop_ix))
            .h_full()
            .flex()
            .gap(u(16.0))
            .p(u(14.0))
            .rounded(u(crate::R_LG))
            .border_1()
            .border_color(crate::rgb(crate::CLR_RULE))
            .bg(crate::rgb(CLR_SURFACE))
            .cursor_pointer()
            .hover(|d| d.bg(crate::rgb(crate::CLR_HOVER)).border_color(crate::rgb(crate::CLR_LINE)))
            .active(|d| d.opacity(0.86))
            .when(!has_unread, |d| d.opacity(0.62))
            .child(
                div()
                    .flex_none()
                    .rounded(u(crate::R_MD))
                    .overflow_hidden()
                    .child(cover(image, "", 56.0, 80.0, 0)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(5.0))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap(u(10.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(u(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(crate::rgb(CLR_TEXT))
                                    .child(series.title().to_string()),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(11.5))
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .child(format!("{} · {}", series.origin_label, ago(drop_ts, epoch_ms()))),
                            ),
                    )
                    .children(chapter_lines)
                    .when(overflow > 0, |d| {
                        d.child(
                            div()
                                .pl(u(12.0))
                                .font_family(crate::fonts::mono())
                                .text_size(u(11.5))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child(format!("+{overflow} more")),
                        )
                    }),
            )
            .child(div().flex_none().child(status_badge))
            .when_some(target_chapter, |d, ci| {
                d.on_click(cx.listener(move |view, _, _, cx| {
                    view.resume_series(series_ix, Some(ci), cx);
                }))
            })
            .into_any_element()
    }
}

impl Render for LibraryView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.cached_zoom != crate::ui_scale() {
            self.cached_zoom = crate::ui_scale();
            self.list_state.remeasure();
        }
        let width = crate::main_pane_width(window);
        self.viewport_w = width;
        let usable = (width / crate::ui_scale() - 2.0 * EDGE_PAD).max(150.0);
        let cols = if usable >= 860.0 {
            6
        } else {
            (((usable + CARD_GAP) / (150.0 + CARD_GAP)).floor() as usize).max(1)
        };
        self.grid_cols = cols;
        self.tile_w = ((usable - CARD_GAP * (cols - 1) as f32) / cols as f32).floor();
        self.undo_len = self.store.read(cx).undo_records().len();

        let rev_key = (self.store_rev, self.updates_page);
        if self.built_rev != Some(rev_key) {
            self.rebuild_dataset(cx);
            self.built_rev = Some(rev_key);
        }

        let plan = self.build_row_plan();
        if self.last_page_mode != self.updates_page {
            self.last_page_mode = self.updates_page;
            self.list_state.reset(plan.len());
        }

        let prev_count = self.list_state.item_count();
        if self.force_relayout || plan.len() != prev_count {
            self.force_relayout = false;
            let keep = plan
                .iter()
                .position(|r| matches!(r, RowKind::HistoryHeader))
                .map_or(0, |idx| idx + 1);
            if keep == self.preserved_prefix && keep <= prev_count {
                self.list_state.splice(keep..prev_count, plan.len() - keep);
            } else {
                self.list_state.reset(plan.len());
            }
            self.preserved_prefix = keep;
        }
        self.rows = plan;

        let entity = cx.entity();
        div().size_full().pb(u(24.0)).child(
            list(self.list_state.clone(), move |ix, _win, cx| {
                entity.update(cx, |view, cx| view.render_row(ix, cx))
            })
            .size_full(),
        )
    }
}

fn with_visible_chapters(mut series: LibraryEntry) -> LibraryEntry {
    series.chapters = Arc::new(series.visible());
    series.muted_groups.clear();
    series.groups_locked = true;
    series
}

fn section_bar(label: &'static str, count: Option<usize>, _accent: bool) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(u(10.0))
        .child(
            div()
                .font_family(crate::fonts::mono())
                .text_size(u(12.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(crate::rgb(CLR_MUTED))
                .child(label),
        )
        .child(div().flex_1().h(px(1.0)).bg(crate::rgb(CLR_RULE)))
        .when_some(count, |d, n| {
            d.child(
                div()
                    .font_family(crate::fonts::mono())
                    .text_size(u(11.5))
                    .text_color(crate::rgb(CLR_FAINT))
                    .child(format!("{n}")),
            )
        })
}

fn progress_arc_canvas(pct: usize) -> impl IntoElement {
    canvas(
        |_, _, _| (),
        move |bounds, _, window, _| {
            if pct == 0 {
                return;
            }
            let cx_pt = f32::from(bounds.origin.x) + f32::from(bounds.size.width) * 0.5;
            let cy_pt = f32::from(bounds.origin.y) + f32::from(bounds.size.height) * 0.5;
            let radius =
                (f32::from(bounds.size.width).min(f32::from(bounds.size.height)) * 0.5 - 1.5)
                    .max(1.0);
            let mut path_builder = PathBuilder::stroke(px(2.0));
            path_builder.move_to(point(px(cx_pt), px(cy_pt - radius)));
            if pct >= 100 {
                path_builder.arc_to(
                    point(px(radius), px(radius)),
                    px(0.0),
                    false,
                    true,
                    point(px(cx_pt), px(cy_pt + radius)),
                );
                path_builder.arc_to(
                    point(px(radius), px(radius)),
                    px(0.0),
                    false,
                    true,
                    point(px(cx_pt), px(cy_pt - radius)),
                );
            } else {
                let rad = (pct as f32 / 100.0) * std::f32::consts::TAU;
                let end_x = cx_pt + radius * rad.sin();
                let end_y = cy_pt - radius * rad.cos();
                path_builder.arc_to(
                    point(px(radius), px(radius)),
                    px(0.0),
                    pct > 50,
                    true,
                    point(px(end_x), px(end_y)),
                );
            }
            if let Ok(path) = path_builder.build() {
                window.paint_path(path, crate::rgb(CLR_ACCENT));
            }
        },
    )
    .absolute()
    .inset_0()
}

fn format_history_bucket(touched_at: i64, now: i64) -> String {
    let days = now.saturating_sub(touched_at) / DAY_MS;
    if days <= 0 {
        "Today".into()
    } else if days == 1 {
        "Yesterday".into()
    } else if days < 7 {
        format!("{days} days ago")
    } else if days < 28 {
        let weeks = days / 7;
        if weeks == 1 {
            "1 week ago".into()
        } else {
            format!("{weeks} weeks ago")
        }
    } else {
        let months = (days / 30).max(1);
        if months == 1 {
            "1 month ago".into()
        } else {
            format!("{months} months ago")
        }
    }
}

fn format_day_heading(ms: i64) -> String {
    const WEEKDAYS: [&str; 7] = ["THU", "FRI", "SAT", "SUN", "MON", "TUE", "WED"];
    const MONTH_TAGS: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    let format_iso_date = crate::manga::format_iso_date(ms);
    let month_ix = format_iso_date
        .get(5..7)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .saturating_sub(1)
        .min(11);
    let day_num = format_iso_date
        .get(8..10)
        .map(|s| s.trim_start_matches('0'))
        .unwrap_or("1");
    let weekday = WEEKDAYS[ms.div_euclid(DAY_MS).rem_euclid(7) as usize];
    format!("{weekday} {day_num} {}", MONTH_TAGS[month_ix])
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_weekday_label_formatting() {
        assert_eq!(super::format_day_heading(0), "THU 1 JAN");
        assert_eq!(super::format_day_heading(1_704_067_200_000), "MON 1 JAN");
        assert_eq!(super::format_day_heading(1_731_715_200_000), "SAT 16 NOV");
    }
}
