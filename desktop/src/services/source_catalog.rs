//! Installed extension bundle loader and source catalog index.

use crate::extensions::{self, ExtBundle, ExtRepo};
use crate::host::JvmBridge;
use crate::store::LibraryStore;
use crate::{SourceHandle, call};
use gpui::{AsyncApp, Context, SharedString, WeakEntity};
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

pub struct ExtensionRegistry {
    host: Arc<JvmBridge>,
    data_dir: PathBuf,
    pub sources: Vec<CatalogSource>,
    pub installed: HashSet<String>,
    pub versions: HashMap<String, String>,
    pub ready: bool,
    pub busy: HashSet<String>,
    pub errors: HashMap<String, String>,
    pub index: Option<Arc<Vec<ExtBundle>>>,
    pub status: SharedString,
    pub index_errors: Vec<String>,
}

impl ExtensionRegistry {
    pub fn new(host: Arc<JvmBridge>, data_dir: PathBuf, cx: &mut Context<Self>) -> Self {
        let instance = Self {
            host,
            data_dir,
            sources: Vec::new(),
            installed: HashSet::new(),
            versions: HashMap::new(),
            ready: false,
            busy: HashSet::new(),
            errors: HashMap::new(),
            index: None,
            status: "Starting extension engine…".into(),
            index_errors: Vec::new(),
        };
        Self::bootstrap_bundles(cx);
        instance
    }

    fn bootstrap_bundles(cx: &mut Context<Self>) {
        cx.spawn(async move |weak, cx| {
            let (host_ref, root_dir) = weak.read_with(cx, |reg, _| (reg.host.clone(), reg.data_dir.clone())).ok()?;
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
                        let reply = call(&host_ref, &mut cx, "load", json!({ "jar": jar_path, "signingKey": sig })).await;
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
                if reg.status.starts_with("Initializing") || reg.status.starts_with("Loading") {
                    reg.status = SharedString::default();
                }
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

    pub fn find_by_folder(&self, dir: &str) -> Option<SourceHandle> {
        let matched = self.sources.iter().find(|entry| {
            let label = format!("{} ({})", entry.name, entry.lang.to_uppercase());
            crate::downloads::sanitize_filename(&label, 240) == dir
        })?;
        self.source(&matched.id)
    }

    pub fn resolve_source_or_stub(&self, id: &str, name: &str) -> SourceHandle {
        self.source(id).unwrap_or_else(|| SourceHandle {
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
        list.sort_by_key(|code| (code != "all", code.clone()));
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
            available
        }
    }

    pub fn browsable(&self, store: &LibraryStore) -> Vec<CatalogSource> {
        let priority = &store.prefs().source_order;
        let mut visible: Vec<CatalogSource> = self
            .sources
            .iter()
            .filter(|entry| {
                self.active_lang_codes(&entry.pkg, store).contains(&entry.lang)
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
        let root_dir = self.data_dir.clone();
        cx.spawn(async move |weak, cx| {
            let items = cx
                .background_executor()
                .spawn(async move { extensions::read_cached_catalog(&repos, &root_dir) })
                .await;
            let _ = weak.update(cx, |reg, cx| {
                if reg.index.is_none() {
                    reg.index = Some(Arc::new(items));
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn reload_repo_index(&mut self, repos: Vec<ExtRepo>, cx: &mut Context<Self>) {
        let root_dir = self.data_dir.clone();
        cx.spawn(async move |weak, cx| {
            let cached = {
                let (d, r) = (root_dir.clone(), repos.clone());
                cx.background_executor()
                    .spawn(async move { extensions::read_cached_catalog(&r, &d) })
                    .await
            };
            let _ = weak.update(cx, |reg, cx| {
                reg.index = Some(Arc::new(cached));
                cx.notify();
            });
            let (updated, failures) = cx
                .background_executor()
                .spawn(async move { extensions::download_repo_index(&repos, &root_dir) })
                .await;
            let _ = weak.update(cx, |reg, cx| {
                reg.index = Some(Arc::new(updated));
                reg.index_errors = failures;
                cx.notify();
            });
        })
        .detach();
    }

    pub fn install(&mut self, ext: ExtBundle, cx: &mut Context<Self>) {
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
        extensions::uninstall(pkg, &self.data_dir);
        self.sources.retain(|entry| entry.pkg != pkg);
        self.installed.remove(pkg);
        self.versions.remove(pkg);
        self.errors.remove(pkg);
        cx.notify();
    }
}

async fn activate_bundle(weak: &WeakEntity<ExtensionRegistry>, host: &Arc<JvmBridge>, cx: &mut AsyncApp, pkg: String, jar: PathBuf) {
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
