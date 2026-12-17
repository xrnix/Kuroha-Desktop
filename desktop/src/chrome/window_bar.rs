//! Custom window decorations, resize hit-testing, and caption controls.

use crate::{CLR_BG, DANGER, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_RULE, CLR_SURFACE, CLR_TEXT, R_LG, R_SM};
use gpui::{
    AnyElement, Bounds, BoxShadow, CursorStyle, Decorations, Div, HitboxBehavior, Hsla,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Point, ResizeEdge, Size,
    StatefulInteractiveElement, Styled, Tiling, TitlebarOptions, Window, WindowControlArea,
    WindowDecorations, canvas, div, point, prelude::FluentBuilder, px, size, transparent_black,
};

const SHADOW_PAD: f32 = 10.0;

pub fn custom_controls() -> bool {
    !cfg!(target_os = "macos")
}

pub fn controls_reserve() -> f32 {
    0.0
}

pub fn drag_handle(el: Div) -> Div {
    if cfg!(target_os = "macos") {
        return el;
    }
    let handle = el.window_control_area(WindowControlArea::Drag);
    #[cfg(target_os = "linux")]
    let handle = handle
        .on_mouse_down(MouseButton::Left, |ev, win, _| {
            if ev.click_count == 2 {
                win.zoom_window();
            } else {
                win.start_window_move();
            }
        })
        .on_mouse_down(MouseButton::Right, |ev, win, _| win.show_window_menu(ev.position));
    handle
}

pub fn controls(window: &Window) -> Option<AnyElement> {
    if !custom_controls() {
        return None;
    }
    let zoom_svg = if window.is_maximized() {
        "icons/win-restore.svg"
    } else {
        "icons/win-max.svg"
    };
    let linux_wm = cfg!(target_os = "linux");

    let caption_btn = |id: &'static str, icon_path: &'static str, role: WindowControlArea, close: bool| {
        let hover_bg = if close {
            crate::rgba((DANGER << 8) | 0x33)
        } else {
            crate::rgb(CLR_HOVER)
        };
        let btn = div()
            .id(id)
            .flex_none()
            .w(crate::u(34.0))
            .h(crate::u(26.0))
            .rounded(crate::u(R_SM))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .window_control_area(role)
            .group(id)
            .hover(move |style| style.bg(hover_bg))
            .active(|style| style.opacity(0.76))
            .child(
                gpui::svg()
                    .path(icon_path)
                    .flex_none()
                    .size(crate::u(12.0))
                    .text_color(crate::rgb(CLR_MUTED))
                    .group_hover(id, |style| {
                        style.text_color(crate::rgb(if close { DANGER } else { CLR_TEXT }))
                    }),
            );
        if !linux_wm {
            return btn;
        }
        match role {
            WindowControlArea::Min => btn.on_click(|_, win, _| win.minimize_window()),
            WindowControlArea::Max => btn.on_click(|_, win, _| win.zoom_window()),
            WindowControlArea::Close => btn.on_click(|_, win, _| win.remove_window()),
            WindowControlArea::Drag => btn,
        }
    };

    Some(
        div()
            .h(crate::u(32.0))
            .px(crate::u(5.0))
            .rounded_bl(crate::u(R_LG))
            .bg(crate::surface_sheen())
            .border_b_1()
            .border_l_1()
            .border_color(crate::rgb(CLR_RULE))
            .flex()
            .items_center()
            .gap(crate::u(2.0))
            .child(caption_btn("win-min", "icons/win-min.svg", WindowControlArea::Min, false))
            .child(caption_btn("win-max", zoom_svg, WindowControlArea::Max, false))
            .child(caption_btn("win-close", "icons/win-close.svg", WindowControlArea::Close, true))
            .into_any_element(),
    )
}

pub fn options() -> (TitlebarOptions, Option<WindowDecorations>) {
    let title = Some("Kuroha".into());
    if cfg!(target_os = "macos") {
        (TitlebarOptions { title, ..Default::default() }, None)
    } else if cfg!(windows) {
        (
            TitlebarOptions {
                title,
                appears_transparent: true,
                ..Default::default()
            },
            None,
        )
    } else {
        (TitlebarOptions { title, ..Default::default() }, Some(WindowDecorations::Client))
    }
}

fn csd_tiling(window: &Window) -> Option<Tiling> {
    match window.window_decorations() {
        Decorations::Client { tiling } => Some(tiling),
        Decorations::Server => None,
    }
}

pub fn viewport(window: &Window) -> Size<Pixels> {
    let bounds = window.viewport_size();
    let trim = |a: bool, b: bool| (u8::from(!a) + u8::from(!b)) as f32 * (SHADOW_PAD + 1.0);
    let (dx, dy) = csd_tiling(window).map_or((0.0, 0.0), |t| (trim(t.left, t.right), trim(t.top, t.bottom)));
    size(bounds.width - px(dx), bounds.height - px(dy))
}

pub fn origin(window: &Window) -> (f32, f32) {
    let edge = |snapped: bool| if snapped { 0.0 } else { SHADOW_PAD + 1.0 };
    csd_tiling(window).map_or((0.0, 0.0), |t| (edge(t.left), edge(t.top)))
}

pub fn wrap(page: Div, window: &mut Window) -> AnyElement {
    if cfg!(target_os = "macos") {
        return page.into_any_element();
    }
    let tiling = csd_tiling(window);
    let show_strip = !window.is_fullscreen();
    let inner = div()
        .size_full()
        .flex()
        .flex_col()
        .bg(crate::rgb(CLR_BG))
        .child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(page)
                .when(show_strip, |el| el.child(drag_strip())),
        );
    let Some(tiling) = tiling else {
        return inner.into_any_element();
    };
    window.set_client_inset(px(SHADOW_PAD));
    outer_frame(inner, tiling)
}

pub fn drag_strip() -> Div {
    drag_handle(div().absolute().top_0().left_0().right_0().h(crate::u(16.0)))
}

fn outer_frame(inner: Div, tiling: Tiling) -> AnyElement {
    let margin = px(SHADOW_PAD);
    let shadow = BoxShadow::new(px(0.0), px(0.0), gpui::hsla(0.0, 0.0, 0.0, 0.4)).blur_radius(margin * 0.5);

    div()
        .id("frame")
        .size_full()
        .bg(transparent_black())
        .child(
            canvas(
                |_, win, _| win.insert_hitbox(Bounds::new(point(px(0.0), px(0.0)), win.viewport_size()), HitboxBehavior::Normal),
                move |_, box_id, win, _| {
                    if let Some(edge) = detect_edge(win, win.mouse_position(), margin, tiling) {
                        win.set_cursor_style(cursor_for_edge(edge), &box_id);
                    }
                },
            )
            .size_full()
            .absolute(),
        )
        .when(!tiling.top, |el| el.pt(margin))
        .when(!tiling.bottom, |el| el.pb(margin))
        .when(!tiling.left, |el| el.pl(margin))
        .when(!tiling.right, |el| el.pr(margin))
        .on_mouse_move(|_, win, _| win.refresh())
        .on_mouse_down(MouseButton::Left, move |ev, win, _| {
            if let Some(edge) = detect_edge(win, ev.position, margin, tiling) {
                win.start_window_resize(edge);
            }
        })
        .child(
            inner
                .cursor(CursorStyle::Arrow)
                .border_color(crate::rgb(CLR_LINE))
                .when(!tiling.top, |el| el.border_t_1())
                .when(!tiling.bottom, |el| el.border_b_1())
                .when(!tiling.left, |el| el.border_l_1())
                .when(!tiling.right, |el| el.border_r_1())
                .when(!tiling.is_tiled(), |el| el.shadow(vec![shadow]))
                .on_mouse_move(|_, _, cx| cx.stop_propagation()),
        )
        .into_any_element()
}

fn cursor_for_edge(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

fn detect_edge(window: &Window, pos: Point<Pixels>, margin: Pixels, tiling: Tiling) -> Option<ResizeEdge> {
    if window.is_maximized() || window.is_fullscreen() {
        return None;
    }
    let vp = window.viewport_size();
    let t = !tiling.top && pos.y < margin;
    let b = !tiling.bottom && pos.y > vp.height - margin;
    let l = !tiling.left && pos.x < margin;
    let r = !tiling.right && pos.x > vp.width - margin;

    Some(match (t, b, l, r) {
        (true, _, true, _) => ResizeEdge::TopLeft,
        (true, _, _, true) => ResizeEdge::TopRight,
        (_, true, true, _) => ResizeEdge::BottomLeft,
        (_, true, _, true) => ResizeEdge::BottomRight,
        (true, ..) => ResizeEdge::Top,
        (_, true, ..) => ResizeEdge::Bottom,
        (_, _, true, _) => ResizeEdge::Left,
        (_, _, _, true) => ResizeEdge::Right,
        _ => return None,
    })
}
