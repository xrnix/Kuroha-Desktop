//! Per-source extension settings drawer backed by Android SharedPreferences in the host.

use crate::catalog::{chip, chip_button};
use crate::controls::{InputSignal, InputField};
use crate::store::LibraryStore;
use crate::{CLR_ACCENT_FG, CLR_FAINT, CLR_LINE, CLR_MUTED, R_LG, CLR_RULE, CLR_SURFACE, SourceHandle, CLR_TEXT, u};
use gpui::{
    AnyElement, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};
use serde_json::{Value, json};
use std::collections::HashMap;

pub struct DismissSheet;

pub struct ExtPrefsSheet {
    sources: Vec<SourceHandle>,
    active_ix: usize,
    store: Entity<LibraryStore>,
    pkg: String,
    visible_langs: Vec<String>,
    items: Vec<Value>,
    notice: SharedString,
    text_fields: HashMap<String, Entity<InputField>>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<DismissSheet> for ExtPrefsSheet {}

impl ExtPrefsSheet {
    pub fn new(
        sources: Vec<SourceHandle>,
        shown: Vec<String>,
        pkg: String,
        store: Entity<LibraryStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut drawer = Self {
            sources,
            active_ix: 0,
            store,
            pkg,
            visible_langs: shown,
            items: Vec::new(),
            notice: "Loading…".into(),
            text_fields: HashMap::new(),
            _subs: Vec::new(),
        };
        drawer.fetch_settings(cx);
        drawer
    }

    fn current_source(&self) -> SourceHandle {
        self.sources[self.active_ix].clone()
    }

    fn fetch_settings(&mut self, cx: &mut Context<Self>) {
        let src = self.current_source();
        cx.spawn(async move |this, cx| {
            let reply = src.call(cx, "settings", json!({})).await;
            let _ = this.update(cx, |view, cx| {
                match reply {
                    Ok(Value::Array(list)) => {
                        view.notice = if list.is_empty() {
                            "This extension has no settings.".into()
                        } else {
                            SharedString::default()
                        };
                        view.rebuild_inputs(list, cx);
                    }
                    Ok(_) => view.notice = "This extension has no settings.".into(),
                    Err(err) => view.notice = err.into(),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn rebuild_inputs(&mut self, list: Vec<Value>, cx: &mut Context<Self>) {
        self.text_fields.clear();
        self._subs.clear();
        for pref in list.iter().filter(|p| p["type"] == "text") {
            let key = pref["key"].as_str().unwrap_or_default().to_string();
            let initial = pref["value"].as_str().unwrap_or_default().to_string();
            let field = cx.new(|cx| {
                let mut input = InputField::new("Press Enter to save", cx);
                input.text = initial;
                input.icon = false;
                input
            });
            let k = key.clone();
            self._subs.push(cx.subscribe(&field, move |view, entity, _: &InputSignal, cx| {
                let text = entity.read(cx).text.clone();
                view.save_pref(&k, json!(text), cx);
            }));
            self.text_fields.insert(key, field);
        }
        self.items = list;
    }

    fn save_pref(&mut self, key: &str, value: Value, cx: &mut Context<Self>) {
        let src = self.current_source();
        let key_owned = key.to_string();
        if let Some(slot) = self.items.iter_mut().find(|p| p["key"] == key_owned.as_str()) {
            slot["value"] = value.clone();
        }
        cx.notify();

        cx.spawn(async move |this, cx| {
            let reply = src
                .call(cx, "updateExtensionPref", json!({ "key": key_owned, "value": value }))
                .await;
            let _ = this.update(cx, |view, cx| {
                view.notice = match reply {
                    Ok(Value::Bool(false)) => "Extension rejected the updated preference value.".into(),
                    Ok(_) => SharedString::default(),
                    Err(err) => err.into(),
                };
                cx.notify();
            });
        })
        .detach();
    }

    fn render_pref_row(&self, ix: usize, pref: &Value, cx: &mut Context<Self>) -> AnyElement {
        let key = pref["key"].as_str().unwrap_or_default().to_string();
        let title = pref["title"].as_str().unwrap_or_default().to_string();
        let kind = pref["type"].as_str().unwrap_or_default();
        let enabled = pref["enabled"].as_bool().unwrap_or(true);

        let arr_strings = |field: &str| -> Vec<String> {
            pref[field]
                .as_array()
                .map(|a| a.iter().map(|v| v.as_str().unwrap_or_default().to_string()).collect())
                .unwrap_or_default()
        };

        let mut summary = pref["summary"].as_str().unwrap_or_default().to_string();
        if kind == "switch" {
            let field = if pref["value"].as_bool() == Some(true) {
                "summaryOn"
            } else {
                "summaryOff"
            };
            if let Some(text) = pref[field].as_str() {
                summary = text.to_string();
            }
        } else if kind == "list" {
            let (labels, vals) = (arr_strings("entries"), arr_strings("values"));
            let active_label = vals
                .iter()
                .position(|v| Some(v.as_str()) == pref["value"].as_str())
                .and_then(|pos| labels.get(pos))
                .cloned()
                .unwrap_or_default();
            summary = summary.replace("%s", &active_label);
        }

        let widget: AnyElement = match kind {
            "switch" => {
                let checked = pref["value"].as_bool().unwrap_or(false);
                let k_off = key.clone();
                div()
                    .flex()
                    .gap(u(6.0))
                    .child(
                        chip_button(("off", ix), "Off", !checked).on_click(cx.listener(
                            move |view, _, _, cx| view.save_pref(&k_off, json!(false), cx),
                        )),
                    )
                    .child(
                        chip_button(("on", ix), "On", checked).on_click(cx.listener(
                            move |view, _, _, cx| view.save_pref(&key, json!(true), cx),
                        )),
                    )
                    .into_any_element()
            }
            "list" | "multi" => {
                let (labels, vals) = (arr_strings("entries"), arr_strings("values"));
                let selected: Vec<String> = match &pref["value"] {
                    Value::Array(arr) => arr
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect(),
                    v => v.as_str().map(|s| vec![s.to_string()]).unwrap_or_default(),
                };
                let allow_multi = kind == "multi";
                div()
                    .flex()
                    .flex_wrap()
                    .gap(u(6.0))
                    .children(labels.into_iter().zip(vals).enumerate().map(
                        |(opt_ix, (label, val))| {
                            let is_on = selected.contains(&val);
                            let (k, sel_copy) = (key.clone(), selected.clone());
                            chip(SharedString::from(format!("opt-{ix}-{opt_ix}")), label, is_on)
                                .on_click(cx.listener(move |view, _, _, cx| {
                                    if allow_multi {
                                        let mut next = sel_copy.clone();
                                        if is_on {
                                            next.retain(|x| *x != val);
                                        } else {
                                            next.push(val.clone());
                                        }
                                        view.save_pref(&k, json!(next), cx);
                                    } else if !is_on {
                                        view.save_pref(&k, json!(val), cx);
                                    }
                                }))
                        },
                    ))
                    .into_any_element()
            }
            "text" => self
                .text_fields
                .get(&key)
                .map(|f| f.clone().into_any_element())
                .unwrap_or_else(|| div().into_any_element()),
            _ => div().into_any_element(),
        };

        div()
            .py(u(14.0))
            .flex()
            .flex_col()
            .gap(u(8.0))
            .border_b_1()
            .border_color(crate::rgb(CLR_RULE))
            .when(!enabled, |d| d.opacity(0.5))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
            .when(!summary.is_empty(), |d| {
                d.child(
                    div()
                        .text_size(u(13.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(summary),
                )
            })
            .when_some(pref["message"].as_str().filter(|_| kind == "text"), |d, msg| {
                d.child(
                    div()
                        .text_size(u(12.0))
                        .text_color(crate::rgb(CLR_FAINT))
                        .child(msg.to_string()),
                )
            })
            .when(!enabled, |d| {
                d.child(
                    div()
                        .text_size(u(12.0))
                        .text_color(crate::rgb(CLR_FAINT))
                        .child("The extension hasn't loaded these options yet. Browse the source once, then come back."),
                )
            })
            .when(enabled, |d| d.child(widget))
            .into_any_element()
    }
}

impl Render for ExtPrefsSheet {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pref_rows: Vec<AnyElement> = self
            .items
            .iter()
            .enumerate()
            .map(|(ix, p)| self.render_pref_row(ix, p, cx))
            .collect();
        let ext_name = self
            .sources
            .first()
            .map(|s| s.name.clone())
            .unwrap_or_default();

        let lang_tabs = (self.sources.len() > 1).then(|| {
            div()
                .flex()
                .flex_wrap()
                .gap(u(6.0))
                .pb(u(8.0))
                .children(self.sources.iter().enumerate().map(|(ix, s)| {
                    chip(
                        SharedString::from(format!("ext-lang-{ix}")),
                        s.lang.clone(),
                        ix == self.active_ix,
                    )
                    .on_click(cx.listener(move |view, _, _, cx| {
                        if view.active_ix != ix {
                            view.active_ix = ix;
                            view.items.clear();
                            view.notice = "Loading…".into();
                            view.fetch_settings(cx);
                            cx.notify();
                        }
                    }))
                }))
        });

        let browse_toggle = (self.sources.len() > 1).then(|| {
            let lang = self.current_source().lang;
            let active = self.visible_langs.contains(&lang);
            div()
                .flex()
                .items_center()
                .gap_3()
                .pb(u(8.0))
                .child(
                    div()
                        .text_size(u(13.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(format!("Show {lang} in Browse")),
                )
                .child(
                    chip("in-browse", if active { "on" } else { "off" }, active).on_click(
                        cx.listener(move |view, _, _, cx| {
                            let mut next = view.visible_langs.clone();
                            if active {
                                next.retain(|x| *x != lang);
                            } else {
                                next.push(lang.clone());
                            }
                            if !next.is_empty() {
                                view.visible_langs = next.clone();
                                let pkg = view.pkg.clone();
                                view.store
                                    .update(cx, |s, cx| s.save_enabled_langs(&pkg, next, cx));
                                cx.notify();
                            }
                        }),
                    ),
                )
        });

        div()
            .id("ext-settings")
            .occlude()
            .absolute()
            .top_0()
            .right_0()
            .bottom_0()
            .w(u(460.0))
            .rounded_l(u(R_LG))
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
                            .child(format!("{ext_name} settings")),
                    )
                    .child(
                        chip_button("ext-settings-close", "Close", false)
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(DismissSheet))),
                    ),
            )
            .child(
                div()
                    .id("ext-prefs-scroll")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(u(24.0))
                    .pb(u(24.0))
                    .children(lang_tabs)
                    .children(browse_toggle)
                    .when(!self.notice.is_empty(), |d| {
                        d.child(
                            div()
                                .py(u(10.0))
                                .text_size(u(13.0))
                                .text_color(crate::rgb(CLR_ACCENT_FG))
                                .child(self.notice.clone()),
                        )
                    })
                    .children(pref_rows),
            )
    }
}
