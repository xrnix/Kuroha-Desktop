//! Command palette (`⌘K` / `Ctrl+K`) for instant navigation, series jumping, and search.

use crate::controls::{InputField, InputSignal};
use crate::*;
use gpui::{AnimationExt, ScrollHandle};
use std::collections::HashSet;

#[derive(Clone, Copy, PartialEq, Eq)]
enum PaletteScope {
    All,
    Series,
    Sources,
    Actions,
}

impl PaletteScope {
    const ALL: [Self; 4] = [Self::All, Self::Series, Self::Sources, Self::Actions];

    fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Series => "Series",
            Self::Sources => "Sources",
            Self::Actions => "Actions",
        }
    }

    fn next(self) -> Self {
        match self {
            Self::All => Self::Series,
            Self::Series => Self::Sources,
            Self::Sources => Self::Actions,
            Self::Actions => Self::All,
        }
    }
}

#[derive(Clone)]
enum PaletteCmd {
    ResumeSeries { source_id: String, url: String },
    OpenSeries { source_id: String, url: String },
    OpenSource(String),
    GoTab(Tab),
    SearchCurrentSource(String),
    SearchEverySource(String),
    SurpriseMe,
    RunSync,
    FlipTheme,
    CycleColorScheme,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ItemKind {
    Resume,
    Series,
    Source,
    Action,
    Navigate,
    Search,
}

impl ItemKind {
    fn glyph(self) -> &'static str {
        match self {
            Self::Resume => "▶",
            Self::Series => "◆",
            Self::Source => "◎",
            Self::Action => "✦",
            Self::Navigate => "↗",
            Self::Search => "⌕",
        }
    }
}

struct PaletteItem {
    group: String,
    kind: ItemKind,
    label: String,
    subtitle: String,
    hint: String,
    accent_hint: bool,
    nsfw_badge: bool,
    cmd: PaletteCmd,
}

pub struct CommandPalette {
    query: Entity<InputField>,
    scope: PaletteScope,
    active_ix: usize,
    scroll: ScrollHandle,
    _sub: Subscription,
}

fn match_score(needle: &str, haystack: &str) -> u8 {
    if needle.is_empty() {
        return 1;
    }
    let hay = haystack.to_lowercase();
    if hay == needle {
        3
    } else if hay.starts_with(needle)
        || hay
            .split(|c: char| !c.is_alphanumeric())
            .any(|word| word.starts_with(needle))
    {
        2
    } else if hay.contains(needle) {
        1
    } else {
        0
    }
}

impl Root {
    pub(crate) fn show_cmd_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let query = cx.new(|cx| {
            let mut input =
                InputField::new("Search series, @sources, >actions, or any title…", cx);
            input.icon = false;
            input
        });
        query.update(cx, |input, cx| input.focus(window, cx));
        let sub = cx.subscribe_in(&query, window, |root, _, _: &InputSignal, window, cx| {
            root.run_palette_cmd(None, window, cx);
        });
        self.palette = Some(CommandPalette {
            query,
            scope: PaletteScope::All,
            active_ix: 0,
            scroll: ScrollHandle::new(),
            _sub: sub,
        });
        cx.notify();
    }

    fn dismiss_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn parse_palette_query(raw: &str, base_scope: PaletteScope) -> (PaletteScope, String, bool) {
        let trimmed = raw.trim();
        if let Some(rest) = trimmed.strip_prefix('@') {
            (PaletteScope::Sources, rest.trim().to_string(), true)
        } else if let Some(rest) = trimmed.strip_prefix('>') {
            (PaletteScope::Actions, rest.trim().to_string(), true)
        } else if let Some(rest) = trimmed.strip_prefix('#') {
            (PaletteScope::Series, rest.trim().to_string(), true)
        } else {
            (base_scope, trimmed.to_string(), false)
        }
    }

    fn collect_palette_items(&self, cx: &App) -> (Vec<PaletteItem>, PaletteScope, usize, usize) {
        let Some(palette) = &self.palette else {
            return (Vec::new(), PaletteScope::All, 0, 0);
        };
        let raw_input = palette.query.read(cx).text.clone();
        let (scope, query_text, used_prefix) = Self::parse_palette_query(&raw_input, palette.scope);
        let needle = query_text.to_lowercase();
        let is_empty = needle.is_empty();

        let store = self.store.read(cx);
        let registry = self.registry.read(cx);

        let all_browsable = registry.browsable(store);
        let total_sources = all_browsable.len();
        let all_library: Vec<_> = store
            .library()
            .into_iter()
            .filter(|s| !store.is_entry_hidden(crate::store::ContentArea::LibraryView, s))
            .collect();
        let total_series = all_library.len();

        let mut items: Vec<PaletteItem> = Vec::new();
        let mut shown_series_keys: HashSet<(String, String)> = HashSet::new();

        // 1. Continue Reading (most recently read series)
        if matches!(scope, PaletteScope::All | PaletteScope::Series) {
            let mut recent_hits: Vec<(u8, PaletteItem)> = store
                .history()
                .into_iter()
                .filter(|s| !store.is_entry_hidden(crate::store::ContentArea::ReadingLog, s))
                .filter_map(|s| {
                    let score = match_score(&needle, s.title())
                        .max(match_score(&needle, &s.origin_label));
                    if score == 0 {
                        return None;
                    }
                    let subtitle = match &s.progress {
                        Some(p) if !p.ep_title.is_empty() => {
                            format!("{} · {}", p.ep_title, s.origin_label)
                        }
                        _ => s.origin_label.clone(),
                    };
                    let (hint, accent_hint) = match s.unread() {
                        n if n > 0 => (format!("{n} new"), true),
                        _ => match &s.progress {
                            Some(p) if p.page > 0 => (format!("p.{}", p.page + 1), false),
                            _ => ("Resume".into(), false),
                        },
                    };
                    Some((
                        score,
                        PaletteItem {
                            group: "CONTINUE READING".into(),
                            kind: ItemKind::Resume,
                            label: s.title().to_string(),
                            subtitle,
                            hint,
                            accent_hint,
                            nsfw_badge: explore::is_source_nsfw(registry, store, &s.source),
                            cmd: PaletteCmd::ResumeSeries {
                                source_id: s.source.clone(),
                                url: s.url().to_string(),
                            },
                        },
                    ))
                })
                .collect();

            if !is_empty {
                recent_hits.sort_by(|a, b| b.0.cmp(&a.0));
            }
            let recent_cap = if is_empty && scope == PaletteScope::All {
                4
            } else {
                8
            };
            for (_, item) in recent_hits.into_iter().take(recent_cap) {
                if let PaletteCmd::ResumeSeries { source_id, url } = &item.cmd {
                    shown_series_keys.insert((source_id.clone(), url.clone()));
                }
                items.push(item);
            }
        }

        // 2. Quick Actions (front-and-center in empty All view so the palette is immediately useful)
        let quick_actions = [
            (
                "Surprise me",
                "Open a random series from a random source",
                PaletteCmd::SurpriseMe,
                "Random",
                true,
                ItemKind::Action,
            ),
            (
                "Search every source",
                "Global search across installed extensions",
                PaletteCmd::GoTab(Tab::Search),
                "",
                false,
                ItemKind::Search,
            ),
            (
                "Sync now",
                "Sync library, shelves, and reading progress",
                PaletteCmd::RunSync,
                "Sync",
                false,
                ItemKind::Action,
            ),
            (
                "Toggle light / dark theme",
                "Switch Kuroha appearance",
                PaletteCmd::FlipTheme,
                "⌘⇧L",
                false,
                ItemKind::Action,
            ),
            (
                "Cycle color scheme",
                "Switch editorial palette",
                PaletteCmd::CycleColorScheme,
                "",
                false,
                ItemKind::Action,
            ),
            (
                "Open Reading Stats",
                "View library analytics, genres, and chapters read",
                PaletteCmd::GoTab(Tab::Stats),
                "Stats",
                false,
                ItemKind::Navigate,
            ),
        ];

        if matches!(scope, PaletteScope::All | PaletteScope::Actions) {
            let mut action_hits: Vec<(u8, PaletteItem)> = quick_actions
                .into_iter()
                .filter_map(|(label, sub, cmd, hint, accent_hint, kind)| {
                    let score = match_score(&needle, label).max(match_score(&needle, sub));
                    if score == 0 {
                        return None;
                    }
                    Some((
                        score,
                        PaletteItem {
                            group: "QUICK ACTIONS".into(),
                            kind,
                            label: label.to_string(),
                            subtitle: sub.to_string(),
                            hint: hint.to_string(),
                            accent_hint,
                            nsfw_badge: false,
                            cmd,
                        },
                    ))
                })
                .collect();
            if !is_empty {
                action_hits.sort_by(|a, b| b.0.cmp(&a.0));
            }
            items.extend(action_hits.into_iter().map(|(_, item)| item));
        }

        // 3. Library Series
        if matches!(scope, PaletteScope::All | PaletteScope::Series) {
            let mut lib_hits: Vec<(u8, PaletteItem)> = all_library
                .into_iter()
                .filter(|s| !shown_series_keys.contains(&(s.source.clone(), s.url().to_string())))
                .filter_map(|s| {
                    let score = match_score(&needle, s.title())
                        .max(match_score(&needle, &s.origin_label));
                    if score == 0 {
                        return None;
                    }
                    let unread = s.unread();
                    Some((
                        score,
                        PaletteItem {
                            group: "LIBRARY".into(),
                            kind: ItemKind::Series,
                            label: s.title().to_string(),
                            subtitle: s.origin_label.clone(),
                            hint: if unread > 0 {
                                format!("{unread} new")
                            } else {
                                String::new()
                            },
                            accent_hint: unread > 0,
                            nsfw_badge: explore::is_source_nsfw(registry, store, &s.source),
                            cmd: PaletteCmd::OpenSeries {
                                source_id: s.source.clone(),
                                url: s.url().to_string(),
                            },
                        },
                    ))
                })
                .collect();
            if !is_empty {
                lib_hits.sort_by(|a, b| b.0.cmp(&a.0));
            }
            let lib_cap = if is_empty && scope == PaletteScope::All {
                5
            } else {
                usize::MAX
            };
            items.extend(lib_hits.into_iter().take(lib_cap).map(|(_, item)| item));
        }

        // 4. Sources (curated SFW cap when empty in All scope; full searchable catalog on query or Sources scope)
        if matches!(scope, PaletteScope::All | PaletteScope::Sources) {
            let hide_nsfw_in_default = is_empty && scope == PaletteScope::All;
            let mut source_hits: Vec<(u8, PaletteItem)> = all_browsable
                .into_iter()
                .filter_map(|s| {
                    let is_nsfw = explore::is_source_nsfw(registry, store, &s.id);
                    if hide_nsfw_in_default && is_nsfw {
                        return None;
                    }
                    let score = match_score(&needle, &s.name)
                        .max(match_score(&needle, &format!("Browse {}", s.name)))
                        .max(match_score(&needle, &s.lang));
                    if score == 0 {
                        return None;
                    }
                    let group = if hide_nsfw_in_default {
                        format!("SOURCES · TYPE @ FOR ALL {total_sources}")
                    } else {
                        format!("SOURCES · {total_sources}")
                    };
                    Some((
                        score,
                        PaletteItem {
                            group,
                            kind: ItemKind::Source,
                            label: s.name.clone(),
                            subtitle: "Browse source".into(),
                            hint: s.lang.to_uppercase(),
                            accent_hint: false,
                            nsfw_badge: is_nsfw,
                            cmd: PaletteCmd::OpenSource(s.id),
                        },
                    ))
                })
                .collect();

            if !is_empty {
                source_hits.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.label.cmp(&b.1.label)));
            }
            let src_cap = if hide_nsfw_in_default { 6 } else { usize::MAX };
            items.extend(source_hits.into_iter().take(src_cap).map(|(_, item)| item));
        }

        // 5. Navigation Destinations
        if matches!(scope, PaletteScope::All | PaletteScope::Actions) {
            let nav_cmds = [
                ("Home", "Continue reading and recent updates", PaletteCmd::GoTab(Tab::LibraryView), ""),
                ("Library", "All pinned series and shelves", PaletteCmd::GoTab(Tab::Library), ""),
                ("Feed", "Latest chapter releases", PaletteCmd::GoTab(Tab::Updates), ""),
                ("Explore", "Discover trending and curated titles", PaletteCmd::GoTab(Tab::DiscoverView), ""),
                ("Downloads", "Offline chapters and queue", PaletteCmd::GoTab(Tab::DownloadManager), ""),
                ("Extensions", "Manage Rust and JVM sources", PaletteCmd::GoTab(Tab::Extensions), ""),
                (
                    "Settings",
                    "Reader, sync, and content preferences",
                    PaletteCmd::GoTab(Tab::PreferencesView),
                    if cfg!(target_os = "macos") { "⌘," } else { "" },
                ),
            ];
            let mut nav_hits: Vec<(u8, PaletteItem)> = nav_cmds
                .into_iter()
                .filter_map(|(label, sub, cmd, hint)| {
                    let score = match_score(&needle, label).max(match_score(&needle, sub));
                    if score == 0 {
                        return None;
                    }
                    Some((
                        score,
                        PaletteItem {
                            group: "GO TO".into(),
                            kind: ItemKind::Navigate,
                            label: label.to_string(),
                            subtitle: sub.to_string(),
                            hint: hint.to_string(),
                            accent_hint: false,
                            nsfw_badge: false,
                            cmd,
                        },
                    ))
                })
                .collect();
            if !is_empty {
                nav_hits.sort_by(|a, b| b.0.cmp(&a.0));
            }
            items.extend(nav_hits.into_iter().map(|(_, item)| item));
        }

        // 6. Instant Search actions when typing a free-text query
        if !query_text.is_empty() && !used_prefix {
            let active_source = self
                .browse
                .read(cx)
                .source_id()
                .and_then(|id| registry.source(id))
                .map(|s| s.name);

            let mut search_items = vec![PaletteItem {
                group: "SEARCH".into(),
                kind: ItemKind::Search,
                label: format!("Search every source for “{query_text}”"),
                subtitle: format!("Across {total_sources} enabled sources"),
                hint: "↵".into(),
                accent_hint: true,
                nsfw_badge: false,
                cmd: PaletteCmd::SearchEverySource(query_text.clone()),
            }];
            if let Some(name) = active_source {
                search_items.push(PaletteItem {
                    group: "SEARCH".into(),
                    kind: ItemKind::Search,
                    label: format!("Search {name} for “{query_text}”"),
                    subtitle: "Current browse source".into(),
                    hint: String::new(),
                    accent_hint: false,
                    nsfw_badge: false,
                    cmd: PaletteCmd::SearchCurrentSource(query_text),
                });
            }

            // If nothing matched locally, put Search at the top so Enter searches immediately.
            if items.is_empty() {
                items = search_items;
            } else {
                items.extend(search_items);
            }
        }

        (items, scope, total_series, total_sources)
    }

    fn run_palette_cmd(
        &mut self,
        picked: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (items, _, _, _) = self.collect_palette_items(cx);
        let ix = picked
            .unwrap_or_else(|| self.palette.as_ref().map_or(0, |p| p.active_ix))
            .min(items.len().saturating_sub(1));
        let Some(cmd) = items.get(ix).map(|item| item.cmd.clone()) else {
            return;
        };
        self.dismiss_palette(window, cx);

        match cmd {
            PaletteCmd::ResumeSeries { source_id, url } => {
                let Some(series) = self.store.read(cx).get(&source_id, &url).cloned() else {
                    return;
                };
                let source = self
                    .registry
                    .read(cx)
                    .resolve_source_or_stub(&series.source, &series.origin_label);
                if let Some(prog) = &series.progress
                    && let Some(index) = series
                        .chapters
                        .iter()
                        .position(|c| c["url"] == prog.ep_url.as_str())
                {
                    self.resume(
                        &ResumeReading {
                            source,
                            manga: series.manga,
                            chapters: series.chapters,
                            index,
                            page: prog.page,
                        },
                        window,
                        cx,
                    );
                } else {
                    self.show(Tab::LibraryView, window, cx);
                    self.show_series_drawer(
                        &browse::OpenSeries {
                            source,
                            manga: series.manga,
                        },
                        window,
                        cx,
                    );
                }
            }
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
            PaletteCmd::SurpriseMe => {
                let candidates =
                    explore::surprise_candidates(self.registry.read(cx), self.store.read(cx));
                if candidates.is_empty() {
                    return;
                }
                cx.spawn_in(window, async move |weak, cx| {
                    if let Ok(open) = explore::pick_random_series(candidates).await {
                        let _ = weak.update_in(cx, |root, window, cx| {
                            root.show_series_drawer(&open, window, cx);
                        });
                    }
                })
                .detach();
            }
            PaletteCmd::RunSync => sync::run(self.store.clone(), cx),
            PaletteCmd::FlipTheme => {
                crate::toggle_theme();
                let next_light = crate::is_light();
                self.store.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| p.light_theme = next_light);
                });
                window.refresh();
            }
            PaletteCmd::CycleColorScheme => {
                let next = crate::next_color_scheme();
                self.store.update(cx, |s, cx| {
                    s.mutate_prefs(cx, |p| p.color_scheme = next.id().to_string());
                });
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
        let (items, active_scope, total_series, total_sources) = self.collect_palette_items(cx);
        let item_count = items.len();
        let selected = palette.active_ix.min(item_count.saturating_sub(1));

        let mut list_rows: Vec<AnyElement> = Vec::with_capacity(item_count + 6);
        let mut last_group = String::new();

        for (ix, item) in items.into_iter().enumerate() {
            if item.group != last_group {
                let is_first = last_group.is_empty();
                last_group = item.group.clone();
                list_rows.push(
                    div()
                        .px(u(10.0))
                        .pt(u(if is_first { 6.0 } else { 12.0 }))
                        .pb(u(4.0))
                        .font_family(crate::fonts::mono())
                        .text_size(u(9.5))
                        .text_color(crate::rgb(CLR_FAINT))
                        .child(item.group)
                        .into_any_element(),
                );
            }
            let active = ix == selected;
            let glyph_color = match item.kind {
                ItemKind::Resume | ItemKind::Action if active => CLR_ACCENT_FG,
                ItemKind::Resume | ItemKind::Action => CLR_ACCENT,
                _ if active => CLR_TEXT,
                _ => CLR_FAINT,
            };

            list_rows.push(
                div()
                    .id(("pick", ix))
                    .relative()
                    .flex()
                    .items_center()
                    .gap(u(10.0))
                    .px(u(10.0))
                    .py(u(7.5))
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
                    .child(
                        div()
                            .flex_none()
                            .w(u(16.0))
                            .flex()
                            .justify_center()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.0))
                            .text_color(crate::rgb(glyph_color))
                            .child(item.kind.glyph()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_baseline()
                            .gap(u(8.0))
                            .child(div().truncate().child(item.label))
                            .when(!item.subtitle.is_empty(), |d| {
                                d.child(
                                    div()
                                        .flex_shrink(1.0)
                                        .min_w_0()
                                        .truncate()
                                        .text_size(u(11.5))
                                        .font_weight(FontWeight::NORMAL)
                                        .text_color(crate::rgb(CLR_MUTED))
                                        .child(item.subtitle),
                                )
                            }),
                    )
                    .when(item.nsfw_badge, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(u(5.0))
                                .py(u(1.5))
                                .rounded(u(crate::R_XS))
                                .border_1()
                                .border_color(crate::rgb(CLR_LINE))
                                .font_family(crate::fonts::mono())
                                .text_size(u(9.5))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child("18+"),
                        )
                    })
                    .when(!item.hint.is_empty(), |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(u(6.0))
                                .py(u(1.5))
                                .rounded(u(crate::R_XS))
                                .when(item.accent_hint, |b| {
                                    b.bg(crate::rgba((CLR_ACCENT << 8) | 0x22))
                                })
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.0))
                                .text_color(crate::rgb(if item.accent_hint || active {
                                    CLR_ACCENT_FG
                                } else {
                                    CLR_FAINT
                                }))
                                .child(item.hint),
                        )
                    })
                    .on_click(cx.listener(move |root, _, window, cx| {
                        root.run_palette_cmd(Some(ix), window, cx)
                    }))
                    .into_any_element(),
            );
        }

        let scope_pills: Vec<AnyElement> = PaletteScope::ALL
            .into_iter()
            .map(|sc| {
                let is_on = sc == active_scope;
                let text = match sc {
                    PaletteScope::Series if total_series > 0 => format!("Series · {total_series}"),
                    PaletteScope::Sources if total_sources > 0 => {
                        format!("Sources · {total_sources}")
                    }
                    _ => sc.label().to_string(),
                };
                div()
                    .id(("palette-scope", sc as usize))
                    .px(u(8.0))
                    .py(u(3.0))
                    .rounded(u(crate::R_XS))
                    .font_family(crate::fonts::mono())
                    .text_size(u(10.5))
                    .cursor_pointer()
                    .when(is_on, |d| {
                        d.bg(crate::rgb(CLR_HOVER))
                            .border_1()
                            .border_color(crate::rgb(CLR_LINE))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(crate::rgb(CLR_TEXT))
                    })
                    .when(!is_on, |d| {
                        d.text_color(crate::rgb(CLR_MUTED))
                            .hover(|h| h.text_color(crate::rgb(CLR_TEXT)))
                    })
                    .child(text)
                    .on_click(cx.listener(move |root, _, _, cx| {
                        if let Some(p) = root.palette.as_mut() {
                            p.scope = sc;
                            p.active_ix = 0;
                            cx.notify();
                        }
                    }))
                    .into_any_element()
            })
            .collect();

        let empty = list_rows.is_empty();
        let count_label = if item_count == 1 {
            "1 result".to_string()
        } else {
            format!("{item_count} results")
        };

        Some(
            div()
                .id("palette")
                .absolute()
                .inset_0()
                .bg(crate::rgba((crate::CLR_BG << 8) | 0xA6))
                .flex()
                .justify_center()
                .pt(u(96.0))
                .occlude()
                .on_click(cx.listener(|root, _, window, cx| root.dismiss_palette(window, cx)))
                .capture_key_down(cx.listener(
                    move |root, ev: &gpui::KeyDownEvent, window, cx| {
                        let Some(p) = root.palette.as_mut() else {
                            return;
                        };
                        match ev.keystroke.key.as_str() {
                            "escape" => root.dismiss_palette(window, cx),
                            "down" => {
                                if item_count > 0 {
                                    p.active_ix = (selected + 1).min(item_count - 1);
                                }
                            }
                            "up" => p.active_ix = selected.saturating_sub(1),
                            "tab" => {
                                p.scope = p.scope.next();
                                p.active_ix = 0;
                            }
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
                        .max_h(u(540.0))
                        .flex()
                        .flex_col()
                        .rounded(u(crate::R_LG))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .bg(crate::surface_elevated())
                        .shadow(crate::shadow_floating())
                        .overflow_hidden()
                        .on_click(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .px(u(14.0))
                                .py(u(11.0))
                                .border_b_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .items_center()
                                .gap(u(10.0))
                                .child(
                                    div()
                                        .flex_none()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(crate::rgb(CLR_ACCENT))
                                        .child(">"),
                                )
                                .child(div().flex_1().min_w_0().child(palette.query.clone()))
                                .child(crate::kbd_chip("ESC")),
                        )
                        .child(
                            div()
                                .px(u(12.0))
                                .py(u(6.0))
                                .border_b_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .bg(crate::rgb(CLR_BG))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(u(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(u(4.0))
                                        .children(scope_pills),
                                )
                                .child(
                                    div()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.0))
                                        .text_color(crate::rgb(CLR_FAINT))
                                        .child("# series · @ sources · > actions"),
                                ),
                        )
                        .child(
                            div()
                                .id("palette-list")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .track_scroll(&palette.scroll)
                                .p(u(6.0))
                                .when(empty, |d| {
                                    d.child(
                                        div()
                                            .p(u(28.0))
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .gap(u(4.0))
                                            .child(
                                                div()
                                                    .text_size(u(13.0))
                                                    .text_color(crate::rgb(CLR_BODY))
                                                    .child("No matching items"),
                                            )
                                            .child(
                                                div()
                                                    .text_size(u(11.5))
                                                    .text_color(crate::rgb(CLR_MUTED))
                                                    .child("Try another keyword or press Tab to switch scope."),
                                            ),
                                    )
                                })
                                .children(list_rows),
                        )
                        .child(
                            div()
                                .px(u(14.0))
                                .py(u(9.0))
                                .border_t_1()
                                .border_color(crate::hsla(CLR_LINE, 0.65))
                                .bg(crate::rgb(CLR_BG))
                                .flex()
                                .items_center()
                                .justify_between()
                                .font_family(crate::fonts::mono())
                                .text_size(u(10.5))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(u(10.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(u(5.0))
                                                .child(crate::kbd_chip("↑↓"))
                                                .child("Navigate"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(u(5.0))
                                                .child(crate::kbd_chip("↵"))
                                                .child("Open"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(u(5.0))
                                                .child(crate::kbd_chip("Tab"))
                                                .child("Scope"),
                                        )
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(u(5.0))
                                                .child(crate::kbd_chip("Esc"))
                                                .child("Dismiss"),
                                        ),
                                )
                                .child(count_label),
                        )
                        .with_animation("palette-box-enter", crate::snap_anim(), |d, t| {
                            d.mt(u(6.0 * (1.0 - t))).opacity(0.4 + 0.6 * t)
                        }),
                )
                .with_animation("palette-bg-enter", crate::snap_anim(), |d, t| {
                    d.opacity(t)
                })
                .into_any_element(),
        )
    }
}
