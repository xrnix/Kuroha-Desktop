//! Bounded LRU texture cache for decoded covers and reader pages, plus image decoders.

use gpui::RenderImage;
use image::DynamicImage;
use image::imageops::FilterType;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub const TEXTURE_BUDGET_BYTES: usize = 96 * 1024 * 1024;
pub const COVER_BUDGET_BYTES: usize = 24 * 1024 * 1024;
pub const STRIP_TILE_HEIGHT: u32 = 4096;

pub type TiledPicture = Arc<Vec<Arc<RenderImage>>>;

pub fn tiled_dimensions(pic: &TiledPicture) -> (u32, u32) {
    let w = pic.first().map_or(0, |tile| tile.size(0).width.0 as u32);
    let h = pic.iter().map(|tile| tile.size(0).height.0 as u32).sum();
    (w, h)
}

struct CacheSlot {
    pic: TiledPicture,
    byte_len: usize,
    tick: u64,
    cover: bool,
}

pub struct TextureCache {
    limit_bytes: usize,
    total_bytes: usize,
    cover_bytes: usize,
    seq: u64,
    map: HashMap<String, CacheSlot>,
    drops: Vec<Arc<RenderImage>>,
}

impl TextureCache {
    pub fn new(budget: usize) -> Self {
        Self {
            limit_bytes: budget,
            total_bytes: 0,
            cover_bytes: 0,
            seq: 0,
            map: HashMap::new(),
            drops: Vec::new(),
        }
    }

    pub fn take_drops(&mut self) -> Vec<Arc<RenderImage>> {
        std::mem::take(&mut self.drops)
    }

    pub fn queue_drops(&mut self, tiles: Vec<Arc<RenderImage>>) {
        self.drops.extend(tiles);
    }

    pub fn get(&mut self, key: &str) -> Option<TiledPicture> {
        self.seq += 1;
        let now = self.seq;
        self.map.get_mut(key).map(|slot| {
            slot.tick = now;
            slot.pic.clone()
        })
    }

    pub fn contains(&self, key: &str) -> bool {
        self.map.contains_key(key)
    }

    pub fn insert(&mut self, key: String, picture: TiledPicture) -> Vec<Arc<RenderImage>> {
        self.insert_keeping(key, picture, &[]).0
    }

    pub fn insert_keeping(
        &mut self,
        key: String,
        picture: TiledPicture,
        protected: &[&str],
    ) -> (Vec<Arc<RenderImage>>, Vec<String>) {
        let mut removed_imgs: Vec<Arc<RenderImage>> = self
            .remove(&key)
            .into_iter()
            .flat_map(|p| p.to_vec())
            .collect();
        let mut removed_keys = Vec::new();

        self.seq += 1;
        let byte_len: usize = picture
            .iter()
            .map(|t| t.as_bytes(0).map_or(0, <[u8]>::len))
            .sum();
        let is_cover = !key.starts_with("page:");

        self.total_bytes += byte_len;
        if is_cover {
            self.cover_bytes += byte_len;
        }

        self.map.insert(
            key.clone(),
            CacheSlot {
                pic: picture,
                byte_len,
                tick: self.seq,
                cover: is_cover,
            },
        );

        if is_cover {
            self.evict_while(
                &key,
                protected,
                |s| s.cover_bytes > COVER_BUDGET_BYTES,
                true,
                &mut removed_imgs,
                &mut removed_keys,
            );
        }

        self.evict_while(
            &key,
            protected,
            |s| s.total_bytes > s.limit_bytes && s.map.len() > 1,
            false,
            &mut removed_imgs,
            &mut removed_keys,
        );

        (removed_imgs, removed_keys)
    }

    fn evict_while(
        &mut self,
        keep_key: &str,
        protected: &[&str],
        cond: fn(&Self) -> bool,
        covers_only: bool,
        out_imgs: &mut Vec<Arc<RenderImage>>,
        out_keys: &mut Vec<String>,
    ) {
        while cond(self) {
            let victim = self
                .map
                .iter()
                .filter(|(k, slot)| {
                    (!covers_only || slot.cover)
                        && **k != keep_key
                        && !protected.contains(&k.as_str())
                })
                .min_by_key(|(_, slot)| slot.tick)
                .map(|(k, _)| k.clone());
            let Some(victim_key) = victim else { break };
            if let Some(pic) = self.remove(&victim_key) {
                out_imgs.extend(pic.iter().cloned());
                out_keys.push(victim_key);
            }
        }
    }

    pub fn remove(&mut self, key: &str) -> Option<TiledPicture> {
        self.map.remove(key).map(|slot| {
            self.total_bytes = self.total_bytes.saturating_sub(slot.byte_len);
            if slot.cover {
                self.cover_bytes = self.cover_bytes.saturating_sub(slot.byte_len);
            }
            slot.pic
        })
    }

    pub fn cache_used_bytes(&self) -> usize {
        self.total_bytes
    }

    pub fn bytes_matching(&self, prefix: &str) -> usize {
        self.map
            .iter()
            .filter(|(k, _)| k.starts_with(prefix))
            .map(|(_, s)| s.byte_len)
            .sum()
    }

    pub fn budget_bytes(&self) -> usize {
        self.limit_bytes
    }
}

static DECODE_GATE: async_lock::Semaphore = async_lock::Semaphore::new(2);

pub async fn decode_img_file(
    path: PathBuf,
    transform: impl FnOnce(DynamicImage) -> Vec<DynamicImage>,
) -> Result<TiledPicture, String> {
    let raw = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()));
    let _ = std::fs::remove_file(&path);
    decode_img_bytes(raw?, transform).await
}

pub async fn decode_img_bytes(
    bytes: Vec<u8>,
    transform: impl FnOnce(DynamicImage) -> Vec<DynamicImage>,
) -> Result<TiledPicture, String> {
    let _guard = DECODE_GATE.acquire().await;
    let decoded = decode_raw_image(&bytes)?;
    drop(bytes);
    let gpu_tiles: Vec<Arc<RenderImage>> = transform(decoded).into_iter().map(into_gpu_tile).collect();
    crate::reclaim_thread_memory();
    Ok(Arc::new(gpu_tiles))
}

fn decode_raw_image(bytes: &[u8]) -> Result<DynamicImage, String> {
    if image::guess_format(bytes).is_ok_and(|fmt| fmt == image::ImageFormat::Avif) {
        return decode_avif_bytes(bytes);
    }
    image::load_from_memory(bytes).map_err(|e| format!("not an image ({e})"))
}

fn decode_avif_bytes(bytes: &[u8]) -> Result<DynamicImage, String> {
    use avif_decode::{Decoder, Image};
    let img = Decoder::from_avif(bytes)
        .and_then(|d| d.to_image())
        .map_err(|e| format!("not an image ({e})"))?;

    let (w, h, rgba) = match img {
        Image::Rgb8(buf) => {
            let mut out = Vec::with_capacity(buf.width() * buf.height() * 4);
            buf.pixels()
                .for_each(|p| out.extend_from_slice(&[p.r, p.g, p.b, 255]));
            (buf.width(), buf.height(), out)
        }
        Image::Rgba8(buf) => {
            let mut out = Vec::with_capacity(buf.width() * buf.height() * 4);
            buf.pixels()
                .for_each(|p| out.extend_from_slice(&[p.r, p.g, p.b, p.a]));
            (buf.width(), buf.height(), out)
        }
        Image::Gray8(buf) => {
            let mut out = Vec::with_capacity(buf.width() * buf.height() * 4);
            buf.pixels().for_each(|p| {
                let v = p.value();
                out.extend_from_slice(&[v, v, v, 255]);
            });
            (buf.width(), buf.height(), out)
        }
        Image::Rgb16(buf) => {
            let mut out = Vec::with_capacity(buf.width() * buf.height() * 4);
            buf.pixels().for_each(|p| {
                out.extend_from_slice(&[(p.r >> 8) as u8, (p.g >> 8) as u8, (p.b >> 8) as u8, 255]);
            });
            (buf.width(), buf.height(), out)
        }
        Image::Rgba16(buf) => {
            let mut out = Vec::with_capacity(buf.width() * buf.height() * 4);
            buf.pixels().for_each(|p| {
                out.extend_from_slice(&[
                    (p.r >> 8) as u8,
                    (p.g >> 8) as u8,
                    (p.b >> 8) as u8,
                    (p.a >> 8) as u8,
                ]);
            });
            (buf.width(), buf.height(), out)
        }
        Image::Gray16(buf) => {
            let mut out = Vec::with_capacity(buf.width() * buf.height() * 4);
            buf.pixels().for_each(|p| {
                let v = (p.value() >> 8) as u8;
                out.extend_from_slice(&[v, v, v, 255]);
            });
            (buf.width(), buf.height(), out)
        }
    };

    image::RgbaImage::from_raw(w as u32, h as u32, rgba)
        .map(DynamicImage::ImageRgba8)
        .ok_or_else(|| "invalid AVIF dimensions".into())
}

pub fn fill(w: u32, h: u32) -> impl FnOnce(DynamicImage) -> Vec<DynamicImage> {
    move |img| {
        let scale = (w as f64 / img.width() as f64).max(h as f64 / img.height() as f64);
        let sw = (img.width() as f64 * scale).ceil() as u32;
        let sh = (img.height() as f64 * scale).ceil() as u32;
        let resized = if scale < 1.0 {
            img.thumbnail_exact(sw.max(w), sh.max(h))
        } else {
            img.resize_exact(sw, sh, FilterType::Triangle)
        };
        let ox = resized.width().saturating_sub(w) / 2;
        let oy = resized.height().saturating_sub(h) / 2;
        vec![resized.crop_imm(ox, oy, w, h)]
    }
}

pub fn fit(w: u32, h: u32) -> impl FnOnce(DynamicImage) -> Vec<DynamicImage> {
    move |img| {
        vec![if img.width() > w || img.height() > h {
            img.thumbnail(w, h)
        } else {
            img
        }]
    }
}

pub fn compute_fit_width(w: u32) -> impl FnOnce(DynamicImage) -> Vec<DynamicImage> {
    move |img| {
        let scaled = if img.width() > w {
            img.thumbnail(w, u32::MAX)
        } else {
            img
        };
        if scaled.height() <= STRIP_TILE_HEIGHT {
            return vec![scaled];
        }
        (0..scaled.height())
            .step_by(STRIP_TILE_HEIGHT as usize)
            .map(|y| {
                let slice_h = STRIP_TILE_HEIGHT.min(scaled.height() - y);
                scaled.crop_imm(0, y, scaled.width(), slice_h)
            })
            .collect()
    }
}

fn into_gpu_tile(img: DynamicImage) -> Arc<RenderImage> {
    let mut bgra = img.into_rgba8();
    for pixel in bgra.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(bgra)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_red(w: u32, h: u32) -> DynamicImage {
        DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(
            w,
            h,
            image::Rgba([255, 0, 0, 255]),
        ))
    }

    fn mk_pic(w: u32, h: u32) -> TiledPicture {
        Arc::new(vec![into_gpu_tile(mk_red(w, h))])
    }

    #[test]
    fn test_avif_cover_decoding() {
        let img = decode_raw_image(include_bytes!("../../testdata/red.avif"))
            .unwrap()
            .to_rgba8();
        assert_eq!(img.dimensions(), (16, 24));
        let p = img.get_pixel(8, 12);
        assert!(p[0] > 200 && p[1] < 60 && p[2] < 60 && p[3] == 255, "{p:?}");
    }

    #[test]
    fn test_lru_budget_eviction() {
        let tile = 10 * 10 * 4;
        let mut cache = TextureCache::new(3 * tile);
        assert!(cache.insert("a".into(), mk_pic(10, 10)).is_empty());
        assert!(cache.insert("b".into(), mk_pic(10, 10)).is_empty());
        assert!(cache.insert("c".into(), mk_pic(10, 10)).is_empty());
        cache.get("a");
        let evicted = cache.insert("d".into(), mk_pic(10, 10));
        assert_eq!(evicted.len(), 1);
        assert!(!cache.contains("b") && cache.contains("a") && cache.contains("c") && cache.contains("d"));
        assert_eq!(cache.cache_used_bytes(), 3 * tile);
    }

    #[test]
    fn test_oversized_texture_retains_solo() {
        let mut cache = TextureCache::new(100);
        cache.insert("small".into(), mk_pic(2, 2));
        let evicted = cache.insert("big".into(), mk_pic(50, 50));
        assert_eq!(evicted.len(), 1);
        assert!(cache.contains("big"));
    }

    #[test]
    fn test_cache_key_overwrite() {
        let mut cache = TextureCache::new(1 << 20);
        cache.insert("a".into(), mk_pic(10, 10));
        let prev = cache.insert("a".into(), mk_pic(20, 20));
        assert_eq!(prev.len(), 1);
        assert_eq!(cache.cache_used_bytes(), 20 * 20 * 4);
    }

    #[test]
    fn test_image_decode_and_rgba_conversion() {
        let pic: TiledPicture = Arc::new(
            fill(336, 504)(mk_red(1000, 1500))
                .into_iter()
                .map(into_gpu_tile)
                .collect(),
        );
        assert_eq!(tiled_dimensions(&pic), (336, 504));
        assert_eq!(&pic[0].as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
        assert_eq!(fit(800, 800)(mk_red(1000, 1500))[0].height(), 800);
        assert_eq!(fit(4000, 4000)(mk_red(1000, 1500))[0].width(), 1000);
    }

    #[test]
    fn test_tall_strip_gpu_tiling() {
        let tiles = compute_fit_width(720)(mk_red(800, 10_000));
        assert!(tiles.iter().all(|t| t.width() == 720 && t.height() <= STRIP_TILE_HEIGHT));
        assert_eq!(tiles.iter().map(|t| t.height()).sum::<u32>(), 9000);
        assert_eq!(compute_fit_width(720)(mk_red(500, 700)).len(), 1);
    }
}
