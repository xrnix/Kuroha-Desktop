//! Installed extension bundle loader and hybrid source catalog index (Kuroha Rust + Android JVM).

use crate::extensions::{self, ExtBundle, ExtRepo};
use crate::host::JvmBridge;
use crate::services::rust_sources::{
    BrandGroup, is_rust_pkg, rust_pkg_id, rust_source_id, strip_rust_pkg,
};
use crate::store::{LibraryStore, SourceEngineMode};
use crate::{SourceHandle, call};
use gpui::{AsyncApp, Context, Entity, SharedString, WeakEntity};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone)]
pub struct CatalogSource {
    pub id: String,
    pub name: String,
    pub lang: String,
    pub pkg: String,
    pub supports_latest: bool,
    pub base_url: String,
}

#[derive(Clone, Debug, Default)]
pub struct SourceHealth {
    pub successes: u32,
    pub failures: u32,
    pub last_latency_ms: Option<u64>,
    pub last_ok: Option<bool>,
}

pub struct ExtensionRegistry {
    host: Arc<JvmBridge>,
    store: Entity<LibraryStore>,
    data_dir: PathBuf,
    pub sources: Vec<CatalogSource>,
    pub installed: HashSet<String>,
    pub versions: HashMap<String, String>,
    pub ready: bool,
    pub busy: HashSet<String>,
    pub errors: HashMap<String, String>,
    pub health: HashMap<String, SourceHealth>,
    pub index: Option<Arc<Vec<ExtBundle>>>,
    jvm_index: Vec<ExtBundle>,
    rust_brands: Vec<BrandGroup>,
    pub rust_count: usize,
    pub rust_status: SharedString,
    pub status: SharedString,
    pub index_errors: Vec<String>,
}

impl ExtensionRegistry {
    pub fn new(
        host: Arc<JvmBridge>,
        data_dir: PathBuf,
        store: Entity<LibraryStore>,
        cx: &mut Context<Self>,
    ) -> Self {
        let mode = store.read(cx).prefs().source_engine;
        let has_url = !store.read(cx).prefs().rust_sources_url.trim().is_empty();
        let instance = Self {
            host,
            store,
            data_dir,
            sources: Vec::new(),
            installed: HashSet::new(),
            versions: HashMap::new(),
            ready: !mode.uses_jvm(),
            busy: HashSet::new(),
            errors: HashMap::new(),
            health: HashMap::new(),
            index: None,
            jvm_index: Vec::new(),
            rust_brands: Vec::new(),
            rust_count: 0,
            rust_status: if !mode.uses_rust() {
                SharedString::default()
            } else if has_url {
                "Loading Kuroha Rust catalog…".into()
            } else {
                "No activation link set. Paste a signed catalog URL to enable.".into()
            },
            status: if mode.uses_jvm() {
                "Starting extension engine…".into()
            } else {
                SharedString::default()
            },
            index_errors: Vec::new(),
        };
        if mode.uses_rust() && has_url {
            Self::bootstrap_rust_sources(cx, false);
        }
        if mode.uses_jvm() {
            Self::bootstrap_bundles(cx);
        }
        instance
    }

    pub fn host(&self) -> &Arc<JvmBridge> {
        &self.host
    }

    pub fn record_probe(&mut self, source_id: &str, ok: bool, latency_ms: u64, cx: &mut Context<Self>) {
        let entry = self.health.entry(source_id.to_string()).or_default();
        if ok {
            entry.successes = entry.successes.saturating_add(1);
        } else {
            entry.failures = entry.failures.saturating_add(1);
        }
        entry.last_latency_ms = Some(latency_ms);
        entry.last_ok = Some(ok);
        cx.notify();
    }

    pub fn health_summary(&self, source_id: &str) -> Option<(bool, String)> {
        let h = self.health.get(source_id)?;
        let ok = h.last_ok.unwrap_or(h.failures == 0);
        let lat = h.last_latency_ms.map(|ms| format!("{ms}ms")).unwrap_or_default();
        let label = if ok {
            if lat.is_empty() { "OK".into() } else { format!("OK · {lat}") }
        } else {
            format!("Err ({})", h.failures)
        };
        Some((ok, label))
    }

    pub fn apply_engine_mode(&mut self, mode: SourceEngineMode, cx: &mut Context<Self>) {
        if let Err(err) = self.host.set_mode(mode) {
            self.status = err.into();
        } else {
            self.status = SharedString::default();
        }

        if !mode.uses_jvm() {
            self.sources.retain(|s| is_rust_pkg(&s.pkg));
            self.installed.retain(|p| is_rust_pkg(p));
            self.versions.retain(|p, _| is_rust_pkg(p));
            self.errors.retain(|p, _| is_rust_pkg(p));
            self.ready = true;
        }
        if !mode.uses_rust() {
            self.sources.retain(|s| !is_rust_pkg(&s.pkg));
            self.installed.retain(|p| !is_rust_pkg(p));
            self.versions.retain(|p, _| !is_rust_pkg(p));
            self.rust_brands.clear();
            self.rust_brands.shrink_to_fit();
            self.rust_count = 0;
            self.rust_status = SharedString::default();
        }

        self.rebuild_combined_index(mode);

        if mode.uses_rust() {
            let has_url = !self.store.read(cx).prefs().rust_sources_url.trim().is_empty();
            if !has_url {
                self.rust_brands.clear();
                self.rust_count = 0;
                if let Some(engine) = self.host.rust_engine() {
                    engine.clear();
                }
                self.rust_status =
                    "No activation link set. Paste a signed catalog URL to enable.".into();
            } else if self.rust_brands.is_empty() {
                Self::bootstrap_rust_sources(cx, false);
            } else {
                self.sync_enabled_rust_sources(cx);
            }
        }
        if mode.uses_jvm() {
            let has_jvm = self.sources.iter().any(|s| !is_rust_pkg(&s.pkg));
            if !has_jvm {
                self.ready = false;
                Self::bootstrap_bundles(cx);
            } else {
                self.remap_library_sources(cx);
            }
        }
        cx.notify();
    }

    pub fn refresh_rust_catalog(&mut self, cx: &mut Context<Self>) {
        let has_url = !self.store.read(cx).prefs().rust_sources_url.trim().is_empty();
        if !has_url {
            self.rust_brands.clear();
            self.rust_count = 0;
            if let Some(engine) = self.host.rust_engine() {
                engine.clear();
            }
            self.sources.retain(|s| !is_rust_pkg(&s.pkg));
            self.installed.retain(|p| !is_rust_pkg(p));
            self.versions.retain(|p, _| !is_rust_pkg(p));
            self.rust_status =
                "No activation link set. Paste a signed catalog URL to enable.".into();
            let mode = self.store.read(cx).prefs().source_engine;
            self.rebuild_combined_index(mode);
            cx.notify();
            return;
        }
        Self::bootstrap_rust_sources(cx, true);
    }

    fn bootstrap_rust_sources(cx: &mut Context<Self>, force_network: bool) {
        cx.spawn(async move |weak, cx| {
            let (host_ref, url) = weak
                .read_with(cx, |reg, cx| {
                    let target = reg.store.read(cx).prefs().rust_sources_url.trim().to_string();
                    (reg.host.clone(), target)
                })
                .ok()?;

            if url.is_empty() {
                return Some(());
            }

            let mut cache_loaded = false;
            if !force_network {
                if let Some(engine) = host_ref.rust_engine() {
                    let cached = cx
                        .background_executor()
                        .spawn(async move {
                            let fresh = engine.is_cache_fresh(std::time::Duration::from_secs(6 * 3600));
                            engine.load_from_cache().map(|brands| (brands, fresh))
                        })
                        .await;
                    if let Ok((brands, fresh)) = cached {
                        cache_loaded = true;
                        let _ = weak.update(cx, |reg, cx| {
                            reg.apply_rust_brands(brands, cx);
                        });
                        if fresh {
                            return Some(());
                        }
                    }
                }
            } else {
                let _ = weak.update(cx, |reg, cx| {
                    reg.rust_status = "Verifying & loading catalog…".into();
                    cx.notify();
                });
            }

            let Some(engine) = host_ref.rust_engine() else {
                return Some(());
            };
            let fetched = cx
                .background_executor()
                .spawn(async move {
                    if force_network || !cache_loaded {
                        engine.fetch_and_load(&url).map(Some)
                    } else {
                        engine.fetch_and_load_if_changed(&url)
                    }
                })
                .await;

            let _ = weak.update(cx, |reg, cx| match fetched {
                Ok(Some(brands)) => {
                    reg.apply_rust_brands(brands, cx);
                }
                Ok(None) => {}
                Err(err) => {
                    if reg.rust_brands.is_empty() {
                        reg.rust_status = format!("Catalog error: {err}").into();
                    }
                    cx.notify();
                }
            });
            Some(())
        })
        .detach();
    }

    fn apply_rust_brands(&mut self, brands: Vec<BrandGroup>, cx: &mut Context<Self>) {
        self.rust_count = brands.len();
        self.rust_brands = brands;
        self.rust_status = format!("{} verified sources (brand-grouped)", self.rust_count).into();
        let mode = self.store.read(cx).prefs().source_engine;
        if mode.uses_rust() {
            self.sync_enabled_rust_sources(cx);
            self.rebuild_combined_index(mode);
        }
        cx.notify();
    }

    fn catalog_entries(&self) -> Vec<crate::data::gdrive_sync::SourceCatalogEntry> {
        let mut out = Vec::with_capacity(self.rust_brands.len() + self.sources.len());
        for brand in &self.rust_brands {
            let pkg = rust_pkg_id(&brand.brand_id);
            let base_url = brand.domains.first().cloned().unwrap_or_default();
            for lang in &brand.langs {
                out.push(crate::data::gdrive_sync::SourceCatalogEntry {
                    id: rust_source_id(&brand.brand_id, lang),
                    name: brand.name.clone(),
                    lang: lang.clone(),
                    pkg: pkg.clone(),
                    base_url: base_url.clone(),
                });
            }
        }
        for s in &self.sources {
            if !is_rust_pkg(&s.pkg) {
                out.push(crate::data::gdrive_sync::SourceCatalogEntry {
                    id: s.id.clone(),
                    name: s.name.clone(),
                    lang: s.lang.clone(),
                    pkg: s.pkg.clone(),
                    base_url: s.base_url.clone(),
                });
            }
        }
        out
    }

    pub fn refresh_enabled_rust_sources_if_changed(&mut self, cx: &mut Context<Self>) {
        if self.rust_brands.is_empty() {
            return;
        }
        let enabled: HashSet<String> = self
            .store
            .read(cx)
            .prefs()
            .enabled_rust_sources
            .iter()
            .cloned()
            .collect();
        let needs_update = self.rust_brands.iter().any(|brand| {
            let is_enabled = enabled.contains(&brand.brand_id)
                || brand.variants.iter().any(|v| enabled.contains(&v.id));
            let pkg = rust_pkg_id(&brand.brand_id);
            is_enabled != self.installed.contains(&pkg)
        });
        if needs_update {
            self.rebuild_enabled_rust_sources(&enabled);
            cx.notify();
        }
    }

    fn rebuild_enabled_rust_sources(&mut self, enabled: &HashSet<String>) {
        self.sources.retain(|s| !is_rust_pkg(&s.pkg));
        self.installed.retain(|p| !is_rust_pkg(p));
        self.versions.retain(|p, _| !is_rust_pkg(p));

        for brand in &self.rust_brands {
            let is_enabled = enabled.contains(&brand.brand_id)
                || brand.variants.iter().any(|v| enabled.contains(&v.id));
            if is_enabled {
                let pkg = rust_pkg_id(&brand.brand_id);
                self.installed.insert(pkg.clone());
                self.versions.insert(pkg.clone(), brand.tier_label.to_string());
                let primary_url = brand.domains.first().cloned().unwrap_or_default();
                for lang in &brand.langs {
                    self.sources.push(CatalogSource {
                        id: rust_source_id(&brand.brand_id, lang),
                        name: brand.name.clone(),
                        lang: lang.clone(),
                        pkg: pkg.clone(),
                        supports_latest: true,
                        base_url: primary_url.clone(),
                    });
                }
            }
        }
        sort_catalog(&mut self.sources);
    }

    fn sync_enabled_rust_sources(&mut self, cx: &mut Context<Self>) {
        let entries = self.catalog_entries();
        if !entries.is_empty() {
            let _ = self
                .store
                .update(cx, |s, cx| s.update_source_catalog(entries, cx));
        }
        let enabled: HashSet<String> = self
            .store
            .read(cx)
            .prefs()
            .enabled_rust_sources
            .iter()
            .cloned()
            .collect();
        self.rebuild_enabled_rust_sources(&enabled);
        self.remap_library_sources(cx);
    }

    fn rebuild_combined_index(&mut self, mode: SourceEngineMode) {
        let mut combined = Vec::new();
        if mode.uses_rust() {
            for brand in &self.rust_brands {
                let origin_ids: Vec<String> = brand
                    .langs
                    .iter()
                    .map(|lang| rust_source_id(&brand.brand_id, lang))
                    .collect();
                combined.push(ExtBundle::rust_source(
                    rust_pkg_id(&brand.brand_id),
                    origin_ids,
                    brand.name.clone(),
                    brand.langs.clone(),
                    brand.nsfw,
                    brand.mixed,
                    brand.badge_url.clone(),
                    brand.tier_label,
                ));
            }
        }
        if mode.uses_jvm() {
            combined.extend(self.jvm_index.iter().cloned());
        }
        if !combined.is_empty() || self.index.is_some() {
            self.index = Some(Arc::new(combined));
        }
    }

    fn bootstrap_bundles(cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            let (host_ref, root_dir) = weak
                .read_with(cx, |reg, _| (reg.host.clone(), reg.data_dir.clone()))
                .ok()?;
            if !host_ref.is_jvm_running() {
                let _ = weak.update(cx, |reg, cx| {
                    reg.ready = true;
                    cx.notify();
                });
                return Some(());
            }
            let discovered: Vec<(String, PathBuf, String, String)> = cx
                .background_executor()
                .spawn(async move {
                    extensions::installed(&root_dir)
                        .into_iter()
                        .map(|(pkg_id, jar_path)| {
                            let sig = extensions::cache_key_for(&jar_path);
                            let ver = extensions::parse_version_num(&jar_path);
                            (pkg_id, jar_path, sig, ver)
                        })
                        .collect()
                })
                .await;

            let mut pending: futures::stream::FuturesUnordered<_> = discovered
                .into_iter()
                .map(|(pkg_id, jar_path, sig, ver)| {
                    let host_ref = host_ref.clone();
                    let mut cx = cx.clone();
                    async move {
                        let reply = call(
                            &host_ref,
                            &mut cx,
                            "load",
                            json!({ "jar": jar_path, "signingKey": sig }),
                        )
                        .await;
                        (pkg_id, ver, reply)
                    }
                })
                .collect();

            let mut batch = Vec::with_capacity(4);
            let mut first_flush = true;
            while let Some(item) = futures::StreamExt::next(&mut pending).await {
                batch.push(item);
                let threshold = if first_flush { 1 } else { 4 };
                if batch.len() >= threshold {
                    first_flush = false;
                    let drained = std::mem::take(&mut batch);
                    if weak
                        .update(cx, |reg, cx| {
                            for (pkg_id, ver, reply) in drained {
                                record_bundle(reg, pkg_id, ver, reply);
                            }
                            sort_catalog(&mut reg.sources);
                            cx.notify();
                        })
                        .is_err()
                    {
                        return None;
                    }
                }
            }

            weak.update(cx, |reg, cx| {
                for (pkg_id, ver, reply) in batch {
                    record_bundle(reg, pkg_id, ver, reply);
                }
                sort_catalog(&mut reg.sources);
                reg.ready = true;
                if reg.status.starts_with("Initializing")
                    || reg.status.starts_with("Loading")
                    || reg.status.starts_with("Starting")
                {
                    reg.status = SharedString::default();
                }
                reg.remap_library_sources(cx);
                cx.notify();
            })
            .ok()
        })
        .detach();
    }

    pub fn source(&self, id: &str) -> Option<SourceHandle> {
        let meta = self.sources.iter().find(|entry| entry.id == id)?;
        Some(SourceHandle {
            host: self.host.clone(),
            id: meta.id.clone(),
            name: meta.name.clone(),
            lang: meta.lang.clone(),
            base_url: meta.base_url.clone(),
            installed: true,
        })
    }

    /// Auto-map a stored source ID from the inactive engine to the matching installed source
    /// on the active engine when in `RustOnly` or `JvmOnly` mode. Disabled in `Both` mode.
    pub fn auto_map_source(&self, id: &str, name: &str) -> Option<SourceHandle> {
        if id.starts_with(crate::store::NOVEL_SOURCE_PREFIX) {
            return None;
        }
        let mode = self.host.mode();
        if mode == SourceEngineMode::Both || self.sources.is_empty() {
            return None;
        }
        use crate::data::gdrive_sync::{mihon_alias_names, mihon_source_id, norm_source_key};

        let is_stored_rust = id.starts_with("rs:");
        let mut best: Option<(u32, &CatalogSource)> = None;

        if is_stored_rust && mode == SourceEngineMode::JvmOnly {
            let rest = id.strip_prefix("rs:").unwrap_or("");
            let (brand_raw, want_lang) = rest.split_once("::").unwrap_or((rest, "en"));
            let want_lang = want_lang.trim().to_ascii_lowercase();
            let norm_name = norm_source_key(name);
            let norm_brand = norm_source_key(brand_raw);

            let mut candidate_norms: HashSet<String> = HashSet::new();
            let mut candidate_names: Vec<String> = Vec::new();
            for raw in [name.trim(), brand_raw.trim()] {
                if !raw.is_empty() {
                    candidate_names.push(raw.to_string());
                }
            }
            if !norm_name.is_empty() {
                candidate_norms.insert(norm_name.clone());
                for &alias in mihon_alias_names(&norm_name) {
                    candidate_names.push(alias.to_string());
                    candidate_norms.insert(norm_source_key(alias));
                }
            }
            if !norm_brand.is_empty() {
                candidate_norms.insert(norm_brand.clone());
                for &alias in mihon_alias_names(&norm_brand) {
                    candidate_names.push(alias.to_string());
                    candidate_norms.insert(norm_source_key(alias));
                }
            }

            let mut candidate_mihon_ids: HashSet<String> = HashSet::new();
            let langs: Vec<&str> = {
                let mut l = Vec::new();
                if !want_lang.is_empty() {
                    l.push(want_lang.as_str());
                }
                if want_lang != "en" {
                    l.push("en");
                }
                if want_lang != "all" {
                    l.push("all");
                }
                l
            };
            for cname in &candidate_names {
                for &l in &langs {
                    for ver in 1..=4 {
                        candidate_mihon_ids.insert(mihon_source_id(cname, l, ver));
                    }
                }
            }

            for entry in &self.sources {
                if is_rust_pkg(&entry.pkg) {
                    continue;
                }
                let elang = entry.lang.trim().to_ascii_lowercase();
                let lang_exact = !want_lang.is_empty() && elang == want_lang;
                let lang_compat = lang_exact || elang == "en" || elang == "all";
                let entry_norm = norm_source_key(&entry.name);
                let entry_head_norm = entry
                    .name
                    .split_once('(')
                    .map(|(h, _)| norm_source_key(h))
                    .unwrap_or_default();

                let score = if candidate_mihon_ids.contains(&entry.id) {
                    if lang_exact { 100 } else { 90 }
                } else if (!entry_norm.is_empty() && candidate_norms.contains(&entry_norm))
                    || (!entry_head_norm.is_empty() && candidate_norms.contains(&entry_head_norm))
                {
                    if lang_exact {
                        80
                    } else if lang_compat {
                        70
                    } else {
                        60
                    }
                } else {
                    0
                };
                if score > best.map_or(0, |(s, _)| s) {
                    best = Some((score, entry));
                }
            }
        } else if !is_stored_rust && mode == SourceEngineMode::RustOnly {
            let norm_name = norm_source_key(name);
            let mut target_norms: HashSet<String> = HashSet::new();
            if !norm_name.is_empty() {
                target_norms.insert(norm_name.clone());
                for &alias in mihon_alias_names(&norm_name) {
                    target_norms.insert(norm_source_key(alias));
                }
            }

            for entry in &self.sources {
                if !is_rust_pkg(&entry.pkg) {
                    continue;
                }
                let elang = entry.lang.trim().to_ascii_lowercase();
                let entry_norm = norm_source_key(&entry.name);
                let entry_brand = entry
                    .id
                    .strip_prefix("rs:")
                    .and_then(|r| r.split("::").next())
                    .map(norm_source_key)
                    .unwrap_or_default();

                let mut name_variants: Vec<String> = Vec::new();
                if !entry.name.trim().is_empty() {
                    name_variants.push(entry.name.trim().to_string());
                    if let Some((h, _)) = entry.name.split_once('(') {
                        let h = h.trim();
                        if !h.is_empty() && h != entry.name.trim() {
                            name_variants.push(h.to_string());
                        }
                    }
                    let ns = entry.name.replace(' ', "");
                    if !ns.is_empty() && ns != entry.name {
                        name_variants.push(ns);
                    }
                }
                for &alias in mihon_alias_names(&entry_norm) {
                    name_variants.push(alias.to_string());
                }
                for &alias in mihon_alias_names(&entry_brand) {
                    name_variants.push(alias.to_string());
                }

                let mut langs = Vec::new();
                if !elang.is_empty() {
                    langs.push(elang.as_str());
                }
                if elang != "en" {
                    langs.push("en");
                }
                if elang != "all" {
                    langs.push("all");
                }

                let mut md5_hit = false;
                'outer: for nv in &name_variants {
                    for &l in &langs {
                        for ver in 1..=4 {
                            if mihon_source_id(nv, l, ver) == id {
                                md5_hit = true;
                                break 'outer;
                            }
                        }
                    }
                }

                let name_hit = (!entry_norm.is_empty() && target_norms.contains(&entry_norm))
                    || (!entry_brand.is_empty() && target_norms.contains(&entry_brand));

                let score = if md5_hit {
                    if elang == "en" || elang == "all" { 100 } else { 95 }
                } else if name_hit {
                    if elang == "en" || elang == "all" { 80 } else { 70 }
                } else {
                    0
                };
                if score > best.map_or(0, |(s, _)| s) {
                    best = Some((score, entry));
                }
            }
        }

        best.map(|(_, meta)| SourceHandle {
            host: self.host.clone(),
            id: meta.id.clone(),
            name: meta.name.clone(),
            lang: meta.lang.clone(),
            base_url: meta.base_url.clone(),
            installed: true,
        })
    }

    pub fn remap_library_sources(&self, cx: &mut Context<Self>) {
        if self.host.mode() == SourceEngineMode::Both || self.sources.is_empty() {
            return;
        }
        let _ = self.store.update(cx, |store, cx| {
            store.remap_sources_for_engine(
                |id, name| {
                    if self.source(id).is_some() {
                        return None;
                    }
                    self.auto_map_source(id, name).map(|h| (h.id, h.name))
                },
                cx,
            );
        });
    }

    pub fn find_by_folder(&self, dir: &str) -> Option<SourceHandle> {
        let matched = self.sources.iter().find(|entry| {
            let label = format!("{} ({})", entry.name, entry.lang.to_uppercase());
            crate::downloads::sanitize_filename(&label, 240) == dir
        })?;
        self.source(&matched.id)
    }

    pub fn resolve_source_or_stub(&self, id: &str, name: &str) -> SourceHandle {
        if id.starts_with(crate::store::NOVEL_SOURCE_PREFIX) {
            return SourceHandle {
                host: self.host.clone(),
                id: id.into(),
                name: name.into(),
                lang: "en".into(),
                base_url: String::new(),
                installed: true,
            };
        }
        self.source(id)
            .or_else(|| self.auto_map_source(id, name))
            .unwrap_or_else(|| SourceHandle {
                host: self.host.clone(),
                id: id.into(),
                name: name.into(),
                lang: String::new(),
                base_url: String::new(),
                installed: false,
            })
    }

    pub fn languages(&self, pkg: &str) -> Vec<String> {
        let mut list: Vec<String> = self
            .sources
            .iter()
            .filter(|entry| entry.pkg == pkg)
            .map(|entry| entry.lang.clone())
            .collect();
        list.sort_by_key(|code| (code != "en", code != "all", code.clone()));
        list.dedup();
        list
    }

    pub fn active_lang_codes(&self, pkg: &str, store: &LibraryStore) -> Vec<String> {
        if let Some(configured) = store.languages(pkg) {
            return configured.clone();
        }
        let available = self.languages(pkg);
        if available.iter().any(|code| code == "en") {
            vec!["en".into()]
        } else {
            available.into_iter().take(1).collect()
        }
    }

    pub fn browsable(&self, store: &LibraryStore) -> Vec<CatalogSource> {
        let priority = &store.prefs().source_order;
        let mut active_langs_by_pkg: HashMap<&str, Vec<String>> = HashMap::new();
        let mut visible: Vec<CatalogSource> = self
            .sources
            .iter()
            .filter(|entry| {
                let langs = active_langs_by_pkg
                    .entry(entry.pkg.as_str())
                    .or_insert_with(|| self.active_lang_codes(&entry.pkg, store));
                langs.contains(&entry.lang)
                    && store
                        .sites(&entry.pkg)
                        .is_none_or(|allowed| allowed.contains(&extensions::extract_site_label(&entry.name)))
                    && !store.hides(crate::store::ContentArea::Sources, &entry.id)
            })
            .cloned()
            .collect();
        visible.sort_by_key(|entry| priority.iter().position(|id| id == &entry.id).unwrap_or(usize::MAX));
        visible
    }

    pub fn load_repo_cache(&mut self, repos: Vec<ExtRepo>, cx: &mut Context<Self>) {
        let mode = self.store.read(cx).prefs().source_engine;
        let jvm_repos: Vec<ExtRepo> = repos
            .into_iter()
            .filter(|r| r.key != crate::services::rust_sources::RUST_REPO_KEY)
            .collect();
        if !mode.uses_jvm() {
            self.rebuild_combined_index(mode);
            cx.notify();
            return;
        }
        let root_dir = self.data_dir.clone();
        cx.spawn(async move |weak, cx| {
            let items = cx
                .background_executor()
                .spawn(async move { extensions::read_cached_catalog(&jvm_repos, &root_dir) })
                .await;
            let _ = weak.update(cx, |reg, cx| {
                if reg.jvm_index.is_empty() {
                    reg.jvm_index = items;
                    let m = reg.store.read(cx).prefs().source_engine;
                    reg.rebuild_combined_index(m);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn reload_repo_index(&mut self, repos: Vec<ExtRepo>, cx: &mut Context<Self>) {
        let mode = self.store.read(cx).prefs().source_engine;
        let jvm_repos: Vec<ExtRepo> = repos
            .into_iter()
            .filter(|r| r.key != crate::services::rust_sources::RUST_REPO_KEY)
            .collect();
        if mode.uses_rust() && !self.store.read(cx).prefs().rust_sources_url.trim().is_empty() {
            Self::bootstrap_rust_sources(cx, true);
        }
        if !mode.uses_jvm() {
            self.rebuild_combined_index(mode);
            cx.notify();
            return;
        }
        let root_dir = self.data_dir.clone();
        cx.spawn(async move |weak, cx| {
            let cached = {
                let (d, r) = (root_dir.clone(), jvm_repos.clone());
                cx.background_executor()
                    .spawn(async move { extensions::read_cached_catalog(&r, &d) })
                    .await
            };
            let _ = weak.update(cx, |reg, cx| {
                reg.jvm_index = cached;
                let m = reg.store.read(cx).prefs().source_engine;
                reg.rebuild_combined_index(m);
                cx.notify();
            });
            let (updated, failures) = cx
                .background_executor()
                .spawn(async move { extensions::download_repo_index(&jvm_repos, &root_dir) })
                .await;
            let _ = weak.update(cx, |reg, cx| {
                reg.jvm_index = updated;
                reg.index_errors = failures;
                let m = reg.store.read(cx).prefs().source_engine;
                reg.rebuild_combined_index(m);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn install(&mut self, ext: ExtBundle, cx: &mut Context<Self>) {
        if let Some(brand_id) = strip_rust_pkg(&ext.pkg).map(str::to_string) {
            self.store.update(cx, |st, cx| {
                st.mutate_prefs(cx, |p| {
                    if !p.enabled_rust_sources.iter().any(|id| id == &brand_id) {
                        p.enabled_rust_sources.push(brand_id.clone());
                    }
                });
            });
            self.sync_enabled_rust_sources(cx);
            cx.notify();
            return;
        }

        if !self.busy.insert(ext.pkg.clone()) {
            return;
        }
        cx.notify();
        let (host_ref, root_dir) = (self.host.clone(), self.data_dir.clone());
        cx.spawn(async move |weak, cx| {
            let pkg_id = ext.pkg.clone();
            match cx
                .background_executor()
                .spawn(async move { extensions::install(&ext, &root_dir) })
                .await
            {
                Ok(jar_path) => activate_bundle(&weak, &host_ref, cx, pkg_id.clone(), jar_path).await,
                Err(err) => {
                    let _ = weak.update(cx, |reg, _| reg.status = err.into());
                }
            }
            let _ = weak.update(cx, |reg, cx| {
                reg.busy.remove(&pkg_id);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn uninstall(&mut self, pkg: &str, cx: &mut Context<Self>) {
        if let Some(brand_id) = strip_rust_pkg(pkg).map(str::to_string) {
            let variant_ids: HashSet<String> = self
                .rust_brands
                .iter()
                .find(|b| b.brand_id == brand_id)
                .map(|b| b.variants.iter().map(|v| v.id.clone()).collect())
                .unwrap_or_default();
            self.store.update(cx, |st, cx| {
                st.mutate_prefs(cx, |p| {
                    p.enabled_rust_sources
                        .retain(|id| id != &brand_id && !variant_ids.contains(id));
                });
            });
            self.sources.retain(|entry| entry.pkg != pkg);
            self.installed.remove(pkg);
            self.versions.remove(pkg);
            self.errors.remove(pkg);
            cx.notify();
            return;
        }

        extensions::uninstall(pkg, &self.data_dir);
        self.sources.retain(|entry| entry.pkg != pkg);
        self.installed.remove(pkg);
        self.versions.remove(pkg);
        self.errors.remove(pkg);
        cx.notify();
    }
}

async fn activate_bundle(
    weak: &WeakEntity<ExtensionRegistry>,
    host: &Arc<JvmBridge>,
    cx: &mut AsyncApp,
    pkg: String,
    jar: PathBuf,
) {
    let ver = extensions::parse_version_num(&jar);
    let sig = {
        let jar_copy = jar.clone();
        cx.background_executor()
            .spawn(async move { extensions::cache_key_for(&jar_copy) })
            .await
    };
    let reply = call(host, cx, "load", json!({ "jar": jar, "signingKey": sig })).await;
    let _ = weak.update(cx, |reg, _| {
        reg.sources.retain(|entry| entry.pkg != pkg);
        record_bundle(reg, pkg, ver, reply);
        sort_catalog(&mut reg.sources);
    });
}

fn record_bundle(reg: &mut ExtensionRegistry, pkg: String, ver: String, reply: Result<Value, String>) {
    reg.installed.insert(pkg.clone());
    reg.versions.insert(pkg.clone(), ver);
    match reply {
        Ok(arr) => {
            reg.errors.remove(&pkg);
            for raw in arr.as_array().into_iter().flatten() {
                reg.sources.push(CatalogSource {
                    id: raw["id"].as_str().unwrap_or_default().into(),
                    name: raw["name"].as_str().unwrap_or_default().into(),
                    lang: raw["lang"].as_str().unwrap_or_default().into(),
                    pkg: pkg.clone(),
                    supports_latest: raw["supportsLatest"].as_bool().unwrap_or(false),
                    base_url: raw["baseUrl"].as_str().unwrap_or_default().into(),
                });
            }
        }
        Err(err) => {
            reg.errors.insert(pkg, err);
        }
    }
}

fn sort_catalog(list: &mut [CatalogSource]) {
    list.sort_by(|lhs, rhs| lhs.name.cmp(&rhs.name).then_with(|| lhs.lang.cmp(&rhs.lang)));
}
