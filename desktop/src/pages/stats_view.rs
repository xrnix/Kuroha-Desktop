//! Visual Reading Statistics dashboard (Swiss-editorial local analytics).

use crate::data::library_model::NOVEL_SOURCE_PREFIX;
use crate::store::{LibraryStore, epoch_ms};
use crate::{
    CLR_ACCENT, CLR_ACCENT_FG, CLR_BG, CLR_LINE, CLR_MUTED, CLR_RULE, CLR_SURFACE, CLR_TEXT,
    PAGE_BOTTOM, PAGE_PAD, PAGE_TOP, R_LG, R_MD, R_SM, fonts, rgb, screen_banner, u,
};
use gpui::{
    App, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, relative,
};
use std::collections::HashMap;

pub struct StatsView {
    store: Entity<LibraryStore>,
}

impl StatsView {
    pub fn new(store: Entity<LibraryStore>) -> Self {
        Self { store }
    }
}

impl Render for StatsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let st = self.store.read(cx);
        let all_entries = st.entries();
        let now = epoch_ms();
        let day_ms: i64 = 86_400_000;

        let mut total_library: usize = 0;
        let mut manga_count: usize = 0;
        let mut novel_count: usize = 0;
        let mut total_chapters_read: usize = 0;
        let mut total_chapters_known: usize = 0;
        let mut completed_series: usize = 0;
        let mut in_progress_series: usize = 0;
        let mut unread_series: usize = 0;
        let mut bookmarked_series: usize = 0;
        let mut tracked_series: usize = 0;
        let mut saved_bookmarks: usize = 0;

        let mut active_24h: usize = 0;
        let mut active_7d: usize = 0;
        let mut active_30d: usize = 0;
        let mut active_older: usize = 0;

        let mut genre_counts: HashMap<String, usize> = HashMap::new();
        let mut source_counts: HashMap<String, usize> = HashMap::new();
        let mut leaderboard: Vec<(String, String, usize, usize)> = Vec::new();

        for entry in all_entries {
            let read_here = entry.marks.values().filter(|&&v| v).count();
            let total_here = entry.chapters.len();
            total_chapters_read += read_here;
            total_chapters_known += total_here;
            saved_bookmarks += entry.saved_marks.len();

            if !entry.track_links.is_empty() {
                tracked_series += 1;
            }
            if entry.bookmarked {
                bookmarked_series += 1;
            }

            if let Some(cur) = &entry.progress {
                let age = (now - cur.at).max(0);
                if age <= day_ms {
                    active_24h += 1;
                } else if age <= day_ms * 7 {
                    active_7d += 1;
                } else if age <= day_ms * 30 {
                    active_30d += 1;
                } else {
                    active_older += 1;
                }
            }

            let src_label = if entry.origin_label.is_empty() {
                entry.source.clone()
            } else {
                entry.origin_label.clone()
            };

            if read_here > 0 {
                let title = entry
                    .title_override
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| entry.manga.get("title").and_then(|v| v.as_str()))
                    .unwrap_or("Untitled")
                    .to_string();
                leaderboard.push((title, src_label.clone(), read_here, total_here));
            }

            if entry.pinned {
                total_library += 1;
                if entry.source.starts_with(NOVEL_SOURCE_PREFIX) {
                    novel_count += 1;
                } else {
                    manga_count += 1;
                }

                *source_counts.entry(src_label).or_insert(0) += 1;

                if total_here > 0 && read_here >= total_here {
                    completed_series += 1;
                } else if read_here > 0 || entry.progress.is_some() {
                    in_progress_series += 1;
                } else {
                    unread_series += 1;
                }

                if let Some(genre_str) = entry.manga.get("genre").and_then(|v| v.as_str()) {
                    for g in genre_str
                        .split(',')
                        .map(|s| s.trim())
                        .filter(|s| !s.is_empty())
                    {
                        *genre_counts.entry(g.to_string()).or_insert(0) += 1;
                    }
                }
            }
        }

        leaderboard.sort_by(|a, b| b.2.cmp(&a.2).then_with(|| a.0.cmp(&b.0)));
        leaderboard.truncate(6);

        let mut top_genres: Vec<(String, usize)> = genre_counts.into_iter().collect();
        top_genres.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top_genres.truncate(8);
        let max_genre = top_genres.first().map(|(_, c)| *c).unwrap_or(1).max(1);
        let total_genre_tags: usize = top_genres.iter().map(|(_, c)| *c).sum::<usize>().max(1);

        let mut top_sources: Vec<(String, usize)> = source_counts.into_iter().collect();
        top_sources.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        top_sources.truncate(8);
        let max_source = top_sources.first().map(|(_, c)| *c).unwrap_or(1).max(1);
        let total_source_items = total_library.max(1);

        let est_hours = (total_chapters_read as f32 * 4.5) / 60.0;
        let avg_per_series = if total_library > 0 {
            total_chapters_read as f32 / total_library as f32
        } else {
            0.0
        };
        let completion_pct = if total_chapters_known > 0 {
            ((total_chapters_read as f32 / total_chapters_known as f32) * 100.0).min(100.0)
        } else {
            0.0
        };

        let status_denom = (completed_series + in_progress_series + unread_series).max(1) as f32;
        let completed_share = completed_series as f32 / status_denom;
        let progress_share = in_progress_series as f32 / status_denom;
        let unread_share = unread_series as f32 / status_denom;

        let activity_max = active_24h
            .max(active_7d)
            .max(active_30d)
            .max(active_older)
            .max(1);

        let kpi = |label: &'static str, value: String, sub: String, highlight: bool| {
            div()
                .rounded(u(R_LG))
                .border_1()
                .border_color(rgb(CLR_RULE))
                .bg(rgb(CLR_SURFACE))
                .p(u(18.0))
                .flex()
                .flex_col()
                .gap(u(6.0))
                .child(
                    div()
                        .font_family(fonts::mono())
                        .text_size(u(10.0))
                        .text_color(rgb(CLR_MUTED))
                        .child(label.to_uppercase()),
                )
                .child(
                    div()
                        .font_family(fonts::display())
                        .text_size(u(26.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(if highlight { CLR_ACCENT_FG } else { CLR_TEXT }))
                        .child(value),
                )
                .child(
                    div()
                        .text_size(u(12.0))
                        .text_color(rgb(CLR_MUTED))
                        .child(sub),
                )
        };

        let card_header = |title: &'static str, right: String| {
            div()
                .pb(u(10.0))
                .border_b_1()
                .border_color(rgb(CLR_RULE))
                .flex()
                .items_center()
                .justify_between()
                .child(
                    div()
                        .font_family(fonts::mono())
                        .text_size(u(10.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(CLR_TEXT))
                        .child(title.to_uppercase()),
                )
                .child(
                    div()
                        .font_family(fonts::mono())
                        .text_size(u(10.5))
                        .text_color(rgb(CLR_MUTED))
                        .child(right),
                )
        };

        let bar_card = |title: &'static str,
                        rows: Vec<(String, usize)>,
                        max_val: usize,
                        denom: usize,
                        empty_msg: &'static str| {
            let count_label = format!("{} shown", rows.len());
            div()
                .rounded(u(R_LG))
                .border_1()
                .border_color(rgb(CLR_RULE))
                .bg(rgb(CLR_SURFACE))
                .p(u(20.0))
                .flex()
                .flex_col()
                .gap(u(12.0))
                .child(card_header(title, count_label))
                .when(rows.is_empty(), |d| {
                    d.child(
                        div()
                            .py(u(18.0))
                            .text_size(u(12.5))
                            .text_color(rgb(CLR_MUTED))
                            .child(empty_msg),
                    )
                })
                .children(rows.into_iter().map(|(label, count)| {
                    let frac = (count as f32 / max_val as f32).clamp(0.04, 1.0);
                    let pct = ((count as f32 / denom as f32) * 100.0).round() as usize;
                    div()
                        .flex()
                        .flex_col()
                        .gap(u(5.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(u(8.0))
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .text_size(u(12.5))
                                        .text_color(rgb(CLR_TEXT))
                                        .child(SharedString::from(label)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(u(8.0))
                                        .child(
                                            div()
                                                .font_family(fonts::mono())
                                                .text_size(u(11.0))
                                                .text_color(rgb(CLR_MUTED))
                                                .child(format!("{pct}%")),
                                        )
                                        .child(
                                            div()
                                                .min_w(u(26.0))
                                                .flex()
                                                .justify_end()
                                                .font_family(fonts::mono())
                                                .text_size(u(11.5))
                                                .font_weight(FontWeight::MEDIUM)
                                                .text_color(rgb(CLR_TEXT))
                                                .child(count.to_string()),
                                        ),
                                ),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(u(5.0))
                                .rounded_full()
                                .bg(rgb(CLR_BG))
                                .child(
                                    div()
                                        .h_full()
                                        .rounded_full()
                                        .bg(rgb(CLR_ACCENT))
                                        .w(relative(frac)),
                                ),
                        )
                }))
        };

        let status_row = |swatch: u32, label: &'static str, count: usize, share: f32| {
            let pct = (share * 100.0).round() as usize;
            div()
                .flex()
                .items_center()
                .justify_between()
                .py(u(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(8.0))
                        .child(div().size(u(8.0)).rounded_full().bg(rgb(swatch)))
                        .child(
                            div()
                                .text_size(u(12.5))
                                .text_color(rgb(CLR_TEXT))
                                .child(label),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(10.0))
                        .child(
                            div()
                                .font_family(fonts::mono())
                                .text_size(u(11.0))
                                .text_color(rgb(CLR_MUTED))
                                .child(format!("{pct}%")),
                        )
                        .child(
                            div()
                                .min_w(u(28.0))
                                .flex()
                                .justify_end()
                                .font_family(fonts::mono())
                                .text_size(u(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(CLR_TEXT))
                                .child(count.to_string()),
                        ),
                )
        };

        let activity_col = |label: &'static str, count: usize, max_v: usize, accent: bool| {
            let h_frac = (count as f32 / max_v as f32).clamp(0.08, 1.0);
            div()
                .flex_1()
                .flex()
                .flex_col()
                .items_center()
                .gap(u(6.0))
                .child(
                    div()
                        .font_family(fonts::mono())
                        .text_size(u(12.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(if accent && count > 0 { CLR_ACCENT_FG } else { CLR_TEXT }))
                        .child(count.to_string()),
                )
                .child(
                    div()
                        .w_full()
                        .h(u(68.0))
                        .rounded(u(R_SM))
                        .bg(rgb(CLR_BG))
                        .border_1()
                        .border_color(rgb(CLR_RULE))
                        .flex()
                        .items_end()
                        .p(u(3.0))
                        .child(
                            div()
                                .w_full()
                                .h(relative(if count == 0 { 0.06 } else { h_frac }))
                                .rounded(u(3.0))
                                .bg(rgb(if accent && count > 0 {
                                    CLR_ACCENT
                                } else if count > 0 {
                                    CLR_LINE
                                } else {
                                    CLR_RULE
                                })),
                        ),
                )
                .child(
                    div()
                        .font_family(fonts::mono())
                        .text_size(u(10.0))
                        .text_color(rgb(CLR_MUTED))
                        .child(label),
                )
        };

        let status_card = div()
            .rounded(u(R_LG))
            .border_1()
            .border_color(rgb(CLR_RULE))
            .bg(rgb(CLR_SURFACE))
            .p(u(20.0))
            .flex()
            .flex_col()
            .gap(u(14.0))
            .child(card_header(
                "Library Breakdown",
                format!("{total_library} pinned"),
            ))
            .child(
                div()
                    .w_full()
                    .h(u(8.0))
                    .rounded_full()
                    .bg(rgb(CLR_BG))
                    .overflow_hidden()
                    .flex()
                    .gap(u(2.0))
                    .when(completed_series > 0, |d| {
                        d.child(div().h_full().bg(rgb(CLR_ACCENT)).w(relative(completed_share)))
                    })
                    .when(in_progress_series > 0, |d| {
                        d.child(div().h_full().bg(rgb(CLR_TEXT)).w(relative(progress_share)))
                    })
                    .when(unread_series > 0, |d| {
                        d.child(div().h_full().bg(rgb(CLR_LINE)).w(relative(unread_share)))
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(2.0))
                    .child(status_row(CLR_ACCENT, "Completed", completed_series, completed_share))
                    .child(status_row(CLR_TEXT, "In Progress", in_progress_series, progress_share))
                    .child(status_row(CLR_LINE, "Unread", unread_series, unread_share)),
            )
            .child(
                div()
                    .pt(u(10.0))
                    .border_t_1()
                    .border_color(rgb(CLR_RULE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .font_family(fonts::mono())
                    .text_size(u(11.0))
                    .text_color(rgb(CLR_MUTED))
                    .child(format!("{bookmarked_series} bookmarked · {saved_bookmarks} saved pages"))
                    .child(format!("{manga_count} manga / {novel_count} novel")),
            );

        let activity_card = div()
            .rounded(u(R_LG))
            .border_1()
            .border_color(rgb(CLR_RULE))
            .bg(rgb(CLR_SURFACE))
            .p(u(20.0))
            .flex()
            .flex_col()
            .gap(u(14.0))
            .child(card_header(
                "Reading Recency",
                format!("{} history items", all_entries.len()),
            ))
            .child(
                div()
                    .w_full()
                    .flex()
                    .items_end()
                    .gap(u(10.0))
                    .child(activity_col("24H", active_24h, activity_max, true))
                    .child(activity_col("7 DAYS", active_7d, activity_max, false))
                    .child(activity_col("30 DAYS", active_30d, activity_max, false))
                    .child(activity_col("EARLIER", active_older, activity_max, false)),
            )
            .child(
                div()
                    .pt(u(10.0))
                    .border_t_1()
                    .border_color(rgb(CLR_RULE))
                    .flex()
                    .items_center()
                    .justify_between()
                    .font_family(fonts::mono())
                    .text_size(u(11.0))
                    .text_color(rgb(CLR_MUTED))
                    .child(format!("{tracked_series} linked to trackers"))
                    .child(format!("avg {avg_per_series:.1} ch / title")),
            );

        let leaderboard_card = div()
            .rounded(u(R_LG))
            .border_1()
            .border_color(rgb(CLR_RULE))
            .bg(rgb(CLR_SURFACE))
            .p(u(20.0))
            .flex()
            .flex_col()
            .gap(u(10.0))
            .child(card_header(
                "Most Read Series",
                format!("top {}", leaderboard.len()),
            ))
            .when(leaderboard.is_empty(), |d| {
                d.child(
                    div()
                        .py(u(16.0))
                        .text_size(u(12.5))
                        .text_color(rgb(CLR_MUTED))
                        .child("Start reading chapters to populate your leaderboard."),
                )
            })
            .children(leaderboard.into_iter().enumerate().map(|(ix, (title, src, read, total))| {
                let frac = if total > 0 {
                    (read as f32 / total as f32).clamp(0.03, 1.0)
                } else {
                    1.0
                };
                div()
                    .py(u(6.0))
                    .when(ix > 0, |d| d.border_t_1().border_color(rgb(CLR_RULE)))
                    .flex()
                    .items_center()
                    .gap(u(12.0))
                    .child(
                        div()
                            .w(u(24.0))
                            .font_family(fonts::mono())
                            .text_size(u(11.0))
                            .text_color(rgb(if ix == 0 { CLR_ACCENT_FG } else { CLR_MUTED }))
                            .child(format!("{:02}", ix + 1)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(4.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(u(10.0))
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(u(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(rgb(CLR_TEXT))
                                            .child(SharedString::from(title)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(u(8.0))
                                            .child(
                                                div()
                                                    .px(u(7.0))
                                                    .py(u(2.0))
                                                    .rounded(u(R_MD))
                                                    .bg(rgb(CLR_BG))
                                                    .border_1()
                                                    .border_color(rgb(CLR_RULE))
                                                    .font_family(fonts::mono())
                                                    .text_size(u(10.0))
                                                    .text_color(rgb(CLR_MUTED))
                                                    .child(SharedString::from(src)),
                                            )
                                            .child(
                                                div()
                                                    .min_w(u(64.0))
                                                    .flex()
                                                    .justify_end()
                                                    .font_family(fonts::mono())
                                                    .text_size(u(11.5))
                                                    .text_color(rgb(CLR_TEXT))
                                                    .child(if total > 0 {
                                                        format!("{read} / {total}")
                                                    } else {
                                                        format!("{read} ch")
                                                    }),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(u(4.0))
                                    .rounded_full()
                                    .bg(rgb(CLR_BG))
                                    .child(
                                        div()
                                            .h_full()
                                            .rounded_full()
                                            .bg(rgb(if ix == 0 { CLR_ACCENT } else { CLR_LINE }))
                                            .w(relative(frac)),
                                    ),
                            ),
                    )
            }));

        div()
            .id("stats-page-scroll")
            .size_full()
            .overflow_y_scroll()
            .bg(rgb(CLR_BG))
            .px(u(PAGE_PAD))
            .pt(u(PAGE_TOP))
            .pb(u(PAGE_BOTTOM))
            .flex()
            .flex_col()
            .gap(u(18.0))
            .child(screen_banner(
                "Reading Statistics",
                "Local reading insights across your library, activity, genres, and sources.",
                vec![],
            ))
            .child(
                div()
                    .w_full()
                    .grid()
                    .grid_cols(4)
                    .gap(u(12.0))
                    .child(kpi(
                        "Library Titles",
                        total_library.to_string(),
                        format!("{manga_count} manga · {novel_count} novels"),
                        false,
                    ))
                    .child(kpi(
                        "Chapters Read",
                        total_chapters_read.to_string(),
                        format!("of {total_chapters_known} indexed"),
                        true,
                    ))
                    .child(kpi(
                        "Reading Time",
                        format!("{est_hours:.1}h"),
                        format!("~4.5 min/ch · {avg_per_series:.1} avg"),
                        false,
                    ))
                    .child(kpi(
                        "Completion",
                        format!("{completion_pct:.0}%"),
                        format!("{completed_series} finished · {in_progress_series} active"),
                        false,
                    )),
            )
            .child(
                div()
                    .w_full()
                    .grid()
                    .grid_cols(2)
                    .gap(u(16.0))
                    .child(status_card)
                    .child(activity_card),
            )
            .child(leaderboard_card)
            .child(
                div()
                    .w_full()
                    .grid()
                    .grid_cols(2)
                    .gap(u(16.0))
                    .child(bar_card(
                        "Top Genres",
                        top_genres,
                        max_genre,
                        total_genre_tags,
                        "Pin series with genre metadata to see genre distribution.",
                    ))
                    .child(bar_card(
                        "Top Sources",
                        top_sources,
                        max_source,
                        total_source_items,
                        "Pin series from sources to see source distribution.",
                    )),
            )
            .into_any_element()
    }
}
