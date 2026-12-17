//! LibraryEntry tracker drawer for MyAnimeList, AniList, Kitsu, and MangaUpdates.

use crate::catalog::{chip, chip_button};
use crate::controls::{InputSignal, InputField};
use crate::store::{LibraryStore, TrackerLink};
use crate::track::{self, TrackerMatch};
use crate::{CLR_ACCENT_FG, CLR_BG, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, R_LG, CLR_RULE, CLR_SURFACE, CLR_TEXT, u};
use gpui::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, MouseButton, ParentElement, Render, SharedString, StatefulInteractiveElement,
    Styled, Subscription, Window, div, prelude::FluentBuilder,
};
use std::collections::HashMap;

pub struct DismissSheet;

pub struct TrackerPanel {
    store: Entity<LibraryStore>,
    series_key: (String, String),
    series_title: String,
    search_input: Entity<InputField>,
    chapter_inputs: HashMap<i64, (Entity<InputField>, String)>,
    active_search: Option<i64>,
    hits: Vec<TrackerMatch>,
    notice: SharedString,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DismissSheet> for TrackerPanel {}

impl TrackerPanel {
    pub fn new(
        store: Entity<LibraryStore>,
        key: (String, String),
        title: String,
        cx: &mut Context<Self>,
    ) -> Self {
        let search_input = cx.new(|cx| {
            let mut field = InputField::new("Search by title", cx);
            field.text = title.clone();
            field
        });
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&search_input, |view, _, _: &InputSignal, cx| {
                if let Some(tracker_id) = view.active_search {
                    view.query_tracker(tracker_id, cx);
                }
            }),
        ];
        store.update(cx, |s, _| s.track_error = None);
        Self {
            store,
            series_key: key,
            series_title: title,
            search_input,
            chapter_inputs: HashMap::new(),
            active_search: None,
            hits: Vec::new(),
            notice: SharedString::default(),
            _subs: subs,
        }
    }

    fn linked_track(&self, tracker: i64, cx: &Context<Self>) -> Option<TrackerLink> {
        let series = self
            .store
            .read(cx)
            .get(&self.series_key.0, &self.series_key.1)?;
        series.track_links.iter().find(|t| t.tracker == tracker).cloned()
    }

    fn query_tracker(&mut self, tracker: i64, cx: &mut Context<Self>) {
        let Some(mut login) = self.store.read(cx).login(tracker).cloned() else {
            return;
        };
        let q = self.search_input.read(cx).text.trim().to_string();
        self.active_search = Some(tracker);
        self.hits.clear();
        self.notice = "Searching…".into();
        cx.notify();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let rotated = track::refresh(tracker, &mut login)?;
                    track::search(tracker, &login, &q).map(|list| (list, rotated.then_some(login)))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok((list, new_login)) => {
                        if let Some(cred) = new_login {
                            view.store.update(cx, |s, cx| s.store_tracker_login(tracker, Some(cred), cx));
                        }
                        view.notice = if list.is_empty() {
                            "No matches found; try an alternate title.".into()
                        } else {
                            SharedString::default()
                        };
                        view.hits = list;
                    }
                    Err(err) => view.notice = err.into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn link_match(&mut self, tracker: i64, hit: TrackerMatch, cx: &mut Context<Self>) {
        let Some(mut login) = self.store.read(cx).login(tracker).cloned() else {
            return;
        };
        let read_num = self
            .store
            .read(cx)
            .get(&self.series_key.0, &self.series_key.1)
            .map_or(0.0, |s| s.max_read_chapter());

        self.notice = "Adding…".into();
        cx.notify();
        let key = self.series_key.clone();

        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    let rotated = track::refresh(tracker, &mut login)?;
                    track::bind(tracker, &login, &hit, read_num)
                        .map(|tr| (tr, rotated.then_some(login)))
                })
                .await;

            let _ = this.update(cx, |view, cx| {
                match res {
                    Ok((entry, new_login)) => {
                        view.store.update(cx, |s, cx| {
                            if let Some(cred) = new_login {
                                s.store_tracker_login(tracker, Some(cred), cx);
                            }
                            s.upsert_track(&key, entry, cx);
                        });
                        view.active_search = None;
                        view.hits.clear();
                        view.notice = SharedString::default();
                        crate::sync::run(view.store.clone(), cx);
                    }
                    Err(err) => view.notice = err.into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn update_track(&mut self, fallback: TrackerLink, edit: impl FnOnce(&mut TrackerLink), cx: &mut Context<Self>) {
        let mut entry = self
            .linked_track(fallback.tracker, cx)
            .unwrap_or(fallback);
        edit(&mut entry);
        let key = self.series_key.clone();
        self.store.update(cx, |s, cx| s.sync_remote_track(key, entry, cx));
        crate::sync::run(self.store.clone(), cx);
    }

    fn ensure_chapter_input(&mut self, entry: &TrackerLink, cx: &mut Context<Self>) {
        let tracker = entry.tracker;
        let text = (entry.last_read as i64).to_string();
        if !self.chapter_inputs.contains_key(&tracker) {
            let input = cx.new(|cx| {
                let mut field = InputField::new("0", cx);
                field.icon = false;
                field.numeric = true;
                field.compact = true;
                field.text = text.clone();
                field
            });
            self._subs.push(cx.subscribe(&input, move |view, _, _: &InputSignal, cx| {
                view.apply_chapter_input(tracker, cx);
            }));
            self.chapter_inputs.insert(tracker, (input, text.clone()));
        }
        let Some((input, last_synced)) = self.chapter_inputs.get_mut(&tracker) else {
            return;
        };
        if input.read(cx).text == *last_synced && *last_synced != text {
            input.update(cx, |i, _| i.text = text.clone());
            *last_synced = text;
        }
    }

    fn apply_chapter_input(&mut self, tracker: i64, cx: &mut Context<Self>) {
        let (Some(entry), Some(input)) = (
            self.linked_track(tracker, cx),
            self.chapter_inputs.get(&tracker).map(|(i, _)| i.clone()),
        ) else {
            return;
        };
        let next_ch = input
            .read(cx)
            .text
            .trim()
            .parse::<u32>()
            .map_or(entry.last_read as i64, i64::from);
        if next_ch != entry.last_read as i64 {
            self.update_track(entry, |t| t.last_read = next_ch as f32, cx);
        }
        let formatted = next_ch.to_string();
        input.update(cx, |i, _| i.text = formatted.clone());
        if let Some(slot) = self.chapter_inputs.get_mut(&tracker) {
            slot.1 = formatted;
        }
        cx.notify();
    }

    fn render_linked_card(&self, entry: TrackerLink, cx: &mut Context<Self>) -> AnyElement {
        let tid = entry.tracker;
        let eid = |tag: &str, ix: i64| SharedString::from(format!("{tag}-{tid}-{ix}"));

        let status_chips = track::statuses(tid).into_iter().map(|(code, label)| {
            let base = entry.clone();
            chip(eid("status", code), label, entry.status == code).on_click(cx.listener(
                move |view, _, _, cx| view.update_track(base.clone(), |t| t.status = code, cx),
            ))
        });

        let cur_score = track::extract_score(&entry);
        let score_chips = (0..=10).map(|pts| {
            let base = entry.clone();
            let text = if pts == 0 { "–".to_string() } else { pts.to_string() };
            chip(eid("score", pts), text, cur_score == pts).on_click(cx.listener(
                move |view, _, _, cx| {
                    view.update_track(base.clone(), |t| track::update_track_score(t, pts), cx)
                },
            ))
        });

        let total_label = if entry.total > 0 {
            entry.total.to_string()
        } else {
            "?".into()
        };

        let step_btn = |tag: &'static str, icon: AnyElement, delta: i64| {
            let base = entry.clone();
            div()
                .id(eid(tag, 0))
                .flex_none()
                .size(u(30.0))
                .rounded(u(7.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .bg(crate::rgb(CLR_BG))
                .border_1()
                .border_color(crate::rgb(CLR_LINE))
                .hover(|s| s.bg(crate::rgb(CLR_HOVER)).border_color(crate::rgb(CLR_MUTED)))
                .child(icon)
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.update_track(
                        base.clone(),
                        |t| t.last_read = (t.last_read as i64 + delta).max(0) as f32,
                        cx,
                    );
                }))
        };

        let url = entry.url.clone();
        div()
            .flex()
            .flex_col()
            .gap(u(12.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .id(eid("open", 0))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_TEXT))
                            .cursor_pointer()
                            .hover(|s| s.text_color(crate::rgb(CLR_ACCENT_FG)).underline())
                            .child(entry.title.clone())
                            .on_click(move |_, _, cx| cx.open_url(&url)),
                    )
                    .child(
                        chip_button(eid("change", 0), "Change", false)
                            .on_click(cx.listener(move |view, _, _, cx| view.query_tracker(tid, cx))),
                    )
                    .child(
                        chip_button(eid("remove", 0), "Remove", false).on_click(cx.listener(
                            move |view, _, _, cx| {
                                let key = view.series_key.clone();
                                view.store.update(cx, |s, cx| {
                                    s.upsert_track(
                                        &key,
                                        TrackerLink {
                                            tracker: tid,
                                            ..TrackerLink::default()
                                        },
                                        cx,
                                    )
                                });
                                crate::sync::run(view.store.clone(), cx);
                            },
                        )),
                    ),
            )
            .child(field_caption("STATUS"))
            .child(div().flex().flex_wrap().gap(u(6.0)).children(status_chips))
            .child(field_caption("CHAPTERS"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(step_btn(
                        "less",
                        crate::icon("icons/minus.svg", 14.0).into_any_element(),
                        -1,
                    ))
                    .children(self.chapter_inputs.get(&tid).map(|(field, _)| {
                        div()
                            .w(u(72.0))
                            .font_family(crate::fonts::mono())
                            .text_size(u(14.0))
                            .child(field.clone())
                    }))
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(14.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(format!("/ {total_label}")),
                    )
                    .child(step_btn(
                        "more",
                        crate::icon("icons/plus.svg", 14.0).into_any_element(),
                        1,
                    )),
            )
            .child(field_caption("SCORE"))
            .child(div().flex().flex_wrap().gap(u(6.0)).children(score_chips))
            .into_any_element()
    }

    fn render_search_hits(&self, tracker: i64, cx: &mut Context<Self>) -> AnyElement {
        let hit_rows = self.hits.iter().enumerate().map(|(ix, hit)| {
            let item = hit.clone();
            let details = [
                hit.kind.clone(),
                hit.year.clone(),
                if hit.chapters > 0 {
                    format!("{} chapters", hit.chapters)
                } else {
                    String::new()
                },
            ]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");

            div()
                .id(SharedString::from(format!("found-{tracker}-{ix}")))
                .py(u(12.0))
                .px(u(10.0))
                .rounded(u(7.0))
                .cursor_pointer()
                .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                .child(
                    div()
                        .text_size(u(14.0))
                        .font_weight(FontWeight::MEDIUM)
                        .line_clamp(2)
                        .child(hit.title.clone()),
                )
                .child(
                    div()
                        .text_size(u(12.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(details),
                )
                .on_click(cx.listener(move |view, _, _, cx| {
                    view.link_match(tracker, item.clone(), cx)
                }))
        });

        div()
            .flex()
            .flex_col()
            .gap(u(8.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(self.search_input.clone()))
                    .child(
                        chip_button(SharedString::from(format!("cancel-{tracker}")), "Cancel", false)
                            .on_click(cx.listener(|view, _, _, cx| {
                                view.active_search = None;
                                view.hits.clear();
                                view.notice = SharedString::default();
                                cx.notify();
                            })),
                    ),
            )
            .children(hit_rows)
            .into_any_element()
    }
}

impl Render for TrackerPanel {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sync_err = self.store.read(cx).track_error.clone();
        for tid in track::ALL_SERVICES.into_iter().filter(|t| track::is_configured(*t)) {
            if let Some(entry) = self.linked_track(tid, cx) {
                self.ensure_chapter_input(&entry, cx);
            }
        }

        let cards: Vec<AnyElement> = track::ALL_SERVICES
            .into_iter()
            .filter(|t| track::is_configured(*t))
            .map(|tid| {
                let authed = self.store.read(cx).login(tid).is_some();
                let body = if self.active_search == Some(tid) {
                    self.render_search_hits(tid, cx)
                } else if let Some(entry) = self.linked_track(tid, cx) {
                    self.render_linked_card(entry, cx)
                } else if authed {
                    chip_button(
                        SharedString::from(format!("find-{tid}")),
                        format!("Find on {}", track::service_label(tid)),
                        true,
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        let title = view.series_title.clone();
                        view.search_input.update(cx, |i, _| i.text = title);
                        view.query_tracker(tid, cx);
                    }))
                    .into_any_element()
                } else {
                    div()
                        .text_size(u(13.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(format!(
                            "Connect {} in Settings before tracking this title.",
                            track::service_label(tid)
                        ))
                        .into_any_element()
                };

                div()
                    .p(u(16.0))
                    .rounded(u(R_LG))
                    .bg(crate::rgb(CLR_BG))
                    .border_1()
                    .border_color(crate::rgb(CLR_RULE))
                    .flex()
                    .flex_col()
                    .gap(u(12.0))
                    .child(
                        div()
                            .text_size(u(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child(track::service_label(tid)),
                    )
                    .child(body)
                    .into_any_element()
            })
            .collect();

        div()
            .id("tracking")
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|view, _, _, cx| {
                for tid in view.chapter_inputs.keys().copied().collect::<Vec<_>>() {
                    view.apply_chapter_input(tid, cx);
                }
            }))
            .absolute()
            .inset_0()
            .bg(crate::surface_elevated())
            .border_l_1()
            .border_color(crate::rgb(CLR_LINE))
            .shadow(crate::shadow_floating())
            .flex()
            .flex_col()
            .child(
                div()
                    .px(u(24.0))
                    .pt(u(24.0))
                    .pb(u(12.0))
                    .flex()
                    .items_center()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(u(17.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child("Tracking"),
                    )
                    .child(
                        chip_button("tracking-close", "Close", false)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissSheet))),
                    ),
            )
            .child(
                div()
                    .id("tracking-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(u(24.0))
                    .pb(u(24.0))
                    .flex()
                    .flex_col()
                    .gap(u(12.0))
                    .when(!self.notice.is_empty(), |d| {
                        d.child(
                            div()
                                .py(u(6.0))
                                .text_size(u(13.0))
                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                .child(self.notice.clone()),
                        )
                    })
                    .when_some(sync_err, |d, err| {
                        d.child(
                            div()
                                .py(u(6.0))
                                .text_size(u(13.0))
                                .text_color(crate::rgb(crate::DANGER))
                                .child(err),
                        )
                    })
                    .children(cards)
                    .child(
                        div()
                            .pt(u(6.0))
                            .text_size(u(12.0))
                            .text_color(crate::rgb(CLR_FAINT))
                            .child("Reading progress syncs to linked trackers and carries over via SyncYomi."),
                    ),
            )
    }
}

fn field_caption(label: &'static str) -> impl IntoElement {
    div()
        .font_family(crate::fonts::mono())
        .text_size(u(10.5))
        .text_color(crate::rgb(CLR_FAINT))
        .child(label)
}
