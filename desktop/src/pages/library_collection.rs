//! Dedicated Library tab: Android-inspired categories (All, Custom, On Device, Bookmarks, Tracking),
//! tracker status breakdown (Reading, Plan to Read, Completed, On Hold, Dropped, Re-reading),
//! dedicated Filter & Sort section, and library-only search.

use crate::browse::OpenSeries;
use crate::catalog::chip_button;
use crate::controls::{InputField, InputSignal, SegmentControl};
use crate::covers::{CARD_COVER_H, CoverSource, CoverStore, TILE_W, cover};
use crate::images::TextureCache;
use crate::registry::ExtensionRegistry;
use crate::store::{
    ContentArea, LibraryEntry, LibraryStore, SHELF_FLAG_AUTO_DOWNLOAD, SHELF_FLAG_EXCLUDE_ALL,
    SHELF_FLAG_HIDDEN, SHELF_FLAG_HIDE_UNREAD, SHELF_FLAG_SKIP_UPDATES, ShelfCategory,
};
use crate::{
    CLR_ACCENT, CLR_ACCENT_FG, CLR_BG, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_RULE,
    CLR_SURFACE, CLR_TEXT, R_LG, R_MD, R_SM, R_XS, pill, u,
};
use gpui::{
    AnimationExt as _,
    AnyElement, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, px,
};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, PartialEq, Eq)]
enum CategoryTab {
    All,
    Custom(i64),
    ReadLater,
    OnDevice,
    Bookmarks,
    Tracking,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ReadingFilter {
    Any,
    Reading,
    Unread,
    Completed,
    Unstarted,
}

impl ReadingFilter {
    fn label(self) -> &'static str {
        match self {
            Self::Any => "Any State",
            Self::Reading => "Reading",
            Self::Unread => "Has Unread",
            Self::Completed => "Completed",
            Self::Unstarted => "Unstarted",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum MediaFilter {
    All,
    Manga,
    Novels,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LibrarySort {
    RecentAdded,
    LastRead,
    TitleAsc,
    UnreadDesc,
}

impl LibrarySort {
    fn label(self) -> &'static str {
        match self {
            Self::RecentAdded => "Recently Added",
            Self::LastRead => "Last Read",
            Self::TitleAsc => "Title A–Z",
            Self::UnreadDesc => "Most Unread",
        }
    }
}

const TRACKER_STATUS_FILTERS: &[&str] = &[
    "All",
    "Reading",
    "Plan to Read",
    "Completed",
    "On Hold",
    "Dropped",
    "Re-reading",
];

pub struct LibraryCollectionView {
    store: Entity<LibraryStore>,
    registry: Entity<ExtensionRegistry>,
    cache: Entity<TextureCache>,
    covers: CoverStore,
    search: Entity<InputField>,
    new_cat_input: Entity<InputField>,
    rename_cat_input: Entity<InputField>,
    active_tab: CategoryTab,
    tab_ctrl: SegmentControl,
    media_filter: MediaFilter,
    media_ctrl: SegmentControl,
    tracker_status: &'static str,
    reading_filter: ReadingFilter,
    selected_genres: BTreeSet<String>,
    sort: LibrarySort,
    filters_open: bool,
    manage_open: bool,
    new_cat_show_in_lib: bool,
    new_cat_check_updates: bool,
    new_cat_include_all: bool,
    new_cat_auto_download: bool,
    new_cat_show_unread: bool,
    expanded_cat: Option<i64>,
    renaming_order: Option<i64>,
    assigning_target: Option<(String, String, String)>,
    bulk_link_busy: bool,
    bulk_link_status: String,
    _subs: Vec<Subscription>,
}

impl EventEmitter<OpenSeries> for LibraryCollectionView {}

impl LibraryCollectionView {
    pub fn new(
        store: Entity<LibraryStore>,
        registry: Entity<ExtensionRegistry>,
        cache: Entity<TextureCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputField::new("Search library…", cx));
        let new_cat_input = cx.new(|cx| InputField::new("New category name…", cx));
        let rename_cat_input = cx.new(|cx| InputField::new("Rename category…", cx));
        let dl_entity = crate::downloads::get(cx);
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&registry, |_, _, cx| cx.notify()),
            cx.observe(&dl_entity, |_, _, cx| cx.notify()),
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |_, _, _: &InputSignal, cx| cx.notify()),
            cx.subscribe(&new_cat_input, |this, _, ev: &InputSignal, cx| {
                if matches!(ev, InputSignal::Submit) {
                    this.create_category(cx);
                }
            }),
            cx.subscribe(&rename_cat_input, |this, _, ev: &InputSignal, cx| {
                if matches!(ev, InputSignal::Submit) {
                    this.commit_rename(cx);
                }
            }),
        ];

        Self {
            store,
            registry,
            cache,
            covers: CoverStore::default(),
            search,
            new_cat_input,
            rename_cat_input,
            active_tab: CategoryTab::All,
            tab_ctrl: SegmentControl::new(&["All"], 0),
            media_filter: MediaFilter::All,
            media_ctrl: SegmentControl::new(&["All", "Manga", "Novels"], 0),
            tracker_status: "All",
            reading_filter: ReadingFilter::Any,
            selected_genres: BTreeSet::new(),
            sort: LibrarySort::RecentAdded,
            filters_open: false,
            manage_open: false,
            new_cat_show_in_lib: true,
            new_cat_check_updates: true,
            new_cat_include_all: true,
            new_cat_auto_download: false,
            new_cat_show_unread: true,
            expanded_cat: None,
            renaming_order: None,
            assigning_target: None,
            bulk_link_busy: false,
            bulk_link_status: String::new(),
            _subs: subs,
        }
    }

    fn run_bulk_tracker_link(&mut self, cx: &mut Context<Self>) {
        if self.bulk_link_busy {
            return;
        }
        let connected: Vec<(i64, crate::track::AuthToken)> = crate::track::ALL_SERVICES
            .iter()
            .filter_map(|&tid| self.store.read(cx).login(tid).cloned().map(|tok| (tid, tok)))
            .collect();
        let Some((tracker_id, token)) = connected.into_iter().next() else {
            self.bulk_link_status = "Sign in to a tracker in Settings → Services first.".into();
            cx.notify();
            return;
        };
        let targets: Vec<(String, String, String)> = self
            .store
            .read(cx)
            .library()
            .into_iter()
            .filter(|e| e.track_links.is_empty())
            .map(|e| (e.source.clone(), e.url().to_string(), e.display_title()))
            .take(25)
            .collect();
        if targets.is_empty() {
            self.bulk_link_status = "All pinned library titles are already tracked.".into();
            cx.notify();
            return;
        }
        let total = targets.len();
        self.bulk_link_busy = true;
        self.bulk_link_status = format!("Linking 0 / {total}…");
        cx.notify();

        cx.spawn(async move |this, cx| {
            let linked = cx
                .background_executor()
                .spawn(async move {
                    let mut results: Vec<((String, String), crate::store::TrackerLink)> = Vec::new();
                    for (src, url, title) in targets {
                        if let Ok(hits) = crate::track::search(tracker_id, &token, &title)
                            && let Some(first) = hits.first()
                            && let Ok(link) = crate::track::bind(tracker_id, &token, first, 0.0)
                        {
                            results.push(((src, url), link));
                        }
                    }
                    results
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                let count = linked.len();
                view.store.update(cx, |s, cx| {
                    for (key, link) in linked {
                        s.upsert_track(&key, link, cx);
                    }
                });
                view.bulk_link_busy = false;
                view.bulk_link_status = format!("Auto-linked {count} of {total} titles.");
                cx.notify();
            });
        })
        .detach();
    }

    fn active_filter_count(&self) -> usize {
        let mut n = self.selected_genres.len();
        if self.reading_filter != ReadingFilter::Any {
            n += 1;
        }
        if self.sort != LibrarySort::RecentAdded {
            n += 1;
        }
        n
    }

    fn create_category(&mut self, cx: &mut Context<Self>) {
        let name = self.new_cat_input.read(cx).text.trim().to_string();
        if name.is_empty() {
            return;
        }
        let mut flags = 0_i64;
        if !self.new_cat_show_in_lib {
            flags |= SHELF_FLAG_HIDDEN;
        }
        if !self.new_cat_check_updates {
            flags |= SHELF_FLAG_SKIP_UPDATES;
        }
        if !self.new_cat_include_all {
            flags |= SHELF_FLAG_EXCLUDE_ALL;
        }
        if self.new_cat_auto_download {
            flags |= SHELF_FLAG_AUTO_DOWNLOAD;
        }
        if !self.new_cat_show_unread {
            flags |= SHELF_FLAG_HIDE_UNREAD;
        }
        self.store.update(cx, |s, cx| s.create_shelf_with_flags(&name, flags, cx));
        self.new_cat_input.update(cx, |f, cx| {
            f.text.clear();
            cx.notify();
        });
        cx.notify();
    }

    fn commit_rename(&mut self, cx: &mut Context<Self>) {
        let Some(order) = self.renaming_order else {
            return;
        };
        let name = self.rename_cat_input.read(cx).text.trim().to_string();
        if !name.is_empty() {
            self.store.update(cx, |s, cx| s.rename_shelf(order, &name, cx));
        }
        self.renaming_order = None;
        self.rename_cat_input.update(cx, |f, cx| {
            f.text.clear();
            cx.notify();
        });
        cx.notify();
    }

    fn entry_genres(entry: &LibraryEntry) -> Vec<String> {
        let genre = &entry.manga["genre"];
        if let Some(arr) = genre.as_array() {
            arr.iter()
                .filter_map(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        } else if let Some(s) = genre.as_str() {
            s.split([',', '|', ';'])
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .map(str::to_string)
                .collect()
        } else {
            Vec::new()
        }
    }

    fn is_downloaded(&self, entry: &LibraryEntry, cx: &Context<Self>) -> bool {
        let src = self
            .registry
            .read(cx)
            .resolve_source_or_stub(&entry.source, &entry.origin_label);
        !crate::downloads::downloaded(&src, entry.title()).is_empty()
    }

    fn tracker_labels(entry: &LibraryEntry) -> Vec<&'static str> {
        entry
            .track_links
            .iter()
            .map(|link| crate::track::normalized_status_label(link.tracker, link.status))
            .collect()
    }

    fn matches_category(
        &self,
        entry: &LibraryEntry,
        tab: CategoryTab,
        shelves: &[ShelfCategory],
        cx: &Context<Self>,
    ) -> bool {
        match tab {
            CategoryTab::All => {
                if !(entry.pinned || entry.bookmarked || entry.read_later) {
                    return false;
                }
                if entry.shelves.is_empty() {
                    return true;
                }
                let excluded_only = entry.shelves.iter().all(|order| {
                    shelves
                        .iter()
                        .find(|s| s.order == *order)
                        .is_some_and(ShelfCategory::excludes_from_all)
                });
                !excluded_only
            }
            CategoryTab::Custom(order) => entry.shelves.contains(&order),
            CategoryTab::ReadLater => entry.read_later,
            CategoryTab::OnDevice => self.is_downloaded(entry, cx),
            CategoryTab::Bookmarks => entry.bookmarked || !entry.saved_marks.is_empty(),
            CategoryTab::Tracking => !entry.track_links.is_empty(),
        }
    }

    fn matches_reading_filter(&self, entry: &LibraryEntry) -> bool {
        match self.reading_filter {
            ReadingFilter::Any => true,
            ReadingFilter::Reading => {
                entry.progress.is_some()
                    || (!entry.compute_stats(&entry.visible()).all_read
                        && entry.marks.values().any(|&v| v))
            }
            ReadingFilter::Unread => entry.unread() > 0,
            ReadingFilter::Completed => {
                let vis = entry.visible();
                !vis.is_empty() && entry.compute_stats(&vis).all_read
            }
            ReadingFilter::Unstarted => entry.progress.is_none() && entry.marks.is_empty(),
        }
    }

    fn matches_search(entry: &LibraryEntry, query: &str) -> bool {
        if query.is_empty() {
            return true;
        }
        let q = query.to_lowercase();
        let in_title = entry.title().to_lowercase().contains(&q);
        let in_origin = entry.origin_label.to_lowercase().contains(&q);
        let in_author = entry.manga["author"]
            .as_str()
            .is_some_and(|a| a.to_lowercase().contains(&q));
        let in_artist = entry.manga["artist"]
            .as_str()
            .is_some_and(|a| a.to_lowercase().contains(&q));
        let in_genres = Self::entry_genres(entry)
            .iter()
            .any(|t| t.to_lowercase().contains(&q));
        in_title || in_origin || in_author || in_artist || in_genres
    }

    fn render_filters_modal(
        &mut self,
        genre_counts: &BTreeMap<String, usize>,
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.filters_open {
            return None;
        }
        let sort_opts = [
            LibrarySort::RecentAdded,
            LibrarySort::LastRead,
            LibrarySort::TitleAsc,
            LibrarySort::UnreadDesc,
        ];
        let state_opts = [
            ReadingFilter::Any,
            ReadingFilter::Reading,
            ReadingFilter::Unread,
            ReadingFilter::Completed,
            ReadingFilter::Unstarted,
        ];

        let genre_els: Vec<AnyElement> = genre_counts
            .iter()
            .take(36)
            .enumerate()
            .map(|(i, (g, cnt))| {
                let active = self.selected_genres.contains(g);
                let g_clone = g.clone();
                chip_button(("lib-flt-g", i), format!("{g} ({cnt})"), active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.selected_genres.remove(&g_clone) {
                            this.selected_genres.insert(g_clone.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();

        Some(
            div()
                .id("lib-filters-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(crate::rgba((CLR_BG << 8) | 0xB4))
                .flex()
                .items_center()
                .justify_center()
                .p(u(24.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.filters_open = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("lib-filters-card")
                        .occlude()
                        .w(u(640.0))
                        .max_w_full()
                        .max_h(gpui::relative(0.86))
                        .p(u(22.0))
                        .rounded(u(R_LG))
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
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(u(2.0))
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(10.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("LIBRARY"),
                                        )
                                        .child(
                                            div()
                                                .text_size(u(16.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .child("Filter & Sort Library"),
                                        ),
                                )
                                .child(
                                    chip_button("lib-flt-close", "Done", true).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.filters_open = false;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .id("lib-flt-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(u(12.0))
                                .child(
                                    div()
                                        .p(u(14.0))
                                        .rounded(u(R_MD))
                                        .bg(crate::rgb(CLR_BG))
                                        .border_1()
                                        .border_color(crate::rgb(CLR_RULE))
                                        .flex()
                                        .flex_col()
                                        .gap(u(8.0))
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(10.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("SORT BY"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap(u(6.0))
                                                .children(sort_opts.into_iter().enumerate().map(|(i, s)| {
                                                    chip_button(("lib-sort-opt", i), s.label(), self.sort == s)
                                                        .on_click(cx.listener(move |this, _, _, cx| {
                                                            this.sort = s;
                                                            cx.notify();
                                                        }))
                                                })),
                                        ),
                                )
                                .child(
                                    div()
                                        .p(u(14.0))
                                        .rounded(u(R_MD))
                                        .bg(crate::rgb(CLR_BG))
                                        .border_1()
                                        .border_color(crate::rgb(CLR_RULE))
                                        .flex()
                                        .flex_col()
                                        .gap(u(8.0))
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(10.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("READING STATE"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap(u(6.0))
                                                .children(state_opts.into_iter().enumerate().map(|(i, st)| {
                                                    chip_button(
                                                        ("lib-state-opt", i),
                                                        st.label(),
                                                        self.reading_filter == st,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.reading_filter = st;
                                                        cx.notify();
                                                    }))
                                                })),
                                        ),
                                )
                                .when(!genre_els.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .p(u(14.0))
                                            .rounded(u(R_MD))
                                            .bg(crate::rgb(CLR_BG))
                                            .flex()
                                            .flex_col()
                                            .gap(u(8.0))
                                            .child(
                                                div()
                                                    .font_family(crate::fonts::mono())
                                                    .text_size(u(10.5))
                                                    .text_color(crate::rgb(CLR_MUTED))
                                                    .child("GENRES"),
                                            )
                                            .child(div().flex().flex_wrap().gap(u(6.0)).children(genre_els)),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .pt(u(12.0))
                                .border_t_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    pill("lib-flt-reset", "Reset All", false).on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.sort = LibrarySort::RecentAdded;
                                            this.reading_filter = ReadingFilter::Any;
                                            this.selected_genres.clear();
                                            cx.notify();
                                        },
                                    )),
                                )
                                .child(
                                    pill("lib-flt-done", "Done", true).on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.filters_open = false;
                                            cx.notify();
                                        },
                                    )),
                                ),
                        ),
                )
                .with_animation("lib-flt-in", crate::modal_anim(), |d, t| d.pt(u(24.0 + 18.0 * (1.0 - t))).opacity(t))
                .into_any_element(),
        )
    }

    fn render_category_modal(
        &mut self,
        shelves: &[ShelfCategory],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        if !self.manage_open {
            return None;
        }
        let entries = self.store.read(cx).entries();
        let rows: Vec<AnyElement> = shelves
            .iter()
            .map(|cat| {
                let order = cat.order;
                let flags = cat.flags;
                let name = cat.name.clone();
                let is_renaming = self.renaming_order == Some(order);
                let is_expanded = self.expanded_cat == Some(order);
                let count = entries
                    .iter()
                    .filter(|e| e.pinned && e.shelves.contains(&order))
                    .count();

                let show_in_lib = !cat.is_hidden_in_library();
                let check_updates = !cat.skips_feed_updates();
                let include_all = !cat.excludes_from_all();
                let auto_dl = cat.auto_downloads();
                let show_unread = !cat.hides_unread_badge();

                let mut summary_tags: Vec<&'static str> = Vec::new();
                if !show_in_lib {
                    summary_tags.push("Hidden");
                }
                if !check_updates {
                    summary_tags.push("Feed paused");
                }
                if !include_all {
                    summary_tags.push("Excluded from All");
                }
                if auto_dl {
                    summary_tags.push("Auto-download");
                }
                if !show_unread {
                    summary_tags.push("Unread hidden");
                }
                let summary_line = if summary_tags.is_empty() {
                    format!("{count} series · Default behavior")
                } else {
                    format!("{count} series · {}", summary_tags.join(" · "))
                };

                div()
                    .id(("lib-cat-row", order as u64))
                    .rounded(u(R_MD))
                    .bg(crate::rgb(CLR_BG))
                    .border_1()
                    .border_color(crate::rgb(if is_expanded { CLR_LINE } else { CLR_RULE }))
                    .overflow_hidden()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .px(u(14.0))
                            .py(u(12.0))
                            .flex()
                            .items_center()
                            .gap(u(10.0))
                            .child(div().flex_1().min_w_0().map(|d| {
                                if is_renaming {
                                    d.child(self.rename_cat_input.clone())
                                } else {
                                    d.flex()
                                        .flex_col()
                                        .gap(u(2.0))
                                        .child(
                                            div()
                                                .text_size(u(14.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .truncate()
                                                .child(name.clone()),
                                        )
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(11.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .truncate()
                                                .child(summary_line),
                                        )
                                }
                            }))
                            .when(is_renaming, |d| {
                                d.child(
                                    chip_button(("lib-cat-save", order as u64), "Save", true)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.commit_rename(cx)
                                        })),
                                )
                                .child(
                                    chip_button(("lib-cat-cancel", order as u64), "Cancel", false)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.renaming_order = None;
                                            cx.notify();
                                        })),
                                )
                            })
                            .when(!is_renaming, |d| {
                                let rename_val = name.clone();
                                d.child(
                                    chip_button(
                                        ("lib-cat-opt", order as u64),
                                        if is_expanded { "Hide" } else { "Options" },
                                        is_expanded,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.expanded_cat = if this.expanded_cat == Some(order) {
                                            None
                                        } else {
                                            Some(order)
                                        };
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    chip_button(("lib-cat-ren", order as u64), "Rename", false)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.renaming_order = Some(order);
                                            this.rename_cat_input.update(cx, |f, cx| {
                                                f.text = rename_val.clone();
                                                f.focus(window, cx);
                                                cx.notify();
                                            });
                                            cx.notify();
                                        })),
                                )
                                .child(
                                    div()
                                        .id(("lib-cat-del", order as u64))
                                        .size(u(28.0))
                                        .rounded(u(R_SM))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .hover(|s| {
                                            s.bg(crate::rgb(CLR_HOVER))
                                                .text_color(crate::rgb(CLR_TEXT))
                                        })
                                        .child(crate::icon("icons/trash.svg", 14.0))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            if matches!(
                                                this.active_tab,
                                                CategoryTab::Custom(o) if o == order
                                            ) {
                                                this.active_tab = CategoryTab::All;
                                            }
                                            if this.expanded_cat == Some(order) {
                                                this.expanded_cat = None;
                                            }
                                            this.store
                                                .update(cx, |s, cx| s.detach_shelf(order, cx));
                                        })),
                                )
                            }),
                    )
                    .when(is_expanded, |d| {
                        d.child(
                            div()
                                .px(u(8.0))
                                .pb(u(8.0))
                                .pt(u(4.0))
                                .border_t_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .flex_col()
                                .child(
                                    smooth_toggle_row(
                                        ("lib-cat-vis", order as u64),
                                        "Show in Library",
                                        "Display this category tab in the Library rail",
                                        show_in_lib,
                                        false,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = flags ^ SHELF_FLAG_HIDDEN;
                                        if next & SHELF_FLAG_HIDDEN != 0
                                            && matches!(this.active_tab, CategoryTab::Custom(o) if o == order)
                                        {
                                            this.active_tab = CategoryTab::All;
                                        }
                                        this.store
                                            .update(cx, |s, cx| s.set_shelf_flags(order, next, cx));
                                    })),
                                )
                                .child(
                                    smooth_toggle_row(
                                        ("lib-cat-feed", order as u64),
                                        "Check Feed for new chapters",
                                        "Include series here in update sweeps and Feed",
                                        check_updates,
                                        true,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = flags ^ SHELF_FLAG_SKIP_UPDATES;
                                        this.store
                                            .update(cx, |s, cx| s.set_shelf_flags(order, next, cx));
                                    })),
                                )
                                .child(
                                    smooth_toggle_row(
                                        ("lib-cat-all", order as u64),
                                        "Include in All tab",
                                        "Keep titles visible in the global All collection",
                                        include_all,
                                        true,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = flags ^ SHELF_FLAG_EXCLUDE_ALL;
                                        this.store
                                            .update(cx, |s, cx| s.set_shelf_flags(order, next, cx));
                                    })),
                                )
                                .child(
                                    smooth_toggle_row(
                                        ("lib-cat-autodl", order as u64),
                                        "Auto-download new chapters",
                                        "Automatically queue newly released chapters offline",
                                        auto_dl,
                                        true,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = flags ^ SHELF_FLAG_AUTO_DOWNLOAD;
                                        this.store
                                            .update(cx, |s, cx| s.set_shelf_flags(order, next, cx));
                                    })),
                                )
                                .child(
                                    smooth_toggle_row(
                                        ("lib-cat-unread", order as u64),
                                        "Show unread badges",
                                        "Display unread chapter count badges on covers",
                                        show_unread,
                                        true,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let next = flags ^ SHELF_FLAG_HIDE_UNREAD;
                                        this.store
                                            .update(cx, |s, cx| s.set_shelf_flags(order, next, cx));
                                    })),
                                ),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        Some(
            div()
                .id("lib-cat-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(crate::rgba((CLR_BG << 8) | 0xB4))
                .flex()
                .items_center()
                .justify_center()
                .p(u(24.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.manage_open = false;
                    this.renaming_order = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("lib-cat-card")
                        .occlude()
                        .w(u(580.0))
                        .max_w_full()
                        .max_h(gpui::relative(0.88))
                        .p(u(24.0))
                        .rounded(u(R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .flex()
                        .flex_col()
                        .gap(u(16.0))
                        .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                        .child(
                            div()
                                .pb(u(14.0))
                                .border_b_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(u(2.0))
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(10.5))
                                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                                .child("LIBRARY ORGANIZATION"),
                                        )
                                        .child(
                                            div()
                                                .text_size(u(17.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .child("Categories"),
                                        ),
                                )
                                .child(
                                    pill("lib-cat-done", "Done", false).on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.manage_open = false;
                                            this.renaming_order = None;
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                        .child(
                            div()
                                .id("lib-cat-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(u(16.0))
                                .child(
                                    div()
                                        .rounded(u(R_MD))
                                        .bg(crate::rgb(CLR_BG))
                                        .border_1()
                                        .border_color(crate::rgb(CLR_RULE))
                                        .flex()
                                        .flex_col()
                                        .child(
                                            div()
                                                .p(u(14.0))
                                                .border_b_1()
                                                .border_color(crate::rgb(CLR_RULE))
                                                .flex()
                                                .items_center()
                                                .gap(u(10.0))
                                                .child(div().flex_1().child(self.new_cat_input.clone()))
                                                .child(
                                                    pill("lib-cat-create", "Create", true).on_click(
                                                        cx.listener(|this, _, _, cx| {
                                                            this.create_category(cx)
                                                        }),
                                                    ),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .px(u(8.0))
                                                .py(u(6.0))
                                                .flex()
                                                .flex_col()
                                                .child(
                                                    smooth_toggle_row(
                                                        "lib-new-vis",
                                                        "Show in Library",
                                                        "Display this category tab in the Library rail",
                                                        self.new_cat_show_in_lib,
                                                        false,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.new_cat_show_in_lib =
                                                            !this.new_cat_show_in_lib;
                                                        cx.notify();
                                                    })),
                                                )
                                                .child(
                                                    smooth_toggle_row(
                                                        "lib-new-feed",
                                                        "Check Feed for new chapters",
                                                        "Include series here in update sweeps and Feed",
                                                        self.new_cat_check_updates,
                                                        true,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.new_cat_check_updates =
                                                            !this.new_cat_check_updates;
                                                        cx.notify();
                                                    })),
                                                )
                                                .child(
                                                    smooth_toggle_row(
                                                        "lib-new-all",
                                                        "Include in All tab",
                                                        "Keep titles visible in the global All collection",
                                                        self.new_cat_include_all,
                                                        true,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.new_cat_include_all =
                                                            !this.new_cat_include_all;
                                                        cx.notify();
                                                    })),
                                                )
                                                .child(
                                                    smooth_toggle_row(
                                                        "lib-new-autodl",
                                                        "Auto-download new chapters",
                                                        "Automatically queue newly released chapters offline",
                                                        self.new_cat_auto_download,
                                                        true,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.new_cat_auto_download =
                                                            !this.new_cat_auto_download;
                                                        cx.notify();
                                                    })),
                                                )
                                                .child(
                                                    smooth_toggle_row(
                                                        "lib-new-unread",
                                                        "Show unread badges",
                                                        "Display unread chapter count badges on covers",
                                                        self.new_cat_show_unread,
                                                        true,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.new_cat_show_unread =
                                                            !this.new_cat_show_unread;
                                                        cx.notify();
                                                    })),
                                                ),
                                        ),
                                )
                                .when(!rows.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(u(8.0))
                                            .child(
                                                div()
                                                    .font_family(crate::fonts::mono())
                                                    .text_size(u(10.5))
                                                    .text_color(crate::rgb(CLR_MUTED))
                                                    .child(format!(
                                                        "YOUR CATEGORIES ({})",
                                                        rows.len()
                                                    )),
                                            )
                                            .children(rows),
                                    )
                                }),
                        ),
                )
                .with_animation("lib-cat-in", crate::modal_anim(), |d, t| d.pt(u(24.0 + 18.0 * (1.0 - t))).opacity(t))
                .into_any_element(),
        )
    }

    fn render_assign_modal(
        &mut self,
        shelves: &[ShelfCategory],
        cx: &mut Context<Self>,
    ) -> Option<AnyElement> {
        let (src_id, url, title) = self.assigning_target.clone()?;
        let current_shelves = self
            .store
            .read(cx)
            .entries()
            .iter()
            .find(|e| e.source == src_id && e.url() == url)
            .map(|e| e.shelves.clone())
            .unwrap_or_default();

        let pills: Vec<AnyElement> = shelves
            .iter()
            .map(|cat| {
                let order = cat.order;
                let active = current_shelves.contains(&order);
                let s_id = src_id.clone();
                let u_str = url.clone();
                chip_button(("lib-assign-cat", order as u64), &cat.name, active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store
                            .update(cx, |s, cx| s.toggle_series_shelf(&s_id, &u_str, order, cx));
                    }))
                    .into_any_element()
            })
            .collect();

        Some(
            div()
                .id("lib-assign-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(crate::rgba((CLR_BG << 8) | 0xB4))
                .flex()
                .items_center()
                .justify_center()
                .p(u(24.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.assigning_target = None;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("lib-assign-card")
                        .occlude()
                        .w(u(480.0))
                        .max_w_full()
                        .p(u(22.0))
                        .rounded(u(R_LG))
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
                                        .flex()
                                        .flex_col()
                                        .gap(u(2.0))
                                        .min_w_0()
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(10.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("ASSIGN CATEGORIES"),
                                        )
                                        .child(
                                            div()
                                                .text_size(u(16.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .truncate()
                                                .child(title),
                                        ),
                                )
                                .child(
                                    pill("lib-assign-close", "Done", false).on_click(cx.listener(
                                        |this, _, _, cx| {
                                            this.assigning_target = None;
                                            cx.notify();
                                        },
                                    )),
                                ),
                        )
                        .map(|d| {
                            if pills.is_empty() {
                                d.child(
                                    div()
                                        .text_size(u(13.0))
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .child("No custom categories yet. Click \"Categories\" above to create one."),
                                )
                            } else {
                                d.child(div().flex().flex_wrap().gap(u(8.0)).children(pills))
                            }
                        }),
                )
                .with_animation("lib-assign-in", crate::modal_anim(), |d, t| d.pt(u(24.0 + 18.0 * (1.0 - t))).opacity(t))
                .into_any_element(),
        )
    }

    fn render_card(
        &mut self,
        entry: LibraryEntry,
        card_w: f32,
        idx: usize,
        show_tracker_badge: bool,
        show_unread_badge: bool,
        offline_path: Option<std::path::PathBuf>,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let title = entry.title().to_string();
        let origin = entry.origin_label.clone();
        let thumb = entry.manga["thumbnailUrl"].as_str().map(str::to_string);
        let unread = entry.unread();
        let downloaded = self.is_downloaded(&entry, cx);
        let tracker_sub = if show_tracker_badge {
            entry.track_links.first().map(|l| {
                format!(
                    "{} · {}",
                    crate::track::normalized_status_label(l.tracker, l.status),
                    crate::track::service_label(l.tracker)
                )
            })
        } else {
            None
        };

        let is_novel = entry.is_novel();
        let src = self
            .registry
            .read(cx)
            .resolve_source_or_stub(&entry.source, &entry.origin_label);
        let cover_src = if is_novel {
            Some(CoverSource::RemoteCover)
        } else {
            Some(CoverSource::Cover(src.clone()))
        };
        let image = self.covers.get(
            &self.cache,
            cover_src,
            thumb.as_deref(),
            |view: &mut LibraryCollectionView| &mut view.covers,
            cx,
        );

        let card_h = card_w * (CARD_COVER_H / TILE_W);
        let manga_payload = entry.manga.clone();
        let src_id = entry.source.clone();
        let url = entry.url().to_string();
        let assign_title = title.clone();

        let artwork = div()
            .relative()
            .w(u(card_w))
            .h(u(card_h))
            .rounded(u(10.0))
            .group_hover("lib-tile", |s| s.shadow(crate::shadow_card_hover()))
            .child(cover(image, &title, card_w, card_h, 0))
            .when(show_unread_badge && unread > 0, |d| {
                d.child(
                    div()
                        .absolute()
                        .top(u(8.0))
                        .left(u(8.0))
                        .px(u(7.0))
                        .py(u(2.0))
                        .rounded(u(R_XS))
                        .bg(crate::rgb(CLR_ACCENT))
                        .shadow(crate::shadow_card())
                        .font_family(crate::fonts::mono())
                        .text_size(u(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(crate::rgb(CLR_BG))
                        .child(format!("{unread}")),
                )
            })
            .when(is_novel, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom(u(8.0))
                        .left(u(8.0))
                        .px(u(6.0))
                        .py(u(2.0))
                        .rounded(u(R_XS))
                        .bg(crate::rgba((CLR_BG << 8) | 0xE6))
                        .border_1()
                        .border_color(crate::rgb(CLR_ACCENT))
                        .font_family(crate::fonts::mono())
                        .text_size(u(9.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(crate::rgb(CLR_ACCENT_FG))
                        .child("NOVEL"),
                )
            })
            .when(!is_novel && downloaded, |d| {
                d.child(
                    div()
                        .absolute()
                        .bottom(u(8.0))
                        .left(u(8.0))
                        .size(u(24.0))
                        .rounded_full()
                        .bg(crate::rgba((CLR_BG << 8) | 0xDC))
                        .flex()
                        .items_center()
                        .justify_center()
                        .text_color(crate::rgb(CLR_TEXT))
                        .child(crate::icon("icons/downloaded.svg", 13.0)),
                )
            })
            .child(
                div()
                    .id(("lib-tag-btn", idx))
                    .absolute()
                    .top(u(8.0))
                    .right(u(8.0))
                    .size(u(26.0))
                    .rounded_full()
                    .bg(crate::rgba((CLR_BG << 8) | 0xDC))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .opacity(0.0)
                    .group_hover("lib-tile", |s| s.opacity(1.0))
                    .text_color(crate::rgb(CLR_MUTED))
                    .hover(|s| {
                        s.bg(crate::rgb(CLR_SURFACE))
                            .text_color(crate::rgb(CLR_TEXT))
                    })
                    .child(crate::icon("icons/tag.svg", 13.0))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.assigning_target =
                            Some((src_id.clone(), url.clone(), assign_title.clone()));
                        cx.notify();
                    })),
            )
            .when_some(offline_path, |d, del_path| {
                d.child(
                    div()
                        .id(("lib-off-del", idx))
                        .absolute()
                        .bottom(u(8.0))
                        .right(u(8.0))
                        .size(u(26.0))
                        .rounded_full()
                        .bg(crate::rgba((CLR_BG << 8) | 0xE6))
                        .flex()
                        .items_center()
                        .justify_center()
                        .cursor_pointer()
                        .opacity(0.0)
                        .group_hover("lib-tile", |s| s.opacity(1.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .hover(|s| {
                            s.bg(crate::rgb(CLR_SURFACE))
                                .text_color(crate::rgb(CLR_TEXT))
                        })
                        .child(crate::icon("icons/trash.svg", 13.0))
                        .on_click(cx.listener(move |_, _, _, cx| {
                            cx.stop_propagation();
                            let _ = std::fs::remove_dir_all(&del_path);
                            crate::downloads::get(cx)
                                .update(cx, |dl, cx| dl.notify_saved_changed(cx));
                        })),
                )
            });

        div()
            .id(("lib-card", idx))
            .group("lib-tile")
            .w(u(card_w))
            .flex_none()
            .flex()
            .flex_col()
            .gap(u(7.0))
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                cx.emit(OpenSeries {
                    source: src.clone(),
                    manga: manga_payload.clone(),
                });
            }))
            .child(artwork)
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
                            .group_hover("lib-tile", |s| s.text_color(crate::rgb(CLR_ACCENT_FG)))
                            .child(title),
                    )
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .text_color(crate::rgb(if tracker_sub.is_some() {
                                CLR_ACCENT_FG
                            } else {
                                CLR_MUTED
                            }))
                            .truncate()
                            .child(tracker_sub.unwrap_or(origin)),
                    ),
            )
            .into_any_element()
    }
}

impl Render for LibraryCollectionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let avail_w = crate::main_pane_width(window);
        let gap = 18.0_f32;
        let usable = (avail_w / crate::ui_scale() - 2.0 * crate::PAGE_PAD).max(150.0);
        let columns = if usable >= 860.0 {
            6
        } else {
            (((usable + gap) / (150.0 + gap)).floor() as usize).max(1)
        };
        let card_w = ((usable - gap * (columns - 1) as f32) / columns as f32).floor();

        let query = self.search.read(cx).text.trim().to_string();
        let shelves = self.store.read(cx).shelves();
        let all_saved: Vec<LibraryEntry> = {
            let store = self.store.read(cx);
            store
                .entries()
                .iter()
                .filter(|e| {
                    (e.pinned || e.bookmarked || e.read_later || !e.track_links.is_empty())
                        && !store.is_entry_hidden(ContentArea::LibraryView, e)
                })
                .cloned()
                .collect()
        };

        // Sync On Device directly with crate::downloads::scan() (same source of truth as Downloads -> Saved Offline)
        let scanned_offline = crate::downloads::scan();
        let mut offline_entries: Vec<(LibraryEntry, std::path::PathBuf)> = Vec::with_capacity(scanned_offline.len());
        {
            let store = self.store.read(cx);
            for hit in &scanned_offline {
                let title_lower = hit.title.trim().to_lowercase();
                let url_opt = hit.saved["manga"]["url"].as_str();
                let matched = store.entries().iter().find(|e| {
                    if let Some(u) = url_opt && !u.is_empty() && e.url() == u {
                        return true;
                    }
                    e.title().trim().to_lowercase() == title_lower
                });
                let entry = if let Some(existing) = matched {
                    existing.clone()
                } else {
                    let src_id = hit.saved["source"]["id"]
                        .as_str()
                        .unwrap_or(&hit.source_dir)
                        .to_string();
                    let src_name = hit.saved["source"]["name"]
                        .as_str()
                        .unwrap_or(&hit.source_dir)
                        .to_string();
                    let manga_val = if hit.saved["manga"].is_object() {
                        hit.saved["manga"].clone()
                    } else {
                        serde_json::json!({
                            "title": hit.title,
                            "url": format!("local://{}", hit.path.display()),
                        })
                    };
                    LibraryEntry::new(src_id, src_name, manga_val)
                };
                offline_entries.push((entry, hit.path.clone()));
            }
        }

        // Genres extracted for the Filter panel only (never dumped inline)
        let mut genre_counts: BTreeMap<String, usize> = BTreeMap::new();
        for entry in &all_saved {
            for g in Self::entry_genres(entry) {
                *genre_counts.entry(g).or_insert(0) += 1;
            }
        }

        let count_for = |tab: CategoryTab| -> usize {
            if tab == CategoryTab::OnDevice {
                return offline_entries.len();
            }
            all_saved
                .iter()
                .filter(|e| self.matches_category(e, tab, &shelves, cx))
                .count()
        };

        let mut filtered: Vec<LibraryEntry> = if self.active_tab == CategoryTab::OnDevice {
            offline_entries.iter().map(|(e, _)| e.clone()).collect()
        } else {
            all_saved
                .iter()
                .filter(|e| self.matches_category(e, self.active_tab, &shelves, cx))
                .cloned()
                .collect()
        };
        filtered = filtered
            .into_iter()
            .filter(|e| match self.media_filter {
                MediaFilter::All => true,
                MediaFilter::Manga => !e.is_novel(),
                MediaFilter::Novels => e.is_novel(),
            })
            .filter(|e| {
                if self.active_tab == CategoryTab::Tracking && self.tracker_status != "All" {
                    Self::tracker_labels(e).contains(&self.tracker_status)
                } else {
                    true
                }
            })
            .filter(|e| self.matches_reading_filter(e))
            .filter(|e| Self::matches_search(e, &query))
            .filter(|e| {
                if self.selected_genres.is_empty() {
                    return true;
                }
                let egenres: BTreeSet<String> = Self::entry_genres(e)
                    .into_iter()
                    .map(|t| t.to_lowercase())
                    .collect();
                self.selected_genres
                    .iter()
                    .all(|sel| egenres.contains(&sel.to_lowercase()))
            })
            .collect();

        match self.sort {
            LibrarySort::RecentAdded => filtered.sort_by_key(|e| -e.added_at),
            LibrarySort::LastRead => {
                filtered.sort_by_key(|e| -e.progress.as_ref().map_or(0, |p| p.at))
            }
            LibrarySort::TitleAsc => {
                filtered.sort_by(|a, b| a.title().to_lowercase().cmp(&b.title().to_lowercase()))
            }
            LibrarySort::UnreadDesc => filtered.sort_by_key(|e| -(e.unread() as isize)),
        }

        let total_saved = all_saved.len();
        let shown_count = filtered.len();
        let filter_n = self.active_filter_count();
        let subtitle = if shown_count == total_saved {
            format!("{total_saved} series saved")
        } else {
            format!("{shown_count} of {total_saved} saved")
        };

        let filter_btn_label = if filter_n > 0 {
            format!("Filters · {filter_n}")
        } else {
            "Filters".to_string()
        };

        let trailing = vec![
            div()
                .w(u(240.0))
                .child(self.search.clone())
                .into_any_element(),
            chip_button(
                "lib-filters-btn",
                filter_btn_label,
                filter_n > 0 || self.filters_open,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.filters_open = !this.filters_open;
                if this.filters_open {
                    this.manage_open = false;
                }
                cx.notify();
            }))
            .into_any_element(),
            chip_button("lib-manage-cats", "Categories", self.manage_open)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.manage_open = !this.manage_open;
                    this.renaming_order = None;
                    if this.manage_open {
                        this.filters_open = false;
                    }
                    cx.notify();
                }))
                .into_any_element(),
        ];

        // Pill segmented toggle bar across all Library categories & smart views
        let mut tab_specs: Vec<(CategoryTab, String)> = Vec::new();
        let fmt_tab = |label: &str, cnt: usize| {
            if cnt > 0 {
                format!("{label} · {cnt}")
            } else {
                label.to_string()
            }
        };
        tab_specs.push((CategoryTab::All, fmt_tab("All", count_for(CategoryTab::All))));
        for cat in shelves.iter().filter(|c| !c.is_hidden_in_library()) {
            let tab = CategoryTab::Custom(cat.order);
            tab_specs.push((tab, fmt_tab(&cat.name, count_for(tab))));
        }
        for (tab, label) in [
            (CategoryTab::ReadLater, "Read Later"),
            (CategoryTab::OnDevice, "On Device"),
            (CategoryTab::Bookmarks, "Bookmarks"),
            (CategoryTab::Tracking, "Tracking"),
        ] {
            tab_specs.push((tab, fmt_tab(label, count_for(tab))));
        }

        let label_refs: Vec<&str> = tab_specs.iter().map(|(_, s)| s.as_str()).collect();
        let active_ix = tab_specs
            .iter()
            .position(|(t, _)| *t == self.active_tab)
            .unwrap_or(0);
        self.tab_ctrl.set(&label_refs, active_ix);
        let tab_targets: Vec<CategoryTab> = tab_specs.iter().map(|(t, _)| *t).collect();

        let media_ix = match self.media_filter {
            MediaFilter::All => 0,
            MediaFilter::Manga => 1,
            MediaFilter::Novels => 2,
        };
        self.media_ctrl.pick(media_ix);

        let category_bar = div()
            .id("library-cat-scroll")
            .w_full()
            .py(u(2.0))
            .pb(u(4.0))
            .overflow_x_scroll()
            .flex()
            .items_center()
            .justify_between()
            .gap(u(12.0))
            .child(self.tab_ctrl.render(
                "library-cat-pill",
                cx.listener(move |this, &ix, _, cx| {
                    if let Some(&tab) = tab_targets.get(ix) {
                        this.active_tab = tab;
                        this.tab_ctrl.pick(ix);
                        cx.notify();
                    }
                }),
            ))
            .child(self.media_ctrl.render(
                "library-media-pill",
                cx.listener(|this, &ix, _, cx| {
                    this.media_filter = match ix {
                        1 => MediaFilter::Manga,
                        2 => MediaFilter::Novels,
                        _ => MediaFilter::All,
                    };
                    this.media_ctrl.pick(ix);
                    cx.notify();
                }),
            ));

        // Tracker status sub-bar when Tracking category is active
        let tracker_bar = (self.active_tab == CategoryTab::Tracking).then(|| {
            let tracked_entries: Vec<&LibraryEntry> = all_saved
                .iter()
                .filter(|e| !e.track_links.is_empty())
                .collect();
            div()
                .w_full()
                .pt(u(2.0))
                .flex()
                .flex_wrap()
                .items_center()
                .gap(u(16.0))
                .children(TRACKER_STATUS_FILTERS.iter().enumerate().map(|(i, &st)| {
                    let count = if st == "All" {
                        tracked_entries.len()
                    } else {
                        tracked_entries
                            .iter()
                            .filter(|e| Self::tracker_labels(e).contains(&st))
                            .count()
                    };
                    let active = self.tracker_status == st;
                    div()
                        .id(("lib-trk-st", i))
                        .cursor_pointer()
                        .pb(u(4.0))
                        .border_b_1()
                        .border_color(if active {
                            crate::rgb(CLR_ACCENT)
                        } else {
                            crate::rgba(0x00000000)
                        })
                        .flex()
                        .items_baseline()
                        .gap(u(5.0))
                        .text_size(u(12.5))
                        .font_weight(if active {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::NORMAL
                        })
                        .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED }))
                        .hover(|s| s.text_color(crate::rgb(CLR_TEXT)))
                        .child(st)
                        .child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(crate::rgb(if active {
                                    CLR_ACCENT_FG
                                } else {
                                    CLR_FAINT
                                }))
                                .child(format!("{count}")),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.tracker_status = st;
                            cx.notify();
                        }))
                }))
                .child(div().flex_1())
                .when(!self.bulk_link_status.is_empty(), |d| {
                    d.child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(self.bulk_link_status.clone()),
                    )
                })
                .child(
                    div()
                        .id("bulk-link-lib-btn")
                        .px(u(10.0))
                        .py(u(4.0))
                        .rounded(u(R_SM))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .bg(crate::rgb(CLR_SURFACE))
                        .text_size(u(11.5))
                        .text_color(crate::rgb(CLR_TEXT))
                        .cursor_pointer()
                        .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                        .on_click(cx.listener(|this, _, _, cx| this.run_bulk_tracker_link(cx)))
                        .child(if self.bulk_link_busy {
                            "Linking…"
                        } else {
                            "Bulk Link Library"
                        }),
                )
        });

        let filters_modal = self.render_filters_modal(&genre_counts, cx);
        let category_modal = self.render_category_modal(&shelves, cx);
        let assign_modal = self.render_assign_modal(&shelves, cx);

        let show_tracker_badge = self.active_tab == CategoryTab::Tracking;
        let show_unread_badge = match self.active_tab {
            CategoryTab::Custom(order) => !shelves
                .iter()
                .find(|s| s.order == order)
                .is_some_and(ShelfCategory::hides_unread_badge),
            _ => true,
        };
        let grid_el = if filtered.is_empty() {
            let msg = if total_saved == 0 {
                "Your library is empty. Save series from Explore or Browse to organize them here."
            } else if self.active_tab == CategoryTab::Tracking {
                "No tracked series in this status. Connect AniList, MAL, Kitsu, or MangaUpdates in Settings and link series from their Overview."
            } else if self.active_tab == CategoryTab::ReadLater {
                "No titles in Read Later yet. Click Save on any series overview to add it to Read Later."
            } else if self.active_tab == CategoryTab::Bookmarks {
                "No bookmarked chapters yet. Bookmark chapters from a series' chapter list to see them here."
            } else if self.active_tab == CategoryTab::OnDevice {
                "No downloaded series on device yet."
            } else {
                "No library entries match the current search or filters."
            };
            div()
                .p(u(32.0))
                .rounded(u(R_LG))
                .bg(crate::rgb(CLR_SURFACE))
                .text_size(u(14.0))
                .text_color(crate::rgb(CLR_MUTED))
                .child(SharedString::from(msg))
                .into_any_element()
        } else {
            let rows: Vec<AnyElement> = filtered
                .chunks(columns)
                .enumerate()
                .map(|(r_idx, chunk)| {
                    let row_cards: Vec<AnyElement> = chunk
                        .iter()
                        .enumerate()
                        .map(|(c_idx, entry)| {
                            let off_path = if self.active_tab == CategoryTab::OnDevice {
                                offline_entries
                                    .iter()
                                    .find(|(oe, _)| oe.url() == entry.url() && oe.title() == entry.title())
                                    .map(|(_, p)| p.clone())
                            } else {
                                None
                            };
                            self.render_card(
                                entry.clone(),
                                card_w,
                                r_idx * columns + c_idx,
                                show_tracker_badge,
                                show_unread_badge,
                                off_path,
                                cx,
                            )
                        })
                        .collect();
                    div()
                        .w_full()
                        .flex()
                        .gap(u(gap))
                        .children(row_cards)
                        .into_any_element()
                })
                .collect();
            div()
                .flex()
                .flex_col()
                .gap(u(20.0))
                .children(rows)
                .into_any_element()
        };

        div()
            .relative()
            .size_full()
            .child(
                crate::fixed_frame()
                    .child(crate::screen_banner("Library", subtitle, trailing))
                    .child(category_bar)
                    .children(tracker_bar)
                    .child(
                        div()
                            .id("library-grid-scroll")
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .pb(u(crate::PAGE_BOTTOM))
                            .child(grid_el),
                    ),
            )
            .children(filters_modal)
            .children(category_modal)
            .children(assign_modal)
    }
}

fn editorial_tab(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    count: usize,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    div()
        .id(id)
        .cursor_pointer()
        .pt(u(4.0))
        .pb(u(11.0))
        .mb(px(-1.0))
        .border_b_2()
        .border_color(if active {
            crate::rgb(CLR_ACCENT)
        } else {
            crate::rgba(0x00000000)
        })
        .flex()
        .items_baseline()
        .gap(u(6.0))
        .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED }))
        .when(!active, |d| {
            d.hover(|s| {
                s.text_color(crate::rgb(CLR_TEXT))
                    .border_color(crate::rgb(CLR_LINE))
            })
        })
        .child(
            div()
                .text_size(u(13.5))
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::NORMAL
                })
                .child(label),
        )
        .child(
            div()
                .font_family(crate::fonts::mono())
                .text_size(u(11.0))
                .text_color(crate::rgb(if active { CLR_ACCENT_FG } else { CLR_FAINT }))
                .child(format!("{count}")),
        )
}

pub(crate) fn smooth_toggle_row(
    id: impl Into<gpui::ElementId>,
    title: &'static str,
    subtitle: &'static str,
    on: bool,
    top_divider: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .w_full()
        .px(u(10.0))
        .py(u(9.0))
        .rounded(u(R_SM))
        .when(top_divider, |d| {
            d.border_t_1().border_color(crate::rgb(CLR_RULE))
        })
        .flex()
        .items_center()
        .justify_between()
        .gap(u(16.0))
        .cursor_pointer()
        .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(u(2.0))
                .child(
                    div()
                        .text_size(u(13.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(crate::rgb(CLR_TEXT))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(u(11.5))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(subtitle),
                ),
        )
        .child(
            div()
                .flex_none()
                .relative()
                .w(u(42.0))
                .h(u(24.0))
                .rounded_full()
                .border_1()
                .border_color(crate::rgb(if on { CLR_ACCENT } else { CLR_LINE }))
                .bg(crate::rgb(if on { CLR_ACCENT } else { CLR_SURFACE }))
                .child(
                    div()
                        .absolute()
                        .rounded_full()
                        .bg(crate::rgb(if on { CLR_BG } else { CLR_MUTED }))
                        .with_animation(
                            SharedString::from(format!("st-knob-{title}-{on}")),
                            crate::toggle_anim(),
                            move |el, t| {
                                let p = if on { t } else { 1.0 - t };
                                el.top(u(4.0 - 1.0 * p))
                                    .left(u(4.0 + 17.0 * p))
                                    .size(u(14.0 + 2.0 * p))
                            },
                        ),
                ),
        )
}
