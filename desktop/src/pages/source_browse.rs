//! SourceHandle catalogue browser with infinite-scroll grid, filter drawer, and search.

use crate::catalog::chip_button;
use crate::covers::{CARD_COVER_H, CoverSource, CoverStore, TILE_W, cover};
use crate::controls::{InputField, InputSignal, SegmentControl};
use crate::filters::{self, Path};
use crate::images::TextureCache;
use crate::registry::ExtensionRegistry;
use crate::services::novel_addon::{self, NovelItem, NovelPluginInfo};
use crate::store::{LibraryStore, NOVEL_SOURCE_PREFIX};
use crate::{
    CLR_ACCENT, CLR_ACCENT_FG, CLR_BG, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_RULE, CLR_SURFACE,
    CLR_TEXT, ON_ACCENT, R_LG, R_MD, R_SM, SourceHandle, pill, u,
};
use gpui::{
    AnimationExt as _,
    AnyElement, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, px, uniform_list,
};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::ops::Range;

const GRID_GAP: f32 = 18.0;

pub struct OpenSeries {
    pub source: SourceHandle,
    pub manga: Value,
}

pub struct OpenNovel {
    pub plugin_id: String,
    pub plugin_name: String,
    pub novel_path: String,
    pub title: String,
    pub cover: String,
}

#[derive(Clone, Copy, PartialEq)]
enum FeedKind {
    Popular,
    Latest,
    Search,
}

#[derive(Default)]
struct FilterPanelState {
    items: Vec<Value>,
    defaults: Vec<Value>,
    text_fields: HashMap<Path, Entity<InputField>>,
    drawer_open: bool,
}

pub struct BrowseView {
    registry: Entity<ExtensionRegistry>,
    store: Entity<LibraryStore>,
    cache: Entity<TextureCache>,
    pub search: Entity<InputField>,
    media_ctrl: SegmentControl,
    media_novels: bool,
    mode_tabs: SegmentControl,
    tab_modes: Vec<FeedKind>,
    active_source: Option<SourceHandle>,
    active_mode: FeedKind,
    query: String,
    entries: Vec<Value>,
    paired_novel: Option<NovelPluginInfo>,
    active_novel_plugin: Option<NovelPluginInfo>,
    novel_entries: Vec<NovelItem>,
    novel_page: u32,
    novel_has_more: bool,
    novel_busy: bool,
    novel_err: String,
    novel_epoch: u64,
    covers: CoverStore,
    loaded_page: u32,
    has_more: bool,
    busy: bool,
    errored: bool,
    epoch: u64,
    status_msg: SharedString,
    tile_w: f32,
    filter_state: FilterPanelState,
    _subs: Vec<Subscription>,
}

impl EventEmitter<OpenSeries> for BrowseView {}
impl EventEmitter<OpenNovel> for BrowseView {}

impl BrowseView {
    pub fn new(
        registry: Entity<ExtensionRegistry>,
        store: Entity<LibraryStore>,
        cache: Entity<TextureCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputField::new("Search this source…", cx));
        let media_ctrl = SegmentControl::new(&["Manga", "Novels"], 0);
        let mode_tabs = SegmentControl::new(&["Popular", "Latest"], 0);
        let subs = vec![
            cx.subscribe(&search, |this, input, _: &InputSignal, cx| {
                this.query = input.read(cx).text.trim().to_string();
                if this.media_novels {
                    this.fetch_novel_feed(true, cx);
                } else {
                    let next_mode = if this.query.is_empty() {
                        FeedKind::Popular
                    } else {
                        FeedKind::Search
                    };
                    this.switch_feed(next_mode, cx);
                }
            }),
            cx.observe(&registry, |this, _, cx| this.reconcile_source(cx)),
            cx.observe(&store, |this, _, cx| this.reconcile_source(cx)),
        ];

        Self {
            registry,
            store,
            cache,
            search,
            media_ctrl,
            media_novels: false,
            mode_tabs,
            tab_modes: vec![FeedKind::Popular, FeedKind::Latest],
            active_source: None,
            active_mode: FeedKind::Popular,
            query: String::new(),
            entries: Vec::new(),
            paired_novel: None,
            active_novel_plugin: None,
            novel_entries: Vec::new(),
            novel_page: 0,
            novel_has_more: true,
            novel_busy: false,
            novel_err: String::new(),
            novel_epoch: 0,
            covers: CoverStore::default(),
            loaded_page: 0,
            has_more: false,
            busy: false,
            errored: false,
            epoch: 0,
            status_msg: "".into(),
            tile_w: TILE_W,
            filter_state: FilterPanelState::default(),
            _subs: subs,
        }
    }

    pub fn active_novel_id(&self) -> Option<&str> {
        if self.media_novels && self.paired_novel.is_none() {
            self.active_novel_plugin.as_ref().map(|p| p.id.as_str())
        } else {
            None
        }
    }

    pub fn select_paired(
        &mut self,
        id: &str,
        paired_novel: Option<NovelPluginInfo>,
        cx: &mut Context<Self>,
    ) {
        self.media_novels = false;
        self.media_ctrl.pick(0);
        self.paired_novel = paired_novel;
        self.active_novel_plugin = None;
        self.active_source = self.registry.read(cx).source(id);
        self.fetch_filters(cx);
        let mode = if self.active_mode == FeedKind::Search && self.query.is_empty() {
            FeedKind::Popular
        } else {
            self.active_mode
        };
        self.switch_feed(mode, cx);
    }

    pub fn open_novel_source(
        &mut self,
        plugin: NovelPluginInfo,
        paired_manga_id: Option<String>,
        cx: &mut Context<Self>,
    ) {
        self.media_novels = true;
        self.media_ctrl.pick(1);
        if let Some(mid) = paired_manga_id {
            self.active_source = self.registry.read(cx).source(&mid);
            self.paired_novel = Some(plugin.clone());
        } else {
            self.paired_novel = None;
        }
        self.active_novel_plugin = Some(plugin);
        self.query.clear();
        self.search.update(cx, |s, cx| {
            s.text.clear();
            cx.notify();
        });
        self.fetch_novel_feed(true, cx);
    }

    fn fetch_novel_feed(&mut self, reset: bool, cx: &mut Context<Self>) {
        let Some(plugin) = self.active_novel_plugin.clone() else {
            return;
        };
        if reset {
            self.novel_epoch = self.novel_epoch.wrapping_add(1);
            self.novel_entries.clear();
            self.novel_page = 0;
            self.novel_has_more = true;
            self.novel_busy = false;
            self.novel_err.clear();
            self.covers.reset();
        }
        if self.novel_busy || (!reset && !self.novel_has_more) {
            return;
        }
        let next_page = self.novel_page + 1;
        let epoch = self.novel_epoch;
        let pid = plugin.id.clone();
        let query = self.query.clone();
        self.novel_busy = true;
        cx.notify();

        cx.spawn(async move |weak, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    if query.is_empty() {
                        novel_addon::get_popular(&pid, next_page)
                    } else {
                        novel_addon::search(&pid, &query, next_page)
                    }
                })
                .await;
            let _ = weak.update(cx, |this, cx| {
                if this.novel_epoch != epoch {
                    return;
                }
                this.novel_busy = false;
                match res {
                    Ok(items) => {
                        this.novel_page = next_page;
                        this.novel_has_more = !items.is_empty();
                        this.novel_entries.extend(items);
                        this.novel_err.clear();
                    }
                    Err(e) => {
                        this.novel_err = e;
                        this.novel_has_more = false;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_novel_card(&mut self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let item = self.novel_entries[index].clone();
        let plugin = self.active_novel_plugin.clone();
        let pid = plugin.as_ref().map(|p| p.id.clone()).unwrap_or_default();
        let pname = plugin.as_ref().map(|p| p.name.clone()).unwrap_or_default();
        let source_key = format!("{NOVEL_SOURCE_PREFIX}{pid}");
        let in_library = self
            .store
            .read(cx)
            .get(&source_key, &item.path)
            .is_some_and(|e| e.pinned);
        let thumb = (!item.cover.is_empty()).then_some(item.cover.as_str());
        let img = self.covers.get(
            &self.cache,
            Some(CoverSource::RemoteCover),
            thumb,
            |b: &mut BrowseView| &mut b.covers,
            cx,
        );
        let h = self.tile_w * CARD_COVER_H / TILE_W;
        let click_title = item.name.clone();
        let click_path = item.path.clone();
        let click_cover = item.cover.clone();

        div()
            .id(("novel-browse-card", index))
            .group("browse-card")
            .w(u(self.tile_w))
            .flex_none()
            .flex()
            .flex_col()
            .gap(u(7.0))
            .cursor_pointer()
            .on_click(cx.listener(move |_, _, _, cx| {
                if !pid.is_empty() {
                    cx.emit(OpenNovel {
                        plugin_id: pid.clone(),
                        plugin_name: pname.clone(),
                        novel_path: click_path.clone(),
                        title: click_title.clone(),
                        cover: click_cover.clone(),
                    });
                }
            }))
            .child(
                div()
                    .relative()
                    .w(u(self.tile_w))
                    .h(u(h))
                    .rounded(u(10.0))
                    .group_hover("browse-card", |s| s.shadow(crate::shadow_card_hover()))
                    .child(cover(img, &item.name, self.tile_w, h, 0))
                    .when(in_library, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(u(8.0))
                                .left(u(8.0))
                                .px(u(7.0))
                                .py(u(3.0))
                                .rounded(u(crate::R_XS))
                                .bg(crate::rgba((CLR_BG << 8) | 0xDE))
                                .border_1()
                                .border_color(crate::rgb(CLR_ACCENT))
                                .font_family(crate::fonts::mono())
                                .text_size(u(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                .child("SAVED"),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(u(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .line_clamp(2)
                    .text_color(crate::rgb(CLR_TEXT))
                    .group_hover("browse-card", |s| s.text_color(crate::rgb(crate::CLR_ACCENT_FG)))
                    .child(item.name),
            )
    }

    fn reconcile_source(&mut self, cx: &mut Context<Self>) {
        let reg = self.registry.read(cx);
        let available = reg.browsable(self.store.read(cx));
        let removed = self
            .active_source
            .as_ref()
            .is_some_and(|s| !available.iter().any(|info| info.id == s.id));

        if removed || self.active_source.is_none() {
            let demo_name = std::env::var("KUROHA_DEMO_SOURCE").ok();
            let chosen = available
                .iter()
                .find(|s| demo_name.as_deref() == Some(s.name.as_str()))
                .or_else(|| available.iter().find(|s| s.lang == "en"))
                .or_else(|| available.first())
                .and_then(|s| reg.source(&s.id));

            if demo_name.is_some()
                && chosen
                    .as_ref()
                    .is_some_and(|s| Some(s.name.as_str()) != demo_name.as_deref())
                && !reg.ready
            {
                return;
            }

            if chosen.is_some() || removed {
                self.active_source = chosen;
                self.fetch_filters(cx);
                self.switch_feed(FeedKind::Popular, cx);
            }
        }
        cx.notify();
    }

    pub fn source_id(&self) -> Option<&str> {
        self.active_source.as_ref().map(|s| s.id.as_str())
    }

    pub fn select(&mut self, id: &str, cx: &mut Context<Self>) {
        self.media_novels = false;
        self.media_ctrl.pick(0);
        self.active_source = self.registry.read(cx).source(id);
        self.fetch_filters(cx);
        let mode = if self.active_mode == FeedKind::Search && self.query.is_empty() {
            FeedKind::Popular
        } else {
            self.active_mode
        };
        self.switch_feed(mode, cx);
    }

    fn fetch_filters(&mut self, cx: &mut Context<Self>) {
        self.filter_state = FilterPanelState::default();
        let Some(source) = self.active_source.clone() else {
            return;
        };

        cx.spawn(async move |this, cx| {
            let reply = source.call(cx, "filters", json!({})).await;
            let _ = this.update(cx, |this, cx| {
                if this.active_source.as_ref().map(|s| &s.id) != Some(&source.id) {
                    return;
                }
                match reply {
                    Ok(Value::Array(items)) => {
                        this.filter_state.text_fields = filters::collect_text_inputs(&items, cx);
                        this.filter_state.defaults = items.clone();
                        this.filter_state.items = items;
                    }
                    Ok(_) => {}
                    Err(err) => eprintln!("filters for {}: {err}", source.name),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(crate) fn apply_ext_filter(&mut self, path: Path, value: usize, cx: &mut Context<Self>) {
        if let Some(node) = filters::get_mut(&mut self.filter_state.items, path) {
            node["state"] = filters::cycle_filter_tri(node, value);
            cx.notify();
        }
    }

    fn commit_filter_inputs(&mut self, cx: &mut Context<Self>) {
        for (path, input) in &self.filter_state.text_fields {
            let val = input.read(cx).text.clone();
            if let Some(node) = filters::get_mut(&mut self.filter_state.items, *path) {
                node["state"] = json!(val);
            }
        }
    }

    fn filter_chapters(&mut self, cx: &mut Context<Self>) {
        self.filter_state.drawer_open = false;
        self.switch_feed(FeedKind::Search, cx);
    }

    fn clear_filter_panel(&mut self, cx: &mut Context<Self>) {
        self.filter_state.items = self.filter_state.defaults.clone();
        self.filter_state.text_fields = filters::collect_text_inputs(&self.filter_state.items, cx);
        cx.notify();
    }

    fn switch_feed(&mut self, mode: FeedKind, cx: &mut Context<Self>) {
        if mode == FeedKind::Search {
            self.commit_filter_inputs(cx);
        }
        self.active_mode = mode;
        self.epoch = self.epoch.wrapping_add(1);
        self.covers.reset();
        self.entries.clear();
        self.loaded_page = 0;
        self.has_more = false;
        self.busy = false;
        self.errored = false;
        self.fetch_next_page(cx);
    }

    fn fetch_next_page(&mut self, cx: &mut Context<Self>) {
        let Some(source) = self.active_source.clone() else {
            return;
        };
        if self.busy || self.errored || (self.loaded_page > 0 && !self.has_more) {
            return;
        }
        self.busy = true;
        self.status_msg = "loading…".into();
        cx.notify();

        let next_page = self.loaded_page + 1;
        let epoch = self.epoch;
        let (method, args) = match self.active_mode {
            FeedKind::Popular => ("popular", json!({ "page": next_page })),
            FeedKind::Latest => ("latest", json!({ "page": next_page })),
            FeedKind::Search if self.filter_state.items.is_empty() => {
                ("search", json!({ "page": next_page, "query": self.query }))
            }
            FeedKind::Search => (
                "search",
                json!({
                    "page": next_page,
                    "query": self.query,
                    "filters": self.filter_state.items
                }),
            ),
        };

        cx.spawn(async move |this, cx| {
            let reply = source.call(cx, method, args).await;
            let _ = this.update(cx, |this, cx| {
                if this.epoch != epoch {
                    return;
                }
                this.busy = false;
                match reply {
                    Ok(payload) => {
                        this.loaded_page = next_page;
                        this.has_more = payload["hasNextPage"].as_bool().unwrap_or(false);
                        this.entries.extend(
                            payload["mangas"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .cloned(),
                        );
                        this.status_msg = if this.entries.is_empty() {
                            "nothing found".into()
                        } else {
                            "".into()
                        };
                        if let (Some(idx), Some(src)) = (crate::demo(), this.active_source.clone())
                            && next_page == 1
                            && let Some(manga) = this.entries.get(idx).cloned()
                        {
                            cx.emit(OpenSeries { source: src, manga });
                        }
                    }
                    Err(err) => {
                        this.status_msg = err.into();
                        this.errored = true;
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_card(&mut self, index: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let title = self.entries[index]["title"]
            .as_str()
            .unwrap_or("Untitled")
            .to_string();
        let url = self.entries[index]["url"]
            .as_str()
            .unwrap_or_default();
        let in_library = self.active_source.as_ref().is_some_and(|src| {
            self.store
                .read(cx)
                .get(&src.id, url)
                .is_some_and(|e| e.pinned)
        });
        let thumb = self.entries[index]["thumbnailUrl"]
            .as_str()
            .map(str::to_string);
        let img = self.covers.get(
            &self.cache,
            self.active_source.clone().map(CoverSource::Cover),
            thumb.as_deref(),
            |b: &mut BrowseView| &mut b.covers,
            cx,
        );
        let h = self.tile_w * CARD_COVER_H / TILE_W;

        div()
            .id(("card", index))
            .group("browse-card")
            .w(u(self.tile_w))
            .flex_none()
            .flex()
            .flex_col()
            .gap(u(7.0))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(source) = this.active_source.clone() {
                    cx.emit(OpenSeries {
                        source,
                        manga: this.entries[index].clone(),
                    });
                }
            }))
            .child(
                div()
                    .relative()
                    .w(u(self.tile_w))
                    .h(u(h))
                    .rounded(u(10.0))
                    .group_hover("browse-card", |s| s.shadow(crate::shadow_card_hover()))
                    .child(cover(img, &title, self.tile_w, h, 0))
                    .when(in_library, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(u(8.0))
                                .left(u(8.0))
                                .px(u(7.0))
                                .py(u(3.0))
                                .rounded(u(crate::R_XS))
                                .bg(crate::rgba((CLR_BG << 8) | 0xDE))
                                .border_1()
                                .border_color(crate::rgb(CLR_ACCENT))
                                .font_family(crate::fonts::mono())
                                .text_size(u(9.5))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                .child("SAVED"),
                        )
                    }),
            )
            .child(
                div()
                    .text_size(u(13.5))
                    .font_weight(FontWeight::MEDIUM)
                    .line_clamp(2)
                    .text_color(crate::rgb(CLR_TEXT))
                    .group_hover("browse-card", |s| s.text_color(crate::rgb(crate::CLR_ACCENT_FG)))
                    .child(title),
            )
    }

    fn render_filter_modal(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.filter_state.drawer_open {
            return None;
        }
        let content = filters::list(
            &self.filter_state.items,
            &self.filter_state.text_fields,
            cx,
        );
        let src_name = self
            .active_source
            .as_ref()
            .map_or_else(|| "Source".to_string(), |s| s.name.clone());

        Some(
            div()
                .id("browse-flt-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(crate::rgba((CLR_BG << 8) | 0xB4))
                .flex()
                .items_center()
                .justify_center()
                .p(u(24.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.filter_state.drawer_open = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("filters-panel")
                        .occlude()
                        .w(u(720.0))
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
                                                .child("SOURCE CATALOG"),
                                        )
                                        .child(
                                            div()
                                                .text_size(u(16.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .child("Source Filters"),
                                        )
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(11.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child(format!("Filters provided by {src_name}")),
                                        ),
                                )
                                .child(
                                    chip_button("filters-close", "Close", false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.filter_state.drawer_open = false;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .id("filters-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .child(content),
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
                                    pill("filters-reset", "Reset All", false).on_click(cx.listener(
                                        |this, _, _, cx| this.clear_filter_panel(cx),
                                    )),
                                )
                                .child(
                                    pill("filters-apply", "Apply Filters", true).on_click(
                                        cx.listener(|this, _, _, cx| this.filter_chapters(cx)),
                                    ),
                                ),
                        ),
                )
                .with_animation("src-flt-in", crate::modal_anim(), |d, t| d.pt(u(24.0 + 18.0 * (1.0 - t))).opacity(t))
                .into_any_element(),
        )
    }
}

pub(crate) fn segment(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(u(30.0))
        .px(u(12.0))
        .rounded(u(crate::R_SM))
        .flex()
        .items_center()
        .flex_none()
        .text_size(u(12.5))
        .cursor_pointer()
        .when(active, |d| {
            d.bg(crate::rgb(CLR_TEXT))
                .text_color(crate::rgb(CLR_BG))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!active, |d| {
            d.text_color(crate::rgb(CLR_MUTED))
                .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
        })
        .child(label.into())
}

impl Render for BrowseView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let width = crate::main_pane_width(window);
        let usable = (width / crate::ui_scale() - 2.0 * crate::PAGE_PAD).max(150.0);
        let cols = if usable >= 860.0 {
            6
        } else {
            (((usable + GRID_GAP) / (150.0 + GRID_GAP)).floor() as usize).max(1)
        };
        let tile_w = ((usable - GRID_GAP * (cols - 1) as f32) / cols as f32).floor();
        self.tile_w = tile_w;
        self.media_ctrl.pick(usize::from(self.media_novels));

        if self.media_novels {
            let title = self
                .active_novel_plugin
                .as_ref()
                .map_or_else(|| "Novel Source".to_string(), |p| p.name.clone());
            let subtitle: SharedString = if self.novel_busy && self.novel_entries.is_empty() {
                format!("Loading catalog from {title}…").into()
            } else if !self.novel_err.is_empty() {
                self.novel_err.clone().into()
            } else {
                let lang = self
                    .active_novel_plugin
                    .as_ref()
                    .map(|p| p.lang.as_str())
                    .filter(|l| !l.is_empty())
                    .map(|l| format!(" · {}", l.to_uppercase()))
                    .unwrap_or_default();
                format!("{} titles loaded{lang}", self.novel_entries.len()).into()
            };

            let novel_row_count = self.novel_entries.len().div_ceil(cols);
            let body_el: AnyElement = if !self.novel_err.is_empty() && self.novel_entries.is_empty() {
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(u(10.0))
                    .pb(u(80.0))
                    .child(
                        div()
                            .text_size(u(28.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(crate::icon("icons/sources.svg", 28.0)),
                    )
                    .child(
                        div()
                            .text_size(u(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child("Source failed to load"),
                    )
                    .child(
                        div()
                            .max_w(u(540.0))
                            .text_size(u(13.0))
                            .text_color(crate::rgb(CLR_ACCENT_FG))
                            .child(self.novel_err.clone()),
                    )
                    .child(
                        pill("novel-retry", "Try again", true).on_click(cx.listener(
                            |this, _, _, cx| this.fetch_novel_feed(true, cx),
                        )),
                    )
                    .into_any_element()
            } else if self.novel_entries.is_empty() && !self.novel_busy {
                let hint = if !self.query.is_empty() {
                    format!("No matches for “{}” — broaden your query.", self.query)
                } else {
                    format!("{title} returned an empty listing; retry later.")
                };
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(u(8.0))
                    .pb(u(80.0))
                    .child(
                        div()
                            .text_size(u(28.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(crate::icon("icons/library.svg", 28.0)),
                    )
                    .child(
                        div()
                            .text_size(u(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child("No novels found"),
                    )
                    .child(div().text_size(u(13.5)).text_color(crate::rgb(CLR_MUTED)).child(hint))
                    .into_any_element()
            } else {
                uniform_list(
                    "novel-grid",
                    novel_row_count,
                    cx.processor(move |this, range: Range<usize>, window, cx| {
                        if !this.novel_busy
                            && this.novel_has_more
                            && range.end + 2 >= novel_row_count
                        {
                            cx.defer_in(window, |this, _, cx| this.fetch_novel_feed(false, cx));
                        }
                        range
                            .map(|row| {
                                let start = row * cols;
                                let end = (start + cols).min(this.novel_entries.len());
                                let cards: Vec<_> = (start..end)
                                    .map(|i| this.render_novel_card(i, cx))
                                    .collect();
                                div()
                                    .w_full()
                                    .flex()
                                    .gap(u(GRID_GAP))
                                    .pb(u(20.0))
                                    .children(cards)
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .flex_1()
                .min_h_0()
                .into_any_element()
            };

            let trailing = vec![
                div()
                    .w(u(260.0))
                    .max_w_full()
                    .child(self.search.clone())
                    .into_any_element(),
            ];

            let has_paired = self.paired_novel.is_some();
            let tab_rail = (has_paired || (self.novel_busy && !self.novel_entries.is_empty())).then(|| {
                div()
                    .w_full()
                    .pb(u(4.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(u(12.0))
                    .when(has_paired, |d| {
                        d.child(self.media_ctrl.render(
                            "browse-media-pill",
                            cx.listener(|this, &ix, _, cx| {
                                this.media_novels = ix == 1;
                                this.media_ctrl.pick(ix);
                                if !this.media_novels && this.entries.is_empty() {
                                    this.switch_feed(FeedKind::Popular, cx);
                                }
                                cx.notify();
                            }),
                        ))
                    })
                    .when(self.novel_busy && !self.novel_entries.is_empty(), |d| {
                        d.child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(u(11.0))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child("LOADING MORE…"),
                        )
                    })
            });

            return div()
                .relative()
                .size_full()
                .child(
                    crate::fixed_frame()
                        .child(crate::screen_banner(title, subtitle, trailing))
                        .children(tab_rail)
                        .child(body_el),
                );
        }

        let row_count = self.entries.len().div_ceil(cols);

        let reg = self.registry.read(cx);
        let selected_id = self.active_source.as_ref().map(|s| s.id.clone());
        let title = self
            .active_source
            .as_ref()
            .map_or_else(|| "Browse".to_string(), |s| s.name.clone());

        let subtitle: SharedString = if !reg.ready {
            reg.status.clone()
        } else if self.active_source.is_none() {
            "No sources available — install an extension first".into()
        } else if !self.status_msg.is_empty() && !self.errored {
            self.status_msg.clone()
        } else if self.busy && self.entries.is_empty() {
            format!("Loading catalog from {title}…").into()
        } else {
            let lang = self
                .active_source
                .as_ref()
                .map(|s| s.lang.as_str())
                .filter(|l| !l.is_empty() && *l != "all")
                .map(|l| format!(" · {}", l.to_uppercase()))
                .unwrap_or_default();
            format!("{} titles loaded{lang}", self.entries.len()).into()
        };

        let mode = self.active_mode;
        let has_latest = reg
            .sources
            .iter()
            .find(|s| Some(&s.id) == selected_id.as_ref())
            .is_none_or(|s| s.supports_latest);

        let mut tabs = vec![(FeedKind::Popular, "Popular")];
        if has_latest {
            tabs.push((FeedKind::Latest, "Latest"));
        }
        if mode == FeedKind::Search {
            tabs.push((FeedKind::Search, "Search"));
        }
        self.tab_modes = tabs.iter().map(|(m, _)| *m).collect();
        let tab_labels: Vec<&str> = tabs.iter().map(|(_, lbl)| *lbl).collect();
        let active_idx = self.tab_modes.iter().position(|m| *m == mode).unwrap_or(0);
        self.mode_tabs.set(&tab_labels, active_idx);

        let filter_modal = self.render_filter_modal(cx);
        let has_base_url = self
            .active_source
            .as_ref()
            .is_some_and(|s| !s.base_url.is_empty());

        let empty = self.active_source.is_some()
            && !self.busy
            && !self.errored
            && self.loaded_page > 0
            && self.entries.is_empty();
        let broken = self.errored && self.entries.is_empty();

        let body_element = if broken {
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(u(10.0))
                .pb(u(80.0))
                .child(
                    div()
                        .text_size(u(28.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(crate::icon("icons/sources.svg", 28.0)),
                )
                .child(
                    div()
                        .text_size(u(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(crate::rgb(CLR_TEXT))
                        .child("Source failed to load"),
                )
                .child(
                    div()
                        .max_w(u(540.0))
                        .text_size(u(13.0))
                        .text_color(crate::rgb(CLR_ACCENT_FG))
                        .child(self.status_msg.clone()),
                )
                .child(
                    div()
                        .pt(u(8.0))
                        .flex()
                        .gap(u(8.0))
                        .child(
                            pill("retry", "Try again", true).on_click(cx.listener(
                                |this, _, _, cx| {
                                    this.errored = false;
                                    this.fetch_next_page(cx);
                                },
                            )),
                        )
                        .when(has_base_url, |d| {
                            d.child(pill("open-site", "Open in WebView", false).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Some(s) = &this.active_source {
                                        let weak = cx.weak_entity();
                                        crate::challenge::browse_with_retry(
                                            cx,
                                            s.host.clone(),
                                            s.base_url.clone(),
                                            crate::challenge::resolve_browser_ua(String::new()),
                                            move |cx| {
                                                let _ = weak.update(cx, |this, cx| {
                                                    this.errored = false;
                                                    this.switch_feed(this.active_mode, cx);
                                                });
                                            },
                                        );
                                    }
                                }),
                            ))
                        }),
                )
                .into_any_element()
        } else if empty {
            let hint = if mode == FeedKind::Search && !self.query.is_empty() {
                format!("No matches for “{}” — broaden your query.", self.query)
            } else {
                format!("{title} returned an empty listing; switch tabs or retry later.")
            };
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(u(8.0))
                .pb(u(80.0))
                .child(
                    div()
                        .text_size(u(28.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(crate::icon("icons/library.svg", 28.0)),
                )
                .child(
                    div()
                        .text_size(u(17.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(crate::rgb(CLR_TEXT))
                        .child("No series found"),
                )
                .child(div().text_size(u(13.5)).text_color(crate::rgb(CLR_MUTED)).child(hint))
                .into_any_element()
        } else {
            uniform_list(
                "grid",
                row_count,
                cx.processor(move |this, range: Range<usize>, window, cx| {
                    if !this.busy
                        && !this.errored
                        && !(this.loaded_page > 0 && !this.has_more)
                        && range.end + 2 >= row_count
                    {
                        cx.defer_in(window, |this, _, cx| this.fetch_next_page(cx));
                    }
                    range
                        .map(|row| {
                            let start = row * cols;
                            let end = (start + cols).min(this.entries.len());
                            let cards: Vec<_> =
                                (start..end).map(|i| this.render_card(i, cx)).collect();
                            div()
                                .w_full()
                                .flex()
                                .gap(u(GRID_GAP))
                                .pb(u(20.0))
                                .children(cards)
                        })
                        .collect::<Vec<_>>()
                }),
            )
            .flex_1()
            .min_h_0()
            .into_any_element()
        };

        let mut trailing: Vec<AnyElement> = vec![
            div()
                .w(u(260.0))
                .max_w_full()
                .child(self.search.clone())
                .into_any_element(),
        ];

        if !self.filter_state.items.is_empty() {
            let modified = filters::changed(
                &self.filter_state.items,
                &self.filter_state.defaults,
            );
            let lbl = if modified > 0 {
                format!("Filters · {modified}")
            } else {
                "Filters".into()
            };
            trailing.push(
                chip_button("filters", lbl, modified > 0 || self.filter_state.drawer_open)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filter_state.drawer_open = !this.filter_state.drawer_open;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }

        if has_base_url {
            trailing.push(
                chip_button("open-webview", "WebView", false)
                    .on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = &this.active_source {
                            let weak = cx.weak_entity();
                            crate::challenge::browse_with_retry(
                                cx,
                                s.host.clone(),
                                s.base_url.clone(),
                                crate::challenge::resolve_browser_ua(String::new()),
                                move |cx| {
                                    let _ = weak.update(cx, |this, cx| {
                                        if this.errored || this.entries.is_empty() {
                                            this.errored = false;
                                            this.switch_feed(this.active_mode, cx);
                                        }
                                    });
                                },
                            );
                        }
                    }))
                    .into_any_element(),
            );
        }

        let has_paired_novel = self.paired_novel.is_some();
        let tab_modes_click = self.tab_modes.clone();
        let tab_rail = div()
            .w_full()
            .pb(u(4.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(u(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(10.0))
                    .when(has_paired_novel, |d| {
                        d.child(self.media_ctrl.render(
                            "browse-media-pill",
                            cx.listener(|this, &ix, _, cx| {
                                this.media_novels = ix == 1;
                                this.media_ctrl.pick(ix);
                                if this.media_novels {
                                    if let Some(paired) = this.paired_novel.clone() {
                                        let changed = this.active_novel_plugin.as_ref().map(|p| &p.id)
                                            != Some(&paired.id)
                                            || this.novel_entries.is_empty();
                                        this.active_novel_plugin = Some(paired);
                                        if changed {
                                            this.fetch_novel_feed(true, cx);
                                        }
                                    }
                                }
                                cx.notify();
                            }),
                        ))
                    })
                    .child(self.mode_tabs.render(
                        "browse-mode-pill",
                        cx.listener(move |this, &ix, _, cx| {
                            this.mode_tabs.pick(ix);
                            if let Some(&kind) = tab_modes_click.get(ix) {
                                if kind != FeedKind::Search {
                                    this.switch_feed(kind, cx);
                                }
                            }
                        }),
                    )),
            )
            .when(self.busy && !self.entries.is_empty(), |d| {
                d.child(
                    div()
                        .font_family(crate::fonts::mono())
                        .text_size(u(11.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child("LOADING MORE…"),
                )
            });

        div()
            .relative()
            .size_full()
            .child(
                crate::fixed_frame()
                    .child(crate::screen_banner(title, subtitle, trailing))
                    .child(tab_rail)
                    .when(self.errored && !broken, |d| {
                        d.child(
                            div()
                                .px(u(14.0))
                                .py(u(10.0))
                                .rounded(u(R_SM))
                                .bg(crate::rgb(CLR_SURFACE))
                                .border_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .text_size(u(13.0))
                                        .text_color(crate::rgb(CLR_ACCENT_FG))
                                        .child(self.status_msg.clone()),
                                )
                                .child(
                                    chip_button("retry", "Try again", false).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.errored = false;
                                            this.fetch_next_page(cx);
                                        }),
                                    ),
                                )
                                .when(has_base_url, |d| {
                                    d.child(
                                        chip_button("open-site-inline", "WebView", false)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(s) = &this.active_source {
                                                    let weak = cx.weak_entity();
                                                    crate::challenge::browse_with_retry(
                                                        cx,
                                                        s.host.clone(),
                                                        s.base_url.clone(),
                                                        crate::challenge::resolve_browser_ua(
                                                            String::new(),
                                                        ),
                                                        move |cx| {
                                                            let _ = weak.update(cx, |this, cx| {
                                                                this.errored = false;
                                                                this.fetch_next_page(cx);
                                                            });
                                                        },
                                                    );
                                                }
                                            })),
                                    )
                                }),
                        )
                    })
                    .child(body_element),
            )
            .children(filter_modal)
    }
}
