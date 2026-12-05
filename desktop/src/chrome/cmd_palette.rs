//! Command palette (`⌘K` / `Ctrl+K`) for instant navigation, series jumping, and search.

use crate::controls::{InputSignal, InputField};
use crate::*;
use gpui::{Animation, AnimationExt};

#[derive(Clone)]
enum PaletteCmd {
    OpenSeries { source_id: String, url: String },
    OpenSource(String),
    GoTab(Tab),
    SearchCurrentSource(String),
    SearchEverySource(String),
    RunSync,
    FlipTheme,
}

struct PaletteItem {
    group: &'static str,
    label: String,
    hint: String,
    cmd: PaletteCmd,
}

pub struct CommandPalette {
    query: Entity<InputField>,
    active_ix: usize,
    _sub: Subscription,
}

impl Root {
    pub(crate) fn show_cmd_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = cx.new(|cx| {
            let mut input = InputField::new("Jump to series, source, or action…", cx);
            input.icon = false;
            input
        });
        query.update(cx, |input, cx| input.focus(window, cx));
        let sub = cx.subscribe_in(&query, window, |root, _, _: &InputSignal, window, cx| {
            root.run_palette_cmd(None, window, cx);
        });
        self.palette = Some(CommandPalette {
            query,
            active_ix: 0,
            _sub: sub,
        });
        cx.notify();
    }

    fn dismiss_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn collect_palette_items(&self, cx: &App) -> Vec<PaletteItem> {
        let Some(palette) = &self.palette else {
            return Vec::new();
        };
        let raw = palette.query.read(cx).text.trim().to_string();
        let needle = raw.to_lowercase();
        let matches = |haystack: &str| needle.is_empty() || haystack.to_lowercase().contains(&needle);

        let store = self.store.read(cx);
        let mut items: Vec<PaletteItem> = store
            .library()
            .into_iter()
            .filter(|s| !store.is_entry_hidden(crate::store::ContentArea::LibraryView, s))
            .filter(|s| matches(s.title()) || matches(&s.origin_label))
            .map(|s| PaletteItem {
                group: "YOUR SERIES",
                label: s.title().to_string(),
                hint: match s.unread() {
                    0 => s.origin_label.clone(),
                    n => format!("{n} new"),
                },
                cmd: PaletteCmd::OpenSeries {
                    source_id: s.source.clone(),
                    url: s.url().to_string(),
                },
            })
            .collect();

        items.extend(
            self.registry
                .read(cx)
                .browsable(store)
                .into_iter()
                .filter(|s| matches(&format!("Browse {}", s.name)))
                .map(|s| PaletteItem {
                    group: "BROWSE",
                    label: format!("Browse {}", s.name),
                    hint: s.lang.clone(),
                    cmd: PaletteCmd::OpenSource(s.id),
                }),
        );

        let static_cmds = [
            ("Home", PaletteCmd::GoTab(Tab::LibraryView), ""),
            ("Library", PaletteCmd::GoTab(Tab::Library), ""),
            ("Feed", PaletteCmd::GoTab(Tab::Updates), ""),
            ("Explore", PaletteCmd::GoTab(Tab::DiscoverView), ""),
            ("Search every source", PaletteCmd::GoTab(Tab::Search), ""),
            ("Downloads", PaletteCmd::GoTab(Tab::DownloadManager), ""),
            ("Extensions", PaletteCmd::GoTab(Tab::Extensions), ""),
            (
                "Settings",
                PaletteCmd::GoTab(Tab::PreferencesView),
                if cfg!(target_os = "macos") { "⌘," } else { "" },
            ),
            ("Sync now", PaletteCmd::RunSync, "SyncYomi"),
            ("Toggle light / dark theme", PaletteCmd::FlipTheme, "⌘⇧L"),
        ];

        items.extend(
            static_cmds
                .into_iter()
                .filter(|(label, _, _)| matches(label))
                .map(|(label, cmd, hint)| PaletteItem {
                    group: "GO TO",
                    label: label.to_string(),
                    hint: hint.to_string(),
                    cmd,
                }),
        );

        if !raw.is_empty() {
            let active_source = self
                .browse
                .read(cx)
                .source_id()
                .and_then(|id| self.registry.read(cx).source(id))
                .map(|s| s.name);

            items.push(PaletteItem {
                group: "SEARCH",
                label: format!("Search every source for “{raw}”"),
                hint: "⏎".into(),
                cmd: PaletteCmd::SearchEverySource(raw.clone()),
            });
            if let Some(name) = active_source {
                items.push(PaletteItem {
                    group: "SEARCH",
                    label: format!("Search {name} for “{raw}”"),
                    hint: String::new(),
                    cmd: PaletteCmd::SearchCurrentSource(raw),
                });
            }
        }

        items
    }

    fn run_palette_cmd(
        &mut self,
        picked: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let items = self.collect_palette_items(cx);
        let ix = picked
            .unwrap_or_else(|| self.palette.as_ref().map_or(0, |p| p.active_ix))
            .min(items.len().saturating_sub(1));
        let Some(cmd) = items.get(ix).map(|item| item.cmd.clone()) else {
            return;
        };
        self.dismiss_palette(window, cx);

        match cmd {
            PaletteCmd::OpenSeries { source_id, url } => {
                let Some(series) = self.store.read(cx).get(&source_id, &url).cloned() else {
                    return;
                };
                self.show(Tab::LibraryView, window, cx);
                let source = self
                    .registry
                    .read(cx)
                    .resolve_source_or_stub(&series.source, &series.origin_label);
                self.show_series_drawer(
                    &browse::OpenSeries {
                        source,
                        manga: series.manga,
                    },
                    window,
                    cx,
                );
            }
            PaletteCmd::OpenSource(id) => {
                self.show(Tab::BrowseView, window, cx);
                self.browse.update(cx, |b, cx| b.select(&id, cx));
            }
            PaletteCmd::GoTab(tab) => self.show(tab, window, cx),
            PaletteCmd::RunSync => sync::run(self.store.clone(), cx),
            PaletteCmd::FlipTheme => {
                crate::toggle_theme();
                window.refresh();
            }
            PaletteCmd::SearchEverySource(q) => {
                self.show(Tab::Search, window, cx);
                self.global.update(cx, |g, cx| g.search(q, cx));
            }
            PaletteCmd::SearchCurrentSource(q) => {
                self.show(Tab::BrowseView, window, cx);
                let search = self.browse.read(cx).search.clone();
                search.update(cx, |input, cx| {
                    input.text = q;
                    cx.emit(InputSignal::Submit);
                });
            }
        }
    }

    pub(crate) fn palette(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let palette = self.palette.as_ref()?;
        let items = self.collect_palette_items(cx);
        let selected = palette.active_ix.min(items.len().saturating_sub(1));

        let mut list_rows: Vec<AnyElement> = Vec::with_capacity(items.len() + 4);
        let mut last_group = "";

        for (ix, item) in items.into_iter().enumerate() {
            if item.group != last_group {
                last_group = item.group;
                list_rows.push(
                    div()
                        .px(u(10.0))
                        .pt(u(10.0))
                        .pb(u(4.0))
                        .font_family(crate::fonts::mono())
                        .text_size(u(10.0))
                        .text_color(crate::rgb(CLR_FAINT))
                        .child(item.group)
                        .into_any_element(),
                );
            }
            let active = ix == selected;
            list_rows.push(
                div()
                    .id(("pick", ix))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(u(10.0))
                    .px(u(12.0))
                    .py(u(8.0))
                    .rounded(u(crate::R_SM))
                    .text_size(u(13.0))
                    .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_BODY }))
                    .when(active, |d| {
                        d.bg(crate::rgb(CLR_HOVER))
                            .font_weight(FontWeight::MEDIUM)
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top(u(6.0))
                                    .bottom(u(6.0))
                                    .w(u(2.0))
                                    .rounded_r(u(1.0))
                                    .bg(crate::rgb(CLR_ACCENT)),
                            )
                    })
                    .hover(|d| d.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                    .cursor_pointer()
                    .child(div().flex_1().min_w_0().truncate().child(item.label))
                    .when(!item.hint.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(crate::rgb(if active { CLR_ACCENT_FG } else { CLR_FAINT }))
                                .child(item.hint),
                        )
                    })
                    .on_click(cx.listener(move |root, _, window, cx| {
                        root.run_palette_cmd(Some(ix), window, cx)
                    }))
                    .into_any_element(),
            );
        }

        let empty = list_rows.is_empty();
        Some(
            div()
                .id("palette")
                .absolute()
                .inset_0()
                .bg(crate::rgba((crate::CLR_BG << 8) | 0x99))
                .flex()
                .justify_center()
                .pt(u(104.0))
                .occlude()
                .on_click(cx.listener(|root, _, window, cx| root.dismiss_palette(window, cx)))
                .capture_key_down(cx.listener(
                    move |root, ev: &gpui::KeyDownEvent, window, cx| {
                        let Some(p) = root.palette.as_mut() else { return };
                        match ev.keystroke.key.as_str() {
                            "escape" => root.dismiss_palette(window, cx),
                            "down" => p.active_ix = selected + 1,
                            "up" => p.active_ix = selected.saturating_sub(1),
                            _ => {
                                p.active_ix = 0;
                                return cx.notify();
                            }
                        }
                        cx.stop_propagation();
                        cx.notify();
                    },
                ))
                .child(
                    div()
                        .id("palette-box")
                        .w(u(640.0))
                        .max_w_full()
                        .max_h(u(520.0))
                        .flex()
                        .flex_col()
                        .rounded(u(crate::R_LG))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .bg(crate::rgb(CLR_SURFACE))
                        .shadow_lg()
                        .overflow_hidden()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .px(u(12.0))
                                .py(u(10.0))
                                .border_b_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .items_center()
                                .gap(u(8.0))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(crate::rgb(CLR_ACCENT))
                                        .child(">"),
                                )
                                .child(div().flex_1().min_w_0().child(palette.query.clone()))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.0))
                                        .text_color(crate::rgb(CLR_FAINT))
                                        .px(u(6.0))
                                        .py(u(2.0))
                                        .rounded(u(crate::R_XS))
                                        .border_1()
                                        .border_color(crate::rgb(CLR_RULE))
                                        .child("ESC"),
                                ),
                        )
                        .child(
                            div()
                                .id("palette-list")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .p(u(6.0))
                                .when(empty, |d| {
                                    d.child(
                                        div()
                                            .p(u(24.0))
                                            .flex()
                                            .justify_center()
                                            .text_color(crate::rgb(CLR_MUTED))
                                            .child("Nothing matches."),
                                    )
                                })
                                .children(list_rows),
                        )
                        .child(
                            div()
                                .px(u(14.0))
                                .py(u(8.0))
                                .border_t_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .bg(crate::rgb(CLR_BG))
                                .flex()
                                .items_center()
                                .justify_between()
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(crate::rgb(CLR_FAINT))
                                .child("↑↓ Navigate  ·  ↵ Open  ·  Esc Dismiss")
                                .child("KUROHA COMMAND"),
                        ),
                )
                .with_animation(
                    "palette-in",
                    Animation::new(std::time::Duration::from_millis(280))
                        .with_easing(gpui::ease_out_quint()),
                    |d, t| d.opacity(t).pt(u(104.0 + 12.0 * (1.0 - t))),
                ),
        )
    }
}
