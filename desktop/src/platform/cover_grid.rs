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
use std::sync::{Arc, OnceLock};
use std::time::Duration;

pub const TILE_W: f32 = 176.0;
pub const CARD_COVER_H: f32 = 256.0;

const DISK_TTL: Duration = Duration::from_secs(7 * 86_400);
const COVER_DIMS: (u32, u32) = ((TILE_W * 1.5) as u32, (CARD_COVER_H * 1.5) as u32);
const ICON_DIMS: (u32, u32) = (88, 88);

static DISK_CACHE_ROOT: OnceLock<PathBuf> = OnceLock::new();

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
    cx.background_executor()
        .spawn(async move {
            let raw = std::fs::read(&path).map_err(|e| e.to_string())?;
            images::decode_img_bytes(raw, images::fill(w, h)).await
        })
        .await
}

pub async fn enqueue_cover(
    source: &SourceHandle,
    cx: &mut AsyncApp,
    url: &str,
) -> Result<TiledPicture, String> {
    let disk_path = cache_entry_path(url);
    if let Some(path) = disk_path.as_ref().filter(|p| is_valid_cached(p))
        && let Ok(pic) = decode_from_disk(path.clone(), COVER_DIMS, cx).await
    {
        return Ok(pic);
    }

    let dl_result = source
        .call(cx, "download", json!({ "url": url }))
        .await
        .and_then(|v| {
            v.as_str()
                .map(PathBuf::from)
                .ok_or_else(|| "no file from host".to_string())
        });

    let temp_file = match (dl_result, &disk_path) {
        (Ok(p), _) => p,
        (Err(err), Some(stale)) if stale.exists() => {
            return decode_from_disk(stale.clone(), COVER_DIMS, cx)
                .await
                .map_err(|_| err);
        }
        (Err(err), _) => return Err(err),
    };

    let Some(dest) = disk_path else {
        return cx
            .background_executor()
            .spawn(async move {
                let res = images::decode_img_file(
                    temp_file.clone(),
                    images::fill(COVER_DIMS.0, COVER_DIMS.1),
                )
                .await;
                let _ = std::fs::remove_file(&temp_file);
                res
            })
            .await;
    };

    cx.background_executor()
        .spawn(async move {
            let moved = dest
                .parent()
                .map(std::fs::create_dir_all)
                .transpose()
                .and_then(|_| {
                    std::fs::rename(&temp_file, &dest)
                        .or_else(|_| std::fs::copy(&temp_file, &dest).map(|_| ()))
                });
            if moved.is_err() {
                let res = images::decode_img_file(
                    temp_file.clone(),
                    images::fill(COVER_DIMS.0, COVER_DIMS.1),
                )
                .await;
                let _ = std::fs::remove_file(&temp_file);
                return res;
            }
            let _ = std::fs::remove_file(&temp_file);
            let raw = std::fs::read(&dest).map_err(|e| e.to_string())?;
            let decoded = images::decode_img_bytes(raw, images::fill(COVER_DIMS.0, COVER_DIMS.1)).await;
            if decoded.is_err() {
                let _ = std::fs::remove_file(&dest);
            }
            decoded
        })
        .await
}

pub enum CoverSource {
    Cover(SourceHandle),
    RemoteCover,
    Icon,
}

async fn load_asset(kind: CoverSource, cx: &mut AsyncApp, url: &str) -> Result<TiledPicture, String> {
    match kind {
        CoverSource::Cover(src) => enqueue_cover(&src, cx, url).await,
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
            let (tx, rx) = futures::channel::oneshot::channel();
            std::thread::spawn(move || {
                let _ = tx.send(crate::extensions::download_ext_icon(&target));
            });

            let bytes = match rx.await {
                Ok(Ok(data)) => data,
                Ok(Err(err)) => {
                    if let Some(stale) = disk_path.filter(|p| p.exists()) {
                        return decode_from_disk(stale, dims, cx)
                            .await
                            .map_err(|_| err);
                    }
                    return Err(err);
                }
                Err(_) => return Err("remote image fetch cancelled".into()),
            };

            if let Some(dest) = disk_path {
                let copy = bytes.clone();
                let _ = cx
                    .background_executor()
                    .spawn(async move {
                        if let Some(dir) = dest.parent() {
                            let _ = std::fs::create_dir_all(dir);
                        }
                        let _ = std::fs::write(&dest, copy);
                    })
                    .await;
            }

            cx.background_executor()
                .spawn(async move {
                    images::decode_img_bytes(bytes, images::fill(dims.0, dims.1)).await
                })
                .await
        }
    }
}

#[derive(Default)]
pub struct CoverStore {
    pending: HashSet<String>,
    errored: HashSet<String>,
    offline_misses: HashSet<String>,
}

impl CoverStore {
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
        cx.spawn(async move |this, cx| {
            let outcome = match kind {
                Some(k) => load_asset(k, cx, &key).await,
                None => match cache_entry_path(&key) {
                    Some(p) => decode_from_disk(p, COVER_DIMS, cx).await,
                    None => Err("no cached cover".into()),
                },
            };

            let _ = this.update(cx, |view, cx| {
                let state = field(view);
                state.pending.remove(&key);
                match outcome {
                    Ok(pic) => {
                        cache.update(cx, |c, _| {
                            let drops = c.insert(key, pic);
                            c.queue_drops(drops);
                        });
                        cx.notify();
                    }
                    Err(_) if offline => {
                        state.offline_misses.insert(key);
                    }
                    Err(err) => {
                        eprintln!("cover: {err}");
                        state.errored.insert(key);
                    }
                }
            });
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
        rgba(0x0000001A)
    } else {
        rgba(0xFFFFFF1A)
    };
    div()
        .relative()
        .flex_none()
        .w(u(w))
        .h(u(h))
        .rounded(u(8.0))
        .overflow_hidden()
        .border_1()
        .border_color(border)
        .bg(crate::rgb(CLR_BG))
        .shadow_sm()
        .map(|d| match image {
            Some(pic) => d.child(img(pic).size_full().object_fit(ObjectFit::Cover)),
            None => d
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
                    .px(u(6.0))
                    .rounded(u(5.0))
                    .border_1()
                    .border_color(crate::rgb(CLR_LINE))
                    .bg(rgba((CLR_BG << 8) | 0xE0))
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
