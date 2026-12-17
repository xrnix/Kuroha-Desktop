//! Shared interactive UI controls: segmented tabs, text inputs, and wheel dial.

mod segmented_ctrl {
//! Animated segmented pill control with sliding active highlight.

use crate::{CLR_BG, CLR_MUTED, CLR_RULE, CLR_SURFACE, CLR_TEXT, u};
use gpui::{
    Animation, AnimationExt, App, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder, px,
};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

pub struct SegmentControl {
    options: Vec<SharedString>,
    pub selected: usize,
    measured_rects: Rc<RefCell<Vec<(f32, f32)>>>,
    prev_rect: Option<(f32, f32)>,
    epoch: usize,
}

impl SegmentControl {
    pub fn new(labels: &[&str], selected: usize) -> Self {
        Self {
            options: labels
                .iter()
                .map(|l| SharedString::from((*l).to_string()))
                .collect(),
            selected,
            measured_rects: Default::default(),
            prev_rect: None,
            epoch: 0,
        }
    }

    pub fn set(&mut self, labels: &[&str], selected: usize) {
        let changed = self.options.len() != labels.len()
            || self.options.iter().zip(labels).any(|(a, b)| a != b);
        if changed {
            self.options = labels
                .iter()
                .map(|l| SharedString::from((*l).to_string()))
                .collect();
            self.measured_rects.borrow_mut().clear();
            self.prev_rect = None;
        }
        self.pick(selected);
    }

    pub fn pick(&mut self, index: usize) {
        if index != self.selected {
            self.prev_rect = self.measured_rects.borrow().get(self.selected).copied();
            self.selected = index;
            self.epoch += 1;
        }
    }

    pub fn render(
        &self,
        id: &'static str,
        on_pick: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        self.render_sized(id, 32.0, 16.0, 13.5, 4.5, false, on_pick)
    }

    pub fn render_fill(
        &self,
        id: &'static str,
        on_pick: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        self.render_sized(id, 36.0, 16.0, 13.5, 4.5, true, on_pick)
    }

    pub fn render_compact(
        &self,
        id: &'static str,
        on_pick: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        self.render_sized(id, 26.0, 10.5, 11.5, 3.0, false, on_pick)
    }

    fn render_sized(
        &self,
        id: &'static str,
        btn_h: f32,
        btn_px: f32,
        font_sz: f32,
        pad: f32,
        fill_width: bool,
        on_pick: impl Fn(&usize, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        let on_pick = Rc::new(on_pick);
        let rects = self.measured_rects.borrow().clone();
        let ready = rects.len() == self.options.len();

        let thumb = ready.then(|| {
            let dest = rects[self.selected.min(rects.len() - 1)];
            let origin = self.prev_rect.unwrap_or(dest);
            div()
                .absolute()
                .top_0()
                .bottom_0()
                .rounded_full()
                .bg(crate::rgb(CLR_TEXT))
                .shadow(crate::shadow_card())
                .with_animation(
                    SharedString::from(format!("{id}-slide-{}", self.epoch)),
                    Animation::new(Duration::from_millis(260)).with_easing(crate::spring_snappy),
                    move |d, t| {
                        d.left(px(origin.0 + (dest.0 - origin.0) * t))
                            .w(px(origin.1 + (dest.1 - origin.1) * t))
                    },
                )
        });

        let interp = ready.then(|| {
            let dest = rects[self.selected.min(rects.len() - 1)];
            let origin = self.prev_rect.unwrap_or(dest);
            move |t: f32| {
                (
                    origin.0 + (dest.0 - origin.0) * t,
                    origin.1 + (dest.1 - origin.1) * t,
                )
            }
        });

        let buttons = self.options.iter().enumerate().map(|(ix, label)| {
            let active = ix == self.selected;
            let cb = on_pick.clone();
            let base = div()
                .id(SharedString::from(format!("{id}-option-{ix}")))
                .h(u(btn_h))
                .px(u(btn_px))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .when(fill_width, |d| d.flex_1())
                .when(!fill_width, |d| d.flex_none())
                .text_size(u(font_sz))
                .cursor_pointer()
                .when(active, |d| d.font_weight(FontWeight::SEMIBOLD))
                .when(!active, |d| d.font_weight(FontWeight::MEDIUM))
                .when(active && !ready, |d| {
                    d.bg(crate::rgb(CLR_TEXT))
                        .text_color(crate::rgb(CLR_BG))
                })
                .when(!active, |d| {
                    d.text_color(crate::rgb(CLR_MUTED))
                        .hover(|s| s.text_color(crate::rgb(CLR_TEXT)))
                })
                .child(label.clone())
                .when(!active, |d| d.on_click(move |_, win, cx| cb(&ix, win, cx)));

            match (interp, rects.get(ix).copied()) {
                (Some(track_fn), Some((x, w))) => base
                    .with_animation(
                        SharedString::from(format!("{id}-label-{ix}-{}", self.epoch)),
                        Animation::new(Duration::from_millis(260))
                            .with_easing(crate::spring_snappy),
                        move |d, t| {
                            let (left, width) = track_fn(t);
                            let mid = x + w * 0.5;
                            let covered = mid > left && mid < left + width;
                            let color = if covered || (active && t > 0.65) {
                                CLR_BG
                            } else {
                                CLR_MUTED
                            };
                            d.text_color(crate::rgb(color))
                        },
                    )
                    .into_any_element(),
                _ => base.into_any_element(),
            }
        });

        let rect_store = self.measured_rects.clone();
        let has_thumb = thumb.is_some();

        div()
            .when(fill_width, |d| d.w_full())
            .when(!fill_width, |d| d.flex_none())
            .p(u(pad))
            .rounded_full()
            .bg(crate::rgb(CLR_SURFACE))
            .border_1()
            .border_color(crate::rgb(CLR_RULE))
            .child(
                div()
                    .relative()
                    .when(fill_width, |d| d.w_full())
                    .flex()
                    .gap_1()
                    .children(thumb)
                    .children(buttons)
                    .on_children_prepainted(move |bounds, window, _| {
                        let slice = if has_thumb { &bounds[1..] } else { &bounds[..] };
                        let Some(first) = slice.first() else { return };
                        let base_x = f32::from(first.origin.x);
                        let snapshot: Vec<(f32, f32)> = slice
                            .iter()
                            .map(|b| (f32::from(b.origin.x) - base_x, f32::from(b.size.width)))
                            .collect();
                        if *rect_store.borrow() != snapshot {
                            *rect_store.borrow_mut() = snapshot;
                            window.refresh();
                        }
                    }),
            )
    }
}

}
mod input_ctrl {
//! Single-line text input widget with caret blink, selection, and clipboard paste.

use crate::{CLR_ACCENT, CLR_FAINT, CLR_LINE, CLR_TEXT, u};
use gpui::{
    ClickEvent, Context, EventEmitter, FocusHandle, Hsla, InteractiveElement, IntoElement,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement,
    Pixels, Render, ShapedLine, SharedString, StatefulInteractiveElement, Styled, Task, TextRun,
    Window, canvas, div,
};
use std::{cell::RefCell, ops::Range, rc::Rc, time::Duration};

pub enum InputSignal {
    Submit,
}

struct BlinkDriver {
    lit: bool,
    epoch: u64,
    task: Option<Task<()>>,
}

impl BlinkDriver {
    fn new() -> Self {
        Self {
            lit: true,
            epoch: 0,
            task: None,
        }
    }

    fn stop(&mut self) {
        self.task = None;
        self.lit = true;
        self.epoch = self.epoch.wrapping_add(1);
    }

    fn restart(&mut self, cx: &mut Context<InputField>) {
        self.lit = true;
        self.epoch = self.epoch.wrapping_add(1);
        let token = self.epoch;
        self.task = Some(cx.spawn(async move |this, cx| loop {
            cx.background_executor()
                .timer(Duration::from_millis(500))
                .await;
            let active = this
                .update(cx, |input, cx| {
                    if input.blink.epoch != token {
                        return false;
                    }
                    input.blink.lit = !input.blink.lit;
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !active {
                break;
            }
        }));
    }
}

pub struct InputField {
    focus: FocusHandle,
    pub text: String,
    pub placeholder: SharedString,
    pub icon: bool,
    pub numeric: bool,
    pub compact: bool,
    pub secret: bool,
    tail_chars: usize,
    mark_chars: Option<usize>,
    selecting: bool,
    blink: BlinkDriver,
    layout_cache: Rc<RefCell<Option<(Pixels, ShapedLine)>>>,
}

impl EventEmitter<InputSignal> for InputField {}

impl InputField {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus: cx.focus_handle(),
            text: String::new(),
            placeholder: placeholder.into(),
            icon: true,
            numeric: false,
            compact: false,
            secret: false,
            tail_chars: 0,
            mark_chars: None,
            selecting: false,
            blink: BlinkDriver::new(),
            layout_cache: Rc::default(),
        }
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        self.blink.restart(cx);
    }

    fn byte_offset(&self, from_end: usize) -> usize {
        let total = self.text.chars().count();
        self.text
            .char_indices()
            .nth(total - from_end.min(total))
            .map_or(self.text.len(), |(ix, _)| ix)
    }

    fn caret_byte(&self) -> usize {
        self.byte_offset(self.tail_chars)
    }

    fn active_range(&self) -> Option<(usize, usize)> {
        let (a, b) = (self.byte_offset(self.mark_chars?), self.caret_byte());
        (a != b).then_some((a.min(b), a.max(b)))
    }

    fn display_string(&self) -> String {
        if self.secret {
            "•".repeat(self.text.chars().count())
        } else {
            self.text.clone()
        }
    }

    fn hit_test_tail(&self, x: Pixels) -> usize {
        let shown = self.display_string();
        let byte_ix = self
            .layout_cache
            .borrow()
            .as_ref()
            .map(|(origin_x, shaped)| {
                let dx = (x - *origin_x).max(gpui::px(0.0));
                let w = shaped.width();
                if w <= gpui::px(0.0) || shown.is_empty() {
                    0
                } else {
                    let frac = (f32::from(dx) / f32::from(w)).clamp(0.0, 1.0);
                    let target_chars = (frac * shown.chars().count() as f32).round() as usize;
                    shown.char_indices().nth(target_chars).map_or(shown.len(), |(i, _)| i)
                }
            });
        byte_ix
            .filter(|&i| shown.is_char_boundary(i))
            .map_or(0, |i| shown[i..].chars().count())
    }

    fn erase_selection(&mut self) -> bool {
        let Some((lo, hi)) = self.active_range() else {
            return false;
        };
        self.text.replace_range(lo..hi, "");
        self.tail_chars = self.text[lo..].chars().count();
        self.mark_chars = None;
        true
    }

    fn push_text(&mut self, slice: &str) {
        self.erase_selection();
        let at = self.caret_byte();
        self.text.insert_str(at, slice);
    }

    fn clear_drag(&mut self, cx: &mut Context<Self>) {
        self.selecting = false;
        if self.mark_chars == Some(self.tail_chars) {
            self.mark_chars = None;
        }
        cx.notify();
    }

    fn handle_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let ks = &ev.keystroke;
        let total = self.text.chars().count();
        self.tail_chars = self.tail_chars.min(total);

        if let Some((lo, hi)) = self.active_range() {
            let next_tail = match ks.key.as_str() {
                "backspace" | "delete" => self.erase_selection().then_some(self.tail_chars),
                "left" => Some(self.text[lo..].chars().count()),
                "home" => Some(total),
                "right" => Some(self.text[hi..].chars().count()),
                "end" => Some(0),
                _ => None,
            };
            if let Some(tail) = next_tail {
                self.tail_chars = tail;
                self.mark_chars = None;
                self.blink.restart(cx);
                cx.stop_propagation();
                cx.notify();
                return;
            }
        }

        let cmd = ks.modifiers.platform || ks.modifiers.control;
        let mut preserve_sel = false;
        match (ks.key.as_str(), cmd) {
            ("backspace", true) | ("escape", _) => {
                self.text.clear();
                self.tail_chars = 0;
            }
            ("backspace", false) => {
                let at = self.caret_byte();
                if let Some(ch) = self.text[..at].chars().next_back() {
                    self.text.remove(at - ch.len_utf8());
                }
            }
            ("delete", _) => {
                let at = self.caret_byte();
                if at < self.text.len() {
                    self.text.remove(at);
                    self.tail_chars -= 1;
                }
            }
            ("left", false) => self.tail_chars = (self.tail_chars + 1).min(total),
            ("right", false) => self.tail_chars = self.tail_chars.saturating_sub(1),
            ("left", true) | ("home", _) => self.tail_chars = total,
            ("right", true) | ("end", _) => self.tail_chars = 0,
            ("enter", _) => cx.emit(InputSignal::Submit),
            ("a", true) => {
                preserve_sel = total > 0;
                self.mark_chars = preserve_sel.then_some(total);
                self.tail_chars = 0;
            }
            ("v", true) => {
                if let Some(raw) = cx.read_from_clipboard().and_then(|c| c.text()) {
                    let only_digits = self.numeric;
                    let first_line: String = raw
                        .lines()
                        .next()
                        .unwrap_or("")
                        .chars()
                        .filter(|c| !only_digits || c.is_ascii_digit())
                        .collect();
                    self.push_text(&first_line);
                }
            }
            (_, false) => match &ks.key_char {
                Some(ch)
                    if !ch.chars().any(char::is_control)
                        && (!self.numeric || ch.chars().all(|c| c.is_ascii_digit())) =>
                {
                    let mac_caps = cfg!(target_os = "macos")
                        && window.capslock().on
                        && ch.chars().count() == 1
                        && ch.chars().all(char::is_alphabetic);
                    if mac_caps {
                        let swapped: String = ch
                            .chars()
                            .flat_map(|c| {
                                if c.is_uppercase() {
                                    c.to_lowercase().collect::<Vec<_>>()
                                } else {
                                    c.to_uppercase().collect()
                                }
                            })
                            .collect();
                        self.push_text(&swapped);
                    } else {
                        self.push_text(ch);
                    }
                }
                _ => return,
            },
            _ => return,
        }

        if !preserve_sel {
            self.mark_chars = None;
        }
        self.blink.restart(cx);
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for InputField {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let focused = self.focus.is_focused(window);
        if focused && self.blink.task.is_none() {
            self.blink.restart(cx);
        } else if !focused && self.blink.task.is_some() {
            self.blink.stop();
        }

        let sel = self.active_range();
        let (lo, hi) = sel.unwrap_or((self.caret_byte(), self.caret_byte()));
        let shown = self.display_string();
        let map_byte = |b: usize| {
            if self.secret {
                self.text[..b].chars().count() * '•'.len_utf8()
            } else {
                b
            }
        };
        let slice = |r: Range<usize>| SharedString::from(shown[r].to_string());
        let (head, mid, tail) = (
            slice(0..map_byte(lo)),
            slice(map_byte(lo)..map_byte(hi)),
            slice(map_byte(hi)..shown.len()),
        );

        let lit = self.blink.lit;
        let caret_el = move || {
            div()
                .flex_none()
                .w(u(2.0))
                .h(u(18.0))
                .bg(crate::rgb(CLR_ACCENT))
                .opacity(if lit { 1.0 } else { 0.0 })
        };

        let is_empty = self.text.is_empty();
        let sel_bg = crate::hsla(CLR_ACCENT, 0.35);
        let cache = self.layout_cache.clone();
        let measure_text = SharedString::from(shown);
        let measurer = canvas(
            |_, _, _| (),
            move |bounds, _, window, _| {
                if measure_text.is_empty() {
                    *cache.borrow_mut() = None;
                    return;
                }
                let style = window.text_style();
                let run = TextRun {
                    len: measure_text.len(),
                    font: style.font(),
                    color: style.color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let line = window.text_system().shape_line(
                    measure_text,
                    style.font_size.to_pixels(window.rem_size()),
                    &[run],
                    None,
                );
                *cache.borrow_mut() = Some((bounds.origin.x, line));
            },
        )
        .absolute()
        .size_full();

        let text_run = |s: SharedString| div().flex_none().text_color(crate::rgb(CLR_TEXT)).child(s);

        div()
            .id("input")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::handle_key))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|view, ev: &MouseDownEvent, _, cx| {
                    view.tail_chars = view.hit_test_tail(ev.position.x);
                    view.mark_chars = Some(view.tail_chars);
                    view.selecting = true;
                    view.blink.restart(cx);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|view, ev: &MouseMoveEvent, _, cx| {
                if view.selecting && ev.pressed_button == Some(MouseButton::Left) {
                    view.tail_chars = view.hit_test_tail(ev.position.x);
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|view, _: &MouseUpEvent, _, cx| view.clear_drag(cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|view, _: &MouseUpEvent, _, cx| view.clear_drag(cx)),
            )
            .on_click(cx.listener(|view, _: &ClickEvent, window, cx| view.focus(window, cx)))
            .h(u(if self.compact { 30.0 } else { 38.0 }))
            .px(u(if self.compact { 10.0 } else { 14.0 }))
            .rounded(u(if self.compact { crate::R_SM } else { crate::R_MD }))
            .border_1()
            .border_color(crate::rgb(if focused { CLR_ACCENT } else { CLR_LINE }))
            .bg(crate::rgb(crate::CLR_BG))
            .flex()
            .items_center()
            .gap_2()
            .cursor_text()
            .children(self.icon.then(crate::find_ext_icon))
            .child(
                div()
                    .relative()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .overflow_hidden()
                    .child(measurer)
                    .children((focused && is_empty).then(caret_el))
                    .children(is_empty.then(|| {
                        div()
                            .flex_none()
                            .text_color(crate::rgb(CLR_FAINT))
                            .child(self.placeholder.clone())
                    }))
                    .children((!is_empty).then(|| text_run(head)))
                    .children(sel.map(|_| text_run(mid).bg(sel_bg)))
                    .children((focused && !is_empty && sel.is_none()).then(caret_el))
                    .children((!is_empty).then(|| text_run(tail))),
            )
    }
}

}
mod dial_ctrl {
//! Searchable selector wheel with animated fly-to-trigger close transition.

use crate::{CLR_ACCENT, CLR_BG, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, R_LG, R_SM, CLR_RULE, CLR_SURFACE, CLR_TEXT, u};
use gpui::{
    Animation, AnimationExt as _, Context, EventEmitter, FocusHandle, InteractiveElement, IntoElement, KeyDownEvent,
    ParentElement, Render, ScrollWheelEvent, StatefulInteractiveElement, Styled, Window, deferred, div, ease_out_quint,
    prelude::FluentBuilder,
};
use std::cell::Cell;
use std::rc::Rc;
use std::time::{Duration, Instant};

const ROW_HEIGHT: f32 = 34.0;
const WHEEL_SLOTS: usize = 5;
const DRAWER_INSET: f32 = 10.0;
const ROW_PADDING_X: f32 = 14.0;
const HEADER_HEIGHT: f32 = 34.0;
const ARROW_HEIGHT: f32 = 20.0;
const TRIGGER_PAD_LEFT: f32 = 12.0;
const CLOSE_ANIM_MS: u64 = 200;

#[derive(Clone, Copy)]
pub struct WheelPicked(pub usize);

impl EventEmitter<WheelPicked> for WheelSelect {}

enum ModalState {
    Closed,
    Open,
    Closing(Option<(String, f32, f32)>),
}

pub struct WheelSelect {
    items: Vec<String>,
    current: usize,
    highlighted: usize,
    state: ModalState,
    anim_seq: u64,
    closed_at: Option<Instant>,
    query: String,
    focus: FocusHandle,
    trigger_width: Rc<Cell<f32>>,
    label_width: Rc<Cell<f32>>,
    panel_width: f32,
    panel_offset_x: f32,
}

impl WheelSelect {
    pub fn new(labels: Vec<String>, selected: usize, cx: &mut Context<Self>) -> Self {
        let count = labels.len();
        let clamped = if count == 0 { 0 } else { selected.min(count - 1) };
        Self {
            items: labels,
            current: clamped,
            highlighted: clamped,
            state: ModalState::Closed,
            anim_seq: 0,
            closed_at: None,
            query: String::new(),
            focus: cx.focus_handle(),
            trigger_width: Rc::new(Cell::new(180.0)),
            label_width: Rc::new(Cell::new(140.0)),
            panel_width: 300.0,
            panel_offset_x: 0.0,
        }
    }

    pub fn set(&mut self, labels: Vec<String>, selected: usize, cx: &mut Context<Self>) {
        let count = labels.len();
        self.items = labels;
        self.current = if count == 0 { 0 } else { selected.min(count - 1) };
        self.highlighted = self.current;
        self.state = ModalState::Closed;
        self.query.clear();
        cx.notify();
    }

    fn filtered_indices(&self) -> Vec<usize> {
        let needle = self.query.trim().to_lowercase();
        if needle.is_empty() {
            return (0..self.items.len()).collect();
        }
        let mut starts = Vec::new();
        let mut contains = Vec::new();
        for (idx, text) in self.items.iter().enumerate() {
            let lower = text.to_lowercase();
            if lower.starts_with(&needle) {
                starts.push(idx);
            } else if lower.contains(&needle) {
                contains.push(idx);
            }
        }
        starts.extend(contains);
        starts
    }

    fn sync_cursor_to_query(&mut self) {
        let matches = self.filtered_indices();
        if let Some(&first) = matches.first() {
            self.highlighted = first;
        }
    }

    fn step_cursor(&mut self, delta: isize, cx: &mut Context<Self>) {
        let matches = self.filtered_indices();
        if matches.is_empty() {
            return;
        }
        let pos = matches.iter().position(|&idx| idx == self.highlighted).unwrap_or(0) as isize;
        let next_pos = (pos + delta).clamp(0, matches.len() as isize - 1) as usize;
        self.highlighted = matches[next_pos];
        cx.notify();
    }

    fn open_panel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let max_len = self.items.iter().map(|s| s.chars().count()).max().unwrap_or(8);
        let tw = self.trigger_width.get();
        let estimated = (max_len as f32 * 8.2 + 2.0 * DRAWER_INSET + 2.0 * ROW_PADDING_X).clamp(240.0, 520.0);
        self.panel_width = estimated.max(tw);
        self.panel_offset_x = ((tw - self.panel_width) * 0.5).max(-40.0);
        self.highlighted = self.current;
        self.query.clear();
        self.state = ModalState::Open;
        self.anim_seq += 1;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close_panel(&mut self, chosen: Option<usize>, cx: &mut Context<Self>) {
        if !matches!(self.state, ModalState::Open) {
            return;
        }
        let matches = self.filtered_indices();
        let fly_info = chosen.and_then(|idx| {
            let text = self.items.get(idx)?.clone();
            let pos = matches.iter().position(|&m| m == idx).unwrap_or(0) as isize;
            let center_pos = matches.iter().position(|&m| m == self.highlighted).unwrap_or(0) as isize;
            let slot_delta = pos - center_pos + (WHEEL_SLOTS / 2) as isize;
            let row_y = DRAWER_INSET + HEADER_HEIGHT + ARROW_HEIGHT + slot_delta as f32 * ROW_HEIGHT;
            let row_x = self.panel_offset_x + DRAWER_INSET + ROW_PADDING_X;
            Some((text, row_x, row_y))
        });

        if let Some(idx) = chosen {
            self.current = idx;
            cx.emit(WheelPicked(idx));
        }

        self.anim_seq += 1;
        let epoch = self.anim_seq;
        self.state = ModalState::Closing(fly_info);
        self.closed_at = Some(Instant::now());
        cx.notify();

        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(Duration::from_millis(CLOSE_ANIM_MS)).await;
            let _ = weak.update(cx, |dial, cx| {
                if dial.anim_seq == epoch && matches!(dial.state, ModalState::Closing(_)) {
                    dial.state = ModalState::Closed;
                    dial.query.clear();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.state, ModalState::Open) {
            return;
        }
        let key = ev.keystroke.key.as_str();
        match key {
            "escape" => {
                cx.stop_propagation();
                self.close_panel(None, cx);
            }
            "enter" => {
                cx.stop_propagation();
                let matches = self.filtered_indices();
                let target = if matches.contains(&self.highlighted) {
                    Some(self.highlighted)
                } else {
                    matches.first().copied()
                };
                self.close_panel(target, cx);
            }
            "up" => {
                cx.stop_propagation();
                self.step_cursor(-1, cx);
            }
            "down" => {
                cx.stop_propagation();
                self.step_cursor(1, cx);
            }
            "pageup" => {
                cx.stop_propagation();
                self.step_cursor(-5, cx);
            }
            "pagedown" => {
                cx.stop_propagation();
                self.step_cursor(5, cx);
            }
            "backspace" => {
                cx.stop_propagation();
                self.query.pop();
                self.sync_cursor_to_query();
                cx.notify();
            }
            _ => {
                if let Some(ch) = ev.keystroke.key_char.as_deref()
                    && !ev.keystroke.modifiers.control
                    && !ev.keystroke.modifiers.alt
                    && !ev.keystroke.modifiers.platform
                {
                    cx.stop_propagation();
                    self.query.push_str(ch);
                    self.sync_cursor_to_query();
                    cx.notify();
                }
            }
        }
    }

    fn on_wheel(&mut self, ev: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !matches!(self.state, ModalState::Open) {
            return;
        }
        cx.stop_propagation();
        let dy = f32::from(ev.delta.pixel_delta(gpui::px(ROW_HEIGHT)).y);
        if dy.abs() < 1.0 {
            return;
        }
        self.step_cursor(if dy > 0.0 { -1 } else { 1 }, cx);
    }

    fn build_drawer(&self, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let matches = self.filtered_indices();
        let center_pos = matches.iter().position(|&idx| idx == self.highlighted).unwrap_or(0);
        let half = (WHEEL_SLOTS / 2) as isize;
        let flying_active = matches!(&self.state, ModalState::Closing(Some(_)));

        let slots: Vec<_> = (-half..=half)
            .map(|offset| {
                let target_pos = center_pos as isize + offset;
                let item_idx = if target_pos >= 0 && (target_pos as usize) < matches.len() {
                    Some(matches[target_pos as usize])
                } else {
                    None
                };
                let distance = offset.abs();
                let is_center = distance == 0;
                let alpha = match distance {
                    0 => 1.0,
                    1 => 0.62,
                    _ => 0.30,
                };
                let size = match distance {
                    0 => 15.0,
                    1 => 13.0,
                    _ => 12.0,
                };
                let label = item_idx.and_then(|i| self.items.get(i)).cloned().unwrap_or_default();

                let mut row = div()
                    .id(("dial-slot", (offset + half) as usize))
                    .h(u(ROW_HEIGHT))
                    .px(u(ROW_PADDING_X))
                    .rounded(u(R_SM))
                    .flex()
                    .items_center()
                    .justify_center()
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .text_size(u(size))
                    .text_color(crate::rgb(if is_center { CLR_TEXT } else { CLR_MUTED }))
                    .opacity(if is_center && flying_active { 0.0 } else { alpha });

                if is_center {
                    row = row.bg(crate::rgb(CLR_HOVER)).border_1().border_color(crate::rgb(CLR_LINE));
                }
                if let Some(idx) = item_idx {
                    row = row.cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                        this.close_panel(Some(idx), cx);
                    }));
                }
                row.child(label)
            })
            .collect();

        let search_row = div()
            .h(u(HEADER_HEIGHT))
            .px(u(10.))
            .flex()
            .items_center()
            .gap(u(8.))
            .border_b_1()
            .border_color(crate::rgb(CLR_RULE))
            .child(gpui::svg().path("icons/search.svg").flex_none().size(u(13.)).text_color(crate::rgb(CLR_FAINT)))
            .child(if self.query.is_empty() {
                div().text_size(u(12.5)).text_color(crate::rgb(CLR_FAINT)).child("Type to search")
            } else {
                div()
                    .flex()
                    .items_center()
                    .text_size(u(13.))
                    .text_color(crate::rgb(CLR_TEXT))
                    .child(self.query.clone())
                    .child(div().ml(u(1.)).w(u(1.5)).h(u(15.)).bg(crate::rgb(CLR_ACCENT)))
            });

        let up_btn = arrow_control("dial-up", true, center_pos > 0)
            .on_click(cx.listener(|this, _, _, cx| this.step_cursor(-1, cx)));
        let down_btn = arrow_control("dial-down", false, center_pos + 1 < matches.len())
            .on_click(cx.listener(|this, _, _, cx| this.step_cursor(1, cx)));

        let wheel = div()
            .id("dial-wheel")
            .on_scroll_wheel(cx.listener(Self::on_wheel))
            .flex()
            .flex_col()
            .children(slots);

        div()
            .id("dial-drawer")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .w(u(self.panel_width))
            .p(u(DRAWER_INSET))
            .rounded(u(R_LG))
            .border_1()
            .border_color(crate::rgb(CLR_LINE))
            .bg(crate::rgb(CLR_SURFACE))
            .shadow(crate::shadow_floating())
            .occlude()
            .overflow_hidden()
            .child(search_row)
            .child(up_btn)
            .child(wheel)
            .child(down_btn)
            .on_mouse_down_out(cx.listener(|this, _, _, cx| {
                if matches!(this.state, ModalState::Open) {
                    this.close_panel(None, cx);
                }
            }))
    }
}

fn arrow_control(id: &'static str, up: bool, enabled: bool) -> gpui::Stateful<gpui::Div> {
    let angle = if up {
        std::f32::consts::FRAC_PI_2
    } else {
        -std::f32::consts::FRAC_PI_2
    };
    div()
        .id(id)
        .h(u(ARROW_HEIGHT))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .opacity(if enabled { 0.85 } else { 0.25 })
        .child(
            gpui::svg()
                .path("icons/chevron.svg")
                .size(u(12.))
                .text_color(crate::rgb(CLR_MUTED))
                .with_transformation(gpui::Transformation::rotate(gpui::radians(angle))),
        )
}

fn width_probe(target: Rc<Cell<f32>>) -> impl IntoElement {
    gpui::canvas(
        move |bounds, _, _| target.set(f32::from(bounds.size.width) / crate::ui_scale()),
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

impl Render for WheelSelect {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let is_flying = matches!(&self.state, ModalState::Closing(Some(_)));
        let is_open = matches!(self.state, ModalState::Open);
        let active_label = self.items.get(self.current).cloned().unwrap_or_default();

        let button = div()
            .id("dial")
            .relative()
            .h(u(34.))
            .max_w(u(240.))
            .pl(u(TRIGGER_PAD_LEFT))
            .pr(u(10.))
            .rounded(u(R_SM))
            .bg(crate::rgb(if is_open { CLR_HOVER } else { CLR_BG }))
            .border_1()
            .border_color(crate::rgb(if is_open { CLR_ACCENT } else { CLR_LINE }))
            .flex()
            .items_center()
            .gap(u(8.))
            .cursor_pointer()
            .hover(|s| s.bg(crate::rgb(CLR_HOVER)).border_color(crate::rgb(CLR_MUTED)))
            .child(
                div()
                    .relative()
                    .min_w_0()
                    .truncate()
                    .text_size(u(13.))
                    .text_color(crate::rgb(CLR_TEXT))
                    .when(is_flying, |d| d.opacity(0.0))
                    .child(active_label)
                    .child(width_probe(self.label_width.clone())),
            )
            .child(
                gpui::svg()
                    .path("icons/chevron.svg")
                    .flex_none()
                    .size(u(13.))
                    .text_color(crate::rgb(CLR_MUTED))
                    .with_transformation(gpui::Transformation::rotate(gpui::radians(-std::f32::consts::FRAC_PI_2))),
            )
            .child(width_probe(self.trigger_width.clone()))
            .on_click(cx.listener(|this, _, window, cx| {
                let cooldown = this.closed_at.is_some_and(|t| t.elapsed() < Duration::from_millis(300));
                match this.state {
                    ModalState::Open => this.close_panel(None, cx),
                    ModalState::Closed if !cooldown => this.open_panel(window, cx),
                    _ => {}
                }
            }));

        let seq = self.anim_seq;
        let (dx, lw) = (self.panel_offset_x, self.label_width.get());

        let popup = match &self.state {
            ModalState::Closed => None,
            ModalState::Open => Some(
                self.build_drawer(cx)
                    .absolute()
                    .top_0()
                    .left(u(dx))
                    .with_animation(
                        ("dial-open", seq),
                        Animation::new(Duration::from_millis(220)).with_easing(crate::spring_gentle),
                        move |d, t| d.opacity(t).left(u(dx - 14.0 * (1.0 - t))),
                    )
                    .into_any_element(),
            ),
            ModalState::Closing(fly) => {
                let drawer = self
                    .build_drawer(cx)
                    .absolute()
                    .top_0()
                    .left(u(dx))
                    .with_animation(
                        ("dial-close", seq),
                        Animation::new(Duration::from_millis(CLOSE_ANIM_MS)).with_easing(crate::ease_out_expo),
                        move |d, t| d.opacity(1.0 - t).left(u(dx - 14.0 * t)),
                    );
                let ghost = fly.clone().map(|(text, x, y)| {
                    let row_w = self.panel_width - 2.0 * DRAWER_INSET - 2.0 * ROW_PADDING_X;
                    div()
                        .absolute()
                        .h(u(ROW_HEIGHT))
                        .flex()
                        .items_center()
                        .justify_center()
                        .overflow_hidden()
                        .text_color(crate::rgb(CLR_TEXT))
                        .whitespace_nowrap()
                        .child(text)
                        .with_animation(
                            ("dial-fly", seq),
                            Animation::new(Duration::from_millis(CLOSE_ANIM_MS)).with_easing(crate::spring_snappy),
                            move |d, t| {
                                d.left(u(x + (TRIGGER_PAD_LEFT - x) * t))
                                    .w(u(row_w + (lw - row_w) * t))
                                    .top(u(y + (3.0 - y) * t))
                                    .text_size(u(15.0 + (13.0 - 15.0) * t))
                            },
                        )
                });
                Some(div().absolute().top_0().left_0().child(drawer).children(ghost).into_any_element())
            }
        };

        div()
            .flex_none()
            .relative()
            .child(button)
            .children(popup.map(|layer| deferred(layer).with_priority(1)))
    }
}

}

pub use dial_ctrl::{WheelPicked, WheelSelect};
pub use input_ctrl::{InputField, InputSignal};
pub use segmented_ctrl::SegmentControl;
