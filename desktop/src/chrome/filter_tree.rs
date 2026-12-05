//! Dynamic source filter controls driven by host filter JSON descriptors.

use crate::browse::BrowseView;
use crate::catalog::chip_button;
use crate::controls::InputField;
use crate::{CLR_ACCENT, CLR_BG, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_RULE, CLR_SURFACE, CLR_TEXT, R_MD, u};
use gpui::{
    AnimationExt as _,
    AnyElement, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use serde_json::{Value, json};
use std::collections::HashMap;

pub type Path = (usize, Option<usize>);

pub fn get_mut(filters: &mut [Value], (outer, inner): Path) -> Option<&mut Value> {
    let node = filters.get_mut(outer)?;
    match inner {
        Some(child) => node["filters"].get_mut(child),
        None => Some(node),
    }
}

pub fn paths(filters: &[Value]) -> Vec<(Path, &Value)> {
    filters
        .iter()
        .enumerate()
        .flat_map(|(outer, entry)| {
            let nested = entry["filters"]
                .as_array()
                .into_iter()
                .flatten()
                .enumerate()
                .map(move |(inner, child)| ((outer, Some(inner)), child));
            std::iter::once(((outer, None), entry)).chain(nested)
        })
        .collect()
}

pub fn collect_text_inputs(filters: &[Value], cx: &mut Context<BrowseView>) -> HashMap<Path, Entity<InputField>> {
    paths(filters)
        .into_iter()
        .filter(|(_, item)| item["type"] == "text")
        .map(|(loc, item)| {
            let hint = item["name"].as_str().unwrap_or("").to_string();
            let value = item["state"].as_str().unwrap_or("").to_string();
            let input = cx.new(|cx| {
                let mut field = InputField::new(hint, cx);
                field.text = value;
                field
            });
            (loc, input)
        })
        .collect()
}

pub fn changed(filters: &[Value], defaults: &[Value]) -> usize {
    paths(filters)
        .into_iter()
        .zip(paths(defaults))
        .filter(|((_, a), (_, b))| a["type"] != "group" && a["state"] != b["state"])
        .count()
}

pub fn cycle_filter_tri(filter: &Value, option_idx: usize) -> Value {
    match filter["type"].as_str() {
        Some("checkbox") => json!(!filter["state"].as_bool().unwrap_or(false)),
        Some("tristate") => json!((filter["state"].as_u64().unwrap_or(0) + 1) % 3),
        Some("select") => json!(option_idx),
        Some("sort") => match filter["state"]["index"].as_u64() {
            Some(cur) if cur as usize == option_idx => json!({
                "index": option_idx,
                "ascending": !filter["state"]["ascending"].as_bool().unwrap_or(false)
            }),
            _ => json!({ "index": option_idx, "ascending": false }),
        },
        _ => filter["state"].clone(),
    }
}

fn group_card(label: &str, body: AnyElement) -> AnyElement {
    div()
        .w_full()
        .p(u(14.0))
        .rounded(u(R_MD))
        .bg(crate::rgb(CLR_BG))
        .flex()
        .flex_col()
        .gap(u(10.0))
        .when(!label.is_empty(), |d| {
            d.child(
                div()
                    .font_family(crate::fonts::mono())
                    .text_size(u(10.5))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(crate::rgb(CLR_MUTED))
                    .child(label.to_uppercase()),
            )
        })
        .child(body)
        .into_any_element()
}

fn filter_toggle_row(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    on: bool,
) -> gpui::Stateful<gpui::Div> {
    let label: SharedString = label.into();
    let knob_key = label.clone();
    div()
        .id(id)
        .w_full()
        .px(u(14.0))
        .py(u(11.0))
        .rounded(u(R_MD))
        .bg(crate::rgb(CLR_BG))
        .flex()
        .items_center()
        .justify_between()
        .gap(u(14.0))
        .cursor_pointer()
        .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_size(u(13.0))
                .font_weight(FontWeight::MEDIUM)
                .text_color(crate::rgb(CLR_TEXT))
                .child(label),
        )
        .child(
            div()
                .flex_none()
                .relative()
                .w(u(42.0))
                .h(u(24.0))
                .rounded_full()
                .border_1()
                .border_color(crate::rgb(if on { CLR_ACCENT } else { CLR_LINE }))
                .bg(crate::rgb(if on { CLR_ACCENT } else { CLR_SURFACE }))
                .child(
                    div()
                        .absolute()
                        .rounded_full()
                        .bg(crate::rgb(if on { CLR_BG } else { CLR_MUTED }))
                        .with_animation(
                            SharedString::from(format!("ft-knob-{knob_key}-{on}")),
                            crate::toggle_anim(),
                            move |el, t| {
                                let p = if on { t } else { 1.0 - t };
                                el.top(u(4.0 - 1.0 * p))
                                    .left(u(4.0 + 17.0 * p))
                                    .size(u(14.0 + 2.0 * p))
                            },
                        ),
                ),
        )
}

fn element_key(loc: Path, choice: usize) -> SharedString {
    format!("f{}-{}-{choice}", loc.0, loc.1.map_or(-1, |idx| idx as i64)).into()
}

fn is_compact_card(item: &Value) -> bool {
    matches!(item["type"].as_str(), Some("select" | "sort"))
        && item["values"].as_array().is_some_and(|v| v.len() <= 8)
}

fn build_widget(
    loc: Path,
    item: &Value,
    inputs: &HashMap<Path, Entity<InputField>>,
    in_chip_group: bool,
    cx: &mut Context<BrowseView>,
) -> AnyElement {
    let label = item["name"].as_str().unwrap_or("");
    let weak_browse = cx.entity().downgrade();
    let pick_handler = |choice: usize| {
        let handle = weak_browse.clone();
        move |_: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut gpui::App| {
            let _ = handle.update(cx, |view, cx| view.apply_ext_filter(loc, choice, cx));
        }
    };

    match item["type"].as_str().unwrap_or("") {
        "header" => div()
            .pt(u(4.0))
            .font_family(crate::fonts::mono())
            .text_size(u(10.5))
            .text_color(crate::rgb(CLR_FAINT))
            .child(label.to_uppercase())
            .into_any_element(),
        "separator" => div().h(u(1.0)).bg(crate::rgb(CLR_RULE)).into_any_element(),
        "text" => {
            let input_el = div().children(inputs.get(&loc).cloned()).into_any_element();
            group_card(label, input_el)
        }
        "checkbox" => {
            let checked = item["state"].as_bool().unwrap_or(false);
            if in_chip_group {
                chip_button(element_key(loc, 0), label.to_string(), checked)
                    .on_click(pick_handler(0))
                    .into_any_element()
            } else {
                filter_toggle_row(element_key(loc, 0), label.to_string(), checked)
                    .on_click(pick_handler(0))
                    .into_any_element()
            }
        }
        "tristate" => {
            let val = item["state"].as_u64().unwrap_or(0);
            let chip = chip_button(element_key(loc, 0), label.to_string(), val == 1);
            let final_chip = if val == 2 {
                chip.border_1()
                    .border_color(crate::rgb(crate::DANGER))
                    .text_color(crate::rgb(crate::DANGER))
                    .line_through()
                    .child(crate::tinted_svg("icons/close.svg", 12.0, crate::DANGER))
            } else {
                chip
            };
            final_chip.on_click(pick_handler(0)).into_any_element()
        }
        kind @ ("select" | "sort") => {
            let options = item["values"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            let (selected_idx, asc) = match kind {
                "select" => (item["state"].as_u64().map(|v| v as usize), false),
                _ => (
                    item["state"]["index"].as_u64().map(|v| v as usize),
                    item["state"]["ascending"].as_bool().unwrap_or(false),
                ),
            };
            let chips = options.iter().enumerate().map(|(idx, val)| {
                let text = val.as_str().unwrap_or("").to_string();
                let active = selected_idx == Some(idx);
                let label_with_dir = if kind == "sort" && active {
                    if asc { format!("{text} ↑") } else { format!("{text} ↓") }
                } else {
                    text
                };
                chip_button(element_key(loc, idx), label_with_dir, active)
                    .on_click(pick_handler(idx))
            });
            group_card(
                label,
                div().flex().flex_wrap().gap(u(6.0)).children(chips).into_any_element(),
            )
        }
        "group" => {
            let nested = item["filters"].as_array().map(Vec::as_slice).unwrap_or(&[]);
            let chip_only = nested
                .iter()
                .all(|child| matches!(child["type"].as_str(), Some("checkbox" | "tristate")));
            let children: Vec<_> = nested
                .iter()
                .enumerate()
                .map(|(inner, child)| build_widget((loc.0, Some(inner)), child, inputs, chip_only, cx))
                .collect();
            let body = if chip_only {
                div().flex().flex_wrap().gap(u(6.0)).children(children).into_any_element()
            } else {
                div().flex().flex_col().gap(u(10.0)).children(children).into_any_element()
            };
            group_card(label, body)
        }
        _ => div().into_any_element(),
    }
}

pub fn list(filters: &[Value], inputs: &HashMap<Path, Entity<InputField>>, cx: &mut Context<BrowseView>) -> AnyElement {
    let mut rows: Vec<AnyElement> = Vec::new();
    let mut i = 0;
    while i < filters.len() {
        if is_compact_card(&filters[i]) && i + 1 < filters.len() && is_compact_card(&filters[i + 1]) {
            let left = build_widget((i, None), &filters[i], inputs, false, cx);
            let right = build_widget((i + 1, None), &filters[i + 1], inputs, false, cx);
            rows.push(
                div()
                    .w_full()
                    .flex()
                    .gap(u(12.0))
                    .child(div().flex_1().min_w_0().child(left))
                    .child(div().flex_1().min_w_0().child(right))
                    .into_any_element(),
            );
            i += 2;
        } else {
            rows.push(build_widget((i, None), &filters[i], inputs, false, cx));
            i += 1;
        }
    }
    div()
        .flex()
        .flex_col()
        .gap(u(12.0))
        .children(rows)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_filter_state_transitions() {
        assert_eq!(cycle_filter_tri(&json!({"type":"tristate","state":2}), 0), json!(0));
        assert_eq!(cycle_filter_tri(&json!({"type":"checkbox","state":false}), 0), json!(true));
        let sort = json!({"type":"sort","state":{"index":1,"ascending":false}});
        assert_eq!(cycle_filter_tri(&sort, 1), json!({"index":1,"ascending":true}));
        assert_eq!(cycle_filter_tri(&sort, 0), json!({"index":0,"ascending":false}));
        let mut items = vec![
            json!({"type":"header"}),
            json!({"type":"group","filters":[{"type":"checkbox","state":false}]}),
        ];
        let baseline = items.clone();
        *get_mut(&mut items, (1, Some(0))).unwrap().get_mut("state").unwrap() = json!(true);
        assert_eq!(paths(&items).len(), 3);
        assert_eq!(changed(&items, &baseline), 1);
    }
}
