//! Cover & extension icon loader with 7-day disk cache.

use crate::images::{self, TextureCache, TiledPicture};
use crate::{CLR_ACCENT_FG, CLR_BG, CLR_FAINT, CLR_LINE, SourceHandle, u};
use gpui::{
    AnyElement, AsyncApp, Context, Entity, FontWeight, IntoElement, ObjectFit, ParentElement,
    RenderImage, Styled, StyledImage, div, img, prelude::FluentBuilder, rgba,
};
use serde_json::json;
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub const TILE_W: f32 = 176.0;
pub const CARD_COVER_H: f32 = 256.0;

const DISK_TTL: Duration = Duration::from_secs(7 * 86_400);
const COVER_DIMS: (u32, u32) = ((TILE_W * 1.5) as u32, (CARD_COVER_H * 1.5) as u32);
const ICON_DIMS: (u32, u32) = (88, 88);

static DISK_CACHE_ROOT: OnceLock<PathBuf> = OnceLock::new();
static COVER_FETCH_GATE: async_lock::Semaphore = async_lock::Semaphore::new(6);

pub fn grid(width: f32, pad: f32, gap: f32, min: f32) -> (usize, f32) {
    let usable = (width / crate::ui_scale() - 2.0 * pad).max(min);
    let cols = (((usable + gap) / (min + gap)).floor() as usize).max(1);
    let tile_w = (usable - gap * (cols - 1) as f32) / cols as f32;
    (cols, tile_w)
}

pub fn configure_cache_dir(dir: PathBuf) {
    let _ = DISK_CACHE_ROOT.set(dir);
}

pub fn clear_cache() {
    if let Some(root) = DISK_CACHE_ROOT.get() {
        let _ = std::fs::remove_dir_all(root);
    }
}

fn cache_entry_path(url: &str) -> Option<PathBuf> {
    let digest = blake3::hash(url.as_bytes());
    let id = u64::from_le_bytes(digest.as_bytes()[..8].try_into().expect("8-byte slice"));
    DISK_CACHE_ROOT
        .get()
        .map(|root| root.join(format!("{id:016x}")))
}

fn is_valid_cached(path: &Path) -> bool {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .is_ok_and(|mtime| mtime.elapsed().is_ok_and(|age| age < DISK_TTL))
}

async fn decode_from_disk(
    path: PathBuf,
    (w, h): (u32, u32),
    cx: &mut AsyncApp,
) -> Result<TiledPicture, String> {
    let bg = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            let raw = std::fs::read(&path).map_err(|e| e.to_string())?;
            images::decode_cover_fit_bytes(raw, w, h, &bg).await
        })
        .await
}

pub async fn enqueue_cover(
    source: &SourceHandle,
    cx: &mut AsyncApp,
    url: &str,
) -> Result<TiledPicture, String> {
    enqueue_cover_checked(source, cx, url, None).await
}

async fn enqueue_cover_checked(
    source: &SourceHandle,
    cx: &mut AsyncApp,
    url: &str,
    cancel: Option<(&Arc<AtomicU64>, u64)>,
) -> Result<TiledPicture, String> {
    let is_cancelled = || cancel.is_some_and(|(cell, ep)| cell.load(Ordering::Relaxed) != ep);
    if is_cancelled() {
        return Err("cancelled".into());
    }
    let disk_path = cache_entry_path(url);
    if let Some(path) = disk_path.as_ref().filter(|p| is_valid_cached(p))
        && let Ok(pic) = decode_from_disk(path.clone(), COVER_DIMS, cx).await
    {
        return Ok(pic);
    }

    let dl_result = {
        let _fetch_guard = COVER_FETCH_GATE.acquire().await;
        if is_cancelled() {
            return Err("cancelled".into());
        }
        source
            .call(cx, "download", json!({ "url": url }))
            .await
            .and_then(|v| {
                v.as_str()
                    .map(PathBuf::from)
                    .ok_or_else(|| "no file from host".to_string())
            })
    };

    let temp_file = match (dl_result, &disk_path) {
        (Ok(p), _) => p,
        (Err(err), Some(stale)) if stale.exists() => {
            if is_cancelled() {
                return Err("cancelled".into());
            }
            return decode_from_disk(stale.clone(), COVER_DIMS, cx)
                .await
                .map_err(|_| err);
        }
        (Err(err), _) => return Err(err),
    };

    let cancel_owned = cancel.map(|(cell, ep)| (cell.clone(), ep));
    let bg = cx.background_executor().clone();
    cx.background_executor()
        .spawn(async move {
            let raw = std::fs::read(&temp_file).map_err(|e| e.to_string());
            let _ = std::fs::remove_file(&temp_file);
            let raw = raw?;
            if let Some(dest) = disk_path {
                if let Some(dir) = dest.parent() {
                    let _ = std::fs::create_dir_all(dir);
                }
                let _ = std::fs::write(&dest, &raw);
            }
            if cancel_owned
                .as_ref()
                .is_some_and(|(cell, ep)| cell.load(Ordering::Relaxed) != *ep)
            {
                return Err("cancelled".into());
            }
            images::decode_cover_fit_bytes(raw, COVER_DIMS.0, COVER_DIMS.1, &bg).await
        })
        .await
}

pub enum CoverSource {
    Cover(SourceHandle),
    RemoteCover,
    Icon,
}

async fn load_asset(
    kind: CoverSource,
    cx: &mut AsyncApp,
    url: &str,
    cancel: Option<(&Arc<AtomicU64>, u64)>,
) -> Result<TiledPicture, String> {
    let is_cancelled = || cancel.is_some_and(|(cell, ep)| cell.load(Ordering::Relaxed) != ep);
    if is_cancelled() {
        return Err("cancelled".into());
    }
    match kind {
        CoverSource::Cover(src) => enqueue_cover_checked(&src, cx, url, cancel).await,
        CoverSource::RemoteCover | CoverSource::Icon => {
            let dims = match kind {
                CoverSource::RemoteCover => COVER_DIMS,
                _ => ICON_DIMS,
            };
            let disk_path = cache_entry_path(url);
            if let Some(path) = disk_path.as_ref().filter(|p| is_valid_cached(p))
                && let Ok(pic) = decode_from_disk(path.clone(), dims, cx).await
            {
                return Ok(pic);
            }

            let target = url.to_string();
            let dl_res = {
                let _fetch_guard = COVER_FETCH_GATE.acquire().await;
                if is_cancelled() {
                    return Err("cancelled".into());
                }
                cx.background_executor()
                    .spawn(async move { crate::extensions::download_ext_icon(&target) })
                    .await
            };

            let bytes = match dl_res {
                Ok(data) => data,
                Err(err) => {
                    if let Some(stale) = disk_path.filter(|p| p.exists()) {
                        return decode_from_disk(stale, dims, cx)
                            .await
                            .map_err(|_| err);
                    }
                    return Err(err);
                }
            };

            let cancel_owned = cancel.map(|(cell, ep)| (cell.clone(), ep));
            let bg = cx.background_executor().clone();
            cx.background_executor()
                .spawn(async move {
                    if let Some(dest) = disk_path {
                        if let Some(dir) = dest.parent() {
                            let _ = std::fs::create_dir_all(dir);
                        }
                        let _ = std::fs::write(&dest, &bytes);
                    }
                    if cancel_owned
                        .as_ref()
                        .is_some_and(|(cell, ep)| cell.load(Ordering::Relaxed) != *ep)
                    {
                        return Err("cancelled".into());
                    }
                    images::decode_cover_fit_bytes(bytes, dims.0, dims.1, &bg).await
                })
                .await
        }
    }
}

pub struct CoverStore {
    pending: HashSet<String>,
    errored: HashSet<String>,
    offline_misses: HashSet<String>,
    notify_scheduled: bool,
    epoch: Arc<AtomicU64>,
}

impl Default for CoverStore {
    fn default() -> Self {
        Self {
            pending: HashSet::new(),
            errored: HashSet::new(),
            offline_misses: HashSet::new(),
            notify_scheduled: false,
            epoch: Arc::new(AtomicU64::new(0)),
        }
    }
}

impl CoverStore {
    pub fn reset(&mut self) {
        self.epoch.fetch_add(1, Ordering::Relaxed);
        self.pending.clear();
        self.errored.clear();
    }

    pub fn get<V: 'static>(
        &mut self,
        cache: &Entity<TextureCache>,
        kind: Option<CoverSource>,
        url: Option<&str>,
        field: fn(&mut V) -> &mut CoverStore,
        cx: &mut Context<V>,
    ) -> Option<Arc<RenderImage>> {
        let url = url?;
        if let Some(pic) = cache.update(cx, |c, _| c.get(url)) {
            return pic.first().cloned();
        }
        let offline = kind.is_none();
        if self.errored.contains(url)
            || (offline && self.offline_misses.contains(url))
            || !self.pending.insert(url.to_string())
        {
            return None;
        }

        let key = url.to_string();
        let cache = cache.clone();
        let epoch_cell = self.epoch.clone();
        let expected_epoch = epoch_cell.load(Ordering::Relaxed);
        cx.spawn(async move |this, cx| {
            let outcome = match kind {
                Some(k) => load_asset(k, cx, &key, Some((&epoch_cell, expected_epoch))).await,
                None => match cache_entry_path(&key) {
                    Some(p) => decode_from_disk(p, COVER_DIMS, cx).await,
                    None => Err("no cached cover".into()),
                },
            };

            if epoch_cell.load(Ordering::Relaxed) != expected_epoch {
                return;
            }

            let schedule_batch = this
                .update(cx, |view, cx| {
                    let state = field(view);
                    if state.epoch.load(Ordering::Relaxed) != expected_epoch {
                        return false;
                    }
                    state.pending.remove(&key);
                    match outcome {
                        Ok(pic) => {
                            cache.update(cx, |c, _| {
                                let drops = c.insert(key, pic);
                                c.queue_drops(drops);
                            });
                            if !state.notify_scheduled {
                                state.notify_scheduled = true;
                                true
                            } else {
                                false
                            }
                        }
                        Err(_) if offline => {
                            state.offline_misses.insert(key);
                            false
                        }
                        Err(err) => {
                            if err != "cancelled" {
                                eprintln!("cover: {err}");
                                state.errored.insert(key);
                            }
                            false
                        }
                    }
                })
                .unwrap_or(false);

            if schedule_batch {
                cx.background_executor()
                    .timer(Duration::from_millis(80))
                    .await;
                let _ = this.update(cx, |view, cx| {
                    field(view).notify_scheduled = false;
                    cx.notify();
                });
            }
        })
        .detach();
        None
    }
}

pub fn cover(
    image: Option<Arc<RenderImage>>,
    _title: &str,
    w: f32,
    h: f32,
    badge: usize,
) -> AnyElement {
    let border = if crate::is_light() {
        rgba(0x00000018)
    } else {
        rgba(0xFFFFFF1C)
    };
    div()
        .relative()
        .flex_none()
        .w(u(w))
        .h(u(h))
        .rounded(u(10.0))
        .overflow_hidden()
        .border_1()
        .border_color(border)
        .bg(crate::rgb(CLR_BG))
        .shadow(crate::shadow_card())
        .map(|d| match image {
            Some(pic) => d
                .child(img(pic).size_full().object_fit(ObjectFit::Cover))
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .bg(crate::vignette_bottom(0.28)),
                ),
            None => d
                .bg(crate::rgb(crate::CLR_SURFACE))
                .flex()
                .items_center()
                .justify_center()
                .text_color(crate::rgb(CLR_FAINT))
                .child(crate::icon(
                    "icons/library.svg",
                    (w * 0.16).clamp(18.0, 28.0),
                )),
        })
        .when(badge > 0, |d| {
            d.child(
                div()
                    .absolute()
                    .top(u(6.0))
                    .right(u(6.0))
                    .h(u(20.0))
                    .px(u(6.5))
                    .rounded(u(6.0))
                    .border_1()
                    .border_color(crate::rgb(crate::CLR_LINE))
                    .bg(rgba((CLR_BG << 8) | 0xE6))
                    .flex()
                    .items_center()
                    .justify_center()
                    .font_family(crate::fonts::mono())
                    .text_size(u(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(crate::rgb(CLR_ACCENT_FG))
                    .child(badge.to_string()),
            )
        })
        .into_any_element()
}

#[cfg(test)]
#[test]
fn test_grid_column_sizing() {
    let (cols, w) = grid(1280.0, 40.0, 24.0, TILE_W);
    assert_eq!(cols, 6);
    assert!((cols as f32 * w + 5.0 * 24.0 - 1200.0).abs() < 0.01);
    assert_eq!(grid(100.0, 40.0, 24.0, TILE_W).0, 1);
}
