//! Global cross-source search screen fanning out queries to every enabled source.

use crate::browse::OpenSeries;
use crate::covers::{CARD_COVER_H, TILE_W, CoverStore, CoverSource, cover};
use crate::images::TextureCache;
use crate::controls::{InputSignal, InputField};
use crate::registry::ExtensionRegistry;
use crate::store::LibraryStore;
use crate::{CLR_ACCENT_FG, CLR_FAINT, CLR_MUTED, CLR_RULE, SourceHandle, CLR_TEXT, u};
use gpui::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder, px,
};
use serde_json::{Value, json};

const TILE_WIDTH: f32 = 124.0;

enum SearchBucket {
    Pending,
    Results(Vec<Value>),
    Failed(String),
}

pub struct MultiSourceSearch {
    registry: Entity<ExtensionRegistry>,
    store: Entity<LibraryStore>,
    cache: Entity<TextureCache>,
    pub input: Entity<InputField>,
    active_query: String,
    buckets: Vec<(SourceHandle, SearchBucket)>,
    covers: CoverStore,
    search_seq: u64,
    _subs: Vec<Subscription>,
}

impl EventEmitter<OpenSeries> for MultiSourceSearch {}

impl MultiSourceSearch {
    pub fn new(
        registry: Entity<ExtensionRegistry>,
        store: Entity<LibraryStore>,
        cache: Entity<TextureCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let input = cx.new(|cx| InputField::new("Search every source…", cx));
        let subs = vec![cx.subscribe(&input, |view, field, _: &InputSignal, cx| {
            let term = field.read(cx).text.trim().to_string();
            view.search(term, cx);
        })];
        Self {
            registry,
            store,
            cache,
            input,
            active_query: String::new(),
            buckets: Vec::new(),
            covers: CoverStore::default(),
            search_seq: 0,
            _subs: subs,
        }
    }

    pub fn search(&mut self, query: String, cx: &mut Context<Self>) {
        if query.is_empty() {
            return;
        }
        self.input.update(cx, |field, cx| {
            field.text = query.clone();
            cx.notify();
        });
        self.active_query = query.clone();
        self.search_seq += 1;
        let seq = self.search_seq;

        let reg = self.registry.read(cx);
        let targets: Vec<SourceHandle> = reg
            .browsable(self.store.read(cx))
            .iter()
            .filter_map(|info| reg.source(&info.id))
            .collect();

        self.buckets = targets
            .iter()
            .map(|s| (s.clone(), SearchBucket::Pending))
            .collect();

        for (ix, src) in targets.into_iter().enumerate() {
            let term = query.clone();
            cx.spawn(async move |this, cx| {
                let reply = src
                    .call(cx, "search", json!({ "page": 1, "query": term }))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if view.search_seq != seq {
                        return;
                    }
                    view.buckets[ix].1 = match reply {
                        Ok(val) => SearchBucket::Results(
                            val["mangas"].as_array().cloned().unwrap_or_default(),
                        ),
                        Err(err) => SearchBucket::Failed(err),
                    };
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn render_source_row(&mut self, ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let src = self.buckets[ix].0.clone();
        let header_title = if src.lang.is_empty() || src.lang == "en" {
            src.name.clone()
        } else {
            format!("{} · {}", src.name, src.lang)
        };

        let status_text = match &self.buckets[ix].1 {
            SearchBucket::Results(items) => format!("{} results", items.len()),
            SearchBucket::Pending => "searching".to_string(),
            SearchBucket::Failed(_) => "failed".to_string(),
        };

        let tile_h = TILE_WIDTH * CARD_COVER_H / TILE_W;
        let strip: AnyElement = match &self.buckets[ix].1 {
            SearchBucket::Pending => div()
                .h(u(tile_h))
                .flex()
                .items_center()
                .text_color(crate::rgb(CLR_FAINT))
                .child("Searching…")
                .into_any_element(),
            SearchBucket::Failed(err) => div()
                .text_size(u(13.0))
                .text_color(crate::rgb(crate::DANGER))
                .child(err.clone())
                .into_any_element(),
            SearchBucket::Results(items) if items.is_empty() => div()
                .text_size(u(13.0))
                .text_color(crate::rgb(CLR_FAINT))
                .child("Nothing found")
                .into_any_element(),
            SearchBucket::Results(_) => {
                let entries: Vec<(String, Option<String>, usize)> = match &self.buckets[ix].1 {
                    SearchBucket::Results(items) => items
                        .iter()
                        .enumerate()
                        .map(|(j, m)| {
                            (
                                m["title"].as_str().unwrap_or("Untitled").to_string(),
                                m["thumbnailUrl"].as_str().map(str::to_string),
                                j,
                            )
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let tiles: Vec<AnyElement> = entries
                    .into_iter()
                    .map(|(title, thumb, item_ix)| {
                        let pic = self.covers.get(
                            &self.cache,
                            Some(CoverSource::Cover(src.clone())),
                            thumb.as_deref(),
                            |g: &mut MultiSourceSearch| &mut g.covers,
                            cx,
                        );
                        let source_ref = src.clone();
                        div()
                            .id(SharedString::from(format!("g-{ix}-{item_ix}")))
                            .group("global-card")
                            .w(u(TILE_WIDTH))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .cursor_pointer()
                            .child(cover(pic, &title, TILE_WIDTH, tile_h, 0))
                            .child(
                                div()
                                    .text_size(u(12.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(crate::rgb(CLR_TEXT))
                                    .line_clamp(2)
                                    .group_hover("global-card", |s| {
                                        s.text_color(crate::rgb(CLR_ACCENT_FG))
                                    })
                                    .child(title),
                            )
                            .on_click(cx.listener(move |view, _, _, cx| {
                                if let SearchBucket::Results(items) = &view.buckets[ix].1
                                    && let Some(manga) = items.get(item_ix)
                                {
                                    cx.emit(OpenSeries {
                                        source: source_ref.clone(),
                                        manga: manga.clone(),
                                    });
                                }
                            }))
                            .into_any_element()
                    })
                    .collect();

                div()
                    .id(SharedString::from(format!("g-row-{ix}")))
                    .flex()
                    .gap(u(14.0))
                    .overflow_x_scroll()
                    .pb(u(6.0))
                    .children(tiles)
                    .into_any_element()
            }
        };

        div()
            .pt(u(20.0))
            .flex()
            .flex_col()
            .gap(u(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(u(10.0))
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(10.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_ACCENT_FG))
                            .child(header_title.to_uppercase()),
                    )
                    .child(div().flex_1().h(px(1.0)).bg(crate::rgb(CLR_RULE)))
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(10.5))
                            .text_color(crate::rgb(CLR_FAINT))
                            .child(status_text),
                    ),
            )
            .child(strip)
            .into_any_element()
    }
}

impl Render for MultiSourceSearch {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let done_count = self
            .buckets
            .iter()
            .filter(|(_, state)| !matches!(state, SearchBucket::Pending))
            .count();
        let subtitle = if self.active_query.is_empty() {
            String::new()
        } else if done_count < self.buckets.len() {
            format!(
                "“{}” · {done_count} of {} sources",
                self.active_query,
                self.buckets.len()
            )
        } else {
            format!("“{}” · {} sources", self.active_query, self.buckets.len())
        };

        let mut ranked_ix: Vec<usize> = (0..self.buckets.len()).collect();
        ranked_ix.sort_by_key(|&ix| match &self.buckets[ix].1 {
            SearchBucket::Results(l) if !l.is_empty() => 0,
            SearchBucket::Pending => 1,
            _ => 2,
        });

        let rows: Vec<AnyElement> = ranked_ix
            .into_iter()
            .map(|ix| self.render_source_row(ix, cx))
            .collect();

        crate::screen_frame("global-search")
            .child(crate::screen_banner(
                "Search",
                subtitle,
                vec![
                    div()
                        .w(u(360.0))
                        .max_w_full()
                        .child(self.input.clone())
                        .into_any_element(),
                ],
            ))
            .when(self.active_query.is_empty(), |d| {
                d.child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(u(6.0))
                        .pb(u(80.0))
                        .child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(crate::rgb(CLR_FAINT))
                                .child("GLOBAL SEARCH"),
                        )
                        .child(
                            div()
                                .text_size(u(15.0))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child("Type a title and press Press Enter to query all browsable sources."),
                        ),
                )
            })
            .children(rows)
    }
}
