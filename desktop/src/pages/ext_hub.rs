//! Extension catalog, multi-select filter studio, and repository manager.

use crate::controls::{InputField, InputSignal, SegmentControl};
use crate::covers::{CoverSource, CoverStore};
use crate::extensions::{self, ExtBundle};
use crate::images::TextureCache;
use crate::registry::ExtensionRegistry;
use crate::services::novel_addon::{self, NovelPluginInfo};
use crate::store::LibraryStore;
use crate::{CLR_ACCENT, CLR_ACCENT_FG, CLR_BG, CLR_FAINT, CLR_HOVER, CLR_LINE, CLR_MUTED, CLR_RULE, CLR_SURFACE, CLR_TEXT, ON_ACCENT, u};
use gpui::{
    AnimationExt, AnyElement, App, AppContext, Context, Entity, EventEmitter, FontWeight, InteractiveElement,
    IntoElement, ListState, ObjectFit, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, StyledImage, Subscription, Window, div, img, list,
    prelude::FluentBuilder,
};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

pub struct BrowseNovelPlugin(pub String);
pub struct NovelPluginsChanged(pub Vec<NovelPluginInfo>);

const RAIL_W: f32 = crate::SUB_RAIL_W;
const RAIL_GAP: f32 = crate::SUB_RAIL_GAP;
const GRID_GAP: f32 = 12.0;
const CARD_MIN_W: f32 = 290.0;

#[derive(Clone, Copy, PartialEq, Eq)]
enum ExtTab {
    Installed,
    Browse,
    Repos,
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct ContentFilter {
    sfw: bool,
    mixed: bool,
    nsfw: bool,
}

impl Default for ContentFilter {
    fn default() -> Self {
        Self {
            sfw: true,
            mixed: true,
            nsfw: false,
        }
    }
}

impl ContentFilter {
    fn matches(self, ext: &ExtBundle) -> bool {
        if ext.nsfw {
            self.nsfw
        } else if ext.mixed {
            self.mixed
        } else {
            self.sfw
        }
    }

    fn is_default(self) -> bool {
        self == Self::default()
    }
}

pub struct ExtensionCatalog {
    registry: Entity<ExtensionRegistry>,
    store: Entity<LibraryStore>,
    cache: Entity<TextureCache>,
    pub search: Entity<InputField>,
    repo_input: Entity<InputField>,
    active_tab: ExtTab,
    media_ctrl: SegmentControl,
    media_novels: bool,
    engine_ctrl: SegmentControl,
    lang_filters: BTreeSet<String>,
    content_filter: ContentFilter,
    icons: CoverStore,
    adding_repo: bool,
    filters_open: bool,
    repo_err: Option<String>,
    settings_sheet: Option<(Entity<crate::ext_settings::ExtPrefsSheet>, Subscription)>,
    installed_exts: Vec<ExtBundle>,
    available_exts: Vec<ExtBundle>,
    novel_repos: Vec<String>,
    novel_installed: Vec<NovelPluginInfo>,
    novel_available: Vec<NovelPluginInfo>,
    novel_filtered_installed: Vec<NovelPluginInfo>,
    novel_filtered_available: Vec<NovelPluginInfo>,
    novel_busy: HashSet<String>,
    novel_loading: bool,
    novel_engine_installing: bool,
    novel_status: String,
    novel_browse_list: ListState,
    novel_installed_list: ListState,
    cols: usize,
    browse_list: ListState,
    installed_list: ListState,
    last_zoom: f32,
    index_sig: Option<(usize, usize)>,
    index_total: usize,
    revision: u64,
    built_sig: Option<(u64, String, Vec<String>, ContentFilter)>,
    expanded_exts: Vec<ExtBundle>,
    known_pkgs: HashSet<String>,
    lang_counts: Vec<(String, usize)>,
    _subs: Vec<Subscription>,
}

impl EventEmitter<BrowseNovelPlugin> for ExtensionCatalog {}
impl EventEmitter<NovelPluginsChanged> for ExtensionCatalog {}

impl ExtensionCatalog {
    pub fn new(
        registry: Entity<ExtensionRegistry>,
        store: Entity<LibraryStore>,
        cache: Entity<TextureCache>,
        cx: &mut Context<Self>,
    ) -> Self {
        let search = cx.new(|cx| InputField::new("Search extensions…", cx));
        let repo_input = cx.new(|cx| {
            InputField::new(
                "Paste a repo URL (Kuroha Rust index.json, Mihon index.min.json, or LNReader plugins.min.json)",
                cx,
            )
        });
        let subs = vec![
            cx.observe(&registry, |this, _, cx| {
                this.revision += 1;
                cx.notify();
            }),
            cx.observe(&store, |this, _, cx| {
                this.revision += 1;
                cx.notify();
            }),
            cx.subscribe(&search, |_, _, _: &InputSignal, cx| cx.notify()),
            cx.subscribe(&repo_input, |this, _, _: &InputSignal, cx| this.submit_repo(cx)),
        ];

        let mut this = Self {
            registry,
            store,
            cache,
            search,
            repo_input,
            active_tab: ExtTab::Browse,
            media_ctrl: SegmentControl::new(&["Manga", "Novels"], 0),
            media_novels: false,
            engine_ctrl: SegmentControl::new(&["Kuroha Rust", "Android (JVM)", "Both"], 0),
            lang_filters: BTreeSet::new(),
            content_filter: ContentFilter::default(),
            icons: CoverStore::default(),
            adding_repo: false,
            filters_open: false,
            repo_err: None,
            settings_sheet: None,
            installed_exts: Vec::new(),
            available_exts: Vec::new(),
            novel_repos: Vec::new(),
            novel_installed: Vec::new(),
            novel_available: Vec::new(),
            novel_filtered_installed: Vec::new(),
            novel_filtered_available: Vec::new(),
            novel_busy: HashSet::new(),
            novel_loading: false,
            novel_engine_installing: false,
            novel_status: String::new(),
            novel_browse_list: ListState::new(0, gpui::ListAlignment::Top, gpui::px(800.0)),
            novel_installed_list: ListState::new(0, gpui::ListAlignment::Top, gpui::px(600.0)),
            cols: 2,
            browse_list: ListState::new(0, gpui::ListAlignment::Top, gpui::px(800.0)),
            installed_list: ListState::new(0, gpui::ListAlignment::Top, gpui::px(600.0)),
            last_zoom: crate::ui_scale(),
            index_sig: None,
            index_total: 0,
            revision: 0,
            built_sig: None,
            expanded_exts: Vec::new(),
            known_pkgs: HashSet::new(),
            lang_counts: Vec::new(),
            _subs: subs,
        };
        this.refresh_novel_catalog(cx);
        this
    }

    fn active_filter_count(&self) -> usize {
        self.lang_filters.len() + usize::from(!self.content_filter.is_default())
    }

    fn reset_filters(&mut self, cx: &mut Context<Self>) {
        self.lang_filters.clear();
        self.content_filter = ContentFilter::default();
        cx.notify();
    }

    fn submit_repo(&mut self, cx: &mut Context<Self>) {
        let raw_url = self.repo_input.read(cx).text.trim().to_string();
        if raw_url.is_empty() || self.adding_repo {
            return;
        }
        self.adding_repo = true;
        self.repo_err = None;
        cx.notify();

        enum RepoOutcome {
            Rust(extensions::ExtRepo),
            Mihon(extensions::ExtRepo),
            LnReader { url: String, count: usize },
        }

        cx.spawn(async move |this, cx| {
            let url_clone = raw_url.clone();
            let res: Result<RepoOutcome, String> = cx
                .background_executor()
                .spawn(async move {
                    let lower = url_clone.to_ascii_lowercase();
                    let looks_lnreader = lower.contains("plugins.min.json")
                        || lower.contains("lnreader");

                    if looks_lnreader {
                        if !novel_addon::is_installed() {
                            return Err(
                                "Novel Engine not installed yet — click 'Install Novel Engine' in the Novels tab or Settings → Novels first."
                                    .into(),
                            );
                        }
                        let plugins = novel_addon::fetch_repo_plugins(&url_clone)?;
                        let count = plugins.len();
                        novel_addon::add_repo_url(&url_clone)?;
                        return Ok(RepoOutcome::LnReader {
                            url: url_clone,
                            count,
                        });
                    }

                    match crate::services::rust_sources::probe_signed_repo(&url_clone) {
                        Ok(Some((name, _brands))) => Ok(RepoOutcome::Rust(extensions::ExtRepo {
                            url: url_clone,
                            name,
                            key: crate::services::rust_sources::RUST_REPO_KEY.to_string(),
                        })),
                        Ok(None) => match extensions::register_repo(&url_clone) {
                            Ok(r) => Ok(RepoOutcome::Mihon(r)),
                            Err(mihon_err) => {
                                // Fallback: try LNReader v3 plugins.min.json if the Novel Engine is installed.
                                if novel_addon::is_installed()
                                    && let Ok(plugins) = novel_addon::fetch_repo_plugins(&url_clone)
                                    && !plugins.is_empty()
                                {
                                    let count = plugins.len();
                                    let _ = novel_addon::add_repo_url(&url_clone);
                                    return Ok(RepoOutcome::LnReader {
                                        url: url_clone,
                                        count,
                                    });
                                }
                                Err(mihon_err)
                            }
                        },
                        Err(e) => Err(e),
                    }
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.adding_repo = false;
                match res {
                    Ok(RepoOutcome::Rust(repo)) => {
                        let repo_url = repo.url.clone();
                        let prev_rust_urls: Vec<String> = this
                            .store
                            .read(cx)
                            .repos()
                            .iter()
                            .filter(|r| r.key == crate::services::rust_sources::RUST_REPO_KEY)
                            .map(|r| r.url.clone())
                            .collect();
                        this.store.update(cx, |s, cx| {
                            for old in prev_rust_urls {
                                s.unregister_repo(&old, cx);
                            }
                            s.register_repo(repo, cx);
                            s.mutate_prefs(cx, |p| {
                                p.rust_sources_url = repo_url;
                                if p.source_engine == crate::store::SourceEngineMode::JvmOnly {
                                    p.source_engine = crate::store::SourceEngineMode::Both;
                                }
                            });
                        });
                        let mode = this.store.read(cx).prefs().source_engine;
                        this.registry.update(cx, |r, cx| {
                            r.apply_engine_mode(mode, cx);
                            r.refresh_rust_catalog(cx);
                        });
                        this.repo_input.update(cx, |i, _| i.text.clear());
                    }
                    Ok(RepoOutcome::Mihon(repo)) => {
                        this.store.update(cx, |s, cx| {
                            s.register_repo(repo, cx);
                            s.mutate_prefs(cx, |p| {
                                if p.source_engine == crate::store::SourceEngineMode::RustOnly {
                                    p.source_engine = crate::store::SourceEngineMode::Both;
                                }
                            });
                        });
                        let mode = this.store.read(cx).prefs().source_engine;
                        this.registry.update(cx, |r, cx| r.apply_engine_mode(mode, cx));
                        this.reload_repos(cx);
                        this.repo_input.update(cx, |i, _| i.text.clear());
                    }
                    Ok(RepoOutcome::LnReader { count, .. }) => {
                        this.novel_status = format!("Added LNReader repository ({count} novel plugins)");
                        this.media_novels = true;
                        this.media_ctrl.pick(1);
                        this.repo_input.update(cx, |i, _| i.text.clear());
                        this.refresh_novel_catalog(cx);
                    }
                    Err(err) => this.repo_err = Some(err),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_novel_catalog(&mut self, cx: &mut Context<Self>) {
        if !novel_addon::is_installed() {
            self.novel_repos.clear();
            self.novel_installed.clear();
            self.novel_available.clear();
            self.novel_loading = false;
            return;
        }
        self.novel_loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res: Result<(Vec<String>, Vec<NovelPluginInfo>, Vec<NovelPluginInfo>), String> = cx
                .background_executor()
                .spawn(async move {
                    let repos = novel_addon::get_repo_urls().unwrap_or_default();
                    let installed = novel_addon::get_installed_plugins().unwrap_or_default();
                    let mut all_avail: Vec<NovelPluginInfo> = Vec::new();
                    let mut seen: HashSet<String> = HashSet::new();
                    for url in &repos {
                        if let Ok(list) = novel_addon::fetch_repo_plugins(url) {
                            for p in list {
                                if seen.insert(p.id.clone()) {
                                    all_avail.push(p);
                                }
                            }
                        }
                    }
                    all_avail.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
                    Ok((repos, installed, all_avail))
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.novel_loading = false;
                if let Ok((repos, installed, avail)) = res {
                    this.novel_repos = repos;
                    this.novel_installed = installed.clone();
                    this.novel_available = avail;
                    cx.emit(NovelPluginsChanged(installed));
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_novel_engine(&mut self, cx: &mut Context<Self>) {
        if self.novel_engine_installing {
            return;
        }
        self.novel_engine_installing = true;
        self.novel_status = "Downloading & verifying Novel Engine…".into();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async { novel_addon::download_and_install() })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.novel_engine_installing = false;
                match res {
                    Ok(tag) => {
                        this.novel_status = format!("Novel Engine {tag} installed.");
                        this.refresh_novel_catalog(cx);
                    }
                    Err(e) => this.novel_status = e,
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn install_novel_plugin(&mut self, plugin: NovelPluginInfo, cx: &mut Context<Self>) {
        let pid = plugin.id.clone();
        if self.novel_busy.contains(&pid) {
            return;
        }
        self.novel_busy.insert(pid.clone());
        self.novel_status.clear();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let res = cx
                .background_executor()
                .spawn(async move {
                    novel_addon::install_plugin(&plugin)?;
                    novel_addon::get_installed_plugins()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.novel_busy.remove(&pid);
                match res {
                    Ok(installed) => {
                        this.novel_installed = installed.clone();
                        cx.emit(NovelPluginsChanged(installed));
                    }
                    Err(e) => {
                        this.novel_status = format!("Failed installing plugin: {e}");
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn uninstall_novel_plugin(&mut self, plugin_id: String, cx: &mut Context<Self>) {
        if self.novel_busy.contains(&plugin_id) {
            return;
        }
        self.novel_busy.insert(plugin_id.clone());
        self.novel_status.clear();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let pid_c = plugin_id.clone();
            let res = cx
                .background_executor()
                .spawn(async move {
                    novel_addon::uninstall_plugin(&pid_c)?;
                    novel_addon::get_installed_plugins()
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.novel_busy.remove(&plugin_id);
                match res {
                    Ok(installed) => {
                        this.novel_installed = installed.clone();
                        cx.emit(NovelPluginsChanged(installed));
                    }
                    Err(e) => this.novel_status = format!("Failed removing plugin: {e}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn render_novel_icon(&mut self, icon_url: &str, px_size: f32, cx: &mut Context<Self>) -> AnyElement {
        let badge_url = (!icon_url.is_empty()).then_some(icon_url);
        let fetched = self.icons.get(
            &self.cache,
            Some(CoverSource::Icon),
            badge_url,
            |c: &mut ExtensionCatalog| &mut c.icons,
            cx,
        );
        div()
            .flex_none()
            .size(u(px_size))
            .rounded(u(crate::R_MD))
            .overflow_hidden()
            .bg(crate::rgb(CLR_BG))
            .flex()
            .items_center()
            .justify_center()
            .text_color(crate::rgb(CLR_MUTED))
            .map(|d| match fetched {
                Some(image) => d.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                None => d.child(crate::icon("icons/book-open.svg", 16.0)),
            })
            .into_any_element()
    }

    fn render_novel_installed_row(&mut self, idx: usize, cx: &mut Context<Self>) -> AnyElement {
        let plugin = self.novel_filtered_installed[idx].clone();
        let icon = self.render_novel_icon(&plugin.icon_url, 44.0, cx);
        let busy = self.novel_busy.contains(&plugin.id);
        let pid_browse = plugin.id.clone();
        let pid_rm = plugin.id.clone();
        let meta = format!(
            "{} · v{}",
            if plugin.lang.is_empty() { "Multi" } else { plugin.lang.as_str() },
            if plugin.version.is_empty() { "3.0" } else { plugin.version.as_str() }
        );

        div()
            .w_full()
            .pb(u(8.0))
            .child(
                div()
                    .w_full()
                    .px(u(16.0))
                    .py(u(12.0))
                    .rounded(u(crate::R_LG))
                    .border_1()
                    .border_color(crate::rgb(CLR_RULE))
                    .bg(crate::surface_sheen())
                    .shadow(crate::shadow_card())
                    .hover(|d| {
                        d.bg(crate::rgb(CLR_HOVER))
                            .border_color(crate::rgb(CLR_LINE))
                            .shadow(crate::shadow_card_hover())
                    })
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(3.0))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_size(u(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(crate::rgb(CLR_TEXT))
                                            .child(plugin.name),
                                    )
                                    .child(
                                        div()
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(11.5))
                                            .text_color(crate::rgb(CLR_MUTED))
                                            .child(meta),
                                    ),
                            )
                            .when(!plugin.site.is_empty(), |d| {
                                d.child(
                                    div()
                                        .truncate()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(11.0))
                                        .text_color(crate::rgb(CLR_FAINT))
                                        .child(plugin.site),
                                )
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(u(6.0))
                            .child(
                                chip_button(
                                    SharedString::from(format!("nbrowse-{}", plugin.id)),
                                    "Browse",
                                    true,
                                )
                                .on_click(cx.listener(move |_, _, _, cx| {
                                    cx.emit(BrowseNovelPlugin(pid_browse.clone()));
                                })),
                            )
                            .child(if busy {
                                chip_button(
                                    SharedString::from(format!("nrm-{}", plugin.id)),
                                    "Removing…",
                                    false,
                                )
                                .opacity(0.6)
                            } else {
                                chip_button(
                                    SharedString::from(format!("nrm-{}", plugin.id)),
                                    "Remove",
                                    false,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.uninstall_novel_plugin(pid_rm.clone(), cx);
                                }))
                            }),
                    ),
            )
            .into_any_element()
    }

    fn render_novel_available_card(&mut self, idx: usize, cx: &mut Context<Self>) -> AnyElement {
        let plugin = self.novel_filtered_available[idx].clone();
        let icon = self.render_novel_icon(&plugin.icon_url, 42.0, cx);
        let busy = self.novel_busy.contains(&plugin.id);
        let id = SharedString::from(format!("nadd-{}", plugin.id));

        let action = if busy {
            div()
                .id(id)
                .h(u(32.0))
                .px(u(12.0))
                .rounded(u(crate::R_MD))
                .bg(crate::rgb(CLR_HOVER))
                .flex()
                .items_center()
                .text_size(u(12.5))
                .text_color(crate::rgb(CLR_MUTED))
                .opacity(0.7)
                .child("Installing…")
        } else {
            let target = plugin.clone();
            div()
                .id(id)
                .h(u(32.0))
                .px(u(14.0))
                .flex_none()
                .rounded(u(crate::R_MD))
                .bg(crate::rgb(CLR_HOVER))
                .flex()
                .items_center()
                .text_size(u(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(crate::rgb(CLR_ACCENT_FG))
                .cursor_pointer()
                .hover(|s| {
                    s.bg(crate::rgb(CLR_ACCENT))
                        .text_color(crate::rgb(ON_ACCENT))
                })
                .child("Install")
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.install_novel_plugin(target.clone(), cx);
                }))
        };

        let meta = format!(
            "{} · v{}",
            if plugin.lang.is_empty() { "Multi" } else { plugin.lang.as_str() },
            if plugin.version.is_empty() { "3.0" } else { plugin.version.as_str() }
        );

        div()
            .flex_1()
            .min_w_0()
            .p(u(14.0))
            .flex()
            .items_center()
            .gap(u(12.0))
            .rounded(u(crate::R_LG))
            .border_1()
            .border_color(crate::rgb(CLR_RULE))
            .bg(crate::surface_sheen())
            .shadow(crate::shadow_card())
            .hover(|d| {
                d.bg(crate::rgb(CLR_HOVER))
                    .border_color(crate::rgb(CLR_LINE))
                    .shadow(crate::shadow_card_hover())
            })
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(3.0))
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_size(u(14.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child(plugin.name),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.5))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(meta),
                    ),
            )
            .child(action)
            .into_any_element()
    }

    fn render_novel_browse_grid_row(&mut self, row_idx: usize, cx: &mut Context<Self>) -> AnyElement {
        let start = row_idx * self.cols;
        let end = ((row_idx + 1) * self.cols).min(self.novel_filtered_available.len());
        let mut cells: Vec<AnyElement> = (start..end)
            .map(|i| self.render_novel_available_card(i, cx))
            .collect();
        while cells.len() < self.cols {
            cells.push(div().flex_1().min_w_0().into_any_element());
        }
        div()
            .w_full()
            .flex()
            .gap(u(GRID_GAP))
            .pb(u(GRID_GAP))
            .children(cells)
            .into_any_element()
    }

    fn reload_repos(&mut self, cx: &mut Context<Self>) {
        let repos = self.store.read(cx).repos().to_vec();
        self.registry
            .update(cx, |r, cx| r.reload_repo_index(repos, cx));
    }

    fn open_ext_settings(&mut self, pkg: &str, site: Option<&str>, cx: &mut Context<Self>) {
        let reg = self.registry.read(cx);
        let enabled = reg.active_lang_codes(pkg, self.store.read(cx));
        let mut matching: Vec<_> = reg
            .sources
            .iter()
            .filter(|s| s.pkg == pkg && site.is_none_or(|n| extensions::extract_site_label(&s.name) == n))
            .cloned()
            .collect();
        matching.sort_by_key(|s| (!enabled.contains(&s.lang), s.lang.clone()));

        let handles: Vec<_> = matching.iter().filter_map(|s| reg.source(&s.id)).collect();
        if handles.is_empty() {
            return;
        }
        let store = self.store.clone();
        let pkg_owned = pkg.to_string();
        let view = cx.new(|cx| {
            crate::ext_settings::ExtPrefsSheet::new(handles, enabled, pkg_owned, store, cx)
        });
        let sub = cx.subscribe(&view, |this, _, _: &crate::ext_settings::DismissSheet, cx| {
            this.settings_sheet = None;
            cx.notify();
        });
        self.settings_sheet = Some((view, sub));
        cx.notify();
    }

    fn install_ext(&mut self, ext: &ExtBundle, cx: &mut Context<Self>) {
        let installed = self.registry.read(cx).installed.contains(&ext.pkg);
        if let Some(site) = &ext.site {
            let mut active_sites = if installed {
                self.store
                    .read(cx)
                    .sites(&ext.pkg)
                    .cloned()
                    .unwrap_or_else(|| ext.sites.clone())
            } else {
                Vec::new()
            };
            active_sites.push(site.clone());
            self.store
                .update(cx, |s, cx| s.save_enabled_sites(&ext.pkg, active_sites, cx));
        }
        if !installed {
            self.registry
                .update(cx, |r, cx| r.install(ext.clone(), cx));
        }
    }

    fn uninstall_ext(&mut self, ext: &ExtBundle, cx: &mut Context<Self>) {
        if let Some(site) = &ext.site {
            let mut active_sites = self
                .store
                .read(cx)
                .sites(&ext.pkg)
                .cloned()
                .unwrap_or_else(|| ext.sites.clone());
            active_sites.retain(|s| s != site);
            if !active_sites.is_empty() {
                self.store
                    .update(cx, |s, cx| s.save_enabled_sites(&ext.pkg, active_sites, cx));
                return;
            }
        }
        self.registry
            .update(cx, |r, cx| r.uninstall(&ext.pkg, cx));
    }

    fn render_icon(&mut self, ext: &ExtBundle, px_size: f32, cx: &mut Context<Self>) -> AnyElement {
        let badge_url = (!ext.badge_url.is_empty()).then_some(ext.badge_url.as_str());
        let fetched = self.icons.get(
            &self.cache,
            Some(CoverSource::Icon),
            badge_url,
            |c: &mut ExtensionCatalog| &mut c.icons,
            cx,
        );

        div()
            .flex_none()
            .size(u(px_size))
            .rounded(u(crate::R_MD))
            .overflow_hidden()
            .bg(crate::rgb(CLR_BG))
            .flex()
            .items_center()
            .justify_center()
            .text_color(crate::rgb(CLR_MUTED))
            .map(|d| match fetched {
                Some(image) => d.child(img(image).size_full().object_fit(ObjectFit::Cover)),
                None => d.child(crate::icon("icons/sources.svg", 16.0)),
            })
            .into_any_element()
    }

    fn render_installed_row(&mut self, idx: usize, cx: &mut Context<Self>) -> AnyElement {
        let ext = self.installed_exts[idx].clone();
        let icon = self.render_icon(&ext, 44.0, cx);
        let reg = self.registry.read(cx);
        let multi_lang = reg.languages(&ext.pkg).len() > 1;
        let load_err = reg
            .errors
            .get(&ext.pkg)
            .map(|e| format!("Couldn't load: {}", e.lines().next().unwrap_or(e)));
        let installed_ver = reg
            .versions
            .get(&ext.pkg)
            .cloned()
            .unwrap_or_else(|| ext.version.clone());

        let update_btn = (!ext.key.is_empty() && installed_ver != ext.version).then(|| {
            let id = SharedString::from(format!("up-{}", ext_key(&ext)));
            if reg.busy.contains(&ext.pkg) {
                chip_button(id, "Updating…", false).opacity(0.6)
            } else {
                let target = ext.clone();
                chip_button(id, "Update", true).on_click(cx.listener(move |this, _, _, cx| {
                    this.registry
                        .update(cx, |r, cx| r.install(target.clone(), cx));
                }))
            }
        });

        let settings_btn = reg.sources.iter().any(|s| s.pkg == ext.pkg).then(|| {
            let pkg = ext.pkg.clone();
            let site = ext.site.clone();
            chip_button(SharedString::from(format!("set-{}", ext_key(&ext))), "Settings", false)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.open_ext_settings(&pkg, site.as_deref(), cx);
                }))
        });

        let target_rm = ext.clone();
        let remove_btn =
            chip_button(SharedString::from(format!("rm-{}", ext_key(&ext))), "Remove", false)
                .on_click(cx.listener(move |this, _, _, cx| this.uninstall_ext(&target_rm, cx)));

        let meta = if multi_lang {
            format!("v{installed_ver}")
        } else {
            format!("{} · v{installed_ver}", ext.langs.join(" "))
        };

        div()
            .w_full()
            .pb(u(8.0))
            .child(
                div()
                    .w_full()
                    .px(u(16.0))
                    .py(u(12.0))
                    .rounded(u(crate::R_LG))
                    .border_1()
                    .border_color(crate::rgb(CLR_RULE))
                    .bg(crate::surface_sheen())
                    .shadow(crate::shadow_card())
                    .hover(|d| {
                        d.bg(crate::rgb(CLR_HOVER))
                            .border_color(crate::rgb(CLR_LINE))
                            .shadow(crate::shadow_card_hover())
                    })
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(icon)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(3.0))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_size(u(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(crate::rgb(CLR_TEXT))
                                            .child(ext.name),
                                    )
                                    .child(
                                        div()
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(11.5))
                                            .text_color(crate::rgb(CLR_MUTED))
                                            .child(meta),
                                    ),
                            )
                            .children(load_err.map(|msg| {
                                div()
                                    .text_size(u(12.5))
                                    .text_color(crate::rgb(crate::DANGER))
                                    .child(msg)
                            })),
                    )
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .items_center()
                            .gap(u(6.0))
                            .children(update_btn)
                            .children(settings_btn)
                            .child(remove_btn),
                    ),
            )
            .into_any_element()
    }

    fn render_available_card(&mut self, idx: usize, cx: &mut Context<Self>) -> AnyElement {
        let ext = self.available_exts[idx].clone();
        let icon = self.render_icon(&ext, 42.0, cx);
        let busy = self.registry.read(cx).busy.contains(&ext.pkg);
        let id = SharedString::from(format!("add-{}", ext_key(&ext)));

        let action = if busy {
            div()
                .id(id)
                .h(u(32.0))
                .px(u(12.0))
                .rounded(u(crate::R_MD))
                .bg(crate::rgb(CLR_HOVER))
                .flex()
                .items_center()
                .text_size(u(12.5))
                .text_color(crate::rgb(CLR_MUTED))
                .opacity(0.7)
                .child("Installing…")
        } else {
            let target = ext.clone();
            div()
                .id(id)
                .h(u(32.0))
                .px(u(14.0))
                .flex_none()
                .rounded(u(crate::R_MD))
                .bg(crate::rgb(CLR_HOVER))
                .flex()
                .items_center()
                .text_size(u(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(crate::rgb(CLR_ACCENT_FG))
                .cursor_pointer()
                .hover(|s| {
                    s.bg(crate::rgb(CLR_ACCENT))
                        .text_color(crate::rgb(ON_ACCENT))
                })
                .child("Install")
                .on_click(cx.listener(move |this, _, _, cx| this.install_ext(&target, cx)))
        };

        let rating_tag = if ext.nsfw {
            Some(("18+", crate::DANGER))
        } else if ext.mixed {
            Some(("Mixed", CLR_MUTED))
        } else {
            None
        };

        div()
            .flex_1()
            .min_w_0()
            .p(u(14.0))
            .flex()
            .items_center()
            .gap(u(12.0))
            .rounded(u(crate::R_LG))
            .border_1()
            .border_color(crate::rgb(CLR_RULE))
            .bg(crate::surface_sheen())
            .shadow(crate::shadow_card())
            .hover(|d| {
                d.bg(crate::rgb(CLR_HOVER))
                    .border_color(crate::rgb(CLR_LINE))
                    .shadow(crate::shadow_card_hover())
            })
            .child(icon)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(u(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(u(6.0))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(u(14.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(crate::rgb(CLR_TEXT))
                                    .child(ext.name),
                            )
                            .when_some(rating_tag, |d, (tag, color)| {
                                d.child(
                                    div()
                                        .flex_none()
                                        .px(u(5.0))
                                        .py(u(1.0))
                                        .rounded(u(crate::R_XS))
                                        .bg(crate::rgb(CLR_BG))
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(10.0))
                                        .text_color(crate::rgb(color))
                                        .child(tag),
                                )
                            }),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(crate::fonts::mono())
                            .text_size(u(11.5))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child(format!("{} · v{}", ext.langs.join(" "), ext.version)),
                    ),
            )
            .child(action)
            .into_any_element()
    }

    fn render_browse_grid_row(&mut self, row_idx: usize, cx: &mut Context<Self>) -> AnyElement {
        let start = row_idx * self.cols;
        let end = ((row_idx + 1) * self.cols).min(self.available_exts.len());
        let mut cells: Vec<AnyElement> = (start..end)
            .map(|i| self.render_available_card(i, cx))
            .collect();
        while cells.len() < self.cols {
            cells.push(div().flex_1().min_w_0().into_any_element());
        }
        div()
            .w_full()
            .flex()
            .gap(u(GRID_GAP))
            .pb(u(GRID_GAP))
            .children(cells)
            .into_any_element()
    }

    fn render_filters_modal(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.filters_open {
            return None;
        }
        let cf = self.content_filter;
        let total_avail = self.expanded_exts.len();
        let matched = self.available_exts.len();

        let rating_card = |id: &'static str,
                           title: &'static str,
                           desc: &'static str,
                           active: bool,
                           on_toggle: Box<dyn Fn(&mut ExtensionCatalog, &mut Context<ExtensionCatalog>)>| {
            div()
                .id(id)
                .flex_1()
                .min_w_0()
                .p(u(14.0))
                .rounded(u(crate::R_MD))
                .bg(crate::rgb(if active { CLR_HOVER } else { CLR_BG }))
                .cursor_pointer()
                .hover(|s| s.bg(crate::rgb(CLR_HOVER)))
                .flex()
                .flex_col()
                .gap(u(4.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .text_size(u(14.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::rgb(if active { CLR_ACCENT_FG } else { CLR_TEXT }))
                                .child(title),
                        )
                        .child(
                            div()
                                .size(u(8.0))
                                .rounded_full()
                                .bg(crate::rgb(if active { CLR_ACCENT } else { CLR_LINE })),
                        ),
                )
                .child(
                    div()
                        .text_size(u(12.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child(desc),
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    on_toggle(this, cx);
                    cx.notify();
                }))
        };

        let lang_chips: Vec<AnyElement> = self
            .lang_counts
            .iter()
            .map(|(lang, count)| {
                let active = self.lang_filters.contains(lang);
                let lang_id = lang.clone();
                let label = format!("{}  ({count})", lang.to_uppercase());
                chip(SharedString::from(format!("flt-lang-{lang}")), label, active)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.lang_filters.remove(&lang_id) {
                            this.lang_filters.insert(lang_id.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            })
            .collect();

        Some(
            div()
                .id("ext-filters-scrim")
                .occlude()
                .absolute()
                .inset_0()
                .bg(crate::rgba((CLR_BG << 8) | 0xB4))
                .flex()
                .items_center()
                .justify_center()
                .p(u(24.0))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.filters_open = false;
                    cx.notify();
                }))
                .child(
                    div()
                        .id("ext-filters-card")
                        .occlude()
                        .w(u(660.0))
                        .max_w_full()
                        .max_h(gpui::relative(0.86))
                        .p(u(22.0))
                        .rounded(u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .border_1()
                        .border_color(crate::rgb(CLR_LINE))
                        .shadow(crate::shadow_floating())
                        .flex()
                        .flex_col()
                        .gap(u(14.0))
                        .on_click(cx.listener(|_, _, _, cx| cx.stop_propagation()))
                        .child(
                            div()
                                .pb(u(12.0))
                                .border_b_1()
                                .border_color(crate::rgb(CLR_RULE))
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .gap(u(2.0))
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(10.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("EXTENSIONS"),
                                        )
                                        .child(
                                            div()
                                                .text_size(u(16.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(crate::rgb(CLR_TEXT))
                                                .child("Extension Filters"),
                                        )
                                        .child(
                                            div()
                                                .font_family(crate::fonts::mono())
                                                .text_size(u(11.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child(format!("{matched} of {total_avail} sources matched")),
                                        ),
                                )
                                .child(
                                    chip_button("ext-flt-close", "Done", true).on_click(
                                        cx.listener(|this, _, _, cx| {
                                            this.filters_open = false;
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                        .child(
                            div()
                                .id("ext-flt-scroll")
                                .flex_1()
                                .min_h_0()
                                .overflow_y_scroll()
                                .flex()
                                .flex_col()
                                .gap(u(14.0))
                                .child(
                                    div()
                                        .p(u(14.0))
                                        .rounded(u(crate::R_MD))
                                        .bg(crate::rgb(CLR_BG))
                                        .border_1()
                                        .border_color(crate::rgb(CLR_RULE))
                                        .flex()
                                        .flex_col()
                                        .gap(u(10.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .font_family(crate::fonts::mono())
                                                        .text_size(u(10.5))
                                                        .text_color(crate::rgb(CLR_MUTED))
                                                        .child("CONTENT RATING (MULTI-SELECT)"),
                                                )
                                                .child(
                                                    chip("flt-rating-all", "Select All", cf.sfw && cf.mixed && cf.nsfw)
                                                        .on_click(cx.listener(|this, _, _, cx| {
                                                            this.content_filter = ContentFilter {
                                                                sfw: true,
                                                                mixed: true,
                                                                nsfw: true,
                                                            };
                                                            cx.notify();
                                                        })),
                                                ),
                                        )
                                        .child(
                                            div()
                                                .w_full()
                                                .flex()
                                                .gap(u(10.0))
                                                .child(rating_card(
                                                    "flt-sfw",
                                                    "SFW",
                                                    "Safe-for-work sources only",
                                                    cf.sfw,
                                                    Box::new(|this, _| this.content_filter.sfw = !this.content_filter.sfw),
                                                ))
                                                .child(rating_card(
                                                    "flt-mixed",
                                                    "Mixed",
                                                    "General sources with 18+ entries",
                                                    cf.mixed,
                                                    Box::new(|this, _| this.content_filter.mixed = !this.content_filter.mixed),
                                                ))
                                                .child(rating_card(
                                                    "flt-nsfw",
                                                    "NSFW (18+)",
                                                    "Dedicated adult-only sources",
                                                    cf.nsfw,
                                                    Box::new(|this, _| this.content_filter.nsfw = !this.content_filter.nsfw),
                                                )),
                                        ),
                                )
                                .child(
                                    div()
                                        .p(u(14.0))
                                        .rounded(u(crate::R_MD))
                                        .bg(crate::rgb(CLR_BG))
                                        .border_1()
                                        .border_color(crate::rgb(CLR_RULE))
                                        .flex()
                                        .flex_col()
                                        .gap(u(10.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .font_family(crate::fonts::mono())
                                                        .text_size(u(10.5))
                                                        .text_color(crate::rgb(CLR_MUTED))
                                                        .child("LANGUAGES"),
                                                )
                                                .when(!self.lang_filters.is_empty(), |d| {
                                                    d.child(
                                                        chip("flt-lang-clear", "Clear", false).on_click(
                                                            cx.listener(|this, _, _, cx| {
                                                                this.lang_filters.clear();
                                                                cx.notify();
                                                            }),
                                                        ),
                                                    )
                                                }),
                                        )
                                        .child(if lang_chips.is_empty() {
                                            div()
                                                .text_size(u(13.0))
                                                .text_color(crate::rgb(CLR_MUTED))
                                                .child("Add a repository first to see available languages.")
                                                .into_any_element()
                                        } else {
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .gap(u(6.0))
                                                .children(lang_chips)
                                                .into_any_element()
                                        }),
                                ),
                        )
                        .with_animation("ext-flt-in", crate::modal_anim(), |d, t| {
                            d.mt(u(14.0 * (1.0 - t))).opacity(t)
                        }),
                )
                .into_any_element(),
        )
    }

    fn render_repos_tab(&mut self, cx: &mut Context<Self>) -> AnyElement {
        use crate::services::rust_sources::RUST_REPO_KEY;
        use crate::store::SourceEngineMode;

        let mut repos = self.store.read(cx).repos().to_vec();
        let prefs = self.store.read(cx).prefs().clone();
        let rust_url = prefs.rust_sources_url.trim().to_string();
        if !rust_url.is_empty() && !repos.iter().any(|r| r.key == RUST_REPO_KEY) {
            repos.insert(
                0,
                extensions::ExtRepo {
                    url: rust_url.clone(),
                    name: "Kuroha Rust Sources".into(),
                    key: RUST_REPO_KEY.into(),
                },
            );
        }
        let errors = self.registry.read(cx).index_errors.clone();
        let rust_status = self.registry.read(cx).rust_status.clone();
        let engine_mode = prefs.source_engine;

        let engine_desc = match engine_mode {
            SourceEngineMode::RustOnly => {
                "Pure-Rust + QuickJS sources only. JVM is stopped for lowest memory usage."
            }
            SourceEngineMode::JvmOnly => {
                "Android (JVM) extensions only. Rust engine is unloaded to save RAM."
            }
            SourceEngineMode::Both => {
                "Both Kuroha Rust and Android (JVM) extensions active side-by-side."
            }
        };

        let engine_card = div()
            .p(u(18.0))
            .rounded(u(crate::R_LG))
            .bg(crate::rgb(CLR_SURFACE))
            .flex()
            .flex_col()
            .gap(u(10.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(u(2.0))
                            .child(
                                div()
                                    .text_size(u(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(crate::rgb(CLR_TEXT))
                                    .child("Source Engine"),
                            )
                            .child(
                                div()
                                    .text_size(u(12.5))
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .child(engine_desc),
                            ),
                    )
                    .child({
                        let engine_ix = match engine_mode {
                            SourceEngineMode::RustOnly => 0,
                            SourceEngineMode::JvmOnly => 1,
                            SourceEngineMode::Both => 2,
                        };
                        self.engine_ctrl.pick(engine_ix);
                        self.engine_ctrl.render(
                            "ext-engine-pill",
                            cx.listener(|this, &ix, _, cx| {
                                let mode = match ix {
                                    1 => SourceEngineMode::JvmOnly,
                                    2 => SourceEngineMode::Both,
                                    _ => SourceEngineMode::RustOnly,
                                };
                                this.engine_ctrl.pick(ix);
                                this.store.update(cx, |s, cx| {
                                    s.mutate_prefs(cx, |p| p.source_engine = mode);
                                });
                                this.registry
                                    .update(cx, |r, cx| r.apply_engine_mode(mode, cx));
                                cx.notify();
                            }),
                        )
                    }),
            );

        let mut repo_rows: Vec<AnyElement> = repos
            .into_iter()
            .map(|repo| {
                let repo_url = repo.url.clone();
                let is_rust = repo.key == RUST_REPO_KEY;
                let err_msg = errors
                    .iter()
                    .find(|e| e.starts_with(&format!("{}: ", repo.name)))
                    .cloned();
                let key_prefix = &repo.key[..repo.key.len().min(16)];
                let subline = if is_rust {
                    if rust_status.is_empty() {
                        "Kuroha Rust · Ed25519 verified".to_string()
                    } else {
                        format!("Kuroha Rust · Ed25519 verified · {rust_status}")
                    }
                } else {
                    format!("Android (JVM) · signed by {key_prefix}…")
                };

                div()
                    .p(u(16.0))
                    .rounded(u(crate::R_LG))
                    .bg(crate::rgb(CLR_SURFACE))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(3.0))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_size(u(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(crate::rgb(CLR_TEXT))
                                            .child(repo.name),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(11.5))
                                            .text_color(crate::rgb(CLR_MUTED))
                                            .child(repo.url.trim_end_matches("/index.json").to_string()),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(11.5))
                                    .text_color(crate::rgb(CLR_FAINT))
                                    .child(subline),
                            )
                            .children(err_msg.map(|msg| {
                                div()
                                    .text_size(u(12.5))
                                    .text_color(crate::rgb(crate::DANGER))
                                    .child(msg)
                            })),
                    )
                    .child(
                        chip_button(SharedString::from(format!("rm-repo-{repo_url}")), "Remove", false)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let target = repo_url.clone();
                                this.store.update(cx, |s, cx| {
                                    s.unregister_repo(&target, cx);
                                    if is_rust {
                                        s.mutate_prefs(cx, |p| p.rust_sources_url.clear());
                                    }
                                });
                                if is_rust {
                                    this.registry
                                        .update(cx, |r, cx| r.refresh_rust_catalog(cx));
                                } else {
                                    this.reload_repos(cx);
                                }
                            })),
                    )
                    .into_any_element()
            })
            .collect();

        for (i, nurl) in self.novel_repos.clone().into_iter().enumerate() {
            let rm_url = nurl.clone();
            let host = nurl
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .split('/')
                .next()
                .unwrap_or("LNReader Repo")
                .to_string();
            repo_rows.push(
                div()
                    .p(u(16.0))
                    .rounded(u(crate::R_LG))
                    .bg(crate::rgb(CLR_SURFACE))
                    .flex()
                    .items_center()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(u(3.0))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap_3()
                                    .child(
                                        div()
                                            .text_size(u(15.0))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(crate::rgb(CLR_TEXT))
                                            .child(format!("LNReader Plugins ({host})")),
                                    )
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .font_family(crate::fonts::mono())
                                            .text_size(u(11.5))
                                            .text_color(crate::rgb(CLR_MUTED))
                                            .child(nurl),
                                    ),
                            )
                            .child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(11.5))
                                    .text_color(crate::rgb(CLR_FAINT))
                                    .child("LNReader v3 · Novel Plugins (QuickJS)"),
                            ),
                    )
                    .child(
                        chip_button(SharedString::from(format!("rm-nrepo-{i}")), "Remove", false)
                            .on_click(cx.listener(move |_, _, _, cx| {
                                let target = rm_url.clone();
                                cx.spawn(async move |weak, cx| {
                                    let _ = cx
                                        .background_executor()
                                        .spawn(async move { novel_addon::remove_repo_url(&target) })
                                        .await;
                                    let _ = weak.update(cx, |this, cx| {
                                        this.refresh_novel_catalog(cx);
                                    });
                                })
                                .detach();
                            })),
                    )
                    .into_any_element(),
            );
        }

        div()
            .id("repos-scroll")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(u(16.0))
            .pb(u(24.0))
            .child(engine_card)
            .child(
                div()
                    .p(u(18.0))
                    .rounded(u(crate::R_LG))
                    .bg(crate::rgb(CLR_SURFACE))
                    .flex()
                    .flex_col()
                    .gap(u(10.0))
                    .child(
                        div()
                            .text_size(u(15.0))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(crate::rgb(CLR_TEXT))
                            .child("Add Extension Repository"),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(div().flex_1().child(self.repo_input.clone()))
                            .child(if self.adding_repo {
                                chip_button("add-repo", "Adding…", false).opacity(0.6)
                            } else {
                                chip_button("add-repo", "Add repo", true)
                                    .on_click(cx.listener(|this, _, _, cx| this.submit_repo(cx)))
                            }),
                    )
                    .child(
                        div()
                            .text_size(u(12.5))
                            .text_color(crate::rgb(if self.repo_err.is_some() {
                                crate::DANGER
                            } else {
                                CLR_MUTED
                            }))
                            .child(self.repo_err.clone().unwrap_or_else(|| {
                                "Supports Kuroha Rust catalogs (index.json), Mihon/Keiyoushi repos (index.min.json), and LNReader v3 novel repos (plugins.min.json).".into()
                            })),
                    ),
            )
            .child(div().flex().flex_col().gap(u(8.0)).children(repo_rows))
            .into_any_element()
    }

    fn sync_index_cache(&mut self, cx: &App) {
        let index_opt = self.registry.read(cx).index.clone();
        let next_sig = index_opt
            .as_ref()
            .map(|idx| (Arc::as_ptr(idx) as usize, idx.len()));
        if self.index_sig == next_sig {
            return;
        }

        self.index_sig = next_sig;
        self.revision += 1;

        if let Some(index) = index_opt.as_deref() {
            self.index_total = index.len();
            self.expanded_exts = index.iter().flat_map(ExtBundle::rows).collect();
            self.known_pkgs = index.iter().map(|e| e.pkg.clone()).collect();

            let mut counts: HashMap<&str, usize> = HashMap::new();
            for lang in self
                .expanded_exts
                .iter()
                .flat_map(|e| e.langs.iter())
                .filter(|l| *l != "all")
            {
                *counts.entry(lang.as_str()).or_default() += 1;
            }
            let mut ranked: Vec<(&str, usize)> = counts.into_iter().collect();
            ranked.sort_by_key(|(l, n)| (std::cmp::Reverse(*n), *l));
            self.lang_counts = ranked
                .into_iter()
                .map(|(l, n)| (l.to_string(), n))
                .collect();
        } else {
            self.index_total = 0;
            self.expanded_exts.clear();
            self.known_pkgs.clear();
            self.lang_counts.clear();
        }
    }

    fn rebuild_filtered_lists(&mut self, query: String, cx: &App) {
        let lang_vec: Vec<String> = self.lang_filters.iter().cloned().collect();
        let sig = (self.revision, query, lang_vec, self.content_filter);
        if self.built_sig.as_ref() == Some(&sig) {
            return;
        }

        let reg = self.registry.read(cx);
        let store = self.store.read(cx);

        let is_active = |e: &ExtBundle| {
            reg.installed.contains(&e.pkg)
                && e.site.as_ref().is_none_or(|site| {
                    store
                        .sites(&e.pkg)
                        .is_none_or(|enabled| enabled.contains(site))
                })
        };

        let query_str = &sig.1;
        let matches_query = |e: &ExtBundle| {
            query_str.is_empty() || e.name.to_lowercase().contains(query_str)
        };
        let matches_langs = |e: &ExtBundle| {
            self.lang_filters.is_empty()
                || e.langs
                    .iter()
                    .any(|x| x == "all" || self.lang_filters.contains(x))
        };

        self.installed_exts.clear();
        self.available_exts.clear();

        for ext in &self.expanded_exts {
            if is_active(ext) {
                if matches_query(ext) {
                    self.installed_exts.push(ext.clone());
                }
            } else if matches_query(ext)
                && matches_langs(ext)
                && self.content_filter.matches(ext)
            {
                self.available_exts.push(ext.clone());
            }
        }

        let mut orphans: Vec<&String> = reg
            .installed
            .iter()
            .filter(|pkg| !self.known_pkgs.contains(*pkg))
            .collect();
        orphans.sort();
        for pkg in orphans {
            let name = reg
                .sources
                .iter()
                .find(|s| &s.pkg == pkg)
                .map_or_else(
                    || pkg.rsplit('.').next().unwrap_or(pkg).to_string(),
                    |s| s.name.clone(),
                );
            if query_str.is_empty() || name.to_lowercase().contains(query_str) {
                let langs = reg.languages(pkg);
                let ver = reg.versions.get(pkg).map_or("", |v| v.as_str());
                self.installed_exts
                    .push(ExtBundle::orphan(pkg, &name, ver, langs));
            }
        }

        self.built_sig = Some(sig);
    }

    fn render_active_filter_bar(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if self.active_filter_count() == 0 {
            return None;
        }

        let mut tags: Vec<AnyElement> = Vec::new();
        let cf = self.content_filter;
        if !cf.is_default() {
            let mut active_ratings = Vec::new();
            if cf.sfw {
                active_ratings.push("SFW");
            }
            if cf.mixed {
                active_ratings.push("Mixed");
            }
            if cf.nsfw {
                active_ratings.push("NSFW");
            }
            let label = if active_ratings.is_empty() {
                "Rating: None".to_string()
            } else {
                format!("Rating: {}", active_ratings.join(" + "))
            };
            tags.push(
                chip("active-rating-tag", label, true)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filters_open = true;
                        cx.notify();
                    }))
                    .into_any_element(),
            );
        }

        for lang in &self.lang_filters {
            let lang_rm = lang.clone();
            tags.push(
                chip(
                    SharedString::from(format!("active-lang-{lang}")),
                    format!("{lang} ×"),
                    true,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lang_filters.remove(&lang_rm);
                    cx.notify();
                }))
                .into_any_element(),
            );
        }

        Some(
            div()
                .mb(u(12.0))
                .px(u(12.0))
                .py(u(8.0))
                .rounded(u(crate::R_LG))
                .bg(crate::rgb(CLR_SURFACE))
                .flex()
                .items_center()
                .gap(u(8.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(u(6.0))
                        .children(tags),
                )
                .child(
                    chip("bar-edit-filters", "Edit filters", false).on_click(cx.listener(
                        |this, _, _, cx| {
                            this.filters_open = true;
                            cx.notify();
                        },
                    )),
                )
                .into_any_element(),
        )
    }
}

pub(crate) fn chip(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    active: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(u(28.0))
        .px(u(11.0))
        .rounded(u(crate::R_MD))
        .flex()
        .items_center()
        .flex_none()
        .text_size(u(12.5))
        .cursor_pointer()
        .when(active, |d| {
            d.bg(crate::rgb(CLR_HOVER))
                .text_color(crate::rgb(CLR_ACCENT_FG))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!active, |d| {
            d.text_color(crate::rgb(CLR_MUTED))
                .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
        })
        .child(label.into())
}

pub fn chip_button(
    id: impl Into<gpui::ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .h(u(32.0))
        .px(u(14.0))
        .flex_none()
        .rounded(u(crate::R_MD))
        .flex()
        .items_center()
        .text_size(u(13.0))
        .cursor_pointer()
        .when(primary, |d| {
            d.bg(crate::rgb(CLR_ACCENT))
                .text_color(crate::rgb(ON_ACCENT))
                .font_weight(FontWeight::SEMIBOLD)
        })
        .when(!primary, |d| {
            d.bg(crate::rgb(CLR_HOVER))
                .text_color(crate::rgb(CLR_TEXT))
                .hover(|s| s.bg(crate::rgb(CLR_LINE)))
        })
        .child(label.into())
}

fn ext_key(e: &ExtBundle) -> String {
    format!("{}-{}", e.pkg, e.site.as_deref().unwrap_or(""))
}

impl Render for ExtensionCatalog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.last_zoom != crate::ui_scale() {
            self.last_zoom = crate::ui_scale();
            self.browse_list.remeasure();
            self.installed_list.remeasure();
        }

        let query = self.search.read(cx).text.trim().to_lowercase();
        self.sync_index_cache(cx);
        self.rebuild_filtered_lists(query.clone(), cx);

        // Filter LNReader novel plugins by search query
        let installed_novel_ids: HashSet<&str> = self
            .novel_installed
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        self.novel_filtered_installed = self
            .novel_installed
            .iter()
            .filter(|p| {
                query.is_empty()
                    || p.name.to_lowercase().contains(&query)
                    || p.lang.to_lowercase().contains(&query)
                    || p.id.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();
        self.novel_filtered_available = self
            .novel_available
            .iter()
            .filter(|p| !installed_novel_ids.contains(p.id.as_str()))
            .filter(|p| {
                query.is_empty()
                    || p.name.to_lowercase().contains(&query)
                    || p.lang.to_lowercase().contains(&query)
                    || p.id.to_lowercase().contains(&query)
            })
            .cloned()
            .collect();

        let pane_w = (crate::main_pane_width(window) / crate::ui_scale()
            - 2.0 * crate::PAGE_PAD
            - RAIL_W
            - RAIL_GAP)
            .max(CARD_MIN_W);
        self.cols = ((pane_w + GRID_GAP) / (CARD_MIN_W + GRID_GAP))
            .floor()
            .clamp(1.0, 4.0) as usize;

        let browse_rows = self.available_exts.len().div_ceil(self.cols);
        if browse_rows != self.browse_list.item_count() {
            self.browse_list.reset(browse_rows);
        }
        if self.installed_exts.len() != self.installed_list.item_count() {
            self.installed_list.reset(self.installed_exts.len());
        }
        let novel_browse_rows = self.novel_filtered_available.len().div_ceil(self.cols);
        if novel_browse_rows != self.novel_browse_list.item_count() {
            self.novel_browse_list.reset(novel_browse_rows);
        }
        if self.novel_filtered_installed.len() != self.novel_installed_list.item_count() {
            self.novel_installed_list
                .reset(self.novel_filtered_installed.len());
        }

        let repo_count = self.store.read(cx).repos().len();
        let total_repo_count = repo_count + self.novel_repos.len();
        let subtitle = if self.media_novels {
            format!(
                "{} novel plugins installed · {} available across {} novel repos",
                self.novel_installed.len(),
                self.novel_available.len(),
                self.novel_repos.len()
            )
        } else {
            match repo_count {
                0 => format!("{} installed · 0 repositories", self.installed_exts.len()),
                1 => format!(
                    "{} installed · {} in 1 repository",
                    self.installed_exts.len(),
                    self.index_total
                ),
                n => format!(
                    "{} installed · {} across {n} repositories",
                    self.installed_exts.len(),
                    self.index_total
                ),
            }
        };

        let filter_count = self.active_filter_count();
        let installed_badge = if self.media_novels {
            self.novel_filtered_installed.len()
        } else {
            self.installed_exts.len()
        };
        let browse_badge = if self.media_novels {
            self.novel_filtered_available.len()
        } else {
            self.available_exts.len()
        };
        let rail_items: [(ExtTab, &'static str, &'static str, Option<usize>); 3] = [
            (ExtTab::Installed, "icons/package-check.svg", "Installed", Some(installed_badge)),
            (ExtTab::Browse, "icons/compass.svg", "Browse", Some(browse_badge)),
            (ExtTab::Repos, "icons/server.svg", "Repositories", Some(total_repo_count)),
        ];

        let nav_rail = div()
            .w(u(RAIL_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap(u(4.0))
            .children(rail_items.into_iter().map(|(tab, icon, label, badge)| {
                let active = self.active_tab == tab;
                div()
                    .id(SharedString::from(format!("ext-tab-{label}")))
                    .relative()
                    .h(u(40.0))
                    .px(u(12.0))
                    .rounded(u(crate::R_MD))
                    .flex()
                    .items_center()
                    .gap(u(11.0))
                    .cursor_pointer()
                    .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED }))
                    .when(active, |d| {
                        d.bg(crate::rgb(CLR_HOVER))
                            .font_weight(FontWeight::MEDIUM)
                            .child(
                                div()
                                    .absolute()
                                    .left_0()
                                    .top(u(8.0))
                                    .bottom(u(8.0))
                                    .w(u(2.5))
                                    .rounded_r(u(1.0))
                                    .bg(crate::rgb(CLR_ACCENT)),
                            )
                    })
                    .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                    .child(
                        gpui::svg()
                            .path(icon)
                            .flex_none()
                            .size(u(17.0))
                            .text_color(crate::rgb(if active { CLR_TEXT } else { CLR_MUTED })),
                    )
                    .child(div().flex_1().text_size(u(14.5)).child(label))
                    .when_some(badge, |d, n| {
                        d.child(
                            div()
                                .font_family(crate::fonts::mono())
                                .text_size(u(11.5))
                                .text_color(crate::rgb(if active { CLR_ACCENT_FG } else { CLR_FAINT }))
                                .child(format!("{n}")),
                        )
                    })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.active_tab = tab;
                        cx.notify();
                    }))
            }))
            .when(filter_count > 0, |d| {
                d.child(
                    div()
                        .mt(u(10.0))
                        .pt(u(10.0))
                        .border_t_1()
                        .border_color(crate::rgb(CLR_RULE))
                        .child(
                            div()
                                .id("rail-clear-filters")
                                .h(u(34.0))
                                .px(u(12.0))
                                .rounded(u(crate::R_MD))
                                .flex()
                                .items_center()
                                .justify_between()
                                .cursor_pointer()
                                .text_size(u(13.0))
                                .text_color(crate::rgb(CLR_MUTED))
                                .hover(|s| s.bg(crate::rgb(CLR_HOVER)).text_color(crate::rgb(CLR_TEXT)))
                                .child("Reset filters")
                                .child(
                                    div()
                                        .font_family(crate::fonts::mono())
                                        .text_size(u(11.0))
                                        .text_color(crate::rgb(CLR_ACCENT_FG))
                                        .child(format!("{filter_count}")),
                                )
                                .on_click(cx.listener(|this, _, _, cx| this.reset_filters(cx))),
                        ),
                )
            });

        let entity = cx.entity();
        self.media_ctrl.pick(usize::from(self.media_novels));
        let media_bar = div()
            .w_full()
            .pb(u(12.0))
            .flex()
            .items_center()
            .justify_between()
            .gap(u(12.0))
            .child(self.media_ctrl.render(
                "ext-media-pill",
                cx.listener(|this, &ix, _, cx| {
                    this.media_novels = ix == 1;
                    this.media_ctrl.pick(ix);
                    if this.media_novels && this.novel_available.is_empty() && !this.novel_loading {
                        this.refresh_novel_catalog(cx);
                    }
                    cx.notify();
                }),
            ))
            .when(self.media_novels, |d| {
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(u(8.0))
                        .when(!self.novel_status.is_empty(), |row| {
                            row.child(
                                div()
                                    .font_family(crate::fonts::mono())
                                    .text_size(u(11.5))
                                    .text_color(crate::rgb(CLR_ACCENT_FG))
                                    .child(self.novel_status.clone()),
                            )
                        })
                        .when(novel_addon::is_installed(), |row| {
                            row.child(
                                chip_button(
                                    "novel-ext-refresh",
                                    if self.novel_loading { "Refreshing…" } else { "Refresh" },
                                    false,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.refresh_novel_catalog(cx);
                                })),
                            )
                        }),
                )
            });

        let novel_engine_missing_card = |cx: &mut Context<Self>, installing: bool| {
            div()
                .p(u(28.0))
                .rounded(u(crate::R_LG))
                .bg(crate::rgb(CLR_SURFACE))
                .flex()
                .flex_col()
                .items_start()
                .gap(u(12.0))
                .child(
                    div()
                        .text_size(u(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(crate::rgb(CLR_TEXT))
                        .child("Novel Engine Not Installed"),
                )
                .child(
                    div()
                        .text_size(u(13.0))
                        .text_color(crate::rgb(CLR_MUTED))
                        .child("Install the lightweight Rust + QuickJS Novel Engine once to run LNReader v3 web novel plugins and read local EPUBs."),
                )
                .child(if installing {
                    chip_button("ext-install-novel-eng", "Installing…", false).opacity(0.6)
                } else {
                    chip_button("ext-install-novel-eng", "Install Novel Engine", true)
                        .on_click(cx.listener(|this, _, _, cx| this.install_novel_engine(cx)))
                })
                .into_any_element()
        };

        let main_pane: AnyElement = match self.active_tab {
            ExtTab::Installed => {
                let body: AnyElement = if self.media_novels {
                    if !novel_addon::is_installed() {
                        novel_engine_missing_card(cx, self.novel_engine_installing)
                    } else if self.novel_filtered_installed.is_empty() {
                        div()
                            .flex_1()
                            .p(u(32.0))
                            .rounded(u(crate::R_LG))
                            .bg(crate::rgb(CLR_SURFACE))
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(u(12.0))
                            .child(
                                div()
                                    .text_size(u(15.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(crate::rgb(CLR_TEXT))
                                    .child("No novel extensions installed"),
                            )
                            .child(
                                div()
                                    .text_size(u(13.0))
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .child("Add an LNReader v3 repository in Repositories, then install novel plugins from Browse."),
                            )
                            .child(
                                chip_button("empty-novel-go-browse", "Browse novel plugins", true)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.active_tab = ExtTab::Browse;
                                        cx.notify();
                                    })),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(
                                list(self.novel_installed_list.clone(), move |ix, _, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.render_novel_installed_row(ix, cx)
                                    })
                                })
                                .size_full(),
                            )
                            .into_any_element()
                    }
                } else if self.installed_exts.is_empty() {
                    div()
                        .flex_1()
                        .p(u(32.0))
                        .rounded(u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(u(12.0))
                        .child(
                            div()
                                .text_size(u(15.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(crate::rgb(CLR_TEXT))
                                .child("No extensions installed"),
                        )
                        .child(
                            div()
                                .text_size(u(13.0))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child("Install sources from the Browse catalog or add a repository first."),
                        )
                        .child(
                            chip_button("empty-go-browse", "Browse catalog", true).on_click(
                                cx.listener(|this, _, _, cx| {
                                    this.active_tab = ExtTab::Browse;
                                    cx.notify();
                                }),
                            ),
                        )
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(
                            list(self.installed_list.clone(), move |ix, _, cx| {
                                entity.update(cx, |this, cx| this.render_installed_row(ix, cx))
                            })
                            .size_full(),
                        )
                        .into_any_element()
                };

                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(media_bar)
                    .child(body)
                    .into_any_element()
            }
            ExtTab::Browse => {
                let active_bar = if self.media_novels {
                    None
                } else {
                    self.render_active_filter_bar(cx)
                };
                let body: AnyElement = if self.media_novels {
                    if !novel_addon::is_installed() {
                        novel_engine_missing_card(cx, self.novel_engine_installing)
                    } else if self.novel_loading && self.novel_available.is_empty() {
                        div()
                            .p(u(28.0))
                            .rounded(u(crate::R_LG))
                            .bg(crate::rgb(CLR_SURFACE))
                            .text_size(u(14.0))
                            .text_color(crate::rgb(CLR_MUTED))
                            .child("Loading LNReader novel plugins…")
                            .into_any_element()
                    } else if self.novel_filtered_available.is_empty() {
                        let empty_msg = if self.novel_repos.is_empty() {
                            "Paste an LNReader v3 repository URL (plugins.min.json) in the Repositories tab to browse novel extensions."
                        } else {
                            "No novel extensions match your search."
                        };
                        div()
                            .p(u(28.0))
                            .rounded(u(crate::R_LG))
                            .bg(crate::rgb(CLR_SURFACE))
                            .flex()
                            .flex_col()
                            .items_start()
                            .gap(u(12.0))
                            .child(
                                div()
                                    .text_size(u(14.0))
                                    .text_color(crate::rgb(CLR_MUTED))
                                    .child(empty_msg),
                            )
                            .when(self.novel_repos.is_empty(), |d| {
                                d.child(
                                    chip_button("empty-novel-go-repos", "Open Repositories", true)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.active_tab = ExtTab::Repos;
                                            cx.notify();
                                        })),
                                )
                            })
                            .into_any_element()
                    } else {
                        div()
                            .flex_1()
                            .min_h_0()
                            .child(
                                list(self.novel_browse_list.clone(), move |ix, _, cx| {
                                    entity.update(cx, |this, cx| {
                                        this.render_novel_browse_grid_row(ix, cx)
                                    })
                                })
                                .size_full(),
                            )
                            .into_any_element()
                    }
                } else if self.available_exts.is_empty() {
                    let empty_msg = if repo_count == 0 {
                        "Add a repository in the Repositories tab to browse extensions."
                    } else {
                        "No extensions match your current search and filters."
                    };
                    div()
                        .p(u(28.0))
                        .rounded(u(crate::R_LG))
                        .bg(crate::rgb(CLR_SURFACE))
                        .flex()
                        .flex_col()
                        .items_start()
                        .gap(u(12.0))
                        .child(
                            div()
                                .text_size(u(14.0))
                                .text_color(crate::rgb(CLR_MUTED))
                                .child(empty_msg),
                        )
                        .when(repo_count == 0, |d| {
                            d.child(
                                chip_button("empty-go-repos", "Open Repositories", true).on_click(
                                    cx.listener(|this, _, _, cx| {
                                        this.active_tab = ExtTab::Repos;
                                        cx.notify();
                                    }),
                                ),
                            )
                        })
                        .when(repo_count > 0 && filter_count > 0, |d| {
                            d.child(
                                chip_button("empty-reset-flt", "Reset filters", true)
                                    .on_click(cx.listener(|this, _, _, cx| this.reset_filters(cx))),
                            )
                        })
                        .into_any_element()
                } else {
                    div()
                        .flex_1()
                        .min_h_0()
                        .child(
                            list(self.browse_list.clone(), move |ix, _, cx| {
                                entity.update(cx, |this, cx| this.render_browse_grid_row(ix, cx))
                            })
                            .size_full(),
                        )
                        .into_any_element()
                };

                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(media_bar)
                    .children(active_bar)
                    .child(body)
                    .into_any_element()
            }
            ExtTab::Repos => self.render_repos_tab(cx),
        };

        let filter_label = if filter_count > 0 {
            format!("Filters · {filter_count}")
        } else {
            "Filters".to_string()
        };
        let trailing = if matches!(self.active_tab, ExtTab::Browse | ExtTab::Installed) {
            vec![
                div().w(u(280.0)).child(self.search.clone()).into_any_element(),
                chip_button("ext-open-filters", filter_label, filter_count > 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.filters_open = true;
                        cx.notify();
                    }))
                    .into_any_element(),
            ]
        } else {
            Vec::new()
        };

        let filters_modal = self.render_filters_modal(cx);
        div()
            .relative()
            .size_full()
            .child(
                crate::screen_frame("extensions")
                    .relative()
                    .child(crate::screen_banner("Extensions", subtitle, trailing))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .gap(u(RAIL_GAP))
                            .child(nav_rail)
                            .child(div().flex_1().min_w_0().min_h_0().flex().flex_col().child(main_pane)),
                    )
                    .children(self.settings_sheet.as_ref().map(|(view, _)| view.clone())),
            )
            .children(filters_modal)
    }
}
