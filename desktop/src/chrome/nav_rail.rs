//! Left navigation rail: reading views, draggable source shortcuts, and utility pages.

use crate::store::SyncState;
use crate::*;
use gpui::{Animation, AnimationExt, StyledImage};
use std::collections::HashMap;
use std::sync::Arc;

pub const RAIL_WIDE_W: f32 = 248.0;
pub const RAIL_NARROW_W: f32 = 68.0;

struct RailTooltip(SharedString);

struct DraggedSource(String);

impl Render for RailTooltip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(u(8.0))
            .py(u(4.0))
            .rounded(u(6.0))
            .bg(crate::rgb(CLR_SURFACE))
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .text_size(u(12.0))
            .text_color(crate::rgb(CLR_TEXT))
            .child(self.0.clone())
    }
}

fn rail_row(
    id: impl Into<gpui::ElementId>,
    leading: AnyElement,
    label: SharedString,
    active: bool,
    collapsed: bool,
) -> gpui::Stateful<gpui::Div> {
    let tip_text = label.clone();
    div()
        .id(id)
        .flex_none()
        .relative()
        .h(u(38.0))
        .px(u(12.0))
        .rounded(u(crate::R_SM))
        .flex()
        .items_center()
        .gap(u(11.0))
        .when(collapsed, |d| d.justify_center().px_0())
        .cursor_pointer()
        .text_size(u(14.5))
        .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED }))
        .when(active, |d| {
            d.bg(crate::rgb(CLR_HOVER))
                .font_weight(FontWeight::MEDIUM)
        })
        .hover(|s| {
            s.bg(crate::rgb(CLR_HOVER))
                .text_color(crate::rgb(CLR_TEXT))
        })
        .when(active, |d| {
            let stick_key = label.clone();
            d.child(
                div()
                    .absolute()
                    .left_0()
                    .w(u(2.5))
                    .rounded_r(u(1.0))
                    .bg(crate::rgb(CLR_ACCENT))
                    .with_animation(
                        SharedString::from(format!("rail-stick-{stick_key}")),
                        Animation::new(std::time::Duration::from_millis(340))
                            .with_easing(gpui::ease_out_quint()),
                        |el, t| {
                            let inset = 17.0 - 9.0 * t;
                            el.top(u(inset)).bottom(u(inset)).opacity(t)
                        },
                    ),
            )
        })
        .child(leading)
        .when(!collapsed, |d| {
            d.child(div().flex_1().min_w_0().truncate().child(label))
        })
        .when(collapsed, |d| {
            d.tooltip(move |_, cx| cx.new(|_| RailTooltip(tip_text.clone())).into())
        })
}

fn drag_grip() -> impl IntoElement {
    let dot_col = || {
        div()
            .flex()
            .flex_col()
            .gap(u(2.0))
            .children((0..3).map(|_| div().size(u(2.0)).rounded(u(1.0)).bg(crate::rgb(CLR_FAINT))))
    };
    div()
        .flex_none()
        .flex()
        .gap(u(2.0))
        .cursor(gpui::CursorStyle::OpenHand)
        .opacity(0.35)
        .group_hover("source-row", |s| s.opacity(1.0))
        .child(dot_col())
        .child(dot_col())
}

fn group_caption(text: &'static str, count: Option<usize>) -> impl IntoElement {
    div()
        .flex_none()
        .px(u(12.0))
        .pb(u(6.0))
        .flex()
        .items_center()
        .justify_between()
        .font_family(crate::fonts::mono())
        .font_weight(FontWeight::MEDIUM)
        .text_size(u(11.5))
        .text_color(crate::rgb(CLR_MUTED))
        .child(text)
        .when_some(count, |d, n| d.child(format!("{n}")))
}

fn source_badge(
    icon: Option<Arc<gpui::RenderImage>>,
    active: bool,
    collapsed: bool,
) -> AnyElement {
    match (collapsed, icon) {
        (true, img_opt) => div()
            .flex_none()
            .size(u(24.0))
            .rounded(u(4.0))
            .overflow_hidden()
            .flex()
            .items_center()
            .justify_center()
            .text_size(u(12.0))
            .font_weight(FontWeight::SEMIBOLD)
            .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED }))
            .map(|d| match img_opt {
                Some(image) => {
                    d.child(gpui::img(image).size_full().object_fit(gpui::ObjectFit::Cover))
                }
                None => d.child(crate::tinted_svg(
                    "icons/sources.svg",
                    15.0,
                    if active { CLR_TEXT } else { CLR_MUTED },
                )),
            })
            .into_any_element(),
        (false, Some(image)) => div()
            .flex_none()
            .size(u(20.0))
            .rounded(u(4.0))
            .overflow_hidden()
            .child(gpui::img(image).size_full().object_fit(gpui::ObjectFit::Cover))
            .into_any_element(),
        (false, None) => div()
            .flex_none()
            .size(u(7.0))
            .rounded(u(3.5))
            .bg(crate::rgb(if active { CLR_ACCENT } else { CLR_LINE }))
            .into_any_element(),
    }
}

impl Root {
    pub(crate) fn toggle_nav_rail(&mut self, cx: &mut Context<Self>) {
        let collapsed = !self.store.read(cx).prefs().compact_rail;
        self.store
            .update(cx, |s, cx| s.mutate_prefs(cx, |p| p.compact_rail = collapsed));
        self.sidebar_moves += 1;
        cx.notify();
    }

    fn render_brand_header(&self, collapsed: bool, cx: &mut Context<Self>) -> AnyElement {
        let emblem = crate::titlebar::drag_handle(
            div()
                .flex_none()
                .flex()
                .items_center()
                .when(!collapsed, |d| {
                    d.px(u(4.0)).child(
                        div()
                            .font_family(crate::fonts::mono())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(u(17.5))
                            .text_color(crate::rgb(CLR_TEXT))
                            .child("Kuroha"),
                    )
                }),
        );

        let collapse_btn = div()
            .id("collapse")
            .size(u(30.0))
            .rounded(u(crate::R_SM))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
            .child(
                gpui::svg()
                    .path("icons/sidebar.svg")
                    .size(u(17.0))
                    .text_color(crate::rgb(CLR_MUTED)),
            )
            .tooltip(move |_, cx| {
                let shortcut = if cfg!(target_os = "macos") {
                    "⌘\\"
                } else {
                    "Ctrl \\"
                };
                let verb = if collapsed { "Expand" } else { "Collapse" };
                cx.new(|_| RailTooltip(format!("{verb} sidebar ({shortcut})").into()))
                    .into()
            })
            .on_click(cx.listener(|view, _, _, cx| view.toggle_nav_rail(cx)));

        div()
            .pb(u(10.0))
            .border_b_1()
            .border_color(crate::rgb(CLR_RULE))
            .flex()
            .items_center()
            .justify_between()
            .when(collapsed, |d| d.flex_col().gap(u(10.0)))
            .child(emblem)
            .child(collapse_btn)
            .into_any_element()
    }

    fn render_search_trigger(&self, collapsed: bool, cx: &mut Context<Self>) -> AnyElement {
        let keycap = if cfg!(target_os = "macos") {
            "⌘K"
        } else {
            "Ctrl K"
        };
        div()
            .id("side-search")
            .flex_none()
            .h(u(38.0))
            .px(u(12.0))
            .rounded(u(crate::R_SM))
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .bg(crate::rgb(CLR_BG))
            .flex()
            .items_center()
            .gap(u(8.0))
            .when(collapsed, |d| d.justify_center().px_0())
            .text_color(crate::rgb(CLR_MUTED))
            .cursor_pointer()
            .hover(|s| {
                s.bg(crate::rgb(CLR_HOVER))
                    .border_color(crate::rgb(CLR_MUTED))
                    .text_color(crate::rgb(CLR_TEXT))
            })
            .child(find_ext_icon())
            .when(!collapsed, |d| {
                d.child(div().flex_1().text_size(u(14.0)).child("Search"))
                    .child(
                        div()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.5))
                            .text_color(crate::rgb(CLR_MUTED))
                            .px(u(6.0))
                            .py(u(2.0))
                            .border_1()
                            .border_color(crate::rgb(CLR_LINE))
                            .rounded(u(4.0))
                            .child(keycap),
                    )
            })
            .on_click(cx.listener(|view, _, window, cx| view.show_cmd_palette(window, cx)))
            .into_any_element()
    }

    pub(crate) fn sidebar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let collapsed = self.store.read(cx).prefs().compact_rail;
        let showing_tab = self.migrate.is_none();
        let sources = self.registry.read(cx).browsable(self.store.read(cx));

        let pkg_icons: HashMap<String, String> = self
            .registry
            .read(cx)
            .index
            .iter()
            .flat_map(|idx| idx.iter())
            .map(|entry| (entry.pkg.clone(), entry.badge_url.clone()))
            .collect();

        let rendered_icons: Vec<Option<Arc<gpui::RenderImage>>> = sources
            .iter()
            .map(|src| {
                let url = pkg_icons.get(&src.pkg).filter(|u| !u.is_empty());
                self.icons.get(
                    &self.cache,
                    Some(crate::covers::CoverSource::Icon),
                    url.map(String::as_str),
                    |root: &mut Root| &mut root.icons,
                    cx,
                )
            })
            .collect();

        let nav_item = |tab: Tab, icon_path: &'static str, title: &'static str, cx: &mut Context<Self>| {
            let active = showing_tab && self.tab == tab;
            let icon = gpui::svg()
                .path(icon_path)
                .flex_none()
                .size(u(18.0))
                .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED }));
            rail_row(title, icon.into_any_element(), title.into(), active, collapsed)
                .on_click(cx.listener(move |view, _, window, cx| view.show(tab, window, cx)))
        };

        let browsing = showing_tab && self.tab == Tab::BrowseView;
        let current_src = self.browse.read(cx).source_id().map(str::to_string);
        let all_ids: Vec<String> = sources.iter().map(|s| s.id.clone()).collect();

        let source_rows: Vec<_> = sources
            .into_iter()
            .zip(rendered_icons)
            .map(|(src, icon)| {
                let active = browsing && current_src.as_deref() == Some(src.id.as_str());
                let badge = source_badge(icon, active, collapsed);
                let title = if src.lang.is_empty() || src.lang == "all" || src.lang == "en" {
                    src.name.clone()
                } else {
                    format!("{} · {}", src.name, src.lang)
                };
                let label: SharedString = title.into();
                let click_id = src.id.clone();
                let drag_id = src.id.clone();
                let drop_id = src.id.clone();
                let hover_id = src.id.clone();
                let order_hover = all_ids.clone();
                let order_drop = all_ids.clone();

                rail_row(
                    SharedString::from(format!("side-{}", src.id)),
                    badge,
                    label.clone(),
                    active,
                    collapsed,
                )
                .group("source-row")
                .when(!collapsed, |d| d.child(drag_grip()))
                .on_drag(DraggedSource(drag_id), move |_, _, _, cx| {
                    cx.new(|_| RailTooltip(label.clone()))
                })
                .drag_over::<DraggedSource>(move |d, dragged, _, _| {
                    let pos = |id: &str| order_hover.iter().position(|x| x == id);
                    if dragged.0 == hover_id {
                        d
                    } else if pos(&dragged.0) < pos(&hover_id) {
                        d.border_b_2().border_color(crate::rgb(CLR_ACCENT))
                    } else {
                        d.border_t_2().border_color(crate::rgb(CLR_ACCENT))
                    }
                })
                .on_drop(cx.listener(move |view, dragged: &DraggedSource, _, cx| {
                    let mut next_order = order_drop.clone();
                    let (Some(from_ix), Some(to_ix)) = (
                        next_order.iter().position(|id| *id == dragged.0),
                        next_order.iter().position(|id| *id == drop_id),
                    ) else {
                        return;
                    };
                    let moved = next_order.remove(from_ix);
                    next_order.insert(to_ix, moved);
                    view.store
                        .update(cx, |s, cx| s.mutate_prefs(cx, |p| p.source_order = next_order));
                }))
                .on_click(cx.listener(move |view, _, window, cx| {
                    view.show(Tab::BrowseView, window, cx);
                    view.browse.update(cx, |b, cx| b.select(&click_id, cx));
                }))
            })
            .collect();

        let sync_badge = match &self.store.read(cx).sync_status {
            SyncState::Idle => None,
            SyncState::Syncing => Some((WARNING, "Syncing…".to_string())),
            SyncState::Done(ts) => {
                Some((SUCCESS, format!("Synced {}", store::ago(*ts, store::epoch_ms()))))
            }
            SyncState::Failed(_) => Some((CLR_ACCENT, "Sync failed".to_string())),
        };

        let (start_w, end_w) = if collapsed {
            (RAIL_WIDE_W, RAIL_NARROW_W)
        } else {
            (RAIL_NARROW_W, RAIL_WIDE_W)
        };
        let from_w = if self.sidebar_moves == 0 {
            end_w
        } else {
            start_w
        };

        let source_count = source_rows.len();
        div()
            .flex_none()
            .overflow_hidden()
            .my(u(SHELL_GAP))
            .ml(u(SHELL_GAP))
            .rounded(u(SHELL_RADIUS))
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .bg(crate::rgb(CLR_SURFACE))
            .flex()
            .flex_col()
            .gap(u(12.0))
            .px(u(10.0))
            .pt(u(12.0))
            .pb(u(10.0))
            .child(self.render_brand_header(collapsed, cx))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(u(2.0))
                    .when(!collapsed, |d| d.child(group_caption("INDEX", None)))
                    .child(nav_item(Tab::LibraryView, "icons/home.svg", "Home", cx))
                    .child(nav_item(Tab::Library, "icons/library.svg", "Library", cx))
                    .child(nav_item(Tab::Updates, "icons/new-chapters.svg", "Feed", cx))
                    .child(nav_item(Tab::DiscoverView, "icons/compass.svg", "Explore", cx)),
            )
            .when(source_rows.is_empty(), |d| {
                d.child(
                    div()
                        .flex_1()
                        .pt(u(8.0))
                        .border_t_1()
                        .border_color(crate::rgb(CLR_RULE))
                        .flex()
                        .flex_col()
                        .child(self.render_search_trigger(collapsed, cx)),
                )
            })
            .when(!source_rows.is_empty(), |d| {
                d.child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .pt(u(8.0))
                        .border_t_1()
                        .border_color(crate::rgb(CLR_RULE))
                        .flex()
                        .flex_col()
                        .gap(u(8.0))
                        .when(!collapsed, |d| {
                            d.child(group_caption("SOURCES", Some(source_count)))
                        })
                        .child(self.render_search_trigger(collapsed, cx))
                        .child(
                            div()
                                .id("side-sources")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(u(2.0))
                                .children(source_rows),
                        ),
                )
            })
            .child(
                div()
                    .pt(u(8.0))
                    .border_t_1()
                    .border_color(crate::rgb(CLR_RULE))
                    .flex()
                    .flex_col()
                    .gap(u(2.0))
                    .child(nav_item(Tab::DownloadManager, "icons/download.svg", "Downloads", cx))
                    .child(nav_item(Tab::Extensions, "icons/extensions.svg", "Extensions", cx))
                    .child(nav_item(Tab::PreferencesView, "icons/settings.svg", "Settings", cx)),
            )
            .children(sync_badge.map(|(dot_color, text)| {
                div()
                    .flex()
                    .items_center()
                    .gap(u(8.0))
                    .pt(u(8.0))
                    .px(u(10.0))
                    .when(collapsed, |d| d.justify_center().px_0())
                    .border_t_1()
                    .border_color(crate::rgb(CLR_RULE))
                    .font_family(crate::fonts::mono())
                    .text_size(u(12.0))
                    .text_color(crate::rgb(CLR_FAINT))
                    .child(
                        div()
                            .flex_none()
                            .size(u(6.0))
                            .rounded(u(3.0))
                            .bg(crate::rgb(dot_color)),
                    )
                    .when(!collapsed, |d| d.child(text))
            }))
            .with_animation(
                ("sidebar-grace", self.sidebar_moves),
                Animation::new(std::time::Duration::from_millis(420))
                    .with_easing(gpui::ease_out_quint()),
                move |d, t| {
                    let width = from_w + (end_w - from_w) * t;
                    update_rail_width(width);
                    d.w(u(width))
                },
            )
    }
}
