//! In-window WebView overlay for bot-gate clearance and manual sign-in flows.

use crate::catalog::chip_button;
use crate::host::JvmBridge;
use crate::store::LibraryStore;
use crate::{CLR_LINE, CLR_RULE, CLR_TEXT, u};
use futures::channel::oneshot;
use gpui::{
    App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Pixels, Render, Size, StatefulInteractiveElement, Styled, Subscription, WeakEntity, Window,
    WindowHandle, div, px,
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const GATE_CLEAR_PROBE_JS: &str = r#"(() => {
  const gated = /just a moment|attention required|un instant|security check/i.test(document.title || '')
    || location.pathname.startsWith('/@waf/challenge')
    || !!document.querySelector('[name="cf-turnstile-response"], #cf-challenge-running, #challenge-stage, #challenge-form, #challenge-running, script[src*="challenges.cloudflare.com/turnstile"]');
  return document.readyState === 'complete' && !gated && !!document.body && document.body.innerText.trim().length > 0;
})()"#;

const TIMEOUT_LIMIT: Duration = Duration::from_secs(120);
const AUTO_REVEAL_AT: Duration = Duration::from_secs(12);
const PILL_SHOW_AT: Duration = Duration::from_secs(2);

enum OverlayMode {
    Clearance(oneshot::Sender<bool>),
    ManualAuth(Option<Box<dyn FnOnce(&mut App) + Send>>),
}

pub struct HealthProbe {
    webview: Option<wry::WebView>,
    heading: &'static str,
    visible: bool,
    show_pill: bool,
    domain: String,
    root: WeakEntity<crate::Root>,
    store: Entity<LibraryStore>,
    #[cfg(target_os = "linux")]
    closed: Arc<AtomicBool>,
    _sub: Subscription,
}

#[cfg(target_os = "linux")]
impl Drop for HealthProbe {
    fn drop(&mut self) {
        if let Some(view) = self.webview.take() {
            crate::webviews::native::close(&view);
            drop(view);
            crate::webviews::native::after_close();
        }
    }
}

pub fn resolve_browser_ua(_extension_agent: String) -> String {
    if cfg!(target_os = "macos") {
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.3 Safari/605.1.15".into()
    } else {
        String::new()
    }
}

fn primary_window(cx: &App) -> Option<WindowHandle<crate::Root>> {
    cx.windows().into_iter().find_map(|win| win.downcast::<crate::Root>())
}

pub fn solve(cx: &mut App, host: Arc<JvmBridge>, url: String, user_agent: String) -> oneshot::Receiver<bool> {
    let (tx, rx) = oneshot::channel();
    open_overlay(cx, host, url, user_agent, "Verify to continue", OverlayMode::Clearance(tx));
    rx
}

pub fn browse(cx: &mut App, host: Arc<JvmBridge>, url: String, user_agent: String) {
    open_overlay(
        cx,
        host,
        url,
        user_agent,
        "Solve captcha or sign in, then close this",
        OverlayMode::ManualAuth(None),
    );
}

pub fn browse_with_retry(
    cx: &mut App,
    host: Arc<JvmBridge>,
    url: String,
    user_agent: String,
    on_done: impl FnOnce(&mut App) + Send + 'static,
) {
    open_overlay(
        cx,
        host,
        url,
        user_agent,
        "Solve captcha or sign in, then close this",
        OverlayMode::ManualAuth(Some(Box::new(on_done))),
    );
}

fn open_overlay(
    cx: &mut App,
    host: Arc<JvmBridge>,
    url: String,
    user_agent: String,
    heading: &'static str,
    mode: OverlayMode,
) {
    cx.defer(move |cx| {
        let Some(handle) = primary_window(cx) else {
            return;
        };
        let _ = handle.update(cx, |root, window, cx| {
            let created = crate::webviews::with_builder(|b| {
                let mut cfg = b.with_url(&url).with_bounds(viewport_rect(crate::titlebar::viewport(window)));
                if !user_agent.is_empty() {
                    cfg = cfg.with_user_agent(&user_agent);
                }
                #[cfg(target_os = "linux")]
                {
                    crate::webviews::native::build(cfg, 600.0, 724.0)
                }
                #[cfg(not(target_os = "linux"))]
                {
                    cfg.build_as_child(window)
                }
            });

            let view = match created {
                Ok(wv) => wv,
                Err(err) => {
                    eprintln!("system webview unavailable: {err}");
                    return;
                }
            };

            let root_weak = cx.weak_entity();
            let store = root.store.clone();
            let entity = cx.new(|cx| HealthProbe::init(view, host, url, user_agent, heading, mode, root_weak, store, window, cx));
            root.check_sub = Some(cx.observe(&entity, |_, _, cx| cx.notify()));
            root.check = Some(entity);
            cx.notify();
        });
    });
}

impl HealthProbe {
    pub fn is_open(&self) -> bool {
        self.visible
    }

    #[allow(clippy::too_many_arguments)]
    fn init(
        webview: wry::WebView,
        host: Arc<JvmBridge>,
        url: String,
        user_agent: String,
        heading: &'static str,
        mode: OverlayMode,
        root: WeakEntity<crate::Root>,
        store: Entity<LibraryStore>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        crate::webviews::native::stay_resident(&webview);
        let manual = matches!(mode, OverlayMode::ManualAuth(_));
        let host_label = url
            .split("//")
            .nth(1)
            .and_then(|tail| tail.split('/').next())
            .unwrap_or(&url)
            .to_string();
        let root_for_close = root.clone();

        #[cfg(target_os = "linux")]
        let closed = Arc::new(AtomicBool::new(false));
        #[cfg(target_os = "linux")]
        let closed_watch = closed.clone();

        cx.spawn_in(window, async move |weak, cx| {
            let (mut waiter, mut on_manual_done) = match mode {
                OverlayMode::Clearance(tx) => (Some(tx), None),
                OverlayMode::ManualAuth(cb) => (None, cb),
            };

            let mut baseline_tokens: Option<Vec<String>> = None;
            let boot_at = Instant::now();
            let probe_ok = Arc::new(AtomicBool::new(false));
            let ua_holder = Arc::new(Mutex::new(user_agent.clone()));
            let mut steady_ticks = 0u8;
            let mut shown = manual;
            let mut captured_cookies = Vec::new();

            if manual {
                let _ = weak.update(cx, |view: &mut HealthProbe, cx| {
                    view.visible = true;
                    cx.notify();
                });
            }

            let dismiss = |cx: &mut gpui::AsyncWindowContext| {
                let _ = root_for_close.update(cx, |root: &mut crate::Root, cx| {
                    root.check = None;
                    cx.notify();
                });
            };

            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;

                #[cfg(target_os = "linux")]
                if closed_watch.load(Ordering::Relaxed) {
                    dismiss(cx);
                    if manual {
                        break;
                    }
                    return;
                }

                if !manual && !shown && boot_at.elapsed() > PILL_SHOW_AT {
                    let _ = weak.update(cx, |view: &mut HealthProbe, cx| {
                        view.show_pill = true;
                        cx.notify();
                    });
                }

                if !shown && boot_at.elapsed() > AUTO_REVEAL_AT {
                    shown = true;
                    let _ = weak.update(cx, |view: &mut HealthProbe, cx| {
                        view.visible = true;
                        cx.notify();
                    });
                }

                if !manual && boot_at.elapsed() > TIMEOUT_LIMIT {
                    dismiss(cx);
                    return;
                }

                let Ok(cookie_res) = weak.update(cx, |view: &mut HealthProbe, _| {
                    view.webview
                        .as_ref()
                        .map(|wv| wv.cookies_for_url(&url))
                        .unwrap_or(Ok(Vec::new()))
                }) else {
                    break;
                };
                let jar = cookie_res.unwrap_or_default();

                if manual {
                    captured_cookies = jar;
                    let ua_sink = user_agent.is_empty().then(|| ua_holder.clone());
                    if let Some(slot) = ua_sink {
                        let _ = weak.update(cx, |view: &mut HealthProbe, _| {
                            if let Some(wv) = view.webview.as_ref() {
                                let _ = wv.evaluate_script_with_callback("navigator.userAgent", move |val| {
                                    if let Ok(parsed) = serde_json::from_str::<String>(&val) {
                                        *slot.lock().unwrap() = parsed;
                                    }
                                });
                            }
                        });
                    }
                    continue;
                }

                let cf_tokens: Vec<String> = jar
                    .iter()
                    .filter(|c| c.name() == "cf_clearance")
                    .map(|c| c.value().to_string())
                    .collect();

                let Some(ref initial) = baseline_tokens else {
                    if !cf_tokens.is_empty() {
                        let _ = weak.update(cx, |view: &mut HealthProbe, _| {
                            if let Some(wv) = view.webview.as_ref() {
                                for item in jar.iter().filter(|c| c.name() == "cf_clearance") {
                                    let _ = wv.delete_cookie(item);
                                }
                                let _ = wv.load_url(&url);
                            }
                        });
                    }
                    baseline_tokens = Some(cf_tokens);
                    continue;
                };

                steady_ticks = if probe_ok.swap(false, Ordering::Relaxed) {
                    steady_ticks.saturating_add(1)
                } else {
                    0
                };

                let flag = probe_ok.clone();
                let ua_sink = user_agent.is_empty().then(|| ua_holder.clone());
                let _ = weak.update(cx, |view: &mut HealthProbe, _| {
                    let Some(wv) = view.webview.as_ref() else {
                        return Ok(());
                    };
                    if let Some(slot) = ua_sink {
                        let _ = wv.evaluate_script_with_callback("navigator.userAgent", move |val| {
                            if let Ok(parsed) = serde_json::from_str::<String>(&val) {
                                *slot.lock().unwrap() = parsed;
                            }
                        });
                    }
                    wv.evaluate_script_with_callback(GATE_CLEAR_PROBE_JS, move |val| {
                        if val == "true" {
                            flag.store(true, Ordering::Relaxed);
                        }
                    })
                });

                let fresh_token = cf_tokens.iter().any(|tok| !initial.contains(tok));
                if steady_ticks == 0 || (!fresh_token && steady_ticks < 2) {
                    continue;
                }

                let effective_ua = ua_holder.lock().unwrap().clone();
                if effective_ua.is_empty() {
                    continue;
                }

                let raw_cookies = jar.iter().map(|c| c.to_string()).collect();
                let synced = host
                    .call("setUserAgent", serde_json::json!({ "url": url, "userAgent": effective_ua }))
                    .await
                    .is_ok()
                    && host.push_host_cookies(&url, raw_cookies).await.is_ok();
                if let Some(tx) = waiter.take() {
                    let _ = tx.send(synced);
                }
                dismiss(cx);
                return;
            }

            let effective_ua = ua_holder.lock().unwrap().clone();
            if !effective_ua.is_empty() {
                let _ = host
                    .call("setUserAgent", serde_json::json!({ "url": url, "userAgent": effective_ua }))
                    .await;
            }
            let raw_cookies = captured_cookies.iter().map(|c| c.to_string()).collect();
            let _ = host.push_host_cookies(&url, raw_cookies).await;
            if let Some(cb) = on_manual_done.take() {
                let _ = cx.update(|_, cx| cb(cx));
            }
        })
        .detach();

        let sub = cx.observe(&store, |_, _, cx| cx.notify());
        Self {
            webview: Some(webview),
            heading,
            visible: manual,
            show_pill: false,
            domain: host_label,
            root,
            store,
            #[cfg(target_os = "linux")]
            closed,
            _sub: sub,
        }
    }
}

fn dialog_frame(viewport: Size<Pixels>) -> (f32, f32, f32, f32) {
    let vw = f32::from(viewport.width);
    let vh = f32::from(viewport.height);
    let w = f32::from(u(600.0)).min(vw - f32::from(u(48.0)));
    let h = f32::from(u(780.0)).min(vh - f32::from(u(48.0)));
    ((vw - w) * 0.5, (vh - h) * 0.5, w, h)
}

impl Render for HealthProbe {
    #[allow(refining_impl_trait)]
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (x, y, w, h) = dialog_frame(crate::titlebar::viewport(window));
        let (win_x, win_y) = crate::titlebar::origin(window);
        let bar_h = f32::from(u(56.0));

        #[cfg(target_os = "linux")]
        if self.visible
            && let Some(wv) = self.webview.as_ref()
        {
            let closed = self.closed.clone();
            crate::webviews::native::present(wv, self.heading, move || {
                closed.store(true, Ordering::Relaxed);
            });
        }

        if self.visible {
            if let Some(wv) = self.webview.as_ref() {
                let _ = wv.set_bounds(rect_of(win_x + x, win_y + y + bar_h, w, h - bar_h));
            }
        } else {
            if let Some(wv) = self.webview.as_ref() {
                let _ = wv.set_bounds(rect_of(-10000.0, 0.0, w, h - bar_h));
            }
            if !self.show_pill {
                return div().into_any_element();
            }
            let bottom = if crate::update::pending(self.store.read(cx)).is_some() {
                76.0
            } else {
                24.0
            };
            return div()
                .id("check-pill")
                .occlude()
                .absolute()
                .bottom(u(bottom))
                .right(u(24.0))
                .h(u(40.0))
                .pl(u(16.0))
                .pr(u(5.0))
                .gap(u(12.0))
                .flex()
                .items_center()
                .rounded(u(20.0))
                .bg(crate::rgb(crate::CLR_SURFACE))
                .border_1()
                .border_color(crate::rgb(CLR_LINE))
                .text_size(u(13.0))
                .text_color(crate::rgb(crate::CLR_MUTED))
                .child(format!("Checking {}…", self.domain))
                .child(chip_button("check-show", "Show now", false).on_click(cx.listener(|this, _, _, cx| {
                    this.visible = true;
                    cx.notify();
                })))
                .into_any_element();
        }

        div()
            .id("check-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .bg(crate::rgba((crate::CLR_BG << 8) | 0x8C))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(w))
                    .h(px(h))
                    .flex()
                    .flex_col()
                    .bg(crate::rgb(crate::CLR_SURFACE))
                    .border_1()
                    .border_color(crate::rgb(CLR_LINE))
                    .rounded(u(12.0))
                    .overflow_hidden()
                    .child(
                        div()
                            .h(px(bar_h))
                            .flex_none()
                            .px(u(20.0))
                            .flex()
                            .items_center()
                            .border_b_1()
                            .border_color(crate::rgb(CLR_RULE))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(u(16.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(crate::rgb(CLR_TEXT))
                                    .child(self.heading),
                            )
                            .child(chip_button("check-close", "Close", false).on_click(cx.listener(|this, _, _, cx| {
                                let _ = this.root.update(cx, |root, cx| {
                                    root.check = None;
                                    cx.notify();
                                });
                            }))),
                    ),
            )
            .into_any_element()
    }
}

fn rect_of(x: f32, y: f32, w: f32, h: f32) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::LogicalPosition::new(f64::from(x), f64::from(y)).into(),
        size: wry::dpi::LogicalSize::new(f64::from(w), f64::from(h)).into(),
    }
}

fn viewport_rect(size: Size<Pixels>) -> wry::Rect {
    rect_of(0.0, 0.0, f32::from(size.width), f32::from(size.height))
}
