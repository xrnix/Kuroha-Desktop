//! Offscreen/hidden WebView manager for extension scripts and interactive anti-bot challenges.
//! Enforces view limits, idle reaping, and WebKit process cleanup to bound memory overhead.

use crate::host::JvmBridge;
use futures::StreamExt;
use gpui::{App, AppContext, Context, IntoElement, Render, Styled, Window, div, px, size};
#[cfg(not(target_os = "linux"))]
use gpui::{Bounds, WindowBounds, WindowHandle, WindowOptions};
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

const VIEW_LIMIT: usize = 6;
const IDLE_TTL_SECS: u64 = 15;

const SHIM_BOOTSTRAP_JS: &str = r#"(() => {
  try { if (window !== window.top && window.top.location.origin !== location.origin) return; } catch (_) { return; }
  if (window !== window.top && !window.webkit) return;
  const emitIpc = (payload) => { try { (window.webkit ? window.webkit.messageHandlers.ipc : window.ipc).postMessage(JSON.stringify(payload)); } catch (_) {} };
  Object.defineProperty(window, '__kurohaPost', { value: emitIpc });
  const resolveAbs = (raw) => { try { return new URL(raw, location.href).href; } catch (_) { return String(raw); } };
  const pending = new Map();
  const makeReqId = () => Math.random().toString(36).slice(2) + Date.now().toString(36);
  Object.defineProperty(window, '__kurohaIntercepted', {
    value: (reqId, res) => { const done = pending.get(reqId); if (done) { pending.delete(reqId); done(res); } }
  });
  const decodeBody = (res) => Uint8Array.from(atob(res.body || ''), (ch) => ch.charCodeAt(0));
  if (window !== window.top && /^https?:/.test(location.href)) {
    const reqId = makeReqId();
    pending.set(reqId, (res) => {
      if (!res || res.error) return;
      document.open();
      document.write(new TextDecoder().decode(decodeBody(res)));
      document.close();
    });
    emitIpc({ t: 'request', id: reqId, url: location.href, method: 'GET', main: false });
  }
  const origFetch = window.fetch;
  if (origFetch) {
    window.fetch = function (target, opts) {
      const ctx = this, callArgs = arguments;
      const absUrl = resolveAbs(typeof target === 'string' ? target : (target && target.url) || String(target));
      const verb = ((opts && opts.method) || (target && target.method) || 'GET').toUpperCase();
      const reqId = makeReqId();
      const gate = new Promise((resolve) => {
        pending.set(reqId, resolve);
        setTimeout(() => window.__kurohaIntercepted(reqId, null), 60000);
      });
      emitIpc({ t: 'request', id: reqId, url: absUrl, method: verb, main: false });
      return gate.then((res) => {
        if (!res) return origFetch.apply(ctx, callArgs);
        if (res.error) throw new TypeError('Failed to fetch');
        return new Response(decodeBody(res), { status: res.status || 200, statusText: res.reason || 'OK', headers: res.headers || {} });
      });
    };
  }
  const proxyRequest = (absUrl, verb) => {
    const reqId = makeReqId();
    const gate = new Promise((resolve) => {
      pending.set(reqId, resolve);
      setTimeout(() => window.__kurohaIntercepted(reqId, null), 60000);
    });
    emitIpc({ t: 'request', id: reqId, url: absUrl, method: verb, main: false });
    return gate;
  };
  const proto = XMLHttpRequest.prototype;
  const baseOpen = proto.open, baseSend = proto.send, baseAbort = proto.abort;
  const xhrState = new WeakMap();
  proto.open = function (verb, rawUrl, asyncMode) {
    xhrState.set(this, { url: resolveAbs(rawUrl), method: String(verb || 'GET').toUpperCase(), async: asyncMode !== false });
    return baseOpen.apply(this, arguments);
  };
  proto.abort = function () {
    const info = xhrState.get(this);
    if (info) info.aborted = true;
    return baseAbort.apply(this, arguments);
  };
  const finishXhr = (xhr, info, res) => {
    const bytes = res.error ? new Uint8Array() : decodeBody(res);
    const bodyText = new TextDecoder().decode(bytes);
    const hdrs = res.headers || {};
    const kind = xhr.responseType;
    let payload = bodyText;
    if (kind === 'json') { try { payload = JSON.parse(bodyText); } catch (_) { payload = null; } }
    else if (kind === 'arraybuffer') payload = bytes.buffer;
    else if (kind === 'blob') payload = new Blob([bytes], { type: hdrs['Content-Type'] || hdrs['content-type'] || '' });
    const fields = {
      readyState: 4,
      status: res.error ? 0 : res.status || 200,
      statusText: res.error ? '' : res.reason || 'OK',
      responseURL: info.url,
      response: payload,
      responseText: kind === '' || kind === 'text' ? bodyText : ''
    };
    for (const key in fields) Object.defineProperty(xhr, key, { configurable: true, get: () => fields[key] });
    const headerBlock = Object.keys(hdrs).map((k) => k.toLowerCase() + ': ' + hdrs[k]).join('\r\n');
    xhr.getAllResponseHeaders = () => (res.error ? '' : headerBlock);
    xhr.getResponseHeader = (name) => {
      const hit = Object.keys(hdrs).find((h) => h.toLowerCase() === String(name).toLowerCase());
      return res.error || hit === undefined ? null : String(hdrs[hit]);
    };
    for (const evName of ['readystatechange', res.error ? 'error' : 'load', 'loadend']) {
      xhr.dispatchEvent(new ProgressEvent(evName));
    }
  };
  proto.send = function () {
    const info = xhrState.get(this), ctx = this, callArgs = arguments;
    if (!info || !info.async) {
      if (info) emitIpc({ t: 'request', url: info.url, method: info.method, main: false });
      return baseSend.apply(this, callArgs);
    }
    proxyRequest(info.url, info.method).then((res) => {
      if (info.aborted) return;
      if (!res) return baseSend.apply(ctx, callArgs);
      finishXhr(ctx, info, res);
    });
  };
  for (const lvl of ['log', 'info', 'warn', 'error', 'debug']) {
    const baseFn = console[lvl];
    console[lvl] = function (...items) {
      try {
        emitIpc({
          t: 'console',
          level: lvl === 'warn' ? 'warning' : lvl === 'info' ? 'log' : lvl,
          message: items.map(String).join(' '),
          source: location.href
        });
      } catch (_) {}
      return baseFn.apply(this, items);
    };
  }
})();"#;

pub struct OffscreenWebManager {
    host: Arc<JvmBridge>,
    views: HashMap<i64, wry::WebView>,
    presented: Option<i64>,
    last_active: HashMap<i64, Instant>,
}

impl Render for OffscreenWebManager {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().size_full()
    }
}

const RUST_FETCH_VIEW_ID: i64 = -999;

struct QueuedRustFetch {
    req_id: u64,
    url: String,
    origin: String,
    headers: HashMap<String, String>,
}

static NEXT_RUST_FETCH_ID: AtomicU64 = AtomicU64::new(1);
static PENDING_RUST_FETCHES: OnceLock<Mutex<HashMap<u64, tokio::sync::oneshot::Sender<Result<(u16, Vec<u8>), String>>>>> =
    OnceLock::new();
static QUEUED_ORIGIN_FETCHES: OnceLock<Mutex<Vec<QueuedRustFetch>>> = OnceLock::new();
static LOADING_ORIGIN: OnceLock<Mutex<Option<String>>> = OnceLock::new();

fn pending_rust_fetches() -> &'static Mutex<HashMap<u64, tokio::sync::oneshot::Sender<Result<(u16, Vec<u8>), String>>>> {
    PENDING_RUST_FETCHES.get_or_init(|| Mutex::new(HashMap::new()))
}

fn queued_origin_fetches() -> &'static Mutex<Vec<QueuedRustFetch>> {
    QUEUED_ORIGIN_FETCHES.get_or_init(|| Mutex::new(Vec::new()))
}

fn loading_origin() -> &'static Mutex<Option<String>> {
    LOADING_ORIGIN.get_or_init(|| Mutex::new(None))
}

fn url_origin(raw: &str) -> String {
    let Some(scheme_end) = raw.find("://") else {
        return String::new();
    };
    let rest = &raw[scheme_end + 3..];
    let host_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    format!("{}://{}", &raw[..scheme_end], &rest[..host_end])
}

fn decode_b64(input: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity((input.len() * 3) / 4);
    let mut buf: u32 = 0;
    let mut bits: u8 = 0;
    for b in input.bytes() {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
            _ => continue,
        };
        buf = (buf << 6) | (val as u32);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xff) as u8);
        }
    }
    out
}

fn execute_rust_fetch(wv: &wry::WebView, req_id: u64, url: &str, headers: &HashMap<String, String>) {
    let mut safe_headers = serde_json::Map::new();
    for (k, v) in headers {
        let lower = k.to_ascii_lowercase();
        if matches!(
            lower.as_str(),
            "user-agent" | "cookie" | "referer" | "host" | "origin" | "content-length" | "accept-encoding"
        ) {
            continue;
        }
        safe_headers.insert(k.clone(), Value::String(v.clone()));
    }
    let url_json = serde_json::to_string(url).unwrap_or_else(|_| "\"\"".into());
    let hdr_json = serde_json::to_string(&Value::Object(safe_headers)).unwrap_or_else(|_| "{}".into());
    let script = format!(
        r#"(async () => {{
  const post = (p) => {{
    try {{ (window.webkit ? window.webkit.messageHandlers.ipc : window.ipc).postMessage(JSON.stringify(p)); }} catch (_) {{}}
  }};
  try {{
    const resp = await fetch({url_json}, {{ credentials: 'include', headers: {hdr_json} }});
    const buf = await resp.arrayBuffer();
    const bytes = new Uint8Array(buf);
    let bin = '';
    const chunk = 0x8000;
    for (let i = 0; i < bytes.length; i += chunk) {{
      bin += String.fromCharCode.apply(null, bytes.subarray(i, i + chunk));
    }}
    post({{ t: 'rustFetchDone', reqId: {req_id}, status: resp.status, b64: btoa(bin) }});
  }} catch (e) {{
    post({{ t: 'rustFetchDone', reqId: {req_id}, error: String(e) }});
  }}
}})();"#,
    );
    if let Err(err) = wv.evaluate_script(&script) {
        if let Some(tx) = pending_rust_fetches().lock().unwrap_or_else(|e| e.into_inner()).remove(&req_id) {
            let _ = tx.send(Err(format!("webview evaluate_script failed: {err}")));
        }
    }
}

struct RustBrowserFetcher {
    host: Arc<JvmBridge>,
}

impl RustBrowserFetcher {
    async fn fetch_raw(
        &self,
        url: &str,
        headers: &HashMap<String, String>,
    ) -> kuroha_sources::error::Result<(u16, Vec<u8>)> {
        let req_id = NEXT_RUST_FETCH_ID.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = tokio::sync::oneshot::channel();
        pending_rust_fetches()
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(req_id, tx);
        let ua = self
            .host
            .rust_engine()
            .map(|r| r.user_agent_for_url(url))
            .unwrap_or_default();
        self.host.queue_webview_cmd(json!({
            "wv": "rustFetch",
            "reqId": req_id,
            "url": url,
            "headers": headers,
            "userAgent": ua,
        }));
        let res = match tokio::time::timeout(Duration::from_secs(25), rx).await {
            Ok(Ok(inner)) => inner,
            Ok(Err(_)) => Err("offscreen webview fetch channel closed".into()),
            Err(_) => {
                pending_rust_fetches().lock().unwrap_or_else(|e| e.into_inner()).remove(&req_id);
                Err("offscreen webview fetch timed out".into())
            }
        };
        let (status, bytes) = res.map_err(|message| kuroha_sources::error::SourceError::Network {
            url: url.to_string(),
            message,
            is_dns: false,
        })?;
        if (200..300).contains(&status) {
            return Ok((status, bytes));
        }
        let cf = status == 403 || status == 503;
        Err(kuroha_sources::error::SourceError::HttpStatus {
            status,
            url: url.to_string(),
            cloudflare: cf,
        })
    }
}

impl kuroha_sources::http::BrowserFetcher for RustBrowserFetcher {
    fn fetch_text<'a>(
        &'a self,
        url: &'a str,
        headers: &'a HashMap<String, String>,
        _referer: Option<&'a str>,
    ) -> kuroha_sources::http::BoxFuture<'a, kuroha_sources::error::Result<String>> {
        Box::pin(async move {
            let (_status, bytes) = self.fetch_raw(url, headers).await?;
            Ok(String::from_utf8_lossy(&bytes).into_owned())
        })
    }

    fn fetch_bytes<'a>(
        &'a self,
        url: &'a str,
        headers: &'a HashMap<String, String>,
        _referer: Option<&'a str>,
    ) -> kuroha_sources::http::BoxFuture<'a, kuroha_sources::error::Result<Vec<u8>>> {
        Box::pin(async move {
            let (_status, bytes) = self.fetch_raw(url, headers).await?;
            Ok(bytes)
        })
    }
}

pub fn start(cx: &mut App, host: Arc<JvmBridge>) {
    let fetcher: Arc<dyn kuroha_sources::http::BrowserFetcher> = Arc::new(RustBrowserFetcher { host: host.clone() });
    crate::services::rust_sources::register_global_browser_fetcher(fetcher.clone());
    if let Some(rust) = host.rust_engine() {
        rust.set_browser_fetcher(fetcher);
    }
    let Some(mut rx) = host.drain_webview_queue() else {
        return;
    };
    #[cfg(target_os = "linux")]
    native::start(cx);

    cx.spawn(async move |cx| {
        #[cfg(target_os = "linux")]
        let mgr = cx.update(|cx| {
            cx.new(|_| OffscreenWebManager {
                host: host.clone(),
                views: HashMap::new(),
                presented: None,
                last_active: HashMap::new(),
            })
        });
        #[cfg(target_os = "linux")]
        {
            let reaper_handle = mgr.clone();
            cx.spawn(async move |cx| loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let _ = reaper_handle.update(cx, |state, cx| state.reap_idle(cx));
            })
            .detach();
        }
        #[cfg(not(target_os = "linux"))]
        let mut host_win: Option<WindowHandle<OffscreenWebManager>> = None;

        while let Some(cmd) = rx.next().await {
            #[cfg(target_os = "linux")]
            let closed_modal = mgr.update(cx, |state, _| state.dispatch(cmd, None));

            #[cfg(not(target_os = "linux"))]
            let closed_modal = {
                let handle = match host_win {
                    Some(existing) => existing,
                    None => {
                        let host_ref = host.clone();
                        let created = cx.update(|cx| {
                            cx.open_window(
                                WindowOptions {
                                    window_bounds: Some(WindowBounds::Windowed(Bounds::new(
                                        Default::default(),
                                        size(px(411.0), px(891.0)),
                                    ))),
                                    show: false,
                                    focus: false,
                                    ..Default::default()
                                },
                                |win, cx| {
                                    cx.new(|cx| {
                                        let weak = cx.entity().downgrade();
                                        win.on_window_should_close(cx, move |_, cx| {
                                            if let Some(ent) = weak.upgrade() {
                                                ent.update(cx, |state: &mut OffscreenWebManager, _| state.abort_visible_webview());
                                            }
                                            false
                                        });
                                        OffscreenWebManager {
                                            host: host_ref,
                                            views: HashMap::new(),
                                            presented: None,
                                            last_active: HashMap::new(),
                                        }
                                    })
                                },
                            )
                        });
                        refocus_main_window(cx);
                        match created {
                            Ok(win) => *host_win.insert(win),
                            Err(err) => {
                                eprintln!("webview window: {err}");
                                continue;
                            }
                        }
                    }
                };
                handle
                    .update(cx, |state, win, _| state.dispatch(cmd, Some(win)))
                    .unwrap_or(false)
            };

            if closed_modal {
                refocus_main_window(cx);
            }
        }
    })
    .detach();
}

fn refocus_main_window(cx: &mut gpui::AsyncApp) {
    let _ = cx.update(|cx| {
        if let Some(primary) = cx.windows().into_iter().find(|w| w.downcast::<OffscreenWebManager>().is_none()) {
            let _ = primary.update(cx, |_, win, _| win.activate_window());
        }
    });
}

pub fn owns_webview_window(cx: &App, id: gpui::WindowId) -> bool {
    cx.windows()
        .iter()
        .any(|w| w.window_id() == id && w.downcast::<OffscreenWebManager>().is_some())
}

impl OffscreenWebManager {
    fn reap_idle(&mut self, _cx: &mut Context<Self>) {
        let stale: Vec<i64> = self
            .views
            .keys()
            .copied()
            .filter(|id| self.presented != Some(*id))
            .filter(|id| {
                let ttl = if *id == RUST_FETCH_VIEW_ID { 2 } else { IDLE_TTL_SECS };
                self.last_active
                    .get(id)
                    .is_none_or(|ts| ts.elapsed() > Duration::from_secs(ttl))
            })
            .collect();

        for id in stale {
            self.teardown_view(id);
        }
    }

    fn teardown_view(&mut self, view: i64) {
        native::cleanup(view);
        if let Some(wv) = self.views.remove(&view) {
            #[cfg(target_os = "linux")]
            {
                native::close(&wv);
                drop(wv);
                native::after_close();
            }
            #[cfg(not(target_os = "linux"))]
            drop(wv);
        }
        self.last_active.remove(&view);
        self.emit_event(view, "gone", json!({ "crashed": false }));
    }

    fn emit_event(&self, view: i64, kind: &str, mut body: Value) {
        body["wvEvent"] = kind.into();
        body["view"] = view.into();
        self.host.notify(&body);
    }

    fn abort_visible_webview(&mut self) {
        if let Some(id) = self.presented.take() {
            self.emit_event(id, "presentClosed", json!({}));
        }
        self.hide_all();
    }

    fn hide_all(&self) {
        #[cfg(target_os = "linux")]
        for wv in self.views.values() {
            native::conceal_window(wv);
        }
        #[cfg(not(target_os = "linux"))]
        if let Some(wv) = self.views.values().next() {
            native::conceal_window(wv);
        }
        for wv in self.views.values() {
            let _ = wv.set_visible(true);
        }
    }

    fn dispatch(&mut self, cmd: Value, mut win: Option<&mut Window>) -> bool {
        trace_log("wv>", &cmd.to_string());
        let view_id = cmd["view"].as_i64().unwrap_or(-1);
        let action = cmd["wv"].as_str().unwrap_or_default();
        if view_id >= 0 && action != "destroy" {
            self.last_active.insert(view_id, Instant::now());
        }

        let field_str = |key: &str| cmd[key].as_str().unwrap_or_default().to_string();

        match action {
            "create" => {
                if self.views.len() >= VIEW_LIMIT {
                    eprintln!("webview: refusing view {view_id}; {VIEW_LIMIT} already open");
                    self.emit_event(view_id, "gone", json!({ "crashed": false }));
                    return false;
                }
                let width = cmd["width"].as_f64().unwrap_or(411.0);
                let height = cmd["height"].as_f64().unwrap_or(891.0);
                match self.spawn_view(view_id, width, height, win.as_deref_mut()) {
                    Ok(wv) => {
                        if self.views.is_empty() && self.presented.is_none() {
                            native::conceal_window(&wv);
                        }
                        self.views.insert(view_id, wv);
                    }
                    Err(err) => {
                        eprintln!("webview {view_id}: {err}");
                        self.emit_event(view_id, "gone", json!({ "crashed": true }));
                    }
                }
                return false;
            }
            "cookies" => {
                if let Some(wv) = self.views.values().next() {
                    let target_url = field_str("url");
                    let domain = target_url
                        .split("://")
                        .nth(1)
                        .and_then(|tail| tail.split(['/', ':']).next())
                        .unwrap_or_default()
                        .to_string();
                    for item in cmd["cookies"].as_array().into_iter().flatten().filter_map(|v| v.as_str()) {
                        if let Ok(mut cookie) = wry::cookie::Cookie::parse(item.to_string()) {
                            if cookie.domain().is_none() {
                                cookie.set_domain(domain.clone());
                            }
                            if cookie.path().is_none() {
                                cookie.set_path("/");
                            }
                            let _ = wv.set_cookie(&cookie);
                        }
                    }
                }
                return false;
            }
            "destroy" => {
                self.teardown_view(view_id);
                if self.presented == Some(view_id) {
                    self.presented = None;
                    self.hide_all();
                    return true;
                }
                return false;
            }
            "unpresent" => {
                if self.presented != Some(view_id) {
                    return false;
                }
                self.presented = None;
                self.hide_all();
                return true;
            }
            "present" => {
                let Some(wv) = self.views.get(&view_id) else {
                    return false;
                };
                for (id, other) in &self.views {
                    let _ = other.set_visible(*id == view_id);
                }
                if let Some(w) = win.as_deref_mut() {
                    if let Ok(b) = wv.bounds() {
                        let logical = b.size.to_logical::<f64>(w.scale_factor() as f64);
                        w.resize(size(px(logical.width as f32), px(logical.height as f32)));
                    }
                    w.set_window_title("Verify to continue");
                }
                native::reveal_window(wv);
                #[cfg(target_os = "linux")]
                {
                    let host_ref = self.host.clone();
                    native::present(wv, "Verify to continue", move || {
                        host_ref.notify(&json!({ "wvEvent": "presentClosed", "view": view_id }));
                    });
                }
                if let Some(w) = win {
                    w.activate_window();
                }
                self.presented = Some(view_id);
                return false;
            }
            "rustFetch" => {
                let req_id = cmd["reqId"].as_u64().unwrap_or(0);
                let url = field_str("url");
                let headers: HashMap<String, String> = cmd["headers"]
                    .as_object()
                    .map(|m| {
                        m.iter()
                            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                            .collect()
                    })
                    .unwrap_or_default();
                let origin = url_origin(&url);
                if origin.is_empty() {
                    if let Some(tx) = pending_rust_fetches().lock().unwrap_or_else(|e| e.into_inner()).remove(&req_id) {
                        let _ = tx.send(Err("invalid url for offscreen webview fetch".into()));
                    }
                    return false;
                }
                if !self.views.contains_key(&RUST_FETCH_VIEW_ID) {
                    match self.spawn_view(RUST_FETCH_VIEW_ID, 411.0, 891.0, win.as_deref_mut()) {
                        Ok(wv) => {
                            if self.presented.is_none() {
                                native::conceal_window(&wv);
                            }
                            self.views.insert(RUST_FETCH_VIEW_ID, wv);
                        }
                        Err(err) => {
                            if let Some(tx) = pending_rust_fetches().lock().unwrap_or_else(|e| e.into_inner()).remove(&req_id) {
                                let _ = tx.send(Err(format!("offscreen webview spawn failed: {err}")));
                            }
                            return false;
                        }
                    }
                }
                self.last_active.insert(RUST_FETCH_VIEW_ID, Instant::now());
                let Some(wv) = self.views.get(&RUST_FETCH_VIEW_ID) else {
                    return false;
                };
                let ua = field_str("userAgent");
                if !ua.is_empty() {
                    native::apply_webview_ua(wv, &ua);
                }
                let current_origin = wv.url().ok().map(|u| url_origin(&u)).unwrap_or_default();
                if current_origin == origin {
                    execute_rust_fetch(wv, req_id, &url, &headers);
                } else {
                    queued_origin_fetches()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(QueuedRustFetch {
                            req_id,
                            url,
                            origin: origin.clone(),
                            headers,
                        });
                    let mut loading = loading_origin().lock().unwrap_or_else(|e| e.into_inner());
                    if loading.as_deref() != Some(origin.as_str()) {
                        *loading = Some(origin.clone());
                        let _ = wv.load_url(&format!("{origin}/"));
                    }
                }
                return false;
            }
            "rustFetchReady" => {
                let loaded_origin = url_origin(&field_str("loadedUrl"));
                let expected_origin = loading_origin().lock().unwrap_or_else(|e| e.into_inner()).take();
                let ready: Vec<QueuedRustFetch> = {
                    let mut q = queued_origin_fetches().lock().unwrap_or_else(|e| e.into_inner());
                    let mut matching = Vec::new();
                    let mut remaining = Vec::new();
                    for item in q.drain(..) {
                        if item.origin == loaded_origin
                            || expected_origin.as_deref() == Some(item.origin.as_str())
                        {
                            matching.push(item);
                        } else {
                            remaining.push(item);
                        }
                    }
                    *q = remaining;
                    matching
                };
                if let Some(wv) = self.views.get(&RUST_FETCH_VIEW_ID) {
                    for item in ready {
                        execute_rust_fetch(wv, item.req_id, &item.url, &item.headers);
                    }
                    // If another origin is still queued, kick off its navigation now.
                    let next_origin = queued_origin_fetches()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .first()
                        .map(|item| item.origin.clone());
                    if let Some(next_orig) = next_origin {
                        *loading_origin().lock().unwrap_or_else(|e| e.into_inner()) = Some(next_orig.clone());
                        let _ = wv.load_url(&format!("{next_orig}/"));
                    }
                }
                return false;
            }
            _ => {}
        }

        let Some(wv) = self.views.get(&view_id) else {
            return false;
        };

        match action {
            "settings" => {
                native::apply_webview_ua(wv, &field_str("userAgent"));
                if let Some(images_on) = cmd["images"].as_bool() {
                    native::toggle_webview_images(view_id, wv, images_on);
                }
            }
            "load" => {
                let mut hdr_map = wry::http::HeaderMap::new();
                if let Some(obj) = cmd["headers"].as_object() {
                    for (k, v) in obj {
                        if let (Ok(name), Ok(val)) = (
                            wry::http::HeaderName::try_from(k.as_str()),
                            wry::http::HeaderValue::try_from(v.as_str().unwrap_or_default()),
                        ) {
                            hdr_map.insert(name, val);
                        }
                    }
                }
                let target = field_str("url");
                let _ = if hdr_map.is_empty() {
                    wv.load_url(&target)
                } else {
                    wv.load_url_with_headers(&target, hdr_map)
                };
            }
            "loadHtml" => native::navigate_html(wv, &field_str("html"), &field_str("baseUrl")),
            "eval" => {
                let code = field_str("script");
                let wrapped = match cmd["cb"].as_i64() {
                    Some(cb) => format!(
                        "(() => {{ let r; try {{ r = JSON.stringify((0, eval)({src})); }} catch (_) {{ r = 'null'; }} \
                         (window.webkit ? window.webkit.messageHandlers.ipc : window.ipc).postMessage(JSON.stringify({{ t: 'eval', cb: {cb}, value: r === undefined ? 'null' : r }})); }})()",
                        src = Value::from(code)
                    ),
                    None => code,
                };
                let _ = wv.evaluate_script(&wrapped);
            }
            "addInterface" => {
                let iface = Value::from(field_str("name"));
                let snippet = format!(
                    "window[{iface}] = new Proxy({{}}, {{ get: (_, prop) => typeof prop !== 'string' || prop === 'then' || prop === 'toJSON' ? undefined : \
                     (...args) => {{ (window.webkit ? window.webkit.messageHandlers.ipc : window.ipc).postMessage(JSON.stringify({{ t: 'call', name: {iface}, method: prop, args }})); }} }});"
                );
                native::inject_user_script(wv, &snippet);
                let _ = wv.evaluate_script(&snippet);
            }
            "addListener" => {
                let listener = Value::from(field_str("name"));
                let snippet = format!(
                    "window[{listener}] = {{ onmessage: null, postMessage: (msg) => (window.webkit ? window.webkit.messageHandlers.ipc : window.ipc).postMessage(JSON.stringify(\
                     {{ t: 'message', name: {listener}, data: typeof msg === 'string' ? msg : String(msg), origin: location.origin, main: window === window.top }})) }};"
                );
                native::inject_user_script(wv, &snippet);
            }
            "addScript" => {
                let rules: Vec<String> = cmd["rules"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect();
                let code = field_str("script");
                let snippet = if rules.iter().any(|r| r == "*") {
                    code
                } else {
                    format!("if ({}) {{\n{code}\n}}", verify_origin(&rules))
                };
                native::inject_user_script(wv, &snippet);
            }
            "touch" => {
                let x = cmd["x"].as_f64().unwrap_or(0.0);
                let y = cmd["y"].as_f64().unwrap_or(0.0);
                native::touch(wv, cmd["action"].as_i64().unwrap_or(-1), x, y);
            }
            "resize" => {
                let width = cmd["width"].as_f64().unwrap_or(411.0);
                let height = cmd["height"].as_f64().unwrap_or(891.0);
                #[cfg(target_os = "linux")]
                native::resize(wv, width, height);
                let _ = wv.set_bounds(rect(width, height));
            }
            "stop" => native::stop(wv),
            "rustFetch" => {
                let req_id = cmd["reqId"].as_u64().unwrap_or(0);
                let url = field_str("url");
                let headers: HashMap<String, String> = cmd["headers"]
                    .as_object()
                    .map(|m| {
                        m.iter()
                            .filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string())))
                            .collect()
                    })
                    .unwrap_or_default();
                let origin = url_origin(&url);
                if origin.is_empty() {
                    if let Some(tx) = pending_rust_fetches().lock().unwrap_or_else(|e| e.into_inner()).remove(&req_id) {
                        let _ = tx.send(Err("invalid url for offscreen webview fetch".into()));
                    }
                    return false;
                }
                if !self.views.contains_key(&RUST_FETCH_VIEW_ID) {
                    match self.spawn_view(RUST_FETCH_VIEW_ID, 411.0, 891.0, win.as_deref_mut()) {
                        Ok(wv) => {
                            if self.presented.is_none() {
                                native::conceal_window(&wv);
                            }
                            self.views.insert(RUST_FETCH_VIEW_ID, wv);
                        }
                        Err(err) => {
                            if let Some(tx) = pending_rust_fetches().lock().unwrap_or_else(|e| e.into_inner()).remove(&req_id) {
                                let _ = tx.send(Err(format!("offscreen webview spawn failed: {err}")));
                            }
                            return false;
                        }
                    }
                }
                self.last_active.insert(RUST_FETCH_VIEW_ID, Instant::now());
                let Some(wv) = self.views.get(&RUST_FETCH_VIEW_ID) else {
                    return false;
                };
                let ua = field_str("userAgent");
                if !ua.is_empty() {
                    native::apply_webview_ua(wv, &ua);
                }
                let current_origin = wv.url().ok().map(|u| url_origin(&u)).unwrap_or_default();
                if current_origin == origin {
                    execute_rust_fetch(wv, req_id, &url, &headers);
                } else {
                    queued_origin_fetches()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(QueuedRustFetch {
                            req_id,
                            url,
                            origin: origin.clone(),
                            headers,
                        });
                    let mut loading = loading_origin().lock().unwrap_or_else(|e| e.into_inner());
                    if loading.as_deref() != Some(origin.as_str()) {
                        *loading = Some(origin.clone());
                        let _ = wv.load_url(&format!("{origin}/"));
                    }
                }
                return false;
            }
            "rustFetchReady" => {
                let loaded_origin = url_origin(&field_str("loadedUrl"));
                let expected_origin = loading_origin().lock().unwrap_or_else(|e| e.into_inner()).take();
                let ready: Vec<QueuedRustFetch> = {
                    let mut q = queued_origin_fetches().lock().unwrap_or_else(|e| e.into_inner());
                    let mut matching = Vec::new();
                    let mut remaining = Vec::new();
                    for item in q.drain(..) {
                        if item.origin == loaded_origin
                            || expected_origin.as_deref() == Some(item.origin.as_str())
                        {
                            matching.push(item);
                        } else {
                            remaining.push(item);
                        }
                    }
                    *q = remaining;
                    matching
                };
                if let Some(wv) = self.views.get(&RUST_FETCH_VIEW_ID) {
                    for item in ready {
                        execute_rust_fetch(wv, item.req_id, &item.url, &item.headers);
                    }
                    // If another origin is still queued, kick off its navigation now.
                    let next_origin = queued_origin_fetches()
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .first()
                        .map(|item| item.origin.clone());
                    if let Some(next_orig) = next_origin {
                        *loading_origin().lock().unwrap_or_else(|e| e.into_inner()) = Some(next_orig.clone());
                        let _ = wv.load_url(&format!("{next_orig}/"));
                    }
                }
                return false;
            }
            _ => {}
        }

        false
    }

    fn spawn_view(
        &self,
        view: i64,
        width: f64,
        height: f64,
        _window: Option<&mut Window>,
    ) -> wry::Result<wry::WebView> {
        let ipc_bridge = self.host.clone();
        let nav_bridge = self.host.clone();

        let wv = with_builder(|builder| {
            let mut configured = builder.with_bounds(rect(width, height));
            if view != RUST_FETCH_VIEW_ID {
                configured = configured.with_initialization_script_for_main_only(SHIM_BOOTSTRAP_JS, false);
            }
            let configured = configured
                .with_ipc_handler(move |req| {
                    let Ok(mut msg) = serde_json::from_str::<Value>(req.body()) else {
                        return;
                    };
                    let kind = msg["t"].as_str().unwrap_or_default().to_string();
                    if kind == "rustFetchDone" {
                        let req_id = msg["reqId"].as_u64().unwrap_or(0);
                        if let Some(tx) = pending_rust_fetches()
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .remove(&req_id)
                        {
                            if let Some(err) = msg["error"].as_str() {
                                let _ = tx.send(Err(err.to_string()));
                            } else {
                                let status = msg["status"].as_u64().unwrap_or(200) as u16;
                                let bytes = decode_b64(msg["b64"].as_str().unwrap_or_default());
                                let _ = tx.send(Ok((status, bytes)));
                            }
                        }
                        return;
                    }
                    if let Some(obj) = msg.as_object_mut() {
                        obj.remove("t");
                    }
                    msg["wvEvent"] = kind.into();
                    msg["view"] = view.into();
                    trace_log("wv<", &msg.to_string());
                    ipc_bridge.notify(&msg);
                })
                .with_on_page_load_handler(move |ev, url| {
                    if view == RUST_FETCH_VIEW_ID && matches!(ev, wry::PageLoadEvent::Finished) {
                        nav_bridge.queue_webview_cmd(json!({
                            "wv": "rustFetchReady",
                            "loadedUrl": url,
                        }));
                        return;
                    }
                    let kind = match ev {
                        wry::PageLoadEvent::Started => "pageStarted",
                        wry::PageLoadEvent::Finished => "pageFinished",
                    };
                    trace_log("wv<", &format!("{kind} {view} {url}"));
                    nav_bridge.notify(&json!({ "wvEvent": kind, "view": view, "url": url }));
                });

            #[cfg(target_os = "linux")]
            return native::build(configured, width, height);

            #[cfg(not(target_os = "linux"))]
            return configured.build_as_child(_window.expect("the host window"));
        })?;

        native::stay_resident(&wv);
        native::init_img_blocker();
        Ok(wv)
    }
}

#[cfg(target_os = "macos")]
pub(crate) mod native {
    use objc2::MainThreadOnly;
    use objc2::rc::Retained;
    use objc2_app_kit::{NSEvent, NSEventModifierFlags, NSEventType};
    use objc2_foundation::{NSError, NSPoint, NSString, NSURL};
    use objc2_web_kit::{
        WKContentRuleList, WKContentRuleListStore, WKInactiveSchedulingPolicy,
        WKUserContentController, WKUserScript, WKUserScriptInjectionTime,
    };
    use std::cell::{Cell, RefCell};
    use wry::{WebView, WebViewExtMacOS};

    const IMG_BLOCK_JSON: &str =
        r#"[{"trigger":{"url-filter":".*","resource-type":["image"]},"action":{"type":"block"}}]"#;

    thread_local! {
        static IMG_BLOCK_COMPILED: RefCell<Option<Retained<WKContentRuleList>>> = const { RefCell::new(None) };
        static QUEUED_WEBVIEWS: RefCell<Vec<Retained<WKUserContentController>>> = const { RefCell::new(Vec::new()) };
        static FILTER_COMPILE_PENDING: Cell<bool> = const { Cell::new(false) };
    }

    pub fn init_img_blocker() {
        let busy = IMG_BLOCK_COMPILED.with(|c| c.borrow().is_some()) || FILTER_COMPILE_PENDING.with(|c| c.get());
        if busy {
            return;
        }
        let Some(main_thread) = objc2::MainThreadMarker::new() else {
            return;
        };
        let Some(rule_store) = (unsafe { WKContentRuleListStore::defaultStore(main_thread) }) else {
            return;
        };
        FILTER_COMPILE_PENDING.with(|c| c.set(true));
        let on_done = block2::RcBlock::new(|compiled: *mut WKContentRuleList, _err: *mut NSError| {
            FILTER_COMPILE_PENDING.with(|c| c.set(false));
            if !compiled.is_null()
                && let Some(rule) = unsafe { Retained::retain(compiled) }
            {
                IMG_BLOCK_COMPILED.with(|slot| *slot.borrow_mut() = Some(rule.clone()));
                let queued: Vec<_> = QUEUED_WEBVIEWS.with(|slot| std::mem::take(&mut *slot.borrow_mut()));
                for manager in queued {
                    unsafe { manager.addContentRuleList(&rule) };
                }
            }
        });
        unsafe {
            rule_store.compileContentRuleListForIdentifier_encodedContentRuleList_completionHandler(
                Some(&NSString::from_str("kuroha-block-images")),
                Some(&NSString::from_str(IMG_BLOCK_JSON)),
                Some(&*on_done),
            );
        }
    }

    pub fn toggle_webview_images(_view: i64, wv: &WebView, allow: bool) {
        let manager = wv.manager();
        if allow {
            QUEUED_WEBVIEWS.with(|slot| {
                slot.borrow_mut()
                    .retain(|c| !std::ptr::eq(Retained::as_ptr(c), Retained::as_ptr(&manager)));
            });
            unsafe { manager.removeAllContentRuleLists() };
            return;
        }
        if let Some(rule) = IMG_BLOCK_COMPILED.with(|slot| slot.borrow().clone()) {
            unsafe { manager.addContentRuleList(&rule) };
            return;
        }
        QUEUED_WEBVIEWS.with(|slot| {
            let mut queued = slot.borrow_mut();
            let exists = queued
                .iter()
                .any(|c| std::ptr::eq(Retained::as_ptr(c), Retained::as_ptr(&manager)));
            if !exists {
                queued.push(manager);
            }
        });
        init_img_blocker();
    }

    pub fn cleanup(_view: i64) {}

    pub fn apply_webview_ua(wv: &WebView, agent: &str) {
        unsafe {
            wv.webview().setCustomUserAgent(Some(&NSString::from_str(agent)));
        }
    }

    pub fn navigate_html(wv: &WebView, html: &str, base_url: &str) {
        unsafe {
            let parsed_base = NSURL::URLWithString(&NSString::from_str(base_url));
            let _ = wv
                .webview()
                .loadHTMLString_baseURL(&NSString::from_str(html), parsed_base.as_deref());
        }
    }

    pub fn stop(wv: &WebView) {
        unsafe { wv.webview().stopLoading() };
    }

    pub fn conceal_window(wv: &WebView) {
        if let Some(ns_win) = wv.webview().window() {
            ns_win.setAlphaValue(0.0);
            ns_win.setIgnoresMouseEvents(true);
            ns_win.orderBack(None);
        }
    }

    pub fn reveal_window(wv: &WebView) {
        if let Some(ns_win) = wv.webview().window() {
            ns_win.setAlphaValue(1.0);
            ns_win.setIgnoresMouseEvents(false);
        }
    }

    pub fn stay_resident(wv: &WebView) {
        let view = wv.webview();
        unsafe {
            view.configuration()
                .preferences()
                .setInactiveSchedulingPolicy(WKInactiveSchedulingPolicy::None);
            let selector = objc2::sel!(_setWindowOcclusionDetectionEnabled:);
            let supported: bool = objc2::msg_send![&*view, respondsToSelector: selector];
            if supported {
                let _: () = objc2::msg_send![&*view, _setWindowOcclusionDetectionEnabled: false];
            }
        }
    }

    pub fn inject_user_script(wv: &WebView, source: &str) {
        let Some(main_thread) = objc2::MainThreadMarker::new() else {
            return;
        };
        unsafe {
            let user_script = WKUserScript::initWithSource_injectionTime_forMainFrameOnly(
                WKUserScript::alloc(main_thread),
                &NSString::from_str(source),
                WKUserScriptInjectionTime::AtDocumentStart,
                false,
            );
            wv.manager().addUserScript(&user_script);
        }
    }

    pub fn touch(wv: &WebView, action: i64, x: f64, y: f64) {
        let evt_kind = match action {
            0 => NSEventType::LeftMouseDown,
            1 => NSEventType::LeftMouseUp,
            2 => NSEventType::LeftMouseDragged,
            _ => return,
        };
        let view = wv.webview();
        let Some(ns_win) = view.window() else {
            return;
        };
        let bounds = view.frame();
        let coords = NSPoint::new(bounds.origin.x + x, bounds.origin.y + bounds.size.height - y);
        let force = if evt_kind == NSEventType::LeftMouseUp { 0.0 } else { 1.0 };
        let synthetic = NSEvent::mouseEventWithType_location_modifierFlags_timestamp_windowNumber_context_eventNumber_clickCount_pressure(
            evt_kind,
            coords,
            NSEventModifierFlags::empty(),
            0.0,
            ns_win.windowNumber(),
            None,
            0,
            1,
            force,
        );
        if let Some(ev) = synthetic {
            match evt_kind {
                NSEventType::LeftMouseDown => view.mouseDown(&ev),
                NSEventType::LeftMouseUp => view.mouseUp(&ev),
                _ => view.mouseDragged(&ev),
            }
        }
    }
}

#[cfg(windows)]
pub(crate) mod native {
    use std::collections::HashMap;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, LazyLock, Mutex};
    use webview2_com::Microsoft::Web::WebView2::Win32::*;
    use webview2_com::{CallDevToolsProtocolMethodCompletedHandler, WebResourceRequestedEventHandler};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Shell::SHCreateMemStream;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::{HSTRING, Interface, w};
    use wry::{WebView, WebViewExtWindows};

    static IMAGE_BLOCK_FLAGS: LazyLock<Mutex<HashMap<i64, Arc<AtomicBool>>>> = LazyLock::new(Mutex::default);

    fn matches_resource_kind(
        req_args: &ICoreWebView2WebResourceRequestedEventArgs,
        expected: COREWEBVIEW2_WEB_RESOURCE_CONTEXT,
    ) -> bool {
        let mut actual = COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL;
        unsafe { req_args.ResourceContext(&mut actual) }.is_ok() && actual == expected
    }

    pub fn init_img_blocker() {}

    pub fn toggle_webview_images(view: i64, wv: &WebView, allow: bool) {
        let deny = !allow;
        if let Some(toggle) = IMAGE_BLOCK_FLAGS.lock().unwrap().get(&view) {
            toggle.store(deny, Ordering::Relaxed);
            return;
        }
        if allow {
            return;
        }
        let toggle = Arc::new(AtomicBool::new(true));
        IMAGE_BLOCK_FLAGS.lock().unwrap().insert(view, toggle.clone());
        let (core, env) = (wv.webview(), wv.environment());
        let callback = WebResourceRequestedEventHandler::create(Box::new(move |_, req_args| {
            let Some(req_args) = req_args else {
                return Ok(());
            };
            if !toggle.load(Ordering::Relaxed) || !matches_resource_kind(&req_args, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE) {
                return Ok(());
            }
            unsafe {
                let empty = env.CreateWebResourceResponse(None, 204, w!("No Content"), w!(""))?;
                req_args.SetResponse(&empty)?;
            }
            Ok(())
        }));
        unsafe {
            let mut reg_token = Default::default();
            let _ = core.AddWebResourceRequestedFilter(w!("*"), COREWEBVIEW2_WEB_RESOURCE_CONTEXT_IMAGE);
            let _ = core.add_WebResourceRequested(&callback, &mut reg_token);
        }
    }

    pub fn cleanup(view: i64) {
        IMAGE_BLOCK_FLAGS.lock().unwrap().remove(&view);
    }

    pub const WEBVIEW_FLAGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection,CalculateNativeWinOcclusion \
        --disable-background-timer-throttling --disable-backgrounding-occluded-windows --disable-renderer-backgrounding";

    pub fn apply_webview_ua(wv: &WebView, agent: &str) {
        unsafe {
            if let Ok(cfg) = wv.webview().Settings().and_then(|s| s.cast::<ICoreWebView2Settings2>()) {
                let _ = cfg.SetUserAgent(&HSTRING::from(agent));
            }
        }
    }

    pub fn navigate_html(wv: &WebView, html: &str, base_url: &str) {
        if !base_url.starts_with("http") {
            let _ = wv.load_html(html);
            return;
        }
        let (core, env) = (wv.webview(), wv.environment());
        let payload = html.as_bytes().to_vec();
        let consumed = Arc::new(AtomicBool::new(false));
        let callback = WebResourceRequestedEventHandler::create(Box::new(move |_, req_args| {
            let Some(req_args) = req_args else {
                return Ok(());
            };
            if !matches_resource_kind(&req_args, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT)
                || consumed.swap(true, Ordering::SeqCst)
            {
                return Ok(());
            }
            unsafe {
                let mem_stream = SHCreateMemStream(Some(&payload));
                let doc_resp = env.CreateWebResourceResponse(
                    mem_stream.as_ref(),
                    200,
                    w!("OK"),
                    w!("Content-Type: text/html; charset=utf-8"),
                )?;
                req_args.SetResponse(&doc_resp)?;
            }
            Ok(())
        }));
        unsafe {
            let mut reg_token = Default::default();
            let pattern = HSTRING::from(format!("{}*", base_url.trim_end_matches('/')));
            let hooked = core
                .AddWebResourceRequestedFilter(&pattern, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_DOCUMENT)
                .is_ok()
                && core.add_WebResourceRequested(&callback, &mut reg_token).is_ok();
            if !hooked || core.Navigate(&HSTRING::from(base_url)).is_err() {
                let _ = wv.load_html(html);
            }
        }
    }

    pub fn stop(wv: &WebView) {
        let _ = unsafe { wv.webview().Stop() };
    }

    fn owner_hwnd(wv: &WebView) -> HWND {
        unsafe { GetAncestor(wv.hwnd(), GA_ROOT) }
    }

    pub fn conceal_window(wv: &WebView) {
        let handle = owner_hwnd(wv);
        unsafe {
            let _ = ShowWindow(handle, SW_HIDE);
            let ex = GetWindowLongPtrW(handle, GWL_EXSTYLE);
            SetWindowLongPtrW(
                handle,
                GWL_EXSTYLE,
                (ex | WS_EX_TOOLWINDOW.0 as isize | WS_EX_NOACTIVATE.0 as isize) & !(WS_EX_APPWINDOW.0 as isize),
            );
            let _ = SetWindowPos(
                handle,
                Some(HWND_BOTTOM),
                -32000,
                -32000,
                0,
                0,
                SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
        }
    }

    pub fn reveal_window(wv: &WebView) {
        let handle = owner_hwnd(wv);
        unsafe {
            let ex = GetWindowLongPtrW(handle, GWL_EXSTYLE);
            SetWindowLongPtrW(
                handle,
                GWL_EXSTYLE,
                (ex & !(WS_EX_TOOLWINDOW.0 as isize | WS_EX_NOACTIVATE.0 as isize)) | WS_EX_APPWINDOW.0 as isize,
            );
            let mut rect = Default::default();
            let _ = GetWindowRect(handle, &mut rect);
            let (win_w, win_h) = (rect.right - rect.left, rect.bottom - rect.top);
            let (scr_w, scr_h) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            let _ = SetWindowPos(
                handle,
                Some(HWND_TOP),
                (scr_w - win_w) / 2,
                (scr_h - win_h) / 2,
                0,
                0,
                SWP_NOSIZE | SWP_SHOWWINDOW,
            );
            let _ = SetForegroundWindow(handle);
        }
    }

    pub fn stay_resident(wv: &WebView) {
        let _ = unsafe { wv.controller().SetIsVisible(true) };
    }

    pub fn inject_user_script(wv: &WebView, source: &str) {
        let cb = webview2_com::AddScriptToExecuteOnDocumentCreatedCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = unsafe {
            wv.webview()
                .AddScriptToExecuteOnDocumentCreated(&HSTRING::from(source), &cb)
        };
    }

    pub fn touch(wv: &WebView, action: i64, x: f64, y: f64) {
        let (event_name, mask) = match action {
            0 => ("mousePressed", 1),
            1 => ("mouseReleased", 0),
            2 => ("mouseMoved", 1),
            _ => return,
        };
        let payload = serde_json::json!({
            "type": event_name,
            "x": x,
            "y": y,
            "button": "left",
            "buttons": mask,
            "clickCount": 1
        })
        .to_string();
        let cb = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        let _ = unsafe {
            wv.webview()
                .CallDevToolsProtocolMethod(w!("Input.dispatchMouseEvent"), &HSTRING::from(payload), &cb)
        };
    }
}

#[cfg(target_os = "linux")]
pub(crate) mod native {
    use gpui::App;
    use gtk::prelude::*;
    use std::cell::RefCell;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::time::{Duration, Instant};
    use webkit2gtk::{
        CacheModel, SettingsExt, URIResponseExt, UserContentInjectedFrames, UserContentManagerExt,
        UserScript, UserScriptInjectionTime, WebContextExt, WebResourceExt, WebViewExt,
    };
    use wry::{WebView, WebViewBuilderExtUnix, WebViewExtUnix};

    static ACTIVE_COUNT: AtomicUsize = AtomicUsize::new(0);
    static IDLE_SINCE: Mutex<Option<Instant>> = Mutex::new(None);
    const CONTEXT_GRACE_PERIOD: Duration = Duration::from_secs(3);

    pub fn start(cx: &mut App) {
        if std::env::var_os("WEBKIT_DISABLE_PROCESS_CACHE").is_none() {
            unsafe { std::env::set_var("WEBKIT_DISABLE_PROCESS_CACHE", "1") };
        }
        // GtkOffscreenWindow does not support OpenGL/EGL contexts; without disabling
        // WebKitGTK's DMA-BUF renderer, WebKit 2.46+ aborts with SIGTRAP ("GDK is not
        // able to create a GL context: The current backend does not support OpenGL").
        if std::env::var_os("WEBKIT_DISABLE_DMABUF_RENDERER").is_none() {
            unsafe { std::env::set_var("WEBKIT_DISABLE_DMABUF_RENDERER", "1") };
        }
        if let Err(err) = gtk::init() {
            eprintln!("gtk init failed: {err}");
            return;
        }
        cx.spawn(async move |cx| {
            loop {
                let tick = if ACTIVE_COUNT.load(Ordering::Relaxed) == 0 {
                    Duration::from_millis(500)
                } else {
                    Duration::from_millis(16)
                };
                cx.background_executor().timer(tick).await;

                while gtk::events_pending() {
                    gtk::main_iteration_do(false);
                }

                if ACTIVE_COUNT.load(Ordering::Relaxed) == 0 {
                    let should_reclaim = {
                        let mut idle = IDLE_SINCE.lock().unwrap();
                        if idle.is_some_and(|since| since.elapsed() >= CONTEXT_GRACE_PERIOD) {
                            *idle = None;
                            true
                        } else {
                            false
                        }
                    };
                    if should_reclaim {
                        super::drop_shared_context();
                        while gtk::events_pending() {
                            gtk::main_iteration_do(false);
                        }
                        reap_webkit_children();
                        crate::reclaim_memory();
                    }
                }
            }
        })
        .detach();
    }

    pub fn build(builder: wry::WebViewBuilder<'_>, width: f64, height: f64) -> wry::Result<WebView> {
        let host_win = gtk::OffscreenWindow::new();
        host_win.set_default_size(width as i32, height as i32);
        let vbox = gtk::Box::new(gtk::Orientation::Vertical, 0);
        host_win.add(&vbox);
        host_win.show_all();

        let view = builder.build_gtk(&vbox)?;
        {
            let wk = view.webview();
            if let Some(settings) = WebViewExt::settings(&wk) {
                settings.set_enable_webgl(false);
                settings.set_enable_accelerated_2d_canvas(false);
                settings.set_enable_webaudio(false);
                settings.set_enable_smooth_scrolling(false);
                settings.set_enable_page_cache(false);
                settings.set_enable_developer_extras(false);
            }
            if let Some(ctx) = wk.context() {
                ctx.set_cache_model(CacheModel::DocumentViewer);
            }
        }
        *IDLE_SINCE.lock().unwrap() = None;
        ACTIVE_COUNT.fetch_add(1, Ordering::Relaxed);

        if std::env::var_os("KUROHA_WV_DEBUG").is_some() {
            view.webview().connect_resource_load_started(|_, res, _| {
                let uri = res.uri().map(|u| u.to_string()).unwrap_or_default();
                let uri_copy = uri.clone();
                res.connect_finished(move |finished| {
                    let resp = finished.response();
                    let status = resp.as_ref().map_or(0, |r| r.status_code());
                    let read_hdr = |key: &str| {
                        resp.as_ref()
                            .and_then(|r| r.http_headers())
                            .and_then(|hdrs| hdrs.one(key))
                            .map(|val| val.to_string())
                            .unwrap_or_default()
                    };
                    if status < 400 && !read_hdr("content-type").contains("text/html") && !uri_copy.contains("/api/") {
                        return;
                    }
                    super::trace_log(
                        "wk",
                        &format!(
                            "{status} {uri_copy} mitigated={} type={} server={}",
                            read_hdr("cf-mitigated"),
                            read_hdr("content-type"),
                            read_hdr("server")
                        ),
                    );
                });
                res.connect_failed(move |_, err| super::trace_log("wk", &format!("failed {uri}: {err}")));
            });
        }
        Ok(view)
    }

    fn root_gtk_window(wv: &WebView) -> Option<gtk::Window> {
        wv.webview().toplevel()?.downcast().ok()
    }

    pub fn resize(wv: &WebView, width: f64, height: f64) {
        if let Some(win) = root_gtk_window(wv) {
            win.resize(width as i32, height as i32);
        }
    }

    pub fn close(wv: &WebView) {
        conceal_window(wv);
        wv.webview().stop_loading();
        wv.webview().terminate_web_process();
        if let Some(win) = root_gtk_window(wv) {
            unsafe { win.destroy() };
        }
    }

    pub fn after_close() {
        if ACTIVE_COUNT.fetch_sub(1, Ordering::Relaxed) <= 1 {
            *IDLE_SINCE.lock().unwrap() = Some(Instant::now());
        }
    }

    fn reap_webkit_children() {
        unsafe extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        const SIGTERM: i32 = 15;
        let expected_ppid = format!("PPid:\t{}", std::process::id());
        let Ok(proc_iter) = std::fs::read_dir("/proc") else {
            return;
        };
        for item in proc_iter.flatten() {
            let Some(pid) = item.file_name().to_str().and_then(|s| s.parse::<i32>().ok()) else {
                continue;
            };
            let proc_dir = item.path();
            let Ok(comm) = std::fs::read_to_string(proc_dir.join("comm")) else {
                continue;
            };
            let bin_name = comm.trim();
            if !bin_name.starts_with("WebKitNetwork") && !bin_name.starts_with("WebKitWeb") {
                continue;
            }
            let Ok(stat) = std::fs::read_to_string(proc_dir.join("status")) else {
                continue;
            };
            if stat.lines().any(|line| line.trim() == expected_ppid) {
                unsafe { kill(pid, SIGTERM) };
            }
        }
    }

    pub fn init_img_blocker() {}

    pub fn toggle_webview_images(_: i64, wv: &WebView, allow: bool) {
        if let Some(cfg) = WebViewExt::settings(&wv.webview()) {
            cfg.set_auto_load_images(allow);
        }
    }

    pub fn cleanup(_: i64) {}

    pub fn apply_webview_ua(wv: &WebView, agent: &str) {
        if ["Macintosh", "Chrome/", "Android", "Windows NT"]
            .iter()
            .any(|marker| agent.contains(marker))
        {
            return;
        }
        if let Some(cfg) = WebViewExt::settings(&wv.webview()) {
            cfg.set_user_agent((!agent.is_empty()).then_some(agent));
        }
    }

    pub fn navigate_html(wv: &WebView, html: &str, base: &str) {
        wv.webview().load_html(html, (!base.is_empty()).then_some(base));
    }

    pub fn stop(wv: &WebView) {
        wv.webview().stop_loading();
    }

    thread_local! {
        static DETACHED_WINDOWS: RefCell<Vec<(gtk::Widget, gtk::Window, gtk::Box)>> =
            const { RefCell::new(Vec::new()) };
    }

    pub fn present(wv: &WebView, title: &str, on_close: impl Fn() + 'static) {
        let widget: gtk::Widget = wv.webview().upcast();
        if DETACHED_WINDOWS.with(|list| list.borrow().iter().any(|entry| entry.0 == widget)) {
            return;
        }
        let Some(origin_box) = widget.parent().and_then(|p| p.downcast::<gtk::Box>().ok()) else {
            return;
        };
        let popup = gtk::Window::new(gtk::WindowType::Toplevel);
        popup.set_title(title);
        popup.set_default_size(widget.allocated_width().max(1), widget.allocated_height().clamp(1, 800));
        let layout = gtk::Box::new(gtk::Orientation::Vertical, 0);
        popup.add(&layout);
        let _ = wv.reparent(&layout);
        popup.connect_delete_event(move |_, _| {
            on_close();
            glib::Propagation::Stop
        });
        popup.show_all();
        popup.present();
        DETACHED_WINDOWS.with(|list| list.borrow_mut().push((widget, popup, origin_box)));
    }

    pub fn conceal_window(wv: &WebView) {
        let widget: gtk::Widget = wv.webview().upcast();
        let removed = DETACHED_WINDOWS.with(|list| {
            let mut entries = list.borrow_mut();
            entries.iter().position(|e| e.0 == widget).map(|pos| entries.remove(pos))
        });
        if let Some((_, popup, origin_box)) = removed {
            let _ = wv.reparent(&origin_box);
            unsafe { popup.destroy() };
        }
    }

    pub fn reveal_window(_: &WebView) {}

    pub fn stay_resident(_: &WebView) {}

    pub fn inject_user_script(wv: &WebView, source: &str) {
        if let Some(content_mgr) = wv.webview().user_content_manager() {
            content_mgr.add_script(&UserScript::new(
                source,
                UserContentInjectedFrames::AllFrames,
                UserScriptInjectionTime::Start,
                &[],
                &[],
            ));
        }
    }

    pub fn touch(wv: &WebView, action: i64, x: f64, y: f64) {
        use glib::translate::{ToGlibPtr, ToGlibPtrMut};
        let widget = wv.webview();
        let Some(gdk_win) = widget.window() else { return };
        let Some(ptr_dev) = gtk::gdk::Display::default()
            .and_then(|disp| disp.default_seat())
            .and_then(|seat| seat.pointer())
        else {
            return;
        };
        let sequence: &[gtk::gdk::EventType] = match action {
            0 => &[gtk::gdk::EventType::MotionNotify, gtk::gdk::EventType::ButtonPress],
            1 => &[gtk::gdk::EventType::ButtonRelease],
            2 => &[gtk::gdk::EventType::MotionNotify],
            _ => return,
        };
        for ev_type in sequence {
            let mut ev = gtk::gdk::Event::new(*ev_type);
            let mask = if action == 0 && *ev_type == gtk::gdk::EventType::MotionNotify {
                0
            } else {
                gtk::gdk::ModifierType::BUTTON1_MASK.bits()
            };
            unsafe {
                let raw_ptr: *mut gtk::gdk::ffi::GdkEvent = ev.to_glib_none_mut().0;
                let btn_ev = raw_ptr as *mut gtk::gdk::ffi::GdkEventButton;
                (*btn_ev).window = gdk_win.to_glib_full();
                (*btn_ev).send_event = 1;
                (*btn_ev).x = x;
                (*btn_ev).y = y;
                (*btn_ev).x_root = x;
                (*btn_ev).y_root = y;
                (*btn_ev).state = mask;
                if *ev_type != gtk::gdk::EventType::MotionNotify {
                    (*btn_ev).button = 1;
                }
                gtk::gdk::ffi::gdk_event_set_device(raw_ptr, ptr_dev.to_glib_none().0);
                gtk::gdk::ffi::gdk_event_set_source_device(raw_ptr, ptr_dev.to_glib_none().0);
            }
            widget.event(&ev);
        }
    }
}

static STORAGE_ROOT: OnceLock<std::path::PathBuf> = OnceLock::new();

pub fn set_data_dir(dir: std::path::PathBuf) {
    let _ = std::fs::create_dir_all(&dir);
    let _ = STORAGE_ROOT.set(dir);
}

thread_local! {
    static CONTEXT_SLOT: std::cell::RefCell<Option<wry::WebContext>> =
        const { std::cell::RefCell::new(None) };
}

pub fn drop_shared_context() {
    CONTEXT_SLOT.with(|slot| {
        slot.borrow_mut().take();
    });
}

pub fn with_builder<T>(f: impl FnOnce(wry::WebViewBuilder<'_>) -> T) -> T {
    CONTEXT_SLOT.with(|slot| {
        let mut guard = slot.borrow_mut();
        let ctx = guard.get_or_insert_with(|| wry::WebContext::new(STORAGE_ROOT.get().cloned()));
        let builder = wry::WebViewBuilder::new_with_web_context(ctx);
        #[cfg(windows)]
        let builder = wry::WebViewBuilderExtWindows::with_additional_browser_args(builder, native::WEBVIEW_FLAGS);
        f(builder)
    })
}

fn verify_origin(rules: &[String]) -> String {
    if rules.is_empty() {
        return "false".into();
    }
    rules
        .iter()
        .map(|pat| match pat.split_once("://*.") {
            Some((proto, domain)) => format!(
                "(location.protocol === {} && (location.hostname === {d} || location.hostname.endsWith('.' + {d})))",
                Value::from(format!("{proto}:")),
                d = Value::from(domain.trim_end_matches('/'))
            ),
            None => format!("location.origin === {}", Value::from(pat.trim_end_matches('/'))),
        })
        .collect::<Vec<_>>()
        .join(" || ")
}

fn trace_log(tag: &str, msg: &str) {
    static BOOT: OnceLock<Instant> = OnceLock::new();
    if std::env::var_os("KUROHA_WV_DEBUG").is_some() {
        let dt = BOOT.get_or_init(Instant::now).elapsed().as_secs_f64();
        eprintln!("[{dt:9.3}] {tag} {}", truncate_str(msg, 300));
    }
}

fn truncate_str(s: &str, limit: usize) -> &str {
    s.char_indices().nth(limit).map_or(s, |(idx, _)| &s[..idx])
}

fn rect(width: f64, height: f64) -> wry::Rect {
    wry::Rect {
        position: wry::dpi::LogicalPosition::new(0.0, 0.0).into(),
        size: wry::dpi::LogicalSize::new(width, height).into(),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn test_origin_rule_js_gen() {
        let expr = super::verify_origin(&["https://comix.to".into(), "https://*.example.com".into()]);
        assert!(expr.contains(r#"location.origin === "https://comix.to""#));
        assert!(expr.contains(r#"location.hostname.endsWith('.' + "example.com")"#));
        assert_eq!(super::verify_origin(&[]), "false");
    }
}
