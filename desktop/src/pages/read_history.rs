//! Reading activity timeline grouped by calendar day.

use crate::browse::OpenSeries;
use crate::covers::{CoverStore, CoverSource, cover};
use crate::images::TextureCache;
use crate::library::ResumeReading;
use crate::registry::ExtensionRegistry;
use crate::store::{LibraryEntry, LibraryStore, ago, epoch_ms};
use crate::{CLR_ACCENT, CLR_ACCENT_FG, CLR_BODY, CLR_FAINT, CLR_HOVER, CLR_MUTED, CLR_RULE, CLR_SURFACE, CLR_TEXT, u};
use gpui::{
    AnyElement, Context, Entity, EventEmitter, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Render, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder, px,
};
use std::sync::Arc;

pub struct ReadingLog {
    store: Entity<LibraryStore>,
    registry: Entity<ExtensionRegistry>,
    cache: Entity<TextureCache>,
    covers: CoverStore,
    entries: Vec<LibraryEntry>,
    rev: u64,
    built_at: Option<u64>,
    _sub: Subscription,
}

impl EventEmitter<ResumeReading> for ReadingLog {}
impl EventEmitter<OpenSeries> for ReadingLog {}

impl ReadingLog {
    pub fn new(
        store: Entity<LibraryStore>,
        registry: Entity<ExtensionRegistry>,
        cache: Entity<TextureCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub = cx.observe(&store, |this, _, cx| {
            this.rev += 1;
            cx.notify();
        });
        Self {
            store,
            registry,
            cache,
            covers: CoverStore::default(),
            entries: Vec::new(),
            rev: 0,
            built_at: None,
            _sub: sub,
        }
    }

    fn entry_row(&mut self, idx: usize, now: i64, cx: &mut Context<Self>) -> AnyElement {
        let is_novel = self.entries[idx].is_novel();
        let src = self.registry.read(cx).source(&self.entries[idx].source);
        let thumb_url = self.entries[idx].manga["thumbnailUrl"].as_str().map(str::to_string);
        let cover_src = if is_novel {
            Some(CoverSource::RemoteCover)
        } else {
            src.map(CoverSource::Cover)
        };
        let art = self
            .covers
            .get(&self.cache, cover_src, thumb_url.as_deref(), |v: &mut ReadingLog| &mut v.covers, cx);
        let item = &self.entries[idx];
        let Some(prog) = item.progress.clone() else {
            return div().into_any_element();
        };
        let series_title = item.title().to_string();
        let ch_label = prog.ep_title.clone();
        let page_info = format!("p. {} / {}", prog.page + 1, prog.pages);
        let when_label = ago(prog.at, now);

        let timeline_line = div()
            .absolute()
            .left(u(9.0))
            .top_0()
            .bottom_0()
            .w(px(1.0))
            .bg(crate::rgb(CLR_RULE));
        let timeline_dot = div()
            .absolute()
            .left(u(6.0))
            .top(u(30.0))
            .size(u(7.5))
            .rounded_full()
            .bg(crate::rgb(CLR_ACCENT))
            .shadow(crate::shadow_accent_dot());

        let title_link = div()
            .id(("history-title", idx))
            .max_w_full()
            .text_size(u(14.5))
            .font_weight(FontWeight::MEDIUM)
            .text_color(crate::rgb(CLR_TEXT))
            .truncate()
            .group_hover("history-row", |style| style.text_color(crate::rgb(CLR_ACCENT_FG)))
            .child(series_title.clone())
            .on_click(cx.listener(move |this, _, _, cx| {
                let entry = &this.entries[idx];
                let source = this.registry.read(cx).resolve_source_or_stub(&entry.source, &entry.origin_label);
                cx.emit(OpenSeries {
                    source,
                    manga: entry.manga.clone(),
                });
                cx.stop_propagation();
            }));

        div()
            .id(("history", idx))
            .group("history-row")
            .relative()
            .w_full()
            .mb(u(8.0))
            .flex()
            .items_center()
            .gap(u(14.0))
            .pl(u(26.0))
            .pr(u(14.0))
            .py(u(12.0))
            .rounded(u(crate::R_LG))
            .border_1()
            .border_color(crate::rgb(CLR_RULE))
            .bg(crate::surface_sheen())
            .shadow(crate::shadow_card())
            .cursor_pointer()
            .hover(|style| {
                style
                    .bg(crate::rgb(CLR_HOVER))
                    .border_color(crate::rgb(crate::CLR_LINE))
                    .shadow(crate::shadow_card_hover())
            })
            .child(timeline_line)
            .child(timeline_dot)
            .child(
                div()
                    .flex_none()
                    .rounded(u(crate::R_SM))
                    .overflow_hidden()
                    .child(cover(art, &series_title, 42.0, 60.0, 0)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(title_link)
                    .child(
                        div()
                            .mt(u(2.0))
                            .text_size(u(13.0))
                            .text_color(crate::rgb(CLR_BODY))
                            .truncate()
                            .child(ch_label),
                    ),
            )
            .child(
                div()
                    .w(u(104.0))
                    .flex_none()
                    .font_family(crate::fonts::mono())
                    .text_size(u(11.5))
                    .text_color(crate::rgb(CLR_FAINT))
                    .child(page_info),
            )
            .child(
                div()
                    .w(u(76.0))
                    .flex_none()
                    .font_family(crate::fonts::mono())
                    .text_size(u(11.5))
                    .text_color(crate::rgb(CLR_FAINT))
                    .child(when_label),
            )
            .child(
                crate::history_trash_btn(("history-rm", idx), "history-row", false).on_click(
                    cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        let (src_id, url) = {
                            let entry = &this.entries[idx];
                            (entry.source.clone(), entry.url().to_string())
                        };
                        this.store.update(cx, |st, cx| st.drop_history_entry(&src_id, &url, cx));
                    }),
                ),
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                let entry = &this.entries[idx];
                let resolved = if entry.is_novel() {
                    Some(
                        this.registry
                            .read(cx)
                            .resolve_source_or_stub(&entry.source, &entry.origin_label),
                    )
                } else {
                    this.registry.read(cx).source(&entry.source)
                };
                let (Some(source), Some(ch_idx)) = (resolved, entry.active_chapter_idx()) else {
                    return;
                };
                let pg = entry.progress.as_ref().map_or(0, |p| p.page);
                cx.emit(ResumeReading {
                    source,
                    manga: entry.manga.clone(),
                    chapters: entry.chapters.clone(),
                    index: ch_idx,
                    page: pg,
                });
            }))
            .into_any_element()
    }
}

impl Render for ReadingLog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let undo_count = self.store.read(cx).undo_records().len();
        if self.built_at != Some(self.rev) {
            let st = self.store.read(cx);
            self.entries = st
                .history()
                .into_iter()
                .filter(|s| !st.is_entry_hidden(crate::store::ContentArea::ReadingLog, s))
                .cloned()
                .map(|mut s| {
                    s.chapters = Arc::new(s.visible());
                    s.muted_groups.clear();
                    s.groups_locked = true;
                    s
                })
                .collect();
            self.built_at = Some(self.rev);
        }

        let count = self.entries.len();
        let now = epoch_ms();
        let mut sections: Vec<(String, Vec<usize>)> = Vec::new();
        for idx in 0..count {
            let ts = self.entries[idx].progress.as_ref().map_or(0, |p| p.at);
            let label = format_day_heading(ts, now);
            match sections.last_mut() {
                Some((prev, list)) if *prev == label => list.push(idx),
                _ => sections.push((label, vec![idx])),
            }
        }

        let rendered_groups: Vec<AnyElement> = sections
            .into_iter()
            .map(|(header, indices)| {
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .items_center()
                            .gap(u(10.0))
                            .pt(u(14.0))
                            .pb(u(8.0))
                            .child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(10.5))
                                    .text_color(crate::rgb(CLR_ACCENT_FG))
                                    .child(header),
                            )
                            .child(div().flex_1().h(px(1.0)).bg(crate::rgb(CLR_RULE))),
                    )
                    .children(indices.into_iter().map(|i| self.entry_row(i, now, cx)))
                    .into_any_element()
            })
            .collect();

        let actions = if count > 0 {
            vec![
                crate::catalog::chip_button("clear-history", "Clear all", false)
                    .on_click(cx.listener(|this, _, _, cx| this.store.update(cx, |s, cx| s.purge_history(cx))))
                    .into_any_element(),
            ]
        } else {
            Vec::new()
        };

        crate::screen_frame("history")
            .child(crate::screen_banner("History", format!("{count} series"), actions))
            .when(undo_count > 0, |el| {
                el.child(div().mb(u(8.0)).child(crate::undo_toast_banner("hist", self.store.clone(), undo_count)))
            })
            .children((count == 0).then(|| {
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .pt(u(24.0))
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(10.5))
                            .text_color(crate::rgb(CLR_FAINT))
                            .child("READING LOG"),
                    )
                    .child(div().text_size(u(15.0)).text_color(crate::rgb(CLR_MUTED)).child("Nothing read yet."))
            }))
            .child(div().w_full().flex().flex_col().children(rendered_groups))
    }
}

fn format_day_heading(ms: i64, now: i64) -> String {
    const WEEKDAY_TAGS: [&str; 7] = ["THU", "FRI", "SAT", "SUN", "MON", "TUE", "WED"];
    const MONTH_TAGS: [&str; 12] = [
        "JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC",
    ];
    let target = crate::manga::format_iso_date(ms);
    if target == crate::manga::format_iso_date(now) {
        return "TODAY".into();
    }
    if target == crate::manga::format_iso_date(now - 86_400_000) {
        return "YESTERDAY".into();
    }
    let m_idx = target
        .get(5..7)
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(1)
        .saturating_sub(1)
        .min(11);
    let dom = target
        .get(8..10)
        .map(|s| s.trim_start_matches('0'))
        .unwrap_or("1");
    let dow = WEEKDAY_TAGS[ms.div_euclid(86_400_000).rem_euclid(7) as usize];
    format!("{dow} {dom} {}", MONTH_TAGS[m_idx])
}
