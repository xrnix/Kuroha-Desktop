//! Bounded LRU texture cache for decoded covers and reader pages, plus SIMD image decoders.

use fast_image_resize::images::{Image as FirImage, ImageRef as FirImageRef};
use fast_image_resize::{FilterType as FirFilter, PixelType, ResizeAlg, ResizeOptions, Resizer};
use gpui::RenderImage;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

pub const TEXTURE_BUDGET_BYTES: usize = 72 * 1024 * 1024;
pub const COVER_BUDGET_BYTES: usize = 18 * 1024 * 1024;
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

static DECODE_GATE: async_lock::Semaphore = async_lock::Semaphore::new(1);
static COVER_DECODE_GATE: async_lock::Semaphore = async_lock::Semaphore::new(1);

/// Tightly-packed 8-bit BGRA image buffer (ready for GPUI's `RenderImage` without pixel swapping).
pub struct DecodedBgra {
    pub width: u32,
    pub height: u32,
    pub data: Vec<u8>,
}

pub async fn decode_img_file(
    path: PathBuf,
    transform: impl FnOnce(DecodedBgra) -> Vec<DecodedBgra>,
) -> Result<TiledPicture, String> {
    let raw = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()));
    let _ = std::fs::remove_file(&path);
    decode_img_bytes(raw?, transform).await
}

pub async fn decode_cover_file(
    path: PathBuf,
    transform: impl FnOnce(DecodedBgra) -> Vec<DecodedBgra>,
) -> Result<TiledPicture, String> {
    let raw = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()));
    let _ = std::fs::remove_file(&path);
    decode_cover_bytes(raw?, transform).await
}

pub async fn decode_img_bytes(
    bytes: Vec<u8>,
    transform: impl FnOnce(DecodedBgra) -> Vec<DecodedBgra>,
) -> Result<TiledPicture, String> {
    let _guard = DECODE_GATE.acquire().await;
    decode_with_transform(bytes, None, transform)
}

pub async fn decode_cover_bytes(
    bytes: Vec<u8>,
    transform: impl FnOnce(DecodedBgra) -> Vec<DecodedBgra>,
) -> Result<TiledPicture, String> {
    let _guard = COVER_DECODE_GATE.acquire().await;
    decode_with_transform(bytes, None, transform)
}

pub async fn decode_cover_fit_bytes(
    bytes: Vec<u8>,
    max_w: u32,
    max_h: u32,
    bg: &gpui::BackgroundExecutor,
) -> Result<TiledPicture, String> {
    let _guard = COVER_DECODE_GATE.acquire().await;
    let started = std::time::Instant::now();
    let result = decode_with_transform(bytes, Some((max_w, max_h)), fit(max_w, max_h));
    let elapsed = started.elapsed();
    if elapsed >= std::time::Duration::from_millis(2) {
        let pace = (elapsed * 2 + std::time::Duration::from_millis(8))
            .min(std::time::Duration::from_millis(75));
        bg.timer(pace).await;
    }
    result
}

fn decode_with_transform(
    bytes: Vec<u8>,
    fit_hint: Option<(u32, u32)>,
    transform: impl FnOnce(DecodedBgra) -> Vec<DecodedBgra>,
) -> Result<TiledPicture, String> {
    let decoded = decode_raw_bgra_hint(&bytes, fit_hint)?;
    let decoded_bytes = decoded.data.len();
    drop(bytes);
    let gpu_tiles: Vec<Arc<RenderImage>> = transform(decoded).into_iter().map(into_gpu_tile).collect();
    reclaim_decode_memory(decoded_bytes);
    Ok(Arc::new(gpu_tiles))
}

fn reclaim_decode_memory(decoded_bytes: usize) {
    crate::reclaim_thread_memory();
    #[cfg(target_os = "linux")]
    {
        static TRIM_ACCUM_BYTES: AtomicUsize = AtomicUsize::new(0);
        static LAST_TRIM_SECS: AtomicU64 = AtomicU64::new(0);
        let accum = TRIM_ACCUM_BYTES.fetch_add(decoded_bytes, Ordering::Relaxed) + decoded_bytes;
        if accum >= 2 * 1024 * 1024 {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs());
            let prev = LAST_TRIM_SECS.load(Ordering::Relaxed);
            if now >= prev.saturating_add(3)
                && LAST_TRIM_SECS
                    .compare_exchange(prev, now, Ordering::Relaxed, Ordering::Relaxed)
                    .is_ok()
            {
                TRIM_ACCUM_BYTES.store(0, Ordering::Relaxed);
                unsafe extern "C" {
                    fn malloc_trim(pad: usize) -> std::ffi::c_int;
                }
                unsafe {
                    malloc_trim(0);
                }
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    let _ = decoded_bytes;
}

#[cfg(test)]
fn decode_raw_bgra(bytes: &[u8]) -> Result<DecodedBgra, String> {
    decode_raw_bgra_hint(bytes, None)
}

fn decode_raw_bgra_hint(bytes: &[u8], fit_hint: Option<(u32, u32)>) -> Result<DecodedBgra, String> {
    #[cfg(target_os = "linux")]
    if let Some(bgra) = decode_libwebp_bgra(bytes, fit_hint) {
        return Ok(bgra);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = fit_hint;
    if image::guess_format(bytes).is_ok_and(|fmt| fmt == image::ImageFormat::Avif) {
        return decode_avif_bgra(bytes);
    }
    let img = image::load_from_memory(bytes).map_err(|e| format!("not an image ({e})"))?;
    let mut rgba = img.into_rgba8();
    let (w, h) = rgba.dimensions();
    for pixel in rgba.pixels_mut() {
        pixel.0.swap(0, 2);
    }
    Ok(DecodedBgra {
        width: w,
        height: h,
        data: rgba.into_raw(),
    })
}

#[cfg(target_os = "linux")]
fn decode_libwebp_bgra(bytes: &[u8], fit_hint: Option<(u32, u32)>) -> Option<DecodedBgra> {
    use std::ffi::{c_char, c_int, c_void};
    use std::sync::OnceLock;

    if bytes.len() < 12 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return None;
    }

    const WEBP_DECODER_ABI_VERSION: c_int = 0x0210;
    const MODE_BGRA: c_int = 3;

    #[repr(C)]
    struct WebPBitstreamFeatures {
        width: c_int,
        height: c_int,
        has_alpha: c_int,
        has_animation: c_int,
        format: c_int,
        pad: [u32; 5],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WebPRGBABuffer {
        rgba: *mut u8,
        stride: c_int,
        size: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct WebPYUVABuffer {
        y: *mut u8,
        u: *mut u8,
        v: *mut u8,
        a: *mut u8,
        y_stride: c_int,
        u_stride: c_int,
        v_stride: c_int,
        a_stride: c_int,
        y_size: usize,
        u_size: usize,
        v_size: usize,
        a_size: usize,
    }

    #[repr(C)]
    union WebPDecBufferUnion {
        rgba: WebPRGBABuffer,
        yuva: WebPYUVABuffer,
    }

    #[repr(C)]
    struct WebPDecBuffer {
        colorspace: c_int,
        width: c_int,
        height: c_int,
        is_external_memory: c_int,
        u: WebPDecBufferUnion,
        pad: [u32; 4],
        private_memory: *mut u8,
    }

    #[repr(C)]
    struct WebPDecoderOptions {
        bypass_filtering: c_int,
        no_fancy_upsampling: c_int,
        use_cropping: c_int,
        crop_left: c_int,
        crop_top: c_int,
        crop_width: c_int,
        crop_height: c_int,
        use_scaling: c_int,
        scaled_width: c_int,
        scaled_height: c_int,
        use_threads: c_int,
        dithering_strength: c_int,
        flip: c_int,
        alpha_dithering_strength: c_int,
        pad: [u32; 5],
    }

    #[repr(C)]
    struct WebPDecoderConfig {
        input: WebPBitstreamFeatures,
        output: WebPDecBuffer,
        options: WebPDecoderOptions,
    }

    type GetInfoFn = unsafe extern "C" fn(*const u8, usize, *mut c_int, *mut c_int) -> c_int;
    type DecodeBgraIntoFn =
        unsafe extern "C" fn(*const u8, usize, *mut u8, usize, c_int) -> *mut u8;
    type InitConfigFn = unsafe extern "C" fn(*mut WebPDecoderConfig, c_int) -> c_int;
    type DecodeFn = unsafe extern "C" fn(*const u8, usize, *mut WebPDecoderConfig) -> c_int;
    type FreeDecBufFn = unsafe extern "C" fn(*mut WebPDecBuffer);

    struct LibWebpApi {
        get_info: GetInfoFn,
        decode_bgra_into: DecodeBgraIntoFn,
        init_config: Option<InitConfigFn>,
        decode: Option<DecodeFn>,
        free_dec_buf: Option<FreeDecBufFn>,
    }

    static API: OnceLock<Option<LibWebpApi>> = OnceLock::new();
    let api = API
        .get_or_init(|| {
            unsafe extern "C" {
                fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
                fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
            }
            const RTLD_LAZY: c_int = 1;
            let handle = unsafe {
                let h = dlopen(c"libwebpdecoder.so.3".as_ptr(), RTLD_LAZY);
                if !h.is_null() {
                    h
                } else {
                    dlopen(c"libwebp.so.7".as_ptr(), RTLD_LAZY)
                }
            };
            if handle.is_null() {
                return None;
            }
            let get_info_sym = unsafe { dlsym(handle, c"WebPGetInfo".as_ptr()) };
            let decode_sym = unsafe { dlsym(handle, c"WebPDecodeBGRAInto".as_ptr()) };
            if get_info_sym.is_null() || decode_sym.is_null() {
                return None;
            }
            let init_sym = unsafe { dlsym(handle, c"WebPInitDecoderConfigInternal".as_ptr()) };
            let adv_sym = unsafe { dlsym(handle, c"WebPDecode".as_ptr()) };
            let free_sym = unsafe { dlsym(handle, c"WebPFreeDecBuffer".as_ptr()) };
            Some(LibWebpApi {
                get_info: unsafe { std::mem::transmute::<*mut c_void, GetInfoFn>(get_info_sym) },
                decode_bgra_into: unsafe {
                    std::mem::transmute::<*mut c_void, DecodeBgraIntoFn>(decode_sym)
                },
                init_config: (!init_sym.is_null())
                    .then(|| unsafe { std::mem::transmute::<*mut c_void, InitConfigFn>(init_sym) }),
                decode: (!adv_sym.is_null())
                    .then(|| unsafe { std::mem::transmute::<*mut c_void, DecodeFn>(adv_sym) }),
                free_dec_buf: (!free_sym.is_null())
                    .then(|| unsafe { std::mem::transmute::<*mut c_void, FreeDecBufFn>(free_sym) }),
            })
        })
        .as_ref()?;

    let mut w: c_int = 0;
    let mut h: c_int = 0;
    let ok = unsafe { (api.get_info)(bytes.as_ptr(), bytes.len(), &mut w, &mut h) };
    if ok == 0 || w <= 0 || h <= 0 {
        return None;
    }
    let src_w = w as u32;
    let src_h = h as u32;

    if let (Some((max_w, max_h)), Some(init_fn), Some(decode_fn), Some(free_fn)) =
        (fit_hint, api.init_config, api.decode, api.free_dec_buf)
        && (src_w > max_w || src_h > max_h)
    {
        let max_w = max_w.max(1);
        let max_h = max_h.max(1);
        let scale = (max_w as f64 / src_w as f64).min(max_h as f64 / src_h as f64);
        let dw = ((src_w as f64 * scale).round() as u32).clamp(1, max_w);
        let dh = ((src_h as f64 * scale).round() as u32).clamp(1, max_h);
        let stride_usize = (dw as usize).checked_mul(4)?;
        let stride = c_int::try_from(stride_usize).ok()?;
        let total = stride_usize.checked_mul(dh as usize)?;
        if total <= 256 * 1024 * 1024 {
            let mut cfg: WebPDecoderConfig = unsafe { std::mem::zeroed() };
            if unsafe { init_fn(&mut cfg, WEBP_DECODER_ABI_VERSION) } != 0 {
                let mut data = vec![0u8; total];
                cfg.options.use_scaling = 1;
                cfg.options.scaled_width = dw as c_int;
                cfg.options.scaled_height = dh as c_int;
                cfg.options.no_fancy_upsampling = 1;
                cfg.output.colorspace = MODE_BGRA;
                cfg.output.is_external_memory = 1;
                cfg.output.u.rgba = WebPRGBABuffer {
                    rgba: data.as_mut_ptr(),
                    stride,
                    size: data.len(),
                };
                let status = unsafe { decode_fn(bytes.as_ptr(), bytes.len(), &mut cfg) };
                unsafe { free_fn(&mut cfg.output) };
                if status == 0 {
                    return Some(DecodedBgra {
                        width: dw,
                        height: dh,
                        data,
                    });
                }
            }
        }
    }

    let stride_usize = (src_w as usize).checked_mul(4)?;
    let stride = c_int::try_from(stride_usize).ok()?;
    let total = stride_usize.checked_mul(src_h as usize)?;
    if total > 256 * 1024 * 1024 {
        return None;
    }

    let mut data = vec![0u8; total];
    let res = unsafe {
        (api.decode_bgra_into)(
            bytes.as_ptr(),
            bytes.len(),
            data.as_mut_ptr(),
            data.len(),
            stride,
        )
    };
    if res.is_null() {
        return None;
    }
    Some(DecodedBgra {
        width: src_w,
        height: src_h,
        data,
    })
}

fn decode_avif_bgra(bytes: &[u8]) -> Result<DecodedBgra, String> {
    use avif_decode::{Decoder, Image};
    let img = Decoder::from_avif(bytes)
        .and_then(|d| d.to_image())
        .map_err(|e| format!("not an image ({e})"))?;

    let (w, h, bgra) = match img {
        Image::Rgb8(buf) => {
            let mut out = Vec::with_capacity(buf.width() * buf.height() * 4);
            buf.pixels()
                .for_each(|p| out.extend_from_slice(&[p.b, p.g, p.r, 255]));
            (buf.width(), buf.height(), out)
        }
        Image::Rgba8(buf) => {
            let mut out = Vec::with_capacity(buf.width() * buf.height() * 4);
            buf.pixels()
                .for_each(|p| out.extend_from_slice(&[p.b, p.g, p.r, p.a]));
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
                out.extend_from_slice(&[(p.b >> 8) as u8, (p.g >> 8) as u8, (p.r >> 8) as u8, 255]);
            });
            (buf.width(), buf.height(), out)
        }
        Image::Rgba16(buf) => {
            let mut out = Vec::with_capacity(buf.width() * buf.height() * 4);
            buf.pixels().for_each(|p| {
                out.extend_from_slice(&[
                    (p.b >> 8) as u8,
                    (p.g >> 8) as u8,
                    (p.r >> 8) as u8,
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

    Ok(DecodedBgra {
        width: w as u32,
        height: h as u32,
        data: bgra,
    })
}

fn resize_bgra(src: &DecodedBgra, dst_w: u32, dst_h: u32, crop: Option<(f64, f64, f64, f64)>) -> DecodedBgra {
    let dst_w = dst_w.max(1);
    let dst_h = dst_h.max(1);
    if crop.is_none() && src.width == dst_w && src.height == dst_h {
        return DecodedBgra {
            width: src.width,
            height: src.height,
            data: src.data.clone(),
        };
    }
    let Ok(src_view) = FirImageRef::new(src.width, src.height, &src.data, PixelType::U8x4) else {
        return DecodedBgra {
            width: src.width,
            height: src.height,
            data: src.data.clone(),
        };
    };
    let mut dst_img = FirImage::new(dst_w, dst_h, PixelType::U8x4);
    let mut opts = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FirFilter::Bilinear));
    if let Some((left, top, width, height)) = crop {
        opts = opts.crop(left, top, width, height);
    }
    let mut resizer = Resizer::new();
    let ok = resizer.resize(&src_view, &mut dst_img, &opts).is_ok();
    if ok {
        DecodedBgra {
            width: dst_w,
            height: dst_h,
            data: dst_img.into_vec(),
        }
    } else {
        DecodedBgra {
            width: src.width,
            height: src.height,
            data: src.data.clone(),
        }
    }
}

pub fn fill(w: u32, h: u32) -> impl FnOnce(DecodedBgra) -> Vec<DecodedBgra> {
    move |img| {
        let w = w.max(1);
        let h = h.max(1);
        let src_w = img.width.max(1) as f64;
        let src_h = img.height.max(1) as f64;
        let dst_ratio = w as f64 / h as f64;
        let src_ratio = src_w / src_h;
        let (crop_w, crop_h) = if src_ratio > dst_ratio {
            (src_h * dst_ratio, src_h)
        } else {
            (src_w, src_w / dst_ratio)
        };
        let left = ((src_w - crop_w) * 0.5).max(0.0);
        let top = ((src_h - crop_h) * 0.5).max(0.0);
        vec![resize_bgra(&img, w, h, Some((left, top, crop_w, crop_h)))]
    }
}

pub fn fit(w: u32, h: u32) -> impl FnOnce(DecodedBgra) -> Vec<DecodedBgra> {
    move |img| {
        let w = w.max(1);
        let h = h.max(1);
        if img.width <= w && img.height <= h {
            return vec![img];
        }
        let scale = (w as f64 / img.width as f64).min(h as f64 / img.height as f64);
        let dw = ((img.width as f64 * scale).round() as u32).clamp(1, w);
        let dh = ((img.height as f64 * scale).round() as u32).clamp(1, h);
        vec![resize_bgra(&img, dw, dh, None)]
    }
}

pub fn compute_fit_width(w: u32) -> impl FnOnce(DecodedBgra) -> Vec<DecodedBgra> {
    move |img| {
        let w = w.max(1);
        let scaled = if img.width > w {
            let dh = ((img.height as f64 * (w as f64 / img.width as f64)).round() as u32).max(1);
            resize_bgra(&img, w, dh, None)
        } else {
            img
        };
        if scaled.height <= STRIP_TILE_HEIGHT {
            return vec![scaled];
        }
        let row_bytes = scaled.width as usize * 4;
        (0..scaled.height)
            .step_by(STRIP_TILE_HEIGHT as usize)
            .map(|y| {
                let slice_h = STRIP_TILE_HEIGHT.min(scaled.height - y);
                let start = y as usize * row_bytes;
                let end = (y + slice_h) as usize * row_bytes;
                DecodedBgra {
                    width: scaled.width,
                    height: slice_h,
                    data: scaled.data[start..end].to_vec(),
                }
            })
            .collect()
    }
}

fn into_gpu_tile(bgra: DecodedBgra) -> Arc<RenderImage> {
    let buf = image::RgbaImage::from_raw(bgra.width, bgra.height, bgra.data)
        .expect("DecodedBgra dimensions match buffer length");
    Arc::new(RenderImage::new(vec![image::Frame::new(buf)]))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_red(w: u32, h: u32) -> DecodedBgra {
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            data.extend_from_slice(&[0, 0, 255, 255]); // BGRA red
        }
        DecodedBgra { width: w, height: h, data }
    }

    fn mk_pic(w: u32, h: u32) -> TiledPicture {
        Arc::new(vec![into_gpu_tile(mk_red(w, h))])
    }

    #[test]
    fn test_raw_cover_decoding() {
        let rgba = image::RgbaImage::from_pixel(16, 24, image::Rgba([255, 0, 0, 255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut buf, image::ImageFormat::Png)
            .unwrap();
        let img = decode_raw_bgra(&buf.into_inner()).unwrap();
        assert_eq!((img.width, img.height), (16, 24));
        let off = (12 * 16 + 8) * 4;
        let p = &img.data[off..off + 4]; // BGRA
        assert!(p[2] > 200 && p[1] < 60 && p[0] < 60 && p[3] == 255, "{p:?}");
    }

    #[test]
    fn test_webp_bgra_decoding() {
        let rgba = image::RgbaImage::from_pixel(16, 24, image::Rgba([255, 0, 0, 255]));
        let mut buf = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba8(rgba)
            .write_to(&mut buf, image::ImageFormat::WebP)
            .unwrap();
        let webp_bytes = buf.into_inner();
        #[cfg(target_os = "linux")]
        {
            let fast = decode_libwebp_bgra(&webp_bytes, None)
                .expect("system libwebpdecoder/libwebp should decode WebP on Linux");
            assert_eq!((fast.width, fast.height), (16, 24));
            assert_eq!(&fast.data[..4], &[0, 0, 255, 255]);

            let scaled = decode_libwebp_bgra(&webp_bytes, Some((8, 12)))
                .expect("system libwebp should support scaled WebP decoding on Linux");
            assert_eq!((scaled.width, scaled.height), (8, 12));
            assert_eq!(&scaled.data[..4], &[0, 0, 255, 255]);
        }
        let img = decode_raw_bgra(&webp_bytes).unwrap();
        assert_eq!((img.width, img.height), (16, 24));
        assert_eq!(&img.data[..4], &[0, 0, 255, 255]);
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
        assert_eq!(fit(800, 800)(mk_red(1000, 1500))[0].height, 800);
        assert_eq!(fit(4000, 4000)(mk_red(1000, 1500))[0].width, 1000);
    }

    #[test]
    fn test_tall_strip_gpu_tiling() {
        let tiles = compute_fit_width(720)(mk_red(800, 10_000));
        assert!(tiles.iter().all(|t| t.width == 720 && t.height <= STRIP_TILE_HEIGHT));
        assert_eq!(tiles.iter().map(|t| t.height).sum::<u32>(), 9000);
        assert_eq!(compute_fit_width(720)(mk_red(500, 700)).len(), 1);
    }
}
