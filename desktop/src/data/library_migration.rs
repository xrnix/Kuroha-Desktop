//! Cross-source series migration preserving reading progress by chapter number or title.

use crate::catalog::chip_button;
use crate::covers::{CARD_COVER_H, TILE_W, CoverStore, CoverSource, cover};
use crate::images::TextureCache;
use crate::controls::{InputSignal, InputField};
use crate::registry::ExtensionRegistry;
use crate::store::{ReadCursor, LibraryEntry, LibraryStore};
use crate::{
    CLR_ACCENT, CLR_ACCENT_FG, CLR_BG, CLR_FAINT, CLR_LINE, CLR_MUTED, PAGE_BOTTOM, PAGE_GAP, PAGE_PAD, PAGE_TOP, CLR_RULE,
    SourceHandle, CLR_TEXT, u,
};
use gpui::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use serde_json::{Value, json};

const MAX_HITS_PER_SOURCE: usize = 8;
const THUMB_SCALE: f32 = 0.7;

pub enum MigrationSignal {
    Cancel,
    Done { source: SourceHandle, manga: Value },
}

enum TargetState {
    Loading,
    Ready(Vec<Value>),
    Failed(String),
}

pub struct MigrationView {
    store: Entity<LibraryStore>,
    cache: Entity<TextureCache>,
    origin: LibraryEntry,
    candidates: Vec<(SourceHandle, TargetState)>,
    selection: Option<(usize, usize)>,
    search_input: Entity<InputField>,
    covers: CoverStore,
    feedback: SharedString,
    committing: bool,
    search_epoch: u64,
    _subs: Vec<Subscription>,
}

impl EventEmitter<MigrationSignal> for MigrationView {}

impl MigrationView {
    pub fn new(
        from: LibraryEntry,
        registry: &Entity<ExtensionRegistry>,
        store: Entity<LibraryStore>,
        cache: Entity<TextureCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let seed = from.title().to_string();
        let search_input = cx.new(|cx| {
            let mut field = InputField::new("Search for…", cx);
            field.text = seed;
            field
        });

        let candidates = {
            let reg = registry.read(cx);
            reg.browsable(store.read(cx))
                .iter()
                .filter(|s| s.id != from.source)
                .filter_map(|s| reg.source(&s.id))
                .map(|s| (s, TargetState::Loading))
                .collect()
        };

        let subs = vec![cx.subscribe(&search_input, |view, _, _: &InputSignal, cx| {
            view.dispatch_searches(cx)
        })];

        let mut view = Self {
            store,
            cache,
            origin: from,
            candidates,
            selection: None,
            search_input,
            covers: CoverStore::default(),
            feedback: SharedString::default(),
            committing: false,
            search_epoch: 0,
            _subs: subs,
        };
        view.dispatch_searches(cx);
        view
    }

    fn dispatch_searches(&mut self, cx: &mut Context<Self>) {
        self.search_epoch += 1;
        self.selection = None;
        let query = self.search_input.read(cx).text.trim().to_string();

        for (ix, (src, state)) in self.candidates.iter_mut().enumerate() {
            *state = TargetState::Loading;
            let (source, q, epoch) = (src.clone(), query.clone(), self.search_epoch);
            cx.spawn(async move |this, cx| {
                let res = source
                    .call(cx, "search", json!({ "page": 1, "query": q }))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    if view.search_epoch != epoch {
                        return;
                    }
                    view.candidates[ix].1 = match res {
                        Ok(val) => {
                            let items = val["mangas"]
                                .as_array()
                                .into_iter()
                                .flatten()
                                .take(MAX_HITS_PER_SOURCE)
                                .cloned()
                                .collect();
                            TargetState::Ready(items)
                        }
                        Err(err) => TargetState::Failed(err),
                    };
                    cx.notify();
                });
            })
            .detach();
        }
        cx.notify();
    }

    fn apply_migration(&mut self, keep_original: bool, cx: &mut Context<Self>) {
        let Some((src_ix, hit_ix)) = self.selection else {
            return;
        };
        let TargetState::Ready(hits) = &self.candidates[src_ix].1 else {
            return;
        };
        let (target_src, target_manga, orig) = (
            self.candidates[src_ix].0.clone(),
            hits[hit_ix].clone(),
            self.origin.clone(),
        );

        self.committing = true;
        self.feedback = format!("Loading chapter list from {}…", target_src.name).into();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = target_src
                .call(cx, "update", json!({ "manga": target_manga, "chapters": [] }))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.committing = false;
                let payload = match res {
                    Ok(v) => v,
                    Err(err) => {
                        view.feedback = format!("Couldn't load it: {err}").into();
                        return cx.notify();
                    }
                };
                let manga = payload["manga"].clone();
                let chapters = payload["chapters"].as_array().cloned().unwrap_or_default();
                let mapped = orig
                    .progress
                    .as_ref()
                    .and_then(|p| remap_cursor(p, &orig.chapters, &chapters));

                view.store.update(cx, |store, cx| {
                    store.update(&target_src.id, &target_src.name, &manga, cx, |s| {
                        s.manga = manga.clone();
                        s.chapters = std::sync::Arc::new(chapters);
                        s.pinned = orig.pinned || s.pinned;
                        s.added_at = orig.added_at;
                        if mapped.is_some() {
                            s.progress = mapped;
                        }
                    });
                    if !keep_original {
                        store.update(&orig.source, &orig.origin_label, &orig.manga, cx, |s| {
                            s.pinned = false;
                            s.progress = None;
                        });
                    }
                });
                cx.emit(MigrationSignal::Done {
                    source: target_src,
                    manga,
                });
            });
        })
        .detach();
    }

    fn render_candidate_row(&mut self, src_ix: usize, cx: &mut Context<Self>) -> AnyElement {
        let (card_w, card_h) = (TILE_W * THUMB_SCALE, CARD_COVER_H * THUMB_SCALE);
        let origin_label = self.candidates[src_ix].0.name.clone();
        let selected = self.selection;

        let (badge, content): (SharedString, AnyElement) = match &self.candidates[src_ix].1 {
            TargetState::Loading => (
                "Searching…".into(),
                div()
                    .text_size(u(13.0))
                    .text_color(crate::rgb(CLR_FAINT))
                    .child("Searching this source…")
                    .into_any_element(),
            ),
            TargetState::Failed(err) => (
                "Failed".into(),
                div()
                    .text_size(u(13.0))
                    .text_color(crate::rgb(CLR_MUTED))
                    .truncate()
                    .child(err.clone())
                    .into_any_element(),
            ),
            TargetState::Ready(list) if list.is_empty() => (
                "0 matches".into(),
                div()
                    .text_size(u(13.0))
                    .text_color(crate::rgb(CLR_FAINT))
                    .child("Nothing found")
                    .into_any_element(),
            ),
            TargetState::Ready(_) => {
                let source = self.candidates[src_ix].0.clone();
                let entries: Vec<(String, Option<String>)> = match &self.candidates[src_ix].1 {
                    TargetState::Ready(list) => list
                        .iter()
                        .map(|m| {
                            (
                                m["title"].as_str().unwrap_or("Untitled").to_string(),
                                m["thumbnailUrl"].as_str().map(str::to_string),
                            )
                        })
                        .collect(),
                    _ => Vec::new(),
                };
                let count_label = SharedString::from(format!(
                    "{} {}",
                    entries.len(),
                    if entries.len() == 1 { "match" } else { "matches" }
                ));
                let cards: Vec<_> = entries
                    .into_iter()
                    .enumerate()
                    .map(|(hit_ix, (title, thumb))| {
                        let image = self.covers.get(
                            &self.cache,
                            Some(CoverSource::Cover(source.clone())),
                            thumb.as_deref(),
                            |m: &mut MigrationView| &mut m.covers,
                            cx,
                        );
                        let active = selected == Some((src_ix, hit_ix));
                        div()
                            .id(("pick", src_ix * 1000 + hit_ix))
                            .w(u(card_w + 10.0))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(u(6.0))
                            .cursor_pointer()
                            .p(u(4.0))
                            .rounded(u(crate::R_SM))
                            .border_2()
                            .border_color(crate::rgb(if active { CLR_ACCENT } else { CLR_BG }))
                            .hover(|s| s.border_color(crate::rgb(if active { CLR_ACCENT } else { CLR_LINE })))
                            .on_click(cx.listener(move |view, _, _, cx| {
                                view.selection = Some((src_ix, hit_ix));
                                cx.notify();
                            }))
                            .child(cover(image, &title, card_w, card_h, 0))
                            .child(
                                div()
                                    .text_size(u(12.5))
                                    .line_clamp(2)
                                    .text_color(crate::rgb(if active { CLR_ACCENT_FG } else { CLR_TEXT }))
                                    .child(title),
                            )
                    })
                    .collect();

                (
                    count_label,
                    div()
                        .id(("results", src_ix))
                        .flex()
                        .gap(u(10.0))
                        .overflow_x_scroll()
                        .pb(u(4.0))
                        .children(cards)
                        .into_any_element(),
                )
            }
        };

        div()
            .p(u(14.0))
            .rounded(u(crate::R_LG))
            .bg(crate::surface_sheen())
            .border_1()
            .border_color(crate::rgb(CLR_RULE))
            .shadow(crate::shadow_card())
            .flex()
            .flex_col()
            .gap(u(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(u(14.0))
                            .text_color(crate::rgb(CLR_TEXT))
                            .child(origin_label),
                    )
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(badge),
                    ),
            )
            .child(content)
            .into_any_element()
    }
}

impl Render for MigrationView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let rows: Vec<AnyElement> = (0..self.candidates.len())
            .map(|ix| self.render_candidate_row(ix, cx))
            .collect();

        let ready_to_apply = self.selection.is_some() && !self.committing;
        let subtitle = format!("{} · from {}", self.origin.title(), self.origin.origin_label);

        div()
            .id("migrate")
            .size_full()
            .overflow_hidden()
            .flex()
            .flex_col()
            .px(u(PAGE_PAD))
            .pt(u(PAGE_TOP))
            .pb(u(PAGE_BOTTOM))
            .gap(u(PAGE_GAP))
            .child(crate::screen_banner(
                "MigrationView",
                subtitle,
                vec![
                    div()
                        .w(u(280.0))
                        .flex_none()
                        .child(self.search_input.clone())
                        .into_any_element(),
                ],
            ))
            .child(
                div()
                    .id("migrate-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .pr(u(4.0))
                    .flex()
                    .flex_col()
                    .gap(u(12.0))
                    .when(rows.is_empty(), |d| {
                        d.child(
                            div()
                                .pt(u(24.0))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child("No target sources installed; install one under Extensions."),
                        )
                    })
                    .children(rows),
            )
            .child(
                div()
                    .flex_none()
                    .pt(u(14.0))
                    .border_t_1()
                    .border_color(crate::rgb(CLR_LINE))
                    .flex()
                    .items_center()
                    .gap(u(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(u(13.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(if self.feedback.is_empty() {
                                SharedString::from(
                                    "Select a replacement series; read progress maps by chapter number.",
                                )
                            } else {
                                self.feedback.clone()
                            }),
                    )
                    .child(
                        chip_button("migrate-cancel", "Cancel", false).on_click(
                            cx.listener(|_, _, _, cx| cx.emit(MigrationSignal::Cancel)),
                        ),
                    )
                    .child(
                        chip_button("migrate-copy", "Copy", false)
                            .when(ready_to_apply, |d| {
                                d.on_click(cx.listener(|v, _, _, cx| v.apply_migration(true, cx)))
                            })
                            .when(!ready_to_apply, |d| d.opacity(0.4)),
                    )
                    .child(
                        chip_button("migrate-move", "MigrationView", true)
                            .when(ready_to_apply, |d| {
                                d.on_click(cx.listener(|v, _, _, cx| v.apply_migration(false, cx)))
                            })
                            .when(!ready_to_apply, |d| d.opacity(0.4))
                            .font_weight(FontWeight::SEMIBOLD),
                    ),
            )
    }
}

pub fn parse_episode_num(chapter: &Value) -> Option<f64> {
    chapter["chapterNumber"]
        .as_f64()
        .filter(|n| *n >= 0.0)
        .or_else(|| chapter["name"].as_str().and_then(extract_ep_number))
}

pub fn extract_ep_number(name: &str) -> Option<f64> {
    let lower = name.to_lowercase();
    let extract = |tail: &str| -> Option<f64> {
        let trimmed =
            tail.trim_start_matches(|c: char| matches!(c, '.' | ':' | '#') || c.is_whitespace());
        let len = trimmed
            .find(|c: char| !(c.is_ascii_digit() || c == '.'))
            .unwrap_or(trimmed.len());
        trimmed[..len].trim_end_matches('.').parse().ok()
    };

    ["chapter", "episode", "ch", "ep"]
        .iter()
        .find_map(|tag| lower.find(tag).and_then(|pos| extract(&lower[pos + tag.len()..])))
        .or_else(|| {
            lower
                .find(|c: char| c.is_ascii_digit())
                .and_then(|pos| extract(&lower[pos..]))
        })
}

pub fn remap_cursor(p: &ReadCursor, old: &[Value], new: &[Value]) -> Option<ReadCursor> {
    let prev = old.iter().find(|ch| ch["url"] == p.ep_url.as_str());
    let num = prev
        .and_then(parse_episode_num)
        .or_else(|| extract_ep_number(&p.ep_title));
    let title = prev
        .and_then(|ch| ch["name"].as_str())
        .unwrap_or(&p.ep_title)
        .to_lowercase();

    let hit = num
        .and_then(|n| {
            new.iter()
                .find(|ch| parse_episode_num(ch).is_some_and(|m| (m - n).abs() < 0.001))
        })
        .or_else(|| {
            new.iter()
                .find(|ch| ch["name"].as_str().is_some_and(|s| s.to_lowercase() == title))
        })?;

    Some(ReadCursor {
        ep_url: hit["url"].as_str()?.to_string(),
        ep_title: hit["name"].as_str().unwrap_or("Chapter").to_string(),
        page: p.page,
        pages: p.pages,
        at: p.at,
        scroll: p.scroll,
    })
}

#[cfg(test)]
#[test]
fn test_migration_maps_episodes_by_num_and_title() {
    let cur = ReadCursor {
        ep_url: "/src-a/ep-8".into(),
        ep_title: "Ep. 8".into(),
        page: 4,
        pages: 24,
        at: 2,
        scroll: 0.0,
    };
    let prev_list = vec![json!({"url":"/src-a/ep-8","name":"Ep. 8","chapterNumber":8.0})];
    let next_list = vec![
        json!({"url":"/src-b/ep-9","name":"Episode 9","chapterNumber":9.0}),
        json!({"url":"/src-b/ep-8","name":"Episode 8","chapterNumber":8.0}),
    ];
    let mapped = remap_cursor(&cur, &prev_list, &next_list).unwrap();
    assert_eq!((mapped.ep_url.as_str(), mapped.page), ("/src-b/ep-8", 4));
    let name_match = vec![json!({"url":"/src-c/x","name":"ep. 8","chapterNumber":-1.0})];
    let unnumbered = vec![json!({"url":"/src-a/ep-8","name":"Ep. 8","chapterNumber":-1.0})];
    assert_eq!(remap_cursor(&cur, &unnumbered, &name_match).unwrap().ep_url, "/src-c/x");
    assert!(
        remap_cursor(&cur, &prev_list, &[json!({"url":"/z","name":"Extra","chapterNumber":14.0})]).is_none()
    );
    let alt_a = vec![json!({"url":"/src-a/ep-8","name":"Ch.8 - Winter Crossing","chapterNumber":-1.0})];
    let alt_b = vec![json!({"url":"/src-c/8","name":"Chapter 8: Winter Crossing","chapterNumber":8.0})];
    assert_eq!(remap_cursor(&cur, &alt_a, &alt_b).unwrap().ep_url, "/src-c/8");
    assert_eq!(extract_ep_number("Episode 14.5"), Some(14.5));
    assert_eq!(extract_ep_number("Vol.3 Ch.19"), Some(19.0));
}
