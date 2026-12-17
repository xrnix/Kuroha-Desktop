mod chrome;
mod data;
mod pages;
mod platform;
mod services;
mod tokens;

pub use chrome::{
    cmd_palette as palette, controls, filter_tree as filters, nav_rail as sidebar,
    rich_text as rich, window_bar as titlebar,
};
pub use data::{
    library_migration as migrate, library_model as store, sync_protocol as sync,
    tracker_client as track,
};
pub use kuroha_media::{archive, error, slicer, upscale};
pub use pages::{
    backup_saved as saved, chapter_viewer as reader, discover_feed as explore,
    dl_queue as downloads, ext_hub as catalog, ext_pkg as extensions, ext_prefs as ext_settings,
    global_search as global, home_library as library, library_collection as collection,
    prefs_view as settings,
    read_history as history, series_detail as manga, source_browse as browse,
    track_sheet as tracking,
};
pub use platform::{
    cf_challenge as challenge, cover_grid as covers, disk_pages as page_cache,
    local_cf as local_solver, solver_client as solver, tex_cache as images,
    webview_mgr as webviews,
};
pub use services::{
    discord_rpc as discord, fs_watcher as watcher, jvm_rpc as host, metadata_cache as cache_db,
    os_keyring as keyring, release_checker as update, source_catalog as registry,
};
pub use tokens::{fonts, *};

use browse::{BrowseView, OpenNovel, OpenSeries};
use catalog::{BrowseNovelPlugin, ExtensionCatalog, NovelPluginsChanged};
use explore::DiscoverView;
use futures::channel::oneshot;
use gpui::{
    Animation, AnimationExt, AnyElement, App, AppContext, AsyncApp, Bounds, Context, Entity,
    FontWeight, InteractiveElement, IntoElement, KeyBinding, KeyDownEvent, Menu, MenuItem,
    ParentElement, Render, RenderImage, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, WindowBounds, WindowOptions, div, prelude::FluentBuilder, px, size,
};
use host::{JvmBridge, BridgeError};
use images::TextureCache;
use library::{OpenBrowseTab, LibraryView, ResumeReading};
use manga::{DrawerSignal, SeriesDrawer};
use reader::{ChapterReader, ReaderSignal};
use registry::ExtensionRegistry;
use serde_json::{Value, json};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;
use store::LibraryStore;

#[cfg(not(target_os = "linux"))]
#[global_allocator]
static ALLOCATOR: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(not(target_os = "linux"))]
unsafe extern "C" {
    fn mi_collect(force: bool);
}

#[cfg(target_os = "linux")]
unsafe extern "C" {
    fn mallopt(param: i32, value: i32) -> i32;
    fn malloc_trim(pad: usize) -> i32;
}

#[cfg(target_os = "linux")]
fn configure_allocator() {
    const M_TRIM_THRESHOLD: i32 = -1;
    const M_MMAP_THRESHOLD: i32 = -3;
    unsafe {
        mallopt(M_MMAP_THRESHOLD, 128 * 1024);
        mallopt(M_TRIM_THRESHOLD, 128 * 1024);
    }
}

pub fn reclaim_thread_memory() {
    #[cfg(not(target_os = "linux"))]
    unsafe {
        mi_collect(false);
    }
}

pub fn reclaim_memory() {
    #[cfg(target_os = "linux")]
    unsafe {
        malloc_trim(0);
    }
    #[cfg(not(target_os = "linux"))]
    unsafe {
        mi_collect(true);
    }
}

static SIDEBAR_W_BITS: AtomicU32 = AtomicU32::new(sidebar::RAIL_WIDE_W.to_bits());
static PANEL_W_BITS: AtomicU32 = AtomicU32::new(0);

fn update_rail_width(width: f32) {
    SIDEBAR_W_BITS.store(width.to_bits(), Ordering::Relaxed);
}

pub fn main_pane_width(window: &Window) -> f32 {
    let chrome_w = f32::from_bits(SIDEBAR_W_BITS.load(Ordering::Relaxed))
        + f32::from_bits(PANEL_W_BITS.load(Ordering::Relaxed));
    f32::from(titlebar::viewport(window).width) - chrome_w * ui_scale()
}

pub const DRAWER_ANIM_DUR: Duration = Duration::from_millis(380);

struct EmbeddedAssets;

macro_rules! svg_entries {
    ($($name:literal),* $(,)?) => {
        [$(
            (concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg")).as_slice()),
        )*]
    };
}

const ICON_ASSETS: [(&str, &[u8]); 38] = svg_entries![
    "home", "search", "chevron", "bookmark", "downloaded", "check", "sidebar", "download",
    "library", "updates", "history", "extensions", "settings", "win-min", "win-max",
    "win-restore", "win-close", "new-chapters", "tag", "network", "sources", "more",
    "plus", "minus", "close", "trash", "filter", "sliders",
    "compass", "palette", "book-open", "globe", "refresh-cw", "archive", "shield",
    "package-check", "server", "folder-check",
];

impl gpui::AssetSource for EmbeddedAssets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICON_ASSETS
            .iter()
            .find(|(key, _)| *key == path)
            .map(|(_, data)| Cow::Borrowed(*data)))
    }

    fn list(&self, prefix: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICON_ASSETS
            .iter()
            .filter(|(key, _)| key.starts_with(prefix))
            .map(|(key, _)| SharedString::from(*key))
            .collect())
    }
}

fn register_bundled_fonts(cx: &App) {
    let font_blobs: [&[u8]; 11] = [
        include_bytes!("../fonts/GoogleSans-Regular.ttf"),
        include_bytes!("../fonts/GoogleSans-Medium.ttf"),
        include_bytes!("../fonts/GoogleSans-Bold.ttf"),
        include_bytes!("../fonts/GoogleSans-Italic.ttf"),
        include_bytes!("../fonts/Geist-Regular.ttf"),
        include_bytes!("../fonts/Geist-SemiBold.ttf"),
        include_bytes!("../fonts/Geist-Bold.ttf"),
        include_bytes!("../fonts/GeistMonoNerdFontMono-Regular.otf"),
        include_bytes!("../fonts/GeistMonoNerdFontMono-Medium.otf"),
        include_bytes!("../fonts/GeistMonoNerdFontMono-SemiBold.otf"),
        include_bytes!("../fonts/GeistMonoNerdFontMono-Bold.otf"),
    ];
    if let Err(err) = cx.text_system().add_fonts(font_blobs.into_iter().map(Cow::Borrowed).collect()) {
        eprintln!("fonts: {err}");
    }
}

pub(crate) struct HoverTip(pub SharedString);

impl Render for HoverTip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px(u(8.0))
            .py(u(4.0))
            .rounded(u(6.0))
            .bg(rgb(CLR_SURFACE))
            .border_1()
            .border_color(rgb(CLR_LINE))
            .text_size(u(12.0))
            .text_color(rgb(CLR_TEXT))
            .child(self.0.clone())
    }
}

pub(crate) fn history_trash_btn(
    id: impl Into<gpui::ElementId>,
    group: &'static str,
    overlay: bool,
) -> gpui::Stateful<gpui::Div> {
    let trash_icon = gpui::svg()
        .path("icons/trash.svg")
        .flex_none()
        .size(u(12.0))
        .text_color(rgb(CLR_MUTED))
        .group_hover("rm-btn", |style| style.size(u(15.0)).text_color(rgb(CLR_TEXT)));

    div()
        .id(id)
        .group("rm-btn")
        .flex_none()
        .size(u(24.0))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .when(overlay, |el| el.absolute().top(u(6.0)).right(u(6.0)))
        .invisible()
        .group_hover(group, |style| style.visible())
        .tooltip(|_, cx| cx.new(|_| HoverTip("Remove from history".into())).into())
        .child(trash_icon)
}

pub(crate) fn undo_toast_banner(id_prefix: &'static str, store: Entity<LibraryStore>, count: usize) -> AnyElement {
    let text = match count {
        1 => "Cleared 1 entry from history.".into(),
        n => format!("Cleared {n} series from history."),
    };
    let store_for_undo = store.clone();
    div()
        .px(u(14.0))
        .py(u(10.0))
        .rounded(u(10.0))
        .border_1()
        .border_color(rgb(CLR_LINE))
        .bg(rgb(CLR_SURFACE))
        .flex()
        .items_center()
        .gap(u(12.0))
        .child(div().flex_1().min_w_0().text_size(u(13.0)).text_color(rgb(CLR_BODY)).child(text))
        .child(
            catalog::chip_button(format!("{id_prefix}-undo"), "Undo", true)
                .on_click(move |_, _, cx| store_for_undo.update(cx, |st, cx| st.restore_history(cx))),
        )
        .child(
            div()
                .id(format!("{id_prefix}-dismiss"))
                .flex_none()
                .size(u(24.0))
                .rounded(u(12.0))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .text_color(rgb(CLR_MUTED))
                .hover(|style| style.bg(rgb(CLR_HOVER)).text_color(rgb(CLR_TEXT)))
                .child(gpui::svg().path("icons/close.svg").size(u(12.0)))
                .on_click(move |_, _, cx| store.update(cx, |st, cx| st.clear_undo_stack(cx))),
        )
        .into_any_element()
}

#[derive(Clone)]
pub struct SourceHandle {
    pub host: Arc<JvmBridge>,
    pub id: String,
    pub name: String,
    pub lang: String,
    pub base_url: String,
    pub installed: bool,
}

impl SourceHandle {
    pub async fn call(&self, cx: &mut AsyncApp, op: &str, mut params: Value) -> Result<Value, String> {
        params["source"] = self.id.clone().into();
        call(&self.host, cx, op, params).await
    }

    pub async fn call_no_challenge(&self, _cx: &mut AsyncApp, op: &str, mut params: Value) -> Result<Value, String> {
        params["source"] = self.id.clone().into();
        self.host
            .call(op, params)
            .await
            .map_err(|err| format_host_error(&err.to_string()))
    }
}

static CHALLENGE_GATE: async_lock::Mutex<()> = async_lock::Mutex::new(());

pub async fn call(host: &Arc<JvmBridge>, cx: &mut AsyncApp, op: &str, params: Value) -> Result<Value, String> {
    dispatch_deduped(host, cx, op, params)
        .await
        .map_err(|err| format_host_error(&err))
}

pub const REQUIRES_ORIGIN_KEY: &str = "The site wants you signed in or checked first. Open it, finish there, then try again.";

fn format_host_error(raw: &str) -> String {
    let headline = raw.lines().next().unwrap_or_default().trim();
    let lower = headline.to_lowercase();
    if headline.contains("HTTP error 401") || lower.contains("webview") || lower.contains("captcha") {
        return REQUIRES_ORIGIN_KEY.into();
    }
    if headline.contains("HTTP error 429") {
        return "Too many requests right now. Wait a moment and try again.".into();
    }
    match headline.split_once(": ") {
        Some((kind, detail)) if kind.ends_with("Exception") && !kind.contains(' ') => detail.into(),
        _ => headline.into(),
    }
}

#[derive(Hash, PartialEq, Eq, Clone, Debug)]
struct FeedRefreshKey {
    source: String,
    url: String,
    needs_details: bool,
    needs_chapters: bool,
    has_chapters: bool,
}

fn series_refresh_key(op: &str, params: &Value) -> Option<FeedRefreshKey> {
    if op != "update" {
        return None;
    }
    Some(FeedRefreshKey {
        source: params["source"].as_str()?.to_string(),
        url: params["manga"]["url"].as_str()?.to_string(),
        needs_details: params["needsDetails"].as_bool().unwrap_or(true),
        needs_chapters: params["needsChapters"].as_bool().unwrap_or(true),
        has_chapters: params["chapters"].as_array().is_some_and(|items| !items.is_empty()),
    })
}

type WaiterMap = HashMap<FeedRefreshKey, Vec<oneshot::Sender<Result<Value, String>>>>;

static ACTIVE_UPDATES: LazyLock<Mutex<WaiterMap>> = LazyLock::new(Mutex::default);

struct UpdateSlotGuard(Option<FeedRefreshKey>);

impl Drop for UpdateSlotGuard {
    fn drop(&mut self) {
        if let Some(key) = self.0.take() {
            ACTIVE_UPDATES.lock().unwrap().remove(&key);
        }
    }
}

async fn dispatch_deduped(
    host: &Arc<JvmBridge>,
    cx: &mut AsyncApp,
    op: &str,
    params: Value,
) -> Result<Value, String> {
    let Some(key) = series_refresh_key(op, &params) else {
        return dispatch_with_challenge(host, cx, op, params).await;
    };

    loop {
        let waiter_rx = {
            let mut map = ACTIVE_UPDATES.lock().unwrap();
            if let Some(queue) = map.get_mut(&key) {
                let (tx, rx) = oneshot::channel();
                queue.push(tx);
                Some(rx)
            } else {
                map.insert(key.clone(), Vec::new());
                None
            }
        };
        if let Some(rx) = waiter_rx {
            if let Ok(result) = rx.await {
                return result;
            }
            continue;
        }
        let mut guard = UpdateSlotGuard(Some(key.clone()));
        let outcome = dispatch_with_challenge(host, cx, op, params).await;
        guard.0 = None;
        if let Some(queue) = ACTIVE_UPDATES.lock().unwrap().remove(&key) {
            for tx in queue {
                let _ = tx.send(outcome.clone());
            }
        }
        return outcome;
    }
}

async fn dispatch_with_challenge(
    bridge: &Arc<JvmBridge>,
    cx: &mut AsyncApp,
    method: &str,
    args: Value,
) -> Result<Value, String> {
    let mut outcome = bridge.call(method, args.clone()).await;
    for _ in 0..60 {
        let busy = matches!(&outcome, Err(err) if err.to_string().contains("must not be called concurrently"));
        if !busy {
            break;
        }
        cx.background_executor().timer(Duration::from_millis(500)).await;
        outcome = bridge.call(method, args.clone()).await;
    }

    let Err(BridgeError::Challenge { .. }) = outcome else {
        return outcome.map_err(|err| err.to_string());
    };

    let _gate_guard = CHALLENGE_GATE.lock().await;
    let (target_url, ua) = match bridge.call(method, args.clone()).await {
        Err(BridgeError::Challenge { url, user_agent }) => (url, user_agent),
        other => return other.map_err(|err| err.to_string()),
    };

    if let Some(solver_base) = solver::url() {
        let check_url = target_url.clone();
        let solved = cx
            .background_executor()
            .spawn(async move { solver::running(&solver_base).then(|| solver::solve(&solver_base, &check_url)) })
            .await;
        match solved {
            Some(Ok(res)) => {
                let _ = bridge
                    .call("setUserAgent", json!({ "url": target_url, "userAgent": res.user_agent }))
                    .await;
                let _ = bridge.push_host_cookies(&target_url, res.cookies).await;
                match bridge.call(method, args.clone()).await {
                    Err(BridgeError::Challenge { .. }) => {
                        eprintln!("Solver cookies failed for {target_url}, falling back to webview");
                    }
                    other => return other.map_err(|err| err.to_string()),
                }
            }
            Some(Err(err)) => eprintln!("{err}, falling back to webview"),
            None => {}
        }
    }

    let user_ua = challenge::resolve_browser_ua(ua);
    let passed = cx
        .update(|cx| challenge::solve(cx, bridge.clone(), target_url.clone(), user_ua))
        .await
        .unwrap_or(false);
    if !passed {
        return Err("Challenge check aborted".into());
    }
    match bridge.call(method, args.clone()).await {
        Err(BridgeError::Challenge { .. }) => {
            let _ = bridge.call("browserOnly", json!({ "url": target_url })).await;
            bridge.call(method, args).await.map_err(|err| err.to_string())
        }
        other => other.map_err(|err| err.to_string()),
    }
}

pub fn fnv(s: &str) -> u64 {
    s.bytes()
        .fold(0xcbf29ce484222325u64, |hash, b| (hash ^ b as u64).wrapping_mul(0x100000001b3))
}

pub fn demo() -> Option<usize> {
    std::env::var("KUROHA_DEMO").ok().map(|raw| raw.parse().unwrap_or(0))
}

pub fn is_demo_active() -> String {
    std::env::var("KUROHA_DEMO_MODE").unwrap_or_default()
}

pub fn purge_img_cache(cx: &mut App, mut window: Option<&mut Window>, images: Vec<Arc<RenderImage>>) {
    for img in images {
        cx.drop_image(img, window.as_deref_mut());
    }
}

gpui::actions!(
    kuroha,
    [
        Quit,
        ShowLibrary,
        ShowBrowse,
        ShowExtensions,
        ShowHistory,
        ShowSettings,
        Search,
        ToggleSidebar,
        ZoomIn,
        ZoomOut,
        ZoomReset
    ]
);

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    LibraryView,
    Library,
    Updates,
    DiscoverView,
    Stats,
    Search,
    DownloadManager,
    BrowseView,
    Extensions,
    PreferencesView,
}

impl Tab {
    fn header_label(self) -> &'static str {
        match self {
            Self::LibraryView => "HOME",
            Self::Library => "LIBRARY",
            Self::Updates => "FEED",
            Self::DiscoverView => "EXPLORE",
            Self::Stats => "STATS",
            Self::BrowseView => "BROWSE",
            Self::Search => "SEARCH",
            Self::DownloadManager => "DOWNLOADS",
            Self::Extensions => "EXTENSIONS",
            Self::PreferencesView => "SETTINGS",
        }
    }
}

struct Root {
    cache: Entity<TextureCache>,
    store: Entity<LibraryStore>,
    registry: Entity<ExtensionRegistry>,
    tab: Tab,
    library: Entity<LibraryView>,
    collection: Option<Entity<collection::LibraryCollectionView>>,
    browse: Entity<BrowseView>,
    global: Entity<global::MultiSourceSearch>,
    explore: Option<Entity<DiscoverView>>,
    stats: Option<Entity<pages::stats_view::StatsView>>,
    installed_novel_plugins: Vec<services::novel_addon::NovelPluginInfo>,
    catalog: Option<Entity<ExtensionCatalog>>,
    settings: Option<Entity<settings::PreferencesView>>,
    manga: Option<(Entity<SeriesDrawer>, Subscription)>,
    migrate: Option<(Entity<migrate::MigrationView>, Subscription)>,
    reader: Option<(Entity<ChapterReader>, Subscription)>,
    novel_reader: Option<(Entity<pages::novel_reader::NovelReaderView>, Subscription)>,
    palette: Option<palette::CommandPalette>,
    check: Option<Entity<challenge::HealthProbe>>,
    check_sub: Option<Subscription>,
    banner: Entity<update::NoticeBanner>,
    closing: Option<Entity<SeriesDrawer>>,
    panel_moves: usize,
    sidebar_moves: usize,
    icons: covers::CoverStore,
    focus: gpui::FocusHandle,
    pin_locked: bool,
    pin_input: Entity<controls::InputField>,
    pin_error: String,
    _subs: Vec<Subscription>,
}

impl Root {
    fn new(
        host: Arc<JvmBridge>,
        data_dir: PathBuf,
        initial_store: LibraryStore,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let img_cache = cx.new(|_| TextureCache::new(images::TEXTURE_BUDGET_BYTES));
        let st = cx.new(|_| initial_store);
        {
            let quit_store = st.clone();
            cx.on_app_quit(move |_root, cx| {
                let pending_sync = quit_store.update(cx, |s, cx| {
                    s.flush_sync();
                    let p = s.prefs();
                    if !p.gdrive_email.is_empty()
                        && p.gdrive_auto_sync_mins > 0
                        && s.has_unsynced_gdrive_changes()
                    {
                        s.prepare_gdrive_sync(false, cx)
                    } else {
                        None
                    }
                });
                let bg = cx.background_executor().clone();
                async move {
                    if let Some(input) = pending_sync {
                        let _ = bg
                            .spawn(async move {
                                data::gdrive_sync::perform_sync(
                                    &input.client_id,
                                    &input.client_secret,
                                    &input.device_id,
                                    &input.flags,
                                    &input.merged_md5s,
                                    &input.last_upload_hash,
                                    &input.entries,
                                    &input.categories,
                                    &input.enabled_sources,
                                    &input.tombstones,
                                    &input.source_catalog,
                                    input.prefer_rust,
                                    input.force_full_merge,
                                    &input.prefs,
                                    &input.data_dir,
                                )
                            })
                            .await;
                    }
                }
            })
            .detach();
        }
        sync::run(st.clone(), cx);
        {
            let gd_store = st.clone();
            cx.spawn(async move |_, cx| {
                const DEBOUNCE_SECS: u64 = 20;
                const TICK_SECS: u64 = 5;

                // Let ExtensionRegistry finish populating source_catalog before first sync.
                cx.background_executor()
                    .timer(std::time::Duration::from_secs(5))
                    .await;

                let mut last_poll = std::time::Instant::now();
                let mut did_startup = false;
                let mut last_seen_dirty = gd_store.read_with(cx, |s, _| s.gdrive_dirty_seq());
                let mut dirty_since: Option<std::time::Instant> = None;

                loop {
                    let (signed_in, mins, cur_dirty, has_unsynced) = gd_store.read_with(cx, |s, _| {
                        let p = s.prefs();
                        (
                            !p.gdrive_email.is_empty(),
                            p.gdrive_auto_sync_mins,
                            s.gdrive_dirty_seq(),
                            s.has_unsynced_gdrive_changes(),
                        )
                    });

                    if cur_dirty != last_seen_dirty {
                        last_seen_dirty = cur_dirty;
                        dirty_since = Some(std::time::Instant::now());
                    }

                    let should_sync = if !signed_in || mins == 0 {
                        dirty_since = None;
                        false
                    } else if !did_startup {
                        did_startup = true;
                        true
                    } else if has_unsynced
                        && dirty_since
                            .is_some_and(|t| t.elapsed() >= std::time::Duration::from_secs(DEBOUNCE_SECS))
                    {
                        true
                    } else if mins >= 5
                        && last_poll.elapsed() >= std::time::Duration::from_secs((mins as u64) * 60)
                    {
                        true
                    } else {
                        false
                    };

                    if should_sync {
                        dirty_since = None;
                        last_poll = std::time::Instant::now();
                        let prep = gd_store.update(cx, |s, cx| s.prepare_gdrive_sync(false, cx));
                        if let Some(input) = prep {
                            let res = cx
                                .background_executor()
                                .spawn(async move {
                                    data::gdrive_sync::perform_sync(
                                        &input.client_id,
                                        &input.client_secret,
                                        &input.device_id,
                                        &input.flags,
                                        &input.merged_md5s,
                                        &input.last_upload_hash,
                                        &input.entries,
                                        &input.categories,
                                        &input.enabled_sources,
                                        &input.tombstones,
                                        &input.source_catalog,
                                        input.prefer_rust,
                                        input.force_full_merge,
                                        &input.prefs,
                                        &input.data_dir,
                                    )
                                })
                                .await;
                            gd_store.update(cx, |s, cx| s.finish_gdrive_sync(res, cx));
                        }
                    }

                    cx.background_executor()
                        .timer(std::time::Duration::from_secs(TICK_SECS))
                        .await;
                }
            })
            .detach();
        }

        {
            let guard = st.read(cx);
            let cfg = guard.prefs();
            set_ui_scale(guard.ui_scale());
            set_light(cfg.light_theme);
            set_color_scheme(ColorScheme::from_id(&cfg.color_scheme));
            downloads::apply(&cfg.download_dir, cfg.download_format);
            page_cache::configure_cache_cap_mb(guard.page_cache_limit_mb());
            solver::set_url(guard.active_solver_url());
            update_rail_width(if cfg.compact_rail {
                sidebar::RAIL_NARROW_W
            } else {
                sidebar::RAIL_WIDE_W
            });
        }

        let reg = cx.new(|cx| ExtensionRegistry::new(host, data_dir.clone(), st.clone(), cx));
        let repo_list = st.read(cx).repos().to_vec();
        reg.update(cx, |r, cx| r.load_repo_cache(repo_list, cx));

        let lib = cx.new(|cx| LibraryView::new(st.clone(), reg.clone(), img_cache.clone(), cx));
        let brw = cx.new(|cx| BrowseView::new(reg.clone(), st.clone(), img_cache.clone(), cx));
        let glb = cx.new(|cx| global::MultiSourceSearch::new(reg.clone(), st.clone(), img_cache.clone(), cx));

        let mut subs = vec![
            cx.observe(&reg, |root, _, cx| root.reconcile_nsfw_shelves(cx)),
            cx.observe(&st, |root, _, cx| {
                root.registry
                    .update(cx, |r, cx| r.refresh_enabled_rust_sources_if_changed(cx));
            }),
            cx.subscribe_in(&brw, window, |root, _, ev: &OpenSeries, win, cx| root.show_series_drawer(ev, win, cx)),
            cx.subscribe_in(&brw, window, |root, _, ev: &OpenNovel, win, cx| {
                let host = root.registry.read(cx).host().clone();
                let source = SourceHandle {
                    host,
                    id: format!("{}{}", store::NOVEL_SOURCE_PREFIX, ev.plugin_id),
                    name: ev.plugin_name.clone(),
                    lang: "en".into(),
                    base_url: String::new(),
                    installed: true,
                };
                let manga = serde_json::json!({
                    "title": ev.title,
                    "url": ev.novel_path,
                    "thumbnailUrl": ev.cover,
                    "_is_novel": true,
                });
                root.show_series_drawer(&OpenSeries { source, manga }, win, cx);
            }),
            cx.subscribe_in(&glb, window, |root, _, ev: &OpenSeries, win, cx| root.show_series_drawer(ev, win, cx)),
            cx.subscribe_in(&lib, window, |root, _, ev: &OpenSeries, win, cx| root.show_series_drawer(ev, win, cx)),
            cx.subscribe_in(&lib, window, |root, _, ev: &ResumeReading, win, cx| root.resume(ev, win, cx)),
            cx.subscribe_in(&lib, window, |root, _, _: &OpenBrowseTab, win, cx| root.show(Tab::BrowseView, win, cx)),
        ];
        let (cache, store, registry, library, browse, global) = (img_cache, st, reg, lib, brw, glb);

        let default_tab = if demo().is_some() {
            Tab::BrowseView
        } else {
            Tab::LibraryView
        };
        let tab = match std::env::var("KUROHA_TAB").as_deref() {
            Ok("home") => Tab::LibraryView,
            Ok("library") => Tab::Library,
            Ok("explore") => Tab::DiscoverView,
            Ok("stats") => Tab::Stats,
            Ok("browse") => Tab::BrowseView,
            Ok("extensions") => Tab::Extensions,
            Ok("settings") => Tab::PreferencesView,
            Ok("search") => Tab::Search,
            _ => default_tab,
        };

        let focus = cx.focus_handle();
        focus.focus(window, cx);
        downloads::get(cx).update(cx, |dl, cx| dl.set_context(cache.clone(), registry.clone(), cx));
        let banner = cx.new(|cx| update::NoticeBanner::new(store.clone(), cx));

        cx.spawn({
            let store = store.clone();
            async move |_, cx| {
                cx.background_executor()
                    .timer(Duration::from_secs(5))
                    .await;
                cx.update(|cx| update::check(store, false, cx));
            }
        })
        .detach();

        let settings = (tab == Tab::PreferencesView).then(|| {
            let (s, r) = (store.clone(), registry.clone());
            let entity = cx.new(|cx| settings::PreferencesView::new(s, r, cx));
            subs.push(cx.subscribe_in(&entity, window, |root, _, _: &settings::OpenNovelsTab, win, cx| {
                root.show(Tab::Extensions, win, cx);
            }));
            entity
        });
        let stats = (tab == Tab::Stats).then(|| {
            let s = store.clone();
            cx.new(|_| pages::stats_view::StatsView::new(s))
        });
        if services::novel_addon::is_installed() {
            cx.spawn(async move |weak, cx| {
                let list = cx
                    .background_executor()
                    .spawn(async { services::novel_addon::get_installed_plugins().unwrap_or_default() })
                    .await;
                let _ = weak.update(cx, |root, cx| {
                    root.installed_novel_plugins = list;
                    cx.notify();
                });
            })
            .detach();
        }
        let pin_locked = !store.read(cx).prefs().app_lock_pin_hash.is_empty();
        let pin_input = cx.new(|cx| {
            let mut f = controls::InputField::new("Enter PIN to unlock…", cx);
            f.icon = false;
            f.secret = true;
            f
        });
        subs.push(cx.subscribe_in(&pin_input, window, |root, _, _: &controls::InputSignal, win, cx| {
            root.try_unlock_pin(win, cx);
        }));
        let catalog = (tab == Tab::Extensions).then(|| {
            let (r, s, c) = (registry.clone(), store.clone(), cache.clone());
            let entity = cx.new(|cx| ExtensionCatalog::new(r, s, c, cx));
            subs.push(cx.subscribe_in(
                &entity,
                window,
                |root, _, ev: &BrowseNovelPlugin, win, cx| {
                    root.open_novel_plugin_in_browse(&ev.0, win, cx);
                },
            ));
            subs.push(cx.subscribe(
                &entity,
                |root, _, ev: &NovelPluginsChanged, cx| {
                    root.installed_novel_plugins = ev.0.clone();
                    cx.notify();
                },
            ));
            entity
        });
        let collection = (tab == Tab::Library).then(|| {
            let (s, r, c) = (store.clone(), registry.clone(), cache.clone());
            cx.new(|cx| collection::LibraryCollectionView::new(s, r, c, cx))
        });
        let explore = (tab == Tab::DiscoverView).then(|| {
            let (r, s, c) = (registry.clone(), store.clone(), cache.clone());
            let entity = cx.new(|cx| DiscoverView::new(r, s, c, cx));
            subs.push(cx.subscribe_in(&entity, window, |root, _, ev: &OpenSeries, win, cx| {
                root.show_series_drawer(ev, win, cx)
            }));
            subs.push(cx.subscribe_in(
                &entity,
                window,
                |root, _, ev: &explore::ExploreSearchTitle, win, cx| {
                    root.show(Tab::Search, win, cx);
                    root.global.update(cx, |g, cx| g.search(ev.0.clone(), cx));
                },
            ));
            entity
        });

        Self {
            cache,
            store,
            registry,
            tab,
            library,
            collection,
            browse,
            global,
            explore,
            stats,
            installed_novel_plugins: Vec::new(),
            catalog,
            settings,
            manga: None,
            migrate: None,
            reader: None,
            novel_reader: None,
            palette: None,
            check: None,
            check_sub: None,
            banner,
            closing: None,
            panel_moves: 0,
            sidebar_moves: 0,
            icons: Default::default(),
            focus,
            pin_locked,
            pin_input,
            pin_error: String::new(),
            _subs: subs,
        }
    }

    fn try_unlock_pin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entered = self.pin_input.read(cx).text.trim().to_string();
        let expected = self.store.read(cx).prefs().app_lock_pin_hash.clone();
        if expected.is_empty() || store::hash_app_pin(&entered) == expected {
            self.pin_locked = false;
            self.pin_error.clear();
            self.pin_input.update(cx, |f, cx| {
                f.text.clear();
                cx.notify();
            });
            self.focus.focus(window, cx);
        } else {
            self.pin_error = "Incorrect PIN. Try again.".into();
            self.pin_input.update(cx, |f, cx| {
                f.text.clear();
                cx.notify();
            });
        }
        cx.notify();
    }

    fn reconcile_nsfw_shelves(&mut self, cx: &mut Context<Self>) {
        let (nsfw_ids, mixed_ids): (Vec<String>, Vec<String>) = {
            let Some(index) = self.registry.read(cx).index.clone() else {
                return;
            };
            let mut active_sources: HashSet<String> = self
                .store
                .read(cx)
                .entries()
                .iter()
                .map(|s| s.source.clone())
                .collect();
            active_sources.extend(self.registry.read(cx).sources.iter().map(|s| s.id.clone()));

            let collect_flagged = |pred: fn(&extensions::ExtBundle) -> bool| -> Vec<String> {
                index
                    .iter()
                    .filter(|ext| pred(ext))
                    .flat_map(|ext| ext.origin_ids.iter())
                    .filter(|id| active_sources.contains(*id))
                    .cloned()
                    .collect()
            };
            (collect_flagged(|e| e.nsfw), collect_flagged(|e| e.mixed))
        };

        let prefs = self.store.read(cx).prefs();
        if nsfw_ids.iter().all(|id| prefs.nsfw_sources.contains(id))
            && mixed_ids.iter().all(|id| prefs.mixed_sources.contains(id))
        {
            return;
        }
        self.store.update(cx, |s, cx| {
            s.mutate_prefs(cx, |p| {
                for (dest, incoming) in [
                    (&mut p.nsfw_sources, nsfw_ids),
                    (&mut p.mixed_sources, mixed_ids),
                ] {
                    for id in incoming {
                        if !dest.contains(&id) {
                            dest.push(id);
                        }
                    }
                }
            })
        });
    }

    fn adjust_zoom(&mut self, delta: f32, cx: &mut Context<Self>) {
        set_ui_scale(ui_scale() + delta);
        let updated = ui_scale();
        self.store.update(cx, |s, cx| s.set_ui_scale(updated, cx));
        cx.refresh_windows();
    }

    fn show(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        self.tab = tab;
        self.library.update(cx, |lib, cx| {
            lib.updates_page = tab == Tab::Updates;
            cx.notify();
        });
        self.dismiss_series_drawer(cx);
        self.migrate = None;

        match tab {
            Tab::Library if self.collection.is_none() => {
                let (st, reg, cache) = (self.store.clone(), self.registry.clone(), self.cache.clone());
                let entity = cx.new(|cx| collection::LibraryCollectionView::new(st, reg, cache, cx));
                self._subs
                    .push(cx.subscribe_in(&entity, window, |root, _, ev: &OpenSeries, win, cx| {
                        root.show_series_drawer(ev, win, cx)
                    }));
                self.collection = Some(entity);
            }
            Tab::DiscoverView if self.explore.is_none() => {
                let (reg, st, cache) = (self.registry.clone(), self.store.clone(), self.cache.clone());
                let entity = cx.new(|cx| DiscoverView::new(reg, st, cache, cx));
                self._subs
                    .push(cx.subscribe_in(&entity, window, |root, _, ev: &OpenSeries, win, cx| {
                        root.show_series_drawer(ev, win, cx)
                    }));
                self._subs.push(cx.subscribe_in(
                    &entity,
                    window,
                    |root, _, ev: &explore::ExploreSearchTitle, win, cx| {
                        root.show(Tab::Search, win, cx);
                        root.global.update(cx, |g, cx| g.search(ev.0.clone(), cx));
                    },
                ));
                self.explore = Some(entity);
            }
            Tab::Stats if self.stats.is_none() => {
                let st = self.store.clone();
                self.stats = Some(cx.new(|_| pages::stats_view::StatsView::new(st)));
            }
            Tab::Extensions if self.catalog.is_none() => {
                let (reg, st, cache) = (self.registry.clone(), self.store.clone(), self.cache.clone());
                let entity = cx.new(|cx| ExtensionCatalog::new(reg, st, cache, cx));
                self._subs.push(cx.subscribe_in(
                    &entity,
                    window,
                    |root, _, ev: &BrowseNovelPlugin, win, cx| {
                        root.open_novel_plugin_in_browse(&ev.0, win, cx);
                    },
                ));
                self._subs.push(cx.subscribe(
                    &entity,
                    |root, _, ev: &NovelPluginsChanged, cx| {
                        root.installed_novel_plugins = ev.0.clone();
                        cx.notify();
                    },
                ));
                self.catalog = Some(entity);
            }
            Tab::PreferencesView if self.settings.is_none() => {
                let (st, reg) = (self.store.clone(), self.registry.clone());
                let entity = cx.new(|cx| settings::PreferencesView::new(st, reg, cx));
                self._subs.push(cx.subscribe_in(&entity, window, |root, _, _: &settings::OpenNovelsTab, win, cx| {
                    root.show(Tab::Extensions, win, cx);
                }));
                self.settings = Some(entity);
            }
            _ => {}
        }
        cx.notify();
    }

    fn open_novel_plugin_in_browse(
        &mut self,
        plugin_id: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let plugin = self
            .installed_novel_plugins
            .iter()
            .find(|p| p.id == plugin_id)
            .cloned()
            .unwrap_or_else(|| services::novel_addon::NovelPluginInfo {
                id: plugin_id.to_string(),
                name: plugin_id.to_string(),
                lang: String::new(),
                version: String::new(),
                site: String::new(),
                icon_url: String::new(),
                script_url: String::new(),
                is_installed: true,
            });
        let dom = services::novel_addon::normalize_domain(&plugin.site);
        let paired_manga_id = if !dom.is_empty() {
            self.registry
                .read(cx)
                .browsable(self.store.read(cx))
                .into_iter()
                .find(|s| services::novel_addon::normalize_domain(&s.base_url) == dom)
                .map(|s| s.id)
        } else {
            None
        };
        self.show(Tab::BrowseView, window, cx);
        self.browse
            .update(cx, |b, cx| b.open_novel_source(plugin, paired_manga_id, cx));
    }

    fn show_series_drawer(&mut self, ev: &OpenSeries, window: &mut Window, cx: &mut Context<Self>) {
        let (src, item, cache, st) = (ev.source.clone(), ev.manga.clone(), self.cache.clone(), self.store.clone());
        let entity = cx.new(|cx| SeriesDrawer::new(src, cache, st, item, cx));
        self.bind_series(entity, window, cx);
    }

    fn bind_series(&mut self, view: Entity<SeriesDrawer>, window: &mut Window, cx: &mut Context<Self>) {
        let sub = cx.subscribe_in(&view, window, |root, entity, ev: &DrawerSignal, win, cx| match ev {
            DrawerSignal::Back => root.dismiss_series_drawer(cx),
            DrawerSignal::Read { chapters, index, page } => {
                let (src, item) = {
                    let guard = entity.read(cx);
                    (guard.source.clone(), guard.manga.clone())
                };
                root.launch_reader_view(src, item, chapters.clone(), *index, *page, win, cx);
            }
            DrawerSignal::MigrationView => {
                let found = {
                    let guard = entity.read(cx);
                    let url = guard.manga["url"].as_str().unwrap_or_default();
                    root.store.read(cx).get(&guard.source.id, url).cloned()
                };
                if let Some(series) = found {
                    root.show_migrate_modal(series, win, cx);
                }
            }
        });
        if self.manga.is_none() {
            self.panel_moves += 1;
        }
        self.closing = None;
        self.manga = Some((view, sub));
        cx.notify();
    }

    fn dismiss_series_drawer(&mut self, cx: &mut Context<Self>) {
        let Some((view, _)) = self.manga.take() else {
            return;
        };
        self.closing = Some(view);
        self.panel_moves += 1;
        let epoch = self.panel_moves;
        cx.spawn(async move |weak, cx| {
            cx.background_executor().timer(DRAWER_ANIM_DUR).await;
            let _ = weak.update(cx, |root, cx| {
                if root.panel_moves == epoch {
                    root.closing = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    fn show_migrate_modal(&mut self, series: store::LibraryEntry, window: &mut Window, cx: &mut Context<Self>) {
        let (reg, st, cache) = (self.registry.clone(), self.store.clone(), self.cache.clone());
        let entity = cx.new(|cx| migrate::MigrationView::new(series, &reg, st, cache, cx));
        let sub = cx.subscribe_in(&entity, window, |root, _, ev: &migrate::MigrationSignal, win, cx| {
            root.migrate = None;
            if let migrate::MigrationSignal::Done { source, manga } = ev {
                root.show_series_drawer(
                    &OpenSeries {
                        source: source.clone(),
                        manga: manga.clone(),
                    },
                    win,
                    cx,
                );
            }
            cx.notify();
        });
        self.migrate = Some((entity, sub));
        cx.notify();
    }

    fn resume(&mut self, ev: &ResumeReading, window: &mut Window, cx: &mut Context<Self>) {
        self.launch_reader_view(
            ev.source.clone(),
            ev.manga.clone(),
            ev.chapters.clone(),
            ev.index,
            ev.page,
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn launch_reader_view(
        &mut self,
        source: SourceHandle,
        manga: Value,
        chapters: Arc<Vec<Value>>,
        index: usize,
        page: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if source.id.starts_with(store::NOVEL_SOURCE_PREFIX) {
            let st = self.store.clone();
            let entity = cx.new(|cx| {
                pages::novel_reader::NovelReaderView::open_from_series(
                    source, st, manga, chapters, index, window, cx,
                )
            });
            let sub = cx.subscribe_in(
                &entity,
                window,
                |root, _, _: &pages::novel_reader::CloseNovelReader, win, cx| {
                    root.novel_reader = None;
                    root.focus.focus(win, cx);
                    cx.notify();
                },
            );
            self.novel_reader = Some((entity, sub));
            cx.notify();
            return;
        }
        let (cache, st) = (self.cache.clone(), self.store.clone());
        let entity = cx.new(|cx| ChapterReader::new(source, cache, st, manga, chapters, index, page, window, cx));
        let sub = cx.subscribe_in(&entity, window, |root, view, _: &ReaderSignal, win, cx| {
            view.update(cx, |reader, cx| {
                reader.evict_all_pages(Some(win), cx);
                reader.exit_fullscreen(win);
            });
            root.reader = None;
            reclaim_memory();
            sync::run(root.store.clone(), cx);
            {
                let gd_store = root.store.clone();
                let auto_on = {
                    let p = gd_store.read(cx).prefs();
                    !p.gdrive_email.is_empty() && p.gdrive_auto_sync_mins > 0
                };
                if auto_on {
                    if let Some(input) =
                        gd_store.update(cx, |s, cx| s.prepare_gdrive_sync(false, cx))
                    {
                        cx.spawn(async move |_, cx| {
                            let res = cx
                                .background_executor()
                                .spawn(async move {
                                    data::gdrive_sync::perform_sync(
                                        &input.client_id,
                                        &input.client_secret,
                                        &input.device_id,
                                        &input.flags,
                                        &input.merged_md5s,
                                        &input.last_upload_hash,
                                        &input.entries,
                                        &input.categories,
                                        &input.enabled_sources,
                                        &input.tombstones,
                                        &input.source_catalog,
                                        input.prefer_rust,
                                        input.force_full_merge,
                                        &input.prefs,
                                        &input.data_dir,
                                    )
                                })
                                .await;
                            let _ = gd_store.update(cx, |s, cx| s.finish_gdrive_sync(res, cx));
                        })
                        .detach();
                    }
                }
            }
            root.focus.focus(win, cx);
            cx.notify();
        });
        self.reader = Some((entity, sub));
        cx.notify();
    }

    fn compose_workspace(&mut self, window: &mut Window, cx: &mut Context<Self>) -> gpui::Div {
        window.set_rem_size(u(16.0));
        let shell = div()
            .relative()
            .size_full()
            .flex()
            .bg(rgb(CLR_BG))
            .text_color(rgb(CLR_TEXT))
            .font_family(fonts::sans())
            .text_size(u(14.0));

        if let Some((reader, _)) = &self.reader {
            return shell.child(reader.clone()).children(self.check.clone());
        }
        if let Some((nreader, _)) = &self.novel_reader {
            return shell.child(nreader.clone()).children(self.check.clone());
        }

        let active_screen: AnyElement = if let Some((mig, _)) = &self.migrate {
            mig.clone().into_any_element()
        } else {
            match self.tab {
                Tab::LibraryView | Tab::Updates => self.library.clone().into_any_element(),
                Tab::Library => self
                    .collection
                    .clone()
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| div().into_any_element()),
                Tab::DiscoverView => self
                    .explore
                    .clone()
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| div().into_any_element()),
                Tab::Stats => self
                    .stats
                    .clone()
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| div().into_any_element()),
                Tab::BrowseView => self.browse.clone().into_any_element(),
                Tab::Search => self.global.clone().into_any_element(),
                Tab::DownloadManager => downloads::get(cx).into_any_element(),
                Tab::Extensions => self
                    .catalog
                    .clone()
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| div().into_any_element()),
                Tab::PreferencesView => self
                    .settings
                    .clone()
                    .map(IntoElement::into_any_element)
                    .unwrap_or_else(|| div().into_any_element()),
            }
        };

        let panel_open = self.manga.is_some();
        let panel_view = self
            .manga
            .as_ref()
            .map(|(m, _)| m.clone())
            .or_else(|| self.closing.clone())
            .filter(|_| self.migrate.is_none());

        let side_panel = panel_view.map(|view| {
            let (from_op, to_op) = if panel_open { (0.0, 1.0) } else { (1.0, 0.0) };
            div()
                .id("series-sheet")
                .absolute()
                .inset_0()
                .bg(rgb(CLR_BG))
                .shadow(shadow_floating())
                .occlude()
                .child(view)
                .with_animation(
                    ("panel", self.panel_moves),
                    sheet_anim(),
                    move |d, t| {
                        let op = from_op + (to_op - from_op) * t;
                        let offset = if panel_open {
                            14.0 * (1.0 - t)
                        } else {
                            8.0 * t
                        };
                        d.pt(u(offset)).opacity(op)
                    },
                )
        });
        PANEL_W_BITS.store(0f32.to_bits(), Ordering::Relaxed);

        let banner_allowed = self.check.as_ref().is_none_or(|chk| !chk.read(cx).is_open());
        let floating_controls = div()
            .absolute()
            .top_0()
            .right_0()
            .flex()
            .items_start()
            .gap(u(8.0))
            .children(titlebar::controls(window));

        shell
            .gap_0()
            .track_focus(&self.focus)
            .on_action(cx.listener(|root, _: &ShowLibrary, win, cx| root.show(Tab::LibraryView, win, cx)))
            .on_action(cx.listener(|root, _: &ShowBrowse, win, cx| root.show(Tab::BrowseView, win, cx)))
            .on_action(cx.listener(|root, _: &ShowExtensions, win, cx| root.show(Tab::Extensions, win, cx)))
            .on_action(cx.listener(|root, _: &ShowHistory, win, cx| root.show(Tab::LibraryView, win, cx)))
            .on_action(cx.listener(|root, _: &ShowSettings, win, cx| root.show(Tab::PreferencesView, win, cx)))
            .on_action(cx.listener(|root, _: &Search, win, cx| root.show_cmd_palette(win, cx)))
            .on_action(cx.listener(|root, _: &ToggleSidebar, _, cx| root.toggle_nav_rail(cx)))
            .on_action(cx.listener(|root, _: &ZoomIn, _, cx| root.adjust_zoom(0.1, cx)))
            .on_action(cx.listener(|root, _: &ZoomOut, _, cx| root.adjust_zoom(-0.1, cx)))
            .on_action(cx.listener(|root, _: &ZoomReset, _, cx| root.adjust_zoom(1.0 - ui_scale(), cx)))
            .child(self.sidebar(cx))
            .on_key_down(cx.listener(|root, ev: &KeyDownEvent, win: &mut Window, cx| {
                if ev.keystroke.key == "escape" {
                    root.dismiss_series_drawer(cx);
                }
                let accel = ev.keystroke.modifiers.platform || ev.keystroke.modifiers.control;
                if ev.keystroke.key == "l" && ev.keystroke.modifiers.shift && accel {
                    toggle_theme();
                    let next_light = is_light();
                    root.store.update(cx, |s, cx| {
                        s.mutate_prefs(cx, |p| p.light_theme = next_light);
                    });
                    win.refresh();
                }
            }))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .relative()
                    .bg(rgb(CLR_BG))
                    .overflow_hidden()
                    .child(
                        div()
                            .size_full()
                            .child(active_screen)
                            .with_animation(
                                ("tab-enter", self.tab as usize),
                                snap_anim(),
                                |d, t| d.pt(u(5.0 * (1.0 - t))).opacity(0.45 + 0.55 * t),
                            ),
                    )
                    .children(side_panel)
                    .child(floating_controls),
            )
            .children(self.palette(cx))
            .children(self.check.clone())
            .children(banner_allowed.then(|| self.banner.clone()))
            .when(self.pin_locked, |d| {
                let err = self.pin_error.clone();
                d.child(
                    div()
                        .id("app-pin-lock-overlay")
                        .absolute()
                        .inset_0()
                        .bg(rgb(CLR_BG))
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .w(u(340.0))
                                .p(u(24.0))
                                .rounded(u(R_LG))
                                .bg(surface_sheen())
                                .border_1()
                                .border_color(rgb(CLR_LINE))
                                .shadow(shadow_floating())
                                .flex()
                                .flex_col()
                                .gap(u(14.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(u(10.0))
                                        .child(tinted_svg("icons/shield.svg", 20.0, CLR_ACCENT))
                                        .child(
                                            div()
                                                .text_size(u(18.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(CLR_TEXT))
                                                .child("Kuroha Locked"),
                                        ),
                                )
                                .child(
                                    div()
                                        .text_size(u(13.0))
                                        .text_color(rgb(CLR_MUTED))
                                        .child("Enter your Privacy PIN to unlock the library."),
                                )
                                .child(self.pin_input.clone())
                                .when(!err.is_empty(), |box_d| {
                                    box_d.child(
                                        div()
                                            .text_size(u(12.0))
                                            .text_color(rgb(CLR_ACCENT))
                                            .child(err),
                                    )
                                })
                                .child(
                                    div()
                                        .id("pin-unlock-btn")
                                        .h(u(36.0))
                                        .rounded(u(R_SM))
                                        .bg(rgb(CLR_ACCENT))
                                        .text_color(rgb(ON_ACCENT))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_size(u(13.5))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .cursor_pointer()
                                        .hover(|s| s.opacity(0.9))
                                        .on_click(cx.listener(|root, _, win, cx| root.try_unlock_pin(win, cx)))
                                        .child("Unlock"),
                                ),
                        ),
                )
            })
    }
}

impl Render for Root {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drops = self.cache.update(cx, |cache, _| cache.take_drops());
        if !drops.is_empty() {
            purge_img_cache(cx, Some(window), drops);
        }
        let ui = self.compose_workspace(window, cx);
        titlebar::wrap(ui, window)
    }
}

pub(crate) fn resolve_data_dir() -> PathBuf {
    if let Some(env_dir) = std::env::var_os("KUROHA_DATA").filter(|v| !v.is_empty()) {
        return env_dir.into();
    }
    let home_dir = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    if cfg!(target_os = "macos") {
        home_dir.join("Library/Application Support/Kuroha")
    } else if cfg!(windows) {
        let base = std::env::var_os("APPDATA")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::env::var_os("USERPROFILE")
                    .filter(|v| !v.is_empty())
                    .map(|p| PathBuf::from(p).join("AppData").join("Roaming"))
            })
            .or_else(|| std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty()).map(PathBuf::from))
            .unwrap_or_else(|| home_dir.join("AppData").join("Roaming"));
        base.join("Kuroha")
    } else {
        let base = std::env::var_os("XDG_DATA_HOME")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| home_dir.join(".local/share"));
        base.join("kuroha")
    }
}

#[cfg(target_os = "linux")]
fn apply_wayland_webkit_workarounds() {
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some()
        && std::env::var("GDK_BACKEND").map_or(true, |val| !val.starts_with("x11"));
    if !is_wayland {
        return;
    }
    for key in ["WEBKIT_DISABLE_COMPOSITING_MODE", "WEBKIT_DISABLE_DMABUF_RENDERER"] {
        if std::env::var_os(key).is_none() {
            unsafe { std::env::set_var(key, "1") };
        }
    }
}

fn main() {
    #[cfg(target_os = "linux")]
    {
        configure_allocator();
        apply_wayland_webkit_workarounds();
    }

    let root_dir = resolve_data_dir();
    std::fs::create_dir_all(&root_dir).expect("create data dir");
    covers::configure_cache_dir(root_dir.join("covers"));
    webviews::set_data_dir(root_dir.join("webkit"));
    cache_db::open(&root_dir.join("cache.db"));
    page_cache::set_dir(root_dir.join("pages"));
    downloads::set_dir(root_dir.join("downloads"));
    jxl_oxide::integration::register_image_decoding_hook();
    fonts::set_dir(root_dir.join("fonts"));

    let boot_store = LibraryStore::load(root_dir.join("library.json"));
    fonts::choose(&boot_store.prefs().fonts);
    let jvm_heap = boot_store.prefs().host_heap_mb.unwrap_or_else(host::detect_heap_mb);
    let _ = host::ACTIVE_HEAP_MB.set(jvm_heap);
    let initial_engine = boot_store.prefs().source_engine;

    let bridge = JvmBridge::new(
        &host::launcher_path(),
        &root_dir.join("host"),
        &root_dir,
        jvm_heap,
        initial_engine,
    )
    .unwrap_or_else(|err| panic!("start source bridge {}: {err}", host::launcher_path().display()));

    gpui_platform::application().with_assets(EmbeddedAssets).run(move |cx: &mut App| {
        register_bundled_fonts(cx);
        fonts::load(cx);
        downloads::init(cx);
        webviews::start(cx, bridge.clone());

        let (k_search, k_sidebar, k_quit) = if cfg!(target_os = "macos") {
            ("cmd-k", "cmd-\\", "cmd-q")
        } else {
            ("ctrl-k", "ctrl-\\", "ctrl-q")
        };

        cx.bind_keys([
            KeyBinding::new("cmd-1", ShowLibrary, None),
            KeyBinding::new("cmd-2", ShowBrowse, None),
            KeyBinding::new("cmd-3", ShowExtensions, None),
            KeyBinding::new("cmd-4", ShowHistory, None),
            KeyBinding::new("cmd-5", ShowSettings, None),
            KeyBinding::new("cmd-,", ShowSettings, None),
            KeyBinding::new(k_search, Search, None),
            KeyBinding::new(k_sidebar, ToggleSidebar, None),
            KeyBinding::new("cmd-=", ZoomIn, None),
            KeyBinding::new("cmd-+", ZoomIn, None),
            KeyBinding::new("cmd--", ZoomOut, None),
            KeyBinding::new("cmd-0", ZoomReset, None),
            KeyBinding::new(k_quit, Quit, None),
        ]);

        cx.on_action(|_: &Quit, cx| cx.quit());
        cx.set_menus(vec![Menu {
            name: "Kuroha".into(),
            items: vec![MenuItem::action("Quit Kuroha", Quit)],
            disabled: false,
        }]);
        cx.on_window_closed(|cx, _| {
            if cx.windows().iter().all(|win| webviews::owns_webview_window(cx, win.window_id())) {
                cx.quit();
            }
        })
        .detach();

        if let Ok(target_url) = std::env::var("KUROHA_CHALLENGE_TEST") {
            let bridge_ref = bridge.clone();
            cx.spawn(async move |cx| {
                let ua = "Mozilla/5.0 (Macintosh; Intel Mac OS X 14_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/18.2 Safari/605.1.15";
                let outcome = cx.update(|cx| challenge::solve(cx, bridge_ref, target_url, ua.into())).await;
                eprintln!("challenge solved: {outcome:?}");
            })
            .detach();
        }

        let initial_bounds = Bounds::centered(None, size(px(1280.0), px(860.0)), cx);
        let (bar_opts, win_decor) = titlebar::options();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(initial_bounds)),
                app_id: Some("kuroha.xrnix.app".to_string()),
                titlebar: Some(bar_opts),
                window_decorations: win_decor,
                ..Default::default()
            },
            |win, cx| cx.new(|cx| Root::new(bridge, root_dir, boot_store, win, cx)),
        )
        .expect("open window");
        cx.activate(true);
    });
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn test_friendly_host_errors() {
        assert_eq!(
            super::format_host_error("eu.kanade.tachiyomi.network.HttpException: HTTP error 503\n\tat x"),
            "HTTP error 503"
        );
        assert!(
            super::format_host_error("eu.kanade.tachiyomi.network.HttpException: HTTP error 429")
                .starts_with("Too many requests")
        );
        assert_eq!(super::format_host_error("Challenge check aborted"), "Challenge check aborted");
    }

    #[test]
    fn test_dedup_update_key_eq() {
        let make_req = |details: Option<bool>, list: Vec<&str>| {
            let mut obj = json!({
                "source": "8412093481203941120",
                "manga": { "url": "/m/1" },
                "chapters": list.into_iter().map(|u| json!({ "url": u })).collect::<Vec<_>>(),
            });
            if let Some(flag) = details {
                obj["needsDetails"] = json!(flag);
            }
            obj
        };
        assert!(super::series_refresh_key("pages", &make_req(None, vec![])).is_none());
        let k1 = super::series_refresh_key("update", &make_req(None, vec!["/c1"])).unwrap();
        let k2 = super::series_refresh_key("update", &make_req(Some(true), vec!["/c1", "/c2"])).unwrap();
        let k3 = super::series_refresh_key("update", &make_req(Some(false), vec!["/c1"])).unwrap();
        let k4 = super::series_refresh_key("update", &make_req(Some(true), vec![])).unwrap();
        assert_eq!(k1, k2);
        assert_ne!(k1, k3);
        assert_ne!(k1, k4);
    }
}
