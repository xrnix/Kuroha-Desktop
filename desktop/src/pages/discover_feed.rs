//! Curated Explore screen powered by AniList GraphQL (primary) with automatic MangaDex REST fallback.
//! Works with zero extensions installed; clicking any title opens it from your library or searches installed sources.

use crate::browse::OpenSeries;
use crate::catalog::chip_button;
use crate::controls::{InputField, InputSignal, SegmentControl};
use crate::covers::{CARD_COVER_H, CoverSource, CoverStore, TILE_W, cover};
use crate::images::TextureCache;
use crate::registry::ExtensionRegistry;
use crate::store::LibraryStore;
use crate::{
    CLR_ACCENT, CLR_ACCENT_FG, CLR_BG, CLR_BODY, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_RULE,
    CLR_SURFACE, CLR_TEXT, R_LG, R_MD, R_XS, pill, u,
};
use gpui::{
    AnimationExt as _,
    AnyElement, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, ScrollHandle, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window, div, prelude::FluentBuilder, px, relative,
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const CACHE_FRESH_SECS: u64 = 30 * 60;
const CACHE_STALE_SECS: u64 = 24 * 60 * 60;

const ANILIST_GQL: &str = "https://graphql.anilist.co";
const MANGADEX_API: &str = "https://api.mangadex.org/manga";

const ANILIST_GENRES: &[&str] = &[
    "Action",
    "Adventure",
    "Comedy",
    "Drama",
    "Ecchi",
    "Fantasy",
    "Horror",
    "Mahou Shoujo",
    "Mecha",
    "Music",
    "Mystery",
    "Psychological",
    "Romance",
    "Sci-Fi",
    "Slice of Life",
    "Sports",
    "Supernatural",
    "Thriller",
];

const ANILIST_TAGS: &[&str] = &[
    "Isekai",
    "Reincarnation",
    "Martial Arts",
    "Historical",
    "School",
    "Seinen",
    "Shounen",
    "Shoujo",
    "Josei",
    "Time Travel",
    "Villainess",
    "Survival",
    "Tragedy",
    "Magic",
    "Military",
    "Vampire",
    "Samurai",
    "Post-Apocalyptic",
    "Dungeons",
    "Demons",
    "Police",
    "Harem",
    "Space",
    "Regression",
];

pub struct ExploreSearchTitle(pub String);

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExploreTab {
    Discover,
    TopCharts,
    Updated,
    ForYou,
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum OriginFilter {
    All,
    MangaJp,
    ManhwaKr,
    ManhuaCn,
}

impl OriginFilter {
    fn label(self) -> &'static str {
        match self {
            Self::All => "All Origins",
            Self::MangaJp => "Manga (JP)",
            Self::ManhwaKr => "Manhwa (KR)",
            Self::ManhuaCn => "Manhua (CN)",
        }
    }

    fn anilist_code(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::MangaJp => Some("JP"),
            Self::ManhwaKr => Some("KR"),
            Self::ManhuaCn => Some("CN"),
        }
    }

    fn mangadex_lang(self) -> Option<&'static str> {
        match self {
            Self::All => None,
            Self::MangaJp => Some("ja"),
            Self::ManhwaKr => Some("ko"),
            Self::ManhuaCn => Some("zh"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum StatusFilter {
    Any,
    Releasing,
    Finished,
    Hiatus,
}

impl StatusFilter {
    fn label(self) -> &'static str {
        match self {
            Self::Any => "Any Status",
            Self::Releasing => "Releasing",
            Self::Finished => "Finished",
            Self::Hiatus => "Hiatus",
        }
    }

    fn anilist_code(self) -> Option<&'static str> {
        match self {
            Self::Any => None,
            Self::Releasing => Some("RELEASING"),
            Self::Finished => Some("FINISHED"),
            Self::Hiatus => Some("HIATUS"),
        }
    }

    fn mangadex_code(self) -> Option<&'static str> {
        match self {
            Self::Any => None,
            Self::Releasing => Some("ongoing"),
            Self::Finished => Some("completed"),
            Self::Hiatus => Some("hiatus"),
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum SortMode {
    Trending,
    TopRated,
    Popular,
    Updated,
    Newest,
}

impl SortMode {
    fn label(self) -> &'static str {
        match self {
            Self::Trending => "Trending",
            Self::TopRated => "Top Rated",
            Self::Popular => "Most Popular",
            Self::Updated => "Recently Updated",
            Self::Newest => "Newest",
        }
    }

    fn anilist_sort(self) -> &'static str {
        match self {
            Self::Trending => "TRENDING_DESC",
            Self::TopRated => "SCORE_DESC",
            Self::Popular => "POPULARITY_DESC",
            Self::Updated => "UPDATED_AT_DESC",
            Self::Newest => "START_DATE_DESC",
        }
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct CatalogItem {
    id: String,
    title: String,
    cover_url: Option<String>,
    description: String,
    genres: Vec<String>,
    score: Option<u32>,
    status: String,
    origin: String,
    year: Option<i64>,
    chapters: Option<i64>,
}

#[derive(Clone, Serialize, Deserialize)]
struct FetchQuery {
    per_page: usize,
    sort: SortMode,
    genres: Vec<String>,
    tags: Vec<String>,
    origin: OriginFilter,
    status: StatusFilter,
    include_adult: bool,
    search: String,
}

struct FetchOutcome {
    items: Vec<CatalogItem>,
    provider: &'static str,
    error: Option<String>,
}

pub struct DiscoverView {
    registry: Entity<ExtensionRegistry>,
    store: Entity<LibraryStore>,
    cache: Entity<TextureCache>,
    covers: CoverStore,
    search: Entity<InputField>,
    tab: ExploreTab,
    tab_ctrl: SegmentControl,
    filters_open: bool,
    selected_genres: BTreeSet<String>,
    selected_tags: BTreeSet<String>,
    origin: OriginFilter,
    status: StatusFilter,
    sort: SortMode,
    include_adult: bool,
    discover_items: Vec<CatalogItem>,
    chart_items: Vec<CatalogItem>,
    updated_items: Vec<CatalogItem>,
    for_you_items: Vec<CatalogItem>,
    provider_label: &'static str,
    error_note: Option<String>,
    busy: bool,
    req_epoch: u64,
    lucky_busy: bool,
    page_scroll: ScrollHandle,
    _subs: Vec<Subscription>,
}

impl EventEmitter<OpenSeries> for DiscoverView {}
impl EventEmitter<ExploreSearchTitle> for DiscoverView {}

impl DiscoverView {
    pub fn new(
        registry: Entity<ExtensionRegistry>,
        store: Entity<LibraryStore>,
        cache: Entity<TextureCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputField::new("Search AniList catalog…", cx));
        let subs = vec![
            cx.observe(&search, |_, _, cx| cx.notify()),
            cx.subscribe(&search, |this, _, ev: &InputSignal, cx| {
                if matches!(ev, InputSignal::Submit) {
                    this.filters_open = false;
                    this.fetch_active_tab(false, cx);
                }
            }),
        ];
        let mut view = Self {
            registry,
            store,
            cache,
            covers: CoverStore::default(),
            search,
            tab: ExploreTab::Discover,
            tab_ctrl: SegmentControl::new(&["Discover", "Top Charts", "Recently Updated", "For You"], 0),
            filters_open: false,
            selected_genres: BTreeSet::new(),
            selected_tags: BTreeSet::new(),
            origin: OriginFilter::All,
            status: StatusFilter::Any,
            sort: SortMode::Trending,
            include_adult: false,
            discover_items: Vec::new(),
            chart_items: Vec::new(),
            updated_items: Vec::new(),
            for_you_items: Vec::new(),
            provider_label: "AniList",
            error_note: None,
            busy: false,
            req_epoch: 0,
            lucky_busy: false,
            page_scroll: ScrollHandle::new(),
            _subs: subs,
        };
        view.fetch_active_tab(false, cx);
        view.prefetch_secondary_tabs(cx);
        view
    }

    fn per_page_for_tab(tab: ExploreTab) -> usize {
        match tab {
            ExploreTab::Discover => 25,  // 1 hero + 24 (4 full 6-col rows)
            ExploreTab::TopCharts => 27, // 3 podium + 24 (4 full 6-col rows)
            ExploreTab::Updated => 24,   // 4 full 6-col rows
            ExploreTab::ForYou => 30,
        }
    }

    fn top_library_genres(&self, cx: &Context<Self>) -> Vec<String> {
        let mut counts: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for entry in self.store.read(cx).library() {
            if let Some(arr) = entry.manga.get("genre").and_then(|v| v.as_array()) {
                for g in arr.iter().filter_map(|v| v.as_str()) {
                    let t = g.trim();
                    if !t.is_empty() {
                        *counts.entry(t.to_string()).or_insert(0) += 1;
                    }
                }
            } else if let Some(s) = entry.manga.get("genre").and_then(|v| v.as_str()) {
                for part in s.split(',') {
                    let t = part.trim();
                    if !t.is_empty() {
                        *counts.entry(t.to_string()).or_insert(0) += 1;
                    }
                }
            }
        }
        let mut pairs: Vec<(String, usize)> = counts.into_iter().collect();
        pairs.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        let top: Vec<String> = pairs.into_iter().take(2).map(|(g, _)| g).collect();
        if top.is_empty() {
            vec!["Action".into(), "Fantasy".into()]
        } else {
            top
        }
    }

    fn build_query(&self, tab: ExploreTab, cx: &Context<Self>) -> FetchQuery {
        let genres = if tab == ExploreTab::ForYou && self.selected_genres.is_empty() {
            self.top_library_genres(cx)
        } else {
            self.selected_genres.iter().cloned().collect()
        };
        FetchQuery {
            per_page: Self::per_page_for_tab(tab),
            sort: self.effective_sort_for_tab(tab),
            genres,
            tags: self.selected_tags.iter().cloned().collect(),
            origin: self.origin,
            status: self.status,
            include_adult: self.include_adult,
            search: self.search.read(cx).text.trim().to_string(),
        }
    }

    fn prefetch_secondary_tabs(&mut self, cx: &mut Context<Self>) {
        for tab in [ExploreTab::TopCharts, ExploreTab::Updated] {
            let query = self.build_query(tab, cx);
            if let Some((cached, fresh)) = lookup_cache(&query) {
                match tab {
                    ExploreTab::TopCharts => self.chart_items = cached.items,
                    ExploreTab::Updated => self.updated_items = cached.items,
                    ExploreTab::Discover | ExploreTab::ForYou => {}
                }
                if fresh {
                    continue;
                }
            }
            let (tx, rx) = futures::channel::oneshot::channel();
            std::thread::spawn(move || {
                let outcome = fetch_catalog_sync(&query);
                let _ = tx.send(outcome);
            });
            cx.spawn(async move |weak, cx| {
                let Ok(outcome) = rx.await else { return };
                if outcome.items.is_empty() {
                    return;
                }
                let _ = weak.update(cx, |view, cx| {
                    match tab {
                        ExploreTab::TopCharts if view.chart_items.is_empty() => {
                            view.chart_items = outcome.items;
                            cx.notify();
                        }
                        ExploreTab::Updated if view.updated_items.is_empty() => {
                            view.updated_items = outcome.items;
                            cx.notify();
                        }
                        _ => {}
                    }
                });
            })
            .detach();
        }
    }

    fn active_filter_count(&self) -> usize {
        let mut n = self.selected_genres.len() + self.selected_tags.len();
        if self.origin != OriginFilter::All {
            n += 1;
        }
        if self.status != StatusFilter::Any {
            n += 1;
        }
        if self.include_adult {
            n += 1;
        }
        if self.sort != SortMode::Trending {
            n += 1;
        }
        n
    }

    fn effective_sort_for_tab(&self, tab: ExploreTab) -> SortMode {
        match tab {
            ExploreTab::TopCharts | ExploreTab::ForYou => SortMode::TopRated,
            ExploreTab::Updated => SortMode::Updated,
            ExploreTab::Discover => self.sort,
        }
    }

    fn fetch_active_tab(&mut self, force_refresh: bool, cx: &mut Context<Self>) {
        let target_tab = self.tab;
        let query = self.build_query(target_tab, cx);

        self.req_epoch += 1;
        let epoch = self.req_epoch;
        self.error_note = None;

        if let Some((cached, fresh)) = lookup_cache(&query) {
            self.provider_label = cached.provider_static();
            match target_tab {
                ExploreTab::Discover => self.discover_items = cached.items,
                ExploreTab::TopCharts => self.chart_items = cached.items,
                ExploreTab::Updated => self.updated_items = cached.items,
                ExploreTab::ForYou => self.for_you_items = cached.items,
            }
            if fresh && !force_refresh {
                self.busy = false;
                cx.notify();
                return;
            }
        }

        self.busy = true;
        cx.notify();

        let (tx, rx) = futures::channel::oneshot::channel();
        std::thread::spawn(move || {
            let outcome = fetch_catalog_sync(&query);
            let _ = tx.send(outcome);
        });

        cx.spawn(async move |weak, cx| {
            let Ok(outcome) = rx.await else { return };
            let _ = weak.update(cx, |view, cx| {
                if view.req_epoch != epoch {
                    return;
                }
                view.busy = false;
                view.provider_label = outcome.provider;
                view.error_note = outcome.error;
                match target_tab {
                    ExploreTab::Discover => {
                        view.discover_items = outcome.items;
                    }
                    ExploreTab::TopCharts => {
                        view.chart_items = outcome.items;
                    }
                    ExploreTab::Updated => {
                        view.updated_items = outcome.items;
                    }
                    ExploreTab::ForYou => {
                        view.for_you_items = outcome.items;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn open_item(&self, item: &CatalogItem, cx: &mut Context<Self>) {
        let needle = item.title.trim().to_lowercase();
        let existing = self
            .store
            .read(cx)
            .entries()
            .iter()
            .find(|e| e.title().trim().to_lowercase() == needle)
            .cloned();

        if let Some(entry) = existing {
            let src = self
                .registry
                .read(cx)
                .resolve_source_or_stub(&entry.source, &entry.origin_label);
            cx.emit(OpenSeries {
                source: src,
                manga: entry.manga,
            });
        } else {
            cx.emit(ExploreSearchTitle(item.title.clone()));
        }
    }

    fn open_lucky(&mut self, cx: &mut Context<Self>) {
        if self.lucky_busy {
            return;
        }
        let candidates = surprise_candidates(self.registry.read(cx), self.store.read(cx));
        if candidates.is_empty() {
            self.error_note = Some(
                "No eligible sources available for Surprise me. Enable a source or adjust NSFW settings."
                    .into(),
            );
            cx.notify();
            return;
        }
        self.lucky_busy = true;
        self.error_note = None;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let result = pick_random_series(candidates).await;
            let _ = weak.update(cx, |this, cx| {
                this.lucky_busy = false;
                match result {
                    Ok(open) => cx.emit(open),
                    Err(err) => this.error_note = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_hero(&mut self, item: &CatalogItem, cx: &mut Context<Self>) -> AnyElement {
        let image = self.covers.get(
            &self.cache,
            Some(CoverSource::RemoteCover),
            item.cover_url.as_deref(),
            |v: &mut DiscoverView| &mut v.covers,
            cx,
        );
        let click_item = item.clone();
        let meta_parts: Vec<String> = [
            Some(item.origin.clone()),
            item.year.map(|y| y.to_string()),
            item.score.map(|s| format!("{s}% score")),
            Some(item.status.clone()),
        ]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_empty())
        .collect();
        let meta_line = meta_parts.join("  ·  ");
        let genres: Vec<String> = item.genres.iter().take(4).cloned().collect();

        div()
            .id("explore-hero")
            .w_full()
            .p(u(24.0))
            .rounded(u(R_LG))
            .border_1()
            .border_color(crate::rgb(CLR_RULE))
            .bg(crate::surface_sheen())
            .shadow(crate::shadow_card())
            .flex()
            .items_center()
            .gap(u(26.0))
            .child(
                div()
                    .id("explore-hero-cover")
                    .flex_none()
                    .rounded(u(10.0))
                    .shadow(crate::shadow_floating())
                    .hover(|s| s.shadow(crate::shadow_card_hover()))
                    .cursor_pointer()
                    .child(cover(image, &item.title, 138.0, 202.0, 0))
                    .on_click(cx.listener({
                        let it = click_item.clone();
                        move |this, _, _, cx| this.open_item(&it, cx)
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
                            .child(crate::eyebrow_pill("FEATURED"))
                            .when(!meta_line.is_empty(), |d| {
                                d.child(div().text_color(crate::rgb(CLR_FAINT)).child("·"))
                                    .child(
                                        div()
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(11.0))
                                            .text_color(crate::rgb(CLR_MUTED))
                                            .child(meta_line.to_uppercase()),
                                    )
                            }),
                    )
                    .child(
                        div()
                            .font_family(crate::fonts::display())
                            .text_size(u(26.0))
                            .font_weight(FontWeight::BOLD)
                            .line_height(relative(1.12))
                            .line_clamp(2)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child(item.title.clone()),
                    )
                    .when(!item.description.is_empty(), |d| {
                        d.child(
                            div()
                                .max_w(u(680.0))
                                .text_size(u(13.5))
                                .line_height(relative(1.55))
                                .line_clamp(3)
                                .text_color(crate::rgb(CLR_BODY))
                                .child(item.description.clone()),
                        )
                    })
                    .when(!genres.is_empty(), |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap(u(6.0))
                                .children(genres.into_iter().map(|g| {
                                    div()
                                        .px(u(8.0))
                                        .py(u(3.0))
                                        .rounded(u(R_XS))
                                        .bg(crate::rgb(CLR_BG))
                                        .border_1()
                                        .border_color(crate::rgb(CLR_RULE))
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.5))
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .child(g)
                                })),
                        )
                    })
                    .child(
                        div().pt(u(4.0)).child(
                            pill("explore-hero-open", "Find & Read", true).on_click(cx.listener(
                                move |this, _, _, cx| this.open_item(&click_item, cx),
                            )),
                        ),
                    ),
            )
            .into_any_element()
    }

    fn render_podium_card(
        &mut self,
        item: &CatalogItem,
        rank: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let image = self.covers.get(
            &self.cache,
            Some(CoverSource::RemoteCover),
            item.cover_url.as_deref(),
            |v: &mut DiscoverView| &mut v.covers,
            cx,
        );
        let click_item = item.clone();
        let sub = match (item.score, item.year) {
            (Some(s), Some(y)) => format!("{s}% · {} · {y}", item.origin),
            (Some(s), None) => format!("{s}% · {}", item.origin),
            (None, Some(y)) => format!("{} · {y}", item.origin),
            (None, None) => item.origin.clone(),
        };

        div()
            .id(("exp-podium", rank))
            .flex_1()
            .min_w_0()
            .p(u(14.0))
            .rounded(u(R_LG))
            .bg(crate::rgb(CLR_SURFACE))
            .cursor_pointer()
            .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
            .flex()
            .items_center()
            .gap(u(14.0))
            .on_click(cx.listener(move |this, _, _, cx| this.open_item(&click_item, cx)))
            .child(
                div()
                    .flex_none()
                    .rounded(u(R_MD))
                    .overflow_hidden()
                    .border_1()
                    .border_color(crate::rgb(CLR_LINE))
                    .child(cover(image, &item.title, 76.0, 112.0, 0)),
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
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(crate::rgb(if rank == 1 {
                                CLR_ACCENT_FG
                            } else {
                                CLR_MUTED
                            }))
                            .child(format!("#{rank:02}")),
                    )
                    .child(
                        div()
                            .text_size(u(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_clamp(2)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child(item.title.clone()),
                    )
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .truncate()
                            .child(sub),
                    ),
            )
            .into_any_element()
    }

    fn render_tile(
        &mut self,
        item: &CatalogItem,
        card_w: f32,
        rank: Option<usize>,
        ns: &'static str,
        idx: usize,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let image = self.covers.get(
            &self.cache,
            Some(CoverSource::RemoteCover),
            item.cover_url.as_deref(),
            |v: &mut DiscoverView| &mut v.covers,
            cx,
        );
        let card_h = card_w * (CARD_COVER_H / TILE_W);
        let click_item = item.clone();
        let meta = match (item.score, item.chapters) {
            (Some(s), Some(ch)) => format!("{s}% · {ch} ch"),
            (Some(s), None) => format!("{s}% · {}", item.origin),
            (None, Some(ch)) => format!("{} · {ch} ch", item.origin),
            (None, None) => item.origin.clone(),
        };

        let poster = div()
            .relative()
            .w(u(card_w))
            .h(u(card_h))
            .rounded(u(10.0))
            .group_hover("exp-card", |s| s.shadow(crate::shadow_card_hover()))
            .child(cover(image, &item.title, card_w, card_h, 0))
            .when_some(rank, |d, r| {
                d.child(
                    div()
                        .absolute()
                        .bottom(u(8.0))
                        .left(u(8.0))
                        .px(u(7.0))
                        .py(u(2.0))
                        .rounded(u(R_XS))
                        .bg(crate::rgba((CLR_BG << 8) | 0xE2))
                        .font_family(crate::fonts::mono())
                        .text_size(u(10.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(crate::rgb(CLR_TEXT))
                        .child(format!("#{r}")),
                )
            });

        div()
            .id((ns, idx))
            .group("exp-card")
            .w(u(card_w))
            .flex_none()
            .flex()
            .flex_col()
            .gap(u(7.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.open_item(&click_item, cx)))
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
                            .line_height(relative(1.28))
                            .line_clamp(2)
                            .text_color(crate::rgb(CLR_TEXT))
                            .group_hover("exp-card", |s| s.text_color(crate::rgb(CLR_ACCENT_FG)))
                            .child(item.title.clone()),
                    )
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .truncate()
                            .child(meta),
                    ),
            )
            .into_any_element()
    }

    fn render_filters_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.filters_open {
            return None;
        }
        let sort_options = [
            SortMode::Trending,
            SortMode::TopRated,
            SortMode::Popular,
            SortMode::Updated,
            SortMode::Newest,
        ];
        let origin_options = [
            OriginFilter::All,
            OriginFilter::MangaJp,
            OriginFilter::ManhwaKr,
            OriginFilter::ManhuaCn,
        ];
        let status_options = [
            StatusFilter::Any,
            StatusFilter::Releasing,
            StatusFilter::Finished,
            StatusFilter::Hiatus,
        ];

        let group = |title: &'static str, body: AnyElement| {
            div()
                .p(u(14.0))
                .rounded(u(R_MD))
                .bg(crate::rgb(CLR_BG))
                .border_1()
                .border_color(crate::rgb(CLR_RULE))
                .flex()
                .flex_col()
                .gap(u(10.0))
                .child(
                    div()
                        .font_family(crate::fonts::mono())
                        .text_size(u(10.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(title),
                )
                .child(body)
        };

        let sort_body = div()
            .flex()
            .flex_wrap()
            .gap(u(6.0))
            .children(sort_options.into_iter().enumerate().map(|(i, s)| {
                chip_button(("exp-sort", i), s.label(), self.sort == s).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.sort = s;
                        cx.notify();
                    },
                ))
            }))
            .into_any_element();

        let origin_body = div()
            .flex()
            .flex_wrap()
            .gap(u(6.0))
            .children(origin_options.into_iter().enumerate().map(|(i, o)| {
                chip_button(("exp-origin", i), o.label(), self.origin == o).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.origin = o;
                        cx.notify();
                    },
                ))
            }))
            .into_any_element();

        let status_body = div()
            .flex()
            .flex_wrap()
            .gap(u(6.0))
            .children(status_options.into_iter().enumerate().map(|(i, st)| {
                chip_button(("exp-status", i), st.label(), self.status == st).on_click(cx.listener(
                    move |this, _, _, cx| {
                        this.status = st;
                        cx.notify();
                    },
                ))
            }))
            .into_any_element();

        let rating_body = div()
            .flex()
            .flex_wrap()
            .gap(u(6.0))
            .child(
                chip_button("exp-rating-sfw", "Safe Only", !self.include_adult).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.include_adult = false;
                        cx.notify();
                    }),
                ),
            )
            .child(
                chip_button("exp-rating-all", "Include 18+", self.include_adult).on_click(
                    cx.listener(|this, _, _, cx| {
                        this.include_adult = true;
                        cx.notify();
                    }),
                ),
            )
            .into_any_element();

        let genre_body = div()
            .flex()
            .flex_wrap()
            .gap(u(6.0))
            .children(ANILIST_GENRES.iter().enumerate().map(|(i, &g)| {
                let active = self.selected_genres.contains(g);
                chip_button(("exp-genre", i), g, active).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if !this.selected_genres.remove(g) {
                            this.selected_genres.insert(g.to_string());
                        }
                        cx.notify();
                    },
                ))
            }))
            .into_any_element();

        let tag_body = div()
            .flex()
            .flex_wrap()
            .gap(u(6.0))
            .children(ANILIST_TAGS.iter().enumerate().map(|(i, &t)| {
                let active = self.selected_tags.contains(t);
                chip_button(("exp-tag", i), t, active).on_click(cx.listener(
                    move |this, _, _, cx| {
                        if !this.selected_tags.remove(t) {
                            this.selected_tags.insert(t.to_string());
                        }
                        cx.notify();
                    },
                ))
            }))
            .into_any_element();

        Some(
            div()
                .id("exp-filters-scrim")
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
                        .id("exp-filters-card")
                        .occlude()
                        .w(u(720.0))
                        .max_w_full()
                        .max_h(relative(0.86))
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
                                                .child("EXPLORE"),
                                        )
                                        .child(
                                            div()
                                                .text_size(u(16.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .child("Explore Filters"),
                                        )
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(11.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("Mapped to AniList GraphQL + MangaDex fallback"),
                                        ),
                                )
                                .child(
                                    chip_button("exp-flt-close", "Done", true).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.filters_open = false;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .id("exp-filters-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(u(12.0))
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .gap(u(12.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(group("SORT ORDER", sort_body)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(group("ORIGIN", origin_body)),
                                        ),
                                )
                                .child(
                                    div()
                                        .w_full()
                                        .flex()
                                        .gap(u(12.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(group("RELEASE STATUS", status_body)),
                                        )
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .child(group("CONTENT RATING", rating_body)),
                                        ),
                                )
                                .child(group("GENRES (ANILIST OFFICIAL)", genre_body))
                                .child(group("THEMES & DEMOGRAPHICS", tag_body)),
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
                                    pill("exp-filter-reset", "Reset All", false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.selected_genres.clear();
                                            this.selected_tags.clear();
                                            this.origin = OriginFilter::All;
                                            this.status = StatusFilter::Any;
                                            this.sort = SortMode::Trending;
                                            this.include_adult = false;
                                            this.filters_open = false;
                                            this.fetch_active_tab(false, cx);
                                        }),
                                    ),
                                )
                                .child(
                                    pill("exp-filter-apply", "Apply Filters", true).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.filters_open = false;
                                            this.fetch_active_tab(false, cx);
                                        }),
                                    ),
                                ),
                        ),
                )
                .with_animation("exp-flt-in", crate::modal_anim(), |d, t| d.pt(u(24.0 + 18.0 * (1.0 - t))).opacity(t))
                .into_any_element(),
        )
    }
}

impl Render for DiscoverView {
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

        let active_items: Vec<CatalogItem> = match self.tab {
            ExploreTab::Discover => self.discover_items.clone(),
            ExploreTab::TopCharts => self.chart_items.clone(),
            ExploreTab::Updated => self.updated_items.clone(),
            ExploreTab::ForYou => {
                let owned: std::collections::HashSet<String> = self
                    .store
                    .read(cx)
                    .library()
                    .into_iter()
                    .map(|e| e.display_title().trim().to_lowercase())
                    .collect();
                self.for_you_items
                    .iter()
                    .filter(|item| !owned.contains(&item.title.trim().to_lowercase()))
                    .cloned()
                    .collect()
            }
        };

        let filter_count = self.active_filter_count();
        let subtitle: SharedString = if self.busy && active_items.is_empty() {
            format!("Loading curated catalog from {}…", self.provider_label).into()
        } else if let Some(err) = &self.error_note {
            format!("{} · {err}", self.provider_label).into()
        } else if filter_count > 0 {
            format!(
                "{} titles · {} · {filter_count} filter{} active",
                active_items.len(),
                self.provider_label,
                if filter_count == 1 { "" } else { "s" }
            )
            .into()
        } else {
            format!("{} titles · Powered by {}", active_items.len(), self.provider_label).into()
        };

        let filter_btn_label = if filter_count > 0 {
            format!("Filters · {filter_count}")
        } else {
            "Filters".to_string()
        };
        let trailing = vec![
            div()
                .w(u(240.0))
                .child(self.search.clone())
                .into_any_element(),
            chip_button("explore-filters-open", filter_btn_label, filter_count > 0)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.filters_open = true;
                    cx.notify();
                }))
                .into_any_element(),
            chip_button(
                "explore-lucky",
                if self.lucky_busy { "Picking…" } else { "Surprise me" },
                self.lucky_busy,
            )
            .when(self.lucky_busy, |d| d.opacity(0.65))
            .when(!self.lucky_busy, |d| {
                d.on_click(cx.listener(|this, _, _, cx| this.open_lucky(cx)))
            })
            .into_any_element(),
            chip_button(
                "explore-refresh",
                if self.busy { "Loading…" } else { "Refresh" },
                false,
            )
            .on_click(cx.listener(|this, _, _, cx| this.fetch_active_tab(true, cx)))
            .into_any_element(),
        ];

        let active_tab_ix = match self.tab {
            ExploreTab::Discover => 0,
            ExploreTab::TopCharts => 1,
            ExploreTab::Updated => 2,
            ExploreTab::ForYou => 3,
        };
        self.tab_ctrl.pick(active_tab_ix);

        let mode_bar = div()
            .w_full()
            .pb(u(4.0))
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(u(12.0))
            .child(self.tab_ctrl.render(
                "explore-tab-pill",
                cx.listener(|this, &ix, _, cx| {
                    let target = match ix {
                        1 => ExploreTab::TopCharts,
                        2 => ExploreTab::Updated,
                        3 => ExploreTab::ForYou,
                        _ => ExploreTab::Discover,
                    };
                    this.tab = target;
                    this.tab_ctrl.pick(ix);
                    let empty = match target {
                        ExploreTab::Discover => this.discover_items.is_empty(),
                        ExploreTab::TopCharts => this.chart_items.is_empty(),
                        ExploreTab::Updated => this.updated_items.is_empty(),
                        ExploreTab::ForYou => this.for_you_items.is_empty(),
                    };
                    if empty {
                        this.fetch_active_tab(false, cx);
                    } else {
                        cx.notify();
                    }
                }),
            ))
            .when(filter_count > 0, |d| {
                d.child(
                    chip_button("exp-quick-clear", "Clear filters", false).on_click(
                            cx.listener(|this, _, _, cx| {
                                this.selected_genres.clear();
                                this.selected_tags.clear();
                                this.origin = OriginFilter::All;
                                this.status = StatusFilter::Any;
                                this.sort = SortMode::Trending;
                                this.include_adult = false;
                                this.fetch_active_tab(false, cx);
                            }),
                        ),
                )
            });

        let content: AnyElement = match self.tab {
            ExploreTab::Discover => {
                if active_items.is_empty() {
                    let msg = if self.busy {
                        "Fetching curated titles from AniList…"
                    } else {
                        "No titles matched your filters. Adjust filters or clear search."
                    };
                    div()
                        .p(u(32.0))
                        .rounded(u(R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .text_size(u(14.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(msg)
                        .into_any_element()
                } else {
                    let hero = self.render_hero(&active_items[0], cx);
                    let rest = &active_items[1..];
                    let rows: Vec<AnyElement> = rest
                        .chunks(columns)
                        .enumerate()
                        .map(|(r_idx, chunk)| {
                            let row_els: Vec<AnyElement> = chunk
                                .iter()
                                .enumerate()
                                .map(|(c_idx, item)| {
                                    self.render_tile(
                                        item,
                                        card_w,
                                        None,
                                        "exp-disc",
                                        r_idx * columns + c_idx,
                                        cx,
                                    )
                                })
                                .collect();
                            div()
                                .w_full()
                                .flex()
                                .gap(u(gap))
                                .children(row_els)
                                .into_any_element()
                        })
                        .collect();

                    div()
                        .flex()
                        .flex_col()
                        .gap(u(24.0))
                        .child(hero)
                        .when(!rows.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(u(12.0))
                                    .child(explore_section_bar(
                                        match self.sort {
                                            SortMode::Trending => "TRENDING NOW",
                                            SortMode::TopRated => "TOP RATED",
                                            SortMode::Popular => "MOST POPULAR",
                                            SortMode::Updated => "RECENTLY UPDATED",
                                            SortMode::Newest => "NEW RELEASES",
                                        },
                                        Some(rest.len()),
                                    ))
                                    .child(div().flex().flex_col().gap(u(20.0)).children(rows)),
                            )
                        })
                        .into_any_element()
                }
            }
            ExploreTab::TopCharts => {
                if active_items.is_empty() {
                    let msg = if self.busy {
                        "Loading Top Charts from AniList…"
                    } else {
                        "No chart titles matched your current filters."
                    };
                    div()
                        .p(u(32.0))
                        .rounded(u(R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .text_size(u(14.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(msg)
                        .into_any_element()
                } else {
                    let podium_n = active_items.len().min(3);
                    let podium_els: Vec<AnyElement> = active_items[..podium_n]
                        .iter()
                        .enumerate()
                        .map(|(i, it)| self.render_podium_card(it, i + 1, cx))
                        .collect();
                    let rest = &active_items[podium_n..];
                    let rows: Vec<AnyElement> = rest
                        .chunks(columns)
                        .enumerate()
                        .map(|(r_idx, chunk)| {
                            let row_els: Vec<AnyElement> = chunk
                                .iter()
                                .enumerate()
                                .map(|(c_idx, item)| {
                                    let idx = r_idx * columns + c_idx;
                                    self.render_tile(
                                        item,
                                        card_w,
                                        Some(idx + podium_n + 1),
                                        "exp-chart",
                                        idx,
                                        cx,
                                    )
                                })
                                .collect();
                            div()
                                .w_full()
                                .flex()
                                .gap(u(gap))
                                .children(row_els)
                                .into_any_element()
                        })
                        .collect();
                    div()
                        .flex()
                        .flex_col()
                        .gap(u(24.0))
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap(u(12.0))
                                .child(explore_section_bar("TOP THREE", Some(podium_n)))
                                .child(div().w_full().flex().gap(u(14.0)).children(podium_els)),
                        )
                        .when(!rows.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(u(12.0))
                                    .child(explore_section_bar("RANKED INDEX", Some(rest.len())))
                                    .child(div().flex().flex_col().gap(u(20.0)).children(rows)),
                            )
                        })
                        .into_any_element()
                }
            }
            ExploreTab::Updated | ExploreTab::ForYou => {
                if active_items.is_empty() {
                    let msg = if self.busy {
                        if self.tab == ExploreTab::ForYou {
                            "Loading personalized recommendations…"
                        } else {
                            "Loading recently updated manga…"
                        }
                    } else if self.tab == ExploreTab::ForYou {
                        "No new recommendations matched your library genres."
                    } else {
                        "No recently updated titles matched your current filters."
                    };
                    div()
                        .p(u(32.0))
                        .rounded(u(R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .text_size(u(14.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(msg)
                        .into_any_element()
                } else {
                    let rows: Vec<AnyElement> = active_items
                        .chunks(columns)
                        .enumerate()
                        .map(|(r_idx, chunk)| {
                            let row_els: Vec<AnyElement> = chunk
                                .iter()
                                .enumerate()
                                .map(|(c_idx, item)| {
                                    self.render_tile(
                                        item,
                                        card_w,
                                        None,
                                        "exp-upd",
                                        r_idx * columns + c_idx,
                                        cx,
                                    )
                                })
                                .collect();
                            div()
                                .w_full()
                                .flex()
                                .gap(u(gap))
                                .children(row_els)
                                .into_any_element()
                        })
                        .collect();
                    div()
                        .flex()
                        .flex_col()
                        .gap(u(12.0))
                        .child(explore_section_bar("RECENTLY UPDATED", Some(active_items.len())))
                        .child(div().flex().flex_col().gap(u(20.0)).children(rows))
                        .into_any_element()
                }
            }
        };

        let modal = self.render_filters_modal(cx);
        div()
            .relative()
            .size_full()
            .child(
                crate::fixed_frame()
                    .child(crate::screen_banner("Explore", subtitle, trailing))
                    .child(mode_bar)
                    .child(
                        div()
                            .id("explore-scroll")
                            .track_scroll(&self.page_scroll)
                            .flex_1()
                            .min_h_0()
                            .overflow_y_scroll()
                            .pb(u(crate::PAGE_BOTTOM))
                            .child(content),
                    ),
            )
            .children(modal)
    }
}

fn explore_section_bar(label: &'static str, count: Option<usize>) -> impl IntoElement {
    div()
        .w_full()
        .flex()
        .items_center()
        .gap(u(10.0))
        .child(
            div()
                .font_family(crate::fonts::mono())
                .text_size(u(11.5))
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

fn strip_html(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut in_tag = false;
    for ch in raw.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    out.replace("&quot;", "\"")
        .replace("&amp;", "&")
        .replace("&#39;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[derive(Clone, Serialize, Deserialize)]
struct CachedCatalog {
    saved_at: u64,
    provider: String,
    items: Vec<CatalogItem>,
}

impl CachedCatalog {
    fn provider_static(&self) -> &'static str {
        if self.provider.starts_with("MangaDex") {
            "MangaDex (fallback)"
        } else {
            "AniList"
        }
    }
}

fn http_agent() -> &'static ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        ureq::Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(8)))
            .timeout_connect(Some(Duration::from_secs(4)))
            .build()
            .new_agent()
    })
}

fn mem_cache() -> &'static Mutex<HashMap<String, CachedCatalog>> {
    static CACHE: OnceLock<Mutex<HashMap<String, CachedCatalog>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn cache_key(q: &FetchQuery) -> String {
    let raw = serde_json::to_vec(q).unwrap_or_default();
    blake3::hash(&raw).to_hex()[..24].to_string()
}

fn cache_file_path(key: &str) -> PathBuf {
    std::env::temp_dir()
        .join("kuroha-explore-cache-v2")
        .join(format!("{key}.json"))
}

fn lookup_cache(q: &FetchQuery) -> Option<(CachedCatalog, bool)> {
    let key = cache_key(q);
    let now = now_secs();
    if let Ok(guard) = mem_cache().lock() {
        if let Some(entry) = guard.get(&key) {
            let age = now.saturating_sub(entry.saved_at);
            if age <= CACHE_STALE_SECS && !entry.items.is_empty() {
                return Some((entry.clone(), age <= CACHE_FRESH_SECS));
            }
        }
    }
    let path = cache_file_path(&key);
    let text = std::fs::read_to_string(&path).ok()?;
    let entry: CachedCatalog = serde_json::from_str(&text).ok()?;
    let age = now.saturating_sub(entry.saved_at);
    if age > CACHE_STALE_SECS || entry.items.is_empty() {
        return None;
    }
    if let Ok(mut guard) = mem_cache().lock() {
        guard.insert(key, entry.clone());
    }
    Some((entry, age <= CACHE_FRESH_SECS))
}

fn store_cache(q: &FetchQuery, provider: &str, items: &[CatalogItem]) {
    if items.is_empty() {
        return;
    }
    let key = cache_key(q);
    let entry = CachedCatalog {
        saved_at: now_secs(),
        provider: provider.to_string(),
        items: items.to_vec(),
    };
    if let Ok(mut guard) = mem_cache().lock() {
        guard.insert(key.clone(), entry.clone());
    }
    let path = cache_file_path(&key);
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if let Ok(bytes) = serde_json::to_vec(&entry) {
        let _ = std::fs::write(&path, bytes);
    }
}

fn fetch_catalog_sync(q: &FetchQuery) -> FetchOutcome {
    match fetch_anilist(q) {
        Ok(items) => {
            store_cache(q, "AniList", &items);
            FetchOutcome {
                items,
                provider: "AniList",
                error: None,
            }
        }
        Err(_anilist_err) => match fetch_mangadex(q) {
            Ok(items) => {
                store_cache(q, "MangaDex (fallback)", &items);
                FetchOutcome {
                    items,
                    provider: "MangaDex (fallback)",
                    error: None,
                }
            }
            Err(md_err) => FetchOutcome {
                items: Vec::new(),
                provider: "AniList",
                error: Some(format!("Offline or API unavailable ({md_err})")),
            },
        },
    }
}

fn fetch_anilist(q: &FetchQuery) -> Result<Vec<CatalogItem>, String> {
    let gql = r#"
query ($page: Int, $perPage: Int, $sort: [MediaSort], $search: String, $genres: [String], $tags: [String], $country: CountryCode, $status: MediaStatus, $isAdult: Boolean) {
  Page(page: $page, perPage: $perPage) {
    media(type: MANGA, sort: $sort, search: $search, genre_in: $genres, tag_in: $tags, countryOfOrigin: $country, status: $status, isAdult: $isAdult) {
      id
      title { english romaji native }
      coverImage { large }
      description(asHtml: false)
      genres
      averageScore
      status
      countryOfOrigin
      chapters
      startDate { year }
    }
  }
}
"#;

    let mut vars = serde_json::Map::new();
    vars.insert("page".into(), json!(1));
    vars.insert("perPage".into(), json!(q.per_page));
    vars.insert("sort".into(), json!([q.sort.anilist_sort()]));
    if !q.search.is_empty() {
        vars.insert("search".into(), json!(q.search));
    }
    if !q.genres.is_empty() {
        vars.insert("genres".into(), json!(q.genres));
    }
    if !q.tags.is_empty() {
        vars.insert("tags".into(), json!(q.tags));
    }
    if let Some(code) = q.origin.anilist_code() {
        vars.insert("country".into(), json!(code));
    }
    if let Some(st) = q.status.anilist_code() {
        vars.insert("status".into(), json!(st));
    }
    if !q.include_adult {
        vars.insert("isAdult".into(), json!(false));
    }

    let body = json!({
        "query": gql,
        "variables": Value::Object(vars),
    });

    let mut resp = http_agent()
        .post(ANILIST_GQL)
        .header("User-Agent", "KurohaDesktop/1.0")
        .header("Accept", "application/json")
        .header("Content-Type", "application/json")
        .send(body.to_string())
        .map_err(|e| e.to_string())?;

    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let val: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;

    let list = val["data"]["Page"]["media"]
        .as_array()
        .ok_or_else(|| "AniList returned unexpected payload".to_string())?;

    let mut out = Vec::with_capacity(list.len());
    for m in list {
        let title = m["title"]["english"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| m["title"]["romaji"].as_str())
            .or_else(|| m["title"]["native"].as_str())
            .unwrap_or("Untitled")
            .trim()
            .to_string();
        let cover_url = m["coverImage"]["large"]
            .as_str()
            .map(str::to_string);
        let description = strip_html(m["description"].as_str().unwrap_or_default());
        let genres = m["genres"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let score = m["averageScore"].as_u64().map(|n| n as u32);
        let status = match m["status"].as_str().unwrap_or("") {
            "RELEASING" => "Releasing",
            "FINISHED" => "Finished",
            "HIATUS" => "Hiatus",
            "CANCELLED" => "Cancelled",
            "NOT_YET_RELEASED" => "Upcoming",
            _ => "Manga",
        }
        .to_string();
        let origin = match m["countryOfOrigin"].as_str().unwrap_or("") {
            "KR" => "Manhwa",
            "CN" | "TW" => "Manhua",
            "JP" => "Manga",
            _ => "Manga",
        }
        .to_string();
        let year = m["startDate"]["year"].as_i64();
        let chapters = m["chapters"].as_i64();

        out.push(CatalogItem {
            id: m["id"].as_i64().map_or_else(|| title.clone(), |n| n.to_string()),
            title,
            cover_url,
            description,
            genres,
            score,
            status,
            origin,
            year,
            chapters,
        });
    }
    Ok(out)
}

fn fetch_mangadex(q: &FetchQuery) -> Result<Vec<CatalogItem>, String> {
    let limit_str = q.per_page.to_string();
    let mut req = http_agent()
        .get(MANGADEX_API)
        .header("User-Agent", "KurohaDesktop/1.0")
        .query("limit", &limit_str)
        .query("includes[]", "cover_art")
        .query("contentRating[]", "safe")
        .query("contentRating[]", "suggestive");

    if q.include_adult {
        req = req
            .query("contentRating[]", "erotica")
            .query("contentRating[]", "pornographic");
    }
    if !q.search.is_empty() {
        req = req.query("title", &q.search);
    }
    if let Some(lang) = q.origin.mangadex_lang() {
        req = req.query("originalLanguage[]", lang);
    }
    if let Some(st) = q.status.mangadex_code() {
        req = req.query("status[]", st);
    }
    req = match q.sort {
        SortMode::TopRated => req.query("order[rating]", "desc"),
        SortMode::Updated => req.query("order[latestUploadedChapter]", "desc"),
        SortMode::Newest => req.query("order[createdAt]", "desc"),
        SortMode::Trending | SortMode::Popular => req.query("order[followedCount]", "desc"),
    };

    let mut resp = req.call().map_err(|e| e.to_string())?;
    let text = resp
        .body_mut()
        .read_to_string()
        .map_err(|e| e.to_string())?;
    let val: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;

    let list = val["data"]
        .as_array()
        .ok_or_else(|| "MangaDex returned unexpected payload".to_string())?;

    let mut out = Vec::with_capacity(list.len());
    for m in list {
        let id = m["id"].as_str().unwrap_or_default().to_string();
        let attrs = &m["attributes"];
        let title_obj = &attrs["title"];
        let title = title_obj["en"]
            .as_str()
            .or_else(|| title_obj.as_object().and_then(|o| o.values().next()).and_then(|v| v.as_str()))
            .unwrap_or("Untitled")
            .trim()
            .to_string();

        let cover_file = m["relationships"].as_array().and_then(|rels| {
            rels.iter().find_map(|r| {
                if r["type"].as_str() == Some("cover_art") {
                    r["attributes"]["fileName"].as_str().map(str::to_string)
                } else {
                    None
                }
            })
        });
        let cover_url = cover_file
            .map(|file| format!("https://uploads.mangadex.org/covers/{id}/{file}.512.jpg"));

        let description = attrs["description"]["en"]
            .as_str()
            .map(strip_html)
            .unwrap_or_default();

        let genres: Vec<String> = attrs["tags"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|t| t["attributes"]["name"]["en"].as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();

        if !q.genres.is_empty() || !q.tags.is_empty() {
            let lower_tags: Vec<String> = genres.iter().map(|g| g.to_lowercase()).collect();
            let all_ok = q
                .genres
                .iter()
                .chain(q.tags.iter())
                .all(|req_g| lower_tags.iter().any(|t| t.contains(&req_g.to_lowercase())));
            if !all_ok {
                continue;
            }
        }

        let origin = match attrs["originalLanguage"].as_str().unwrap_or("") {
            "ko" => "Manhwa",
            "zh" | "zh-hk" => "Manhua",
            _ => "Manga",
        }
        .to_string();
        let status = match attrs["status"].as_str().unwrap_or("") {
            "ongoing" => "Releasing",
            "completed" => "Finished",
            "hiatus" => "Hiatus",
            "cancelled" => "Cancelled",
            _ => "Manga",
        }
        .to_string();
        let year = attrs["year"].as_i64();

        out.push(CatalogItem {
            id,
            title,
            cover_url,
            description,
            genres,
            score: None,
            status,
            origin,
            year,
            chapters: None,
        });
    }
    Ok(out)
}

pub(crate) fn rand_u64() -> u64 {
    let mut buf = [0u8; 8];
    if getrandom::fill(&mut buf).is_ok() {
        u64::from_le_bytes(buf)
    } else {
        crate::store::epoch_ms().unsigned_abs()
    }
}

pub(crate) fn is_source_nsfw(
    registry: &ExtensionRegistry,
    store: &LibraryStore,
    source_id: &str,
) -> bool {
    if store.prefs().nsfw_sources.iter().any(|id| id == source_id) {
        return true;
    }
    if let Some(index) = &registry.index {
        return index
            .iter()
            .any(|ext| ext.nsfw && ext.origin_ids.iter().any(|id| id == source_id));
    }
    false
}

pub(crate) fn surprise_candidates(
    registry: &ExtensionRegistry,
    store: &LibraryStore,
) -> Vec<crate::SourceHandle> {
    let allow_nsfw = store.prefs().surprise_nsfw && !store.prefs().nsfw.all;
    registry
        .browsable(store)
        .into_iter()
        .filter(|s| allow_nsfw || !is_source_nsfw(registry, store, &s.id))
        .filter_map(|s| registry.source(&s.id))
        .collect()
}

pub(crate) async fn pick_random_series(
    mut candidates: Vec<crate::SourceHandle>,
) -> Result<OpenSeries, String> {
    if candidates.is_empty() {
        return Err("No eligible sources available for Surprise me.".into());
    }
    // Fisher-Yates shuffle for unbiased random source selection.
    for i in (1..candidates.len()).rev() {
        let j = (rand_u64() as usize) % (i + 1);
        candidates.swap(i, j);
    }

    let mut last_err = String::new();
    for source in candidates.into_iter().take(4) {
        let initial_page = ((rand_u64() % 2) + 1) as u32;
        let pages_to_try = if initial_page == 2 { [2, 1] } else { [1, 2] };
        for page in pages_to_try {
            match source
                .host
                .call(
                    "popular",
                    serde_json::json!({ "source": source.id, "page": page }),
                )
                .await
            {
                Ok(payload) => {
                    let mangas: Vec<serde_json::Value> = payload["mangas"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .filter(|m| {
                            m["url"].as_str().is_some_and(|u| !u.is_empty())
                                && m["title"].as_str().is_some_and(|t| !t.is_empty())
                        })
                        .cloned()
                        .collect();
                    if !mangas.is_empty() {
                        let pick = (rand_u64() as usize) % mangas.len();
                        return Ok(OpenSeries {
                            source,
                            manga: mangas[pick].clone(),
                        });
                    }
                }
                Err(err) => {
                    last_err = format!("{}: {err}", source.name);
                    if page == 1 {
                        break;
                    }
                }
            }
        }
    }

    if last_err.is_empty() {
        Err("Could not pick a random series from your sources right now.".into())
    } else {
        Err(format!("Surprise me failed ({last_err}). Try again."))
    }
}
