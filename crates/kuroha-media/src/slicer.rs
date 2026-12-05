use crate::error::{Error, Result};
use crate::upscale::UpscalePreset;
use fast_image_resize::images::Image as FirImage;
use fast_image_resize::{FilterType, PixelType, ResizeAlg, ResizeOptions, Resizer};
use zune_core::bytestream::ZCursor;
use zune_core::colorspace::ColorSpace;
use zune_core::options::DecoderOptions;
use zune_image::codecs::ImageFormat;
use zune_image::image::Image as ZuneImage;

/// Width, height and unpremultiplied `RGBA_8888` pixels of one reader tile.
///
/// `pixels.len() == width * height * 4`, i.e. `stride == width * 4`, which is exactly what
/// `Image.makeRaster(ImageInfo(..., ColorType.RGBA_8888, ColorAlphaType.UNPREMUL), ...)` expects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tile {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u8>,
}

/// Decode `bytes` and cut the result into tiles of at most `max_tile_height` rows.
///
/// A page that already fits into one tile comes back as a single element, so callers do not need a
/// special case for normal (non-webtoon) pages. Alpha is never premultiplied here: the JVM side
/// uploads these bytes as `RGBA_8888`/`UNPREMUL` straight into Skia.
pub fn decode_and_slice(bytes: &[u8], max_tile_height: u32) -> Result<Vec<Tile>> {
    let (width, height, pixels) = decode_rgba(bytes)?;
    slice_rgba(width, height, pixels, max_tile_height)
}

/// Decode, run the optional GPU Anime4K-style pass and slice. A missing/incompatible GPU adapter
/// is a clean passthrough, never a page failure.
pub fn decode_and_slice_upscaled(
    bytes: &[u8],
    max_tile_height: u32,
    preset: UpscalePreset,
) -> Result<Vec<Tile>> {
    let (width, height, pixels) = decode_rgba(bytes)?;
    let (width, height, pixels) = crate::upscale::upscale(width, height, pixels, preset)?;
    slice_rgba(width, height, pixels, max_tile_height)
}

/// Decode any supported image container into tightly packed unpremultiplied RGBA.
///
/// `zune-image` runs JPEG/PNG/WebP/JPEG-XL decoding on its own SIMD paths and, unlike the `image`
/// crate, produces interleaved RGBA without a second conversion pass. Only the first frame is
/// returned: comic pages are static, and an animated WebP cover should not multiply the memory.
pub fn decode_rgba(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    if bytes.is_empty() {
        return Err(Error::Corrupt("empty image payload".to_owned()));
    }
    // Atsumaru (and other CDNs that negotiate on Accept) serve roughly every other page as AVIF.
    // zune-image has no AV1 decoder, so route ISO-BMFF payloads through `image`'s dav1d-backed
    // AVIF path instead of letting them fail as "unknown format" and surface as a broken page.
    if is_iso_bmff(bytes) {
        return decode_avif(bytes);
    }
    let mut image = ZuneImage::read(ZCursor::new(bytes), DecoderOptions::default())
        .map_err(|error| Error::Zune(error.to_string()))?;
    if image.colorspace() != ColorSpace::RGBA {
        image
            .convert_color(ColorSpace::RGBA)
            .map_err(|error| Error::Zune(error.to_string()))?;
    }
    let (width, height) = image.dimensions();
    if width == 0 || height == 0 {
        return Err(Error::Corrupt("decoded image has zero dimensions".to_owned()));
    }
    let mut frames = image.flatten_to_u8();
    let frame = if frames.len() == 1 {
        frames.pop().expect("one frame")
    } else {
        frames
            .into_iter()
            .next()
            .ok_or_else(|| Error::Corrupt("decoded image has no frames".to_owned()))?
    };
    let expected = width
        .checked_mul(height)
        .and_then(|pixels| pixels.checked_mul(4))
        .ok_or_else(|| Error::Corrupt(format!("image dimensions {width}x{height} overflow")))?;
    if frame.len() < expected {
        return Err(Error::Corrupt(format!(
            "decoded {} bytes, expected {expected} for {width}x{height} RGBA",
            frame.len(),
        )));
    }
    let mut pixels = frame;
    pixels.truncate(expected);
    Ok((width as u32, height as u32, pixels))
}

/// ISO Base Media File ArchiveFormat (`ftyp` box at offset 4). AVIF, HEIF and MP4 share it.
fn is_iso_bmff(bytes: &[u8]) -> bool {
    bytes.len() >= 12 && &bytes[4..8] == b"ftyp"
}

/// AVIF/HEIF decode through `avif-decode` (pure Rust rav1d).
///
/// zune-image covers JPEG/PNG/WebP/JPEG-XL but has no AV1 decoder, and Skia in Skiko is built
/// without AVIF support, so without this path every AVIF page and cover fails to decode. A pure
/// Rust decoder also keeps the Windows/macOS packages free of a C dav1d build dependency.
fn decode_avif(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    use avif_decode::{Decoder, Image};

    let decoded = Decoder::from_avif(bytes)
        .and_then(|decoder| decoder.to_image())
        .map_err(|error| Error::Corrupt(format!("invalid AVIF: {error}")))?;
    let (width, height, pixels): (usize, usize, Vec<u8>) = match decoded {
        Image::Rgb8(image) => (
            image.width(),
            image.height(),
            image.pixels().flat_map(|p| [p.r, p.g, p.b, 255]).collect(),
        ),
        Image::Rgba8(image) => (
            image.width(),
            image.height(),
            image.pixels().flat_map(|p| [p.r, p.g, p.b, p.a]).collect(),
        ),
        Image::Gray8(image) => (
            image.width(),
            image.height(),
            image.pixels().flat_map(|p| [p.value(), p.value(), p.value(), 255]).collect(),
        ),
        Image::Rgb16(image) => (
            image.width(),
            image.height(),
            image.pixels().flat_map(|p| [(p.r >> 8) as u8, (p.g >> 8) as u8, (p.b >> 8) as u8, 255]).collect(),
        ),
        Image::Rgba16(image) => (
            image.width(),
            image.height(),
            image.pixels().flat_map(|p| [(p.r >> 8) as u8, (p.g >> 8) as u8, (p.b >> 8) as u8, (p.a >> 8) as u8]).collect(),
        ),
        Image::Gray16(image) => (
            image.width(),
            image.height(),
            image.pixels().flat_map(|p| [(p.value() >> 8) as u8; 3].into_iter().chain([255])).collect(),
        ),
    };
    Ok((width as u32, height as u32, pixels))
}

/// Slice already decoded `RGBA_8888` pixels. Split out so the arithmetic is unit testable without
/// an image codec in the loop.
pub fn slice_rgba(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    max_tile_height: u32,
) -> Result<Vec<Tile>> {
    let stride = width as usize * 4;
    let expected = stride * height as usize;
    if pixels.len() != expected {
        return Err(Error::Corrupt(format!(
            "pixel buffer is {} bytes, expected {expected} for {width}x{height}",
            pixels.len(),
        )));
    }
    let tile_height = max_tile_height.max(1);
    if height <= tile_height {
        return Ok(vec![Tile {
            width,
            height,
            pixels,
        }]);
    }

    let mut tiles = Vec::with_capacity(height.div_ceil(tile_height) as usize);
    let mut y = 0u32;
    while y < height {
        let rows = tile_height.min(height - y);
        let start = y as usize * stride;
        let end = start + rows as usize * stride;
        tiles.push(Tile {
            width,
            height: rows,
            pixels: pixels[start..end].to_vec(),
        });
        y += rows;
    }
    Ok(tiles)
}

/// Downscale `RGBA_8888` pixels to exactly `width`x`height` with a SIMD Lanczos3 kernel.
pub fn resize_rgba(
    width: u32,
    height: u32,
    pixels: &[u8],
    target_width: u32,
    target_height: u32,
) -> Result<Vec<u8>> {
    if width == 0 || height == 0 || target_width == 0 || target_height == 0 {
        return Err(Error::Corrupt("cannot resize a zero-sized image".to_owned()));
    }
    let src = FirImage::from_vec_u8(width, height, pixels.to_vec(), PixelType::U8x4)
        .map_err(|error| Error::Resize(error.to_string()))?;
    let mut dst = FirImage::new(target_width, target_height, PixelType::U8x4);
    let options = ResizeOptions::new().resize_alg(ResizeAlg::Convolution(FilterType::Lanczos3));
    Resizer::new()
        .resize(&src, &mut dst, &options)
        .map_err(|error| Error::Resize(error.to_string()))?;
    Ok(dst.into_vec())
}

/// Render one encoded page into a cover thumbnail, preserving its aspect ratio inside
/// `max_width`x`max_height` and encoding lossless WebP.
pub fn thumbnail(bytes: &[u8], max_width: u32, max_height: u32) -> Result<Vec<u8>> {
    let (width, height, pixels) = decode_rgba(bytes)?;
    let (target_width, target_height) = fit_within(width, height, max_width.max(1), max_height.max(1));
    let pixels = if (target_width, target_height) == (width, height) {
        pixels
    } else {
        resize_rgba(width, height, &pixels, target_width, target_height)?
    };
    let image = ZuneImage::from_u8(
        &pixels,
        target_width as usize,
        target_height as usize,
        ColorSpace::RGBA,
    );
    image
        .write_to_vec(ImageFormat::WEBP)
        .map_err(|error| Error::Zune(error.to_string()))
}

/// Render many encoded pages into cover thumbnails in parallel across the rayon pool.
///
/// Used by the local-library scanner when a folder import produces dozens of covers at once; the
/// per-image Lanczos3 resize stays SIMD, and rayon spreads independent pages over the cores.
pub fn thumbnail_batch(items: &[Vec<u8>], max_width: u32, max_height: u32) -> Result<Vec<Vec<u8>>> {
    use rayon::prelude::*;
    items
        .par_iter()
        .map(|bytes| thumbnail(bytes, max_width, max_height))
        .collect()
}

/// Largest `(width, height)` that fits into the box while keeping the source aspect ratio.
///
/// Never upscales: a page smaller than the box keeps its native size.
pub fn fit_within(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    if width <= max_width && height <= max_height {
        return (width.max(1), height.max(1));
    }
    let scale = f64::from(max_width) / f64::from(width);
    let scale_y = f64::from(max_height) / f64::from(height);
    let scale = scale.min(scale_y);
    let target_width = (f64::from(width) * scale).round().max(1.0) as u32;
    let target_height = (f64::from(height) * scale).round().max(1.0) as u32;
    (target_width.min(max_width), target_height.min(max_height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::GenericImageView;

    fn checkerboard(width: u32, height: u32) -> Vec<u8> {
        let mut pixels = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                pixels.push((x * 16) as u8);
                pixels.push((y * 8) as u8);
                pixels.push(0x40);
                pixels.push(if (x + y) % 2 == 0 { 0xFF } else { 0x80 });
            }
        }
        pixels
    }

    fn png_bytes(width: u32, height: u32) -> Vec<u8> {
        use image::{ExtendedColorType, ImageEncoder};
        let pixels = checkerboard(width, height);
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png)
            .write_image(&pixels, width, height, ExtendedColorType::Rgba8)
            .unwrap();
        png
    }

    #[test]
    fn single_tile_keeps_original_pixels() {
        let pixels = checkerboard(4, 10);
        let tiles = slice_rgba(4, 10, pixels.clone(), 2048).unwrap();
        assert_eq!(tiles.len(), 1);
        assert_eq!(tiles[0].width, 4);
        assert_eq!(tiles[0].height, 10);
        assert_eq!(tiles[0].pixels, pixels);
    }

    #[test]
    fn tall_page_is_cut_into_contiguous_tiles() {
        let width = 4u32;
        let height = 10u32;
        let pixels = checkerboard(width, height);
        let stride = width as usize * 4;

        let tiles = slice_rgba(width, height, pixels.clone(), 4).unwrap();

        assert_eq!(tiles.len(), 3);
        assert_eq!(tiles.iter().map(|t| t.height).sum::<u32>(), height);
        assert_eq!(tiles[0].height, 4);
        assert_eq!(tiles[1].height, 4);
        assert_eq!(tiles[2].height, 2);
        for tile in &tiles {
            assert_eq!(tile.width, width);
            assert_eq!(tile.pixels.len(), stride * tile.height as usize);
        }
        // Tile 2 starts exactly at source row 4 and tile 3 at row 8.
        assert_eq!(&tiles[1].pixels[..stride], &pixels[4 * stride..5 * stride]);
        assert_eq!(&tiles[2].pixels[..stride], &pixels[8 * stride..9 * stride]);
    }

    #[test]
    fn zero_tile_height_is_treated_as_one_row() {
        let tiles = slice_rgba(1, 3, checkerboard(1, 3), 0).unwrap();
        assert_eq!(tiles.len(), 3);
        assert!(tiles.iter().all(|t| t.height == 1));
    }

    #[test]
    fn wrong_buffer_size_is_rejected() {
        let error = slice_rgba(2, 2, vec![0; 15], 2048).unwrap_err();
        assert!(error.to_string().contains("expected 16"));
    }

    #[test]
    fn png_round_trip_preserves_rgba() {
        let width = 8u32;
        let height = 32u32;
        let pixels = checkerboard(width, height);
        let png = png_bytes(width, height);

        let tiles = decode_and_slice(&png, 16).unwrap();
        assert_eq!(tiles.len(), 2);
        assert_eq!(tiles[0].width, width);
        assert_eq!(tiles[0].height, 16);
        assert_eq!(tiles[1].height, 16);
        assert_eq!(tiles[0].pixels, pixels[..width as usize * 16 * 4]);
        assert_eq!(tiles[1].pixels, pixels[width as usize * 16 * 4..]);
    }

    #[test]
    fn decoding_returns_straight_alpha() {
        let (width, height, pixels) = decode_rgba(&png_bytes(2, 2)).unwrap();
        assert_eq!((width, height), (2, 2));
        assert_eq!(pixels.len(), 16);
        // Alpha of the first pixel survives decoding untouched.
        assert_eq!(pixels[3], 0xFF);
    }

    #[test]
    fn empty_payload_is_rejected() {
        assert!(decode_rgba(&[]).is_err());
    }

    #[test]
    fn resizing_produces_the_requested_size() {
        let pixels = checkerboard(16, 16);
        let resized = resize_rgba(16, 16, &pixels, 8, 4).unwrap();
        assert_eq!(resized.len(), 8 * 4 * 4);
    }

    #[test]
    fn thumbnails_are_webp_and_bounded() {
        let png = png_bytes(200, 300);
        let webp = thumbnail(&png, 320, 480).unwrap();
        assert!(webp.starts_with(b"RIFF"), "thumbnail is not WebP");
        let decoded = image::load_from_memory(&webp).unwrap();
        assert_eq!(decoded.dimensions(), (200, 300));
    }

    #[test]
    fn test_slicer_thumbnail_aspect() {
        let png = png_bytes(640, 960);
        let webp = thumbnail(&png, 320, 480).unwrap();
        let decoded = image::load_from_memory(&webp).unwrap();
        assert_eq!(decoded.dimensions(), (320, 480));
    }

    #[test]
    fn batch_thumbnails_preserve_order_and_shape() {
        let pages = vec![png_bytes(640, 960), png_bytes(200, 300), png_bytes(1000, 200)];
        let webps = thumbnail_batch(&pages, 320, 480).unwrap();
        assert_eq!(webps.len(), pages.len());
        let dimensions: Vec<(u32, u32)> = webps
            .iter()
            .map(|webp| image::load_from_memory(webp).unwrap().dimensions())
            .collect();
        assert_eq!(dimensions, vec![(320, 480), (200, 300), (320, 64)]);
        assert!(webps.iter().all(|webp| webp.starts_with(b"RIFF")));
    }

    #[test]
    fn test_slicer_avif_decode() {
        // Atsumaru serves about half its pages as AVIF; the JVM has no AVIF decoder at all.
        let bytes = include_bytes!("../../../desktop/testdata/avif-page.avif");
        let (width, height, pixels) = decode_rgba(bytes).unwrap();
        assert_eq!((width, height), (900, 1525));
        assert_eq!(pixels.len(), (width * height * 4) as usize);
    }

    #[test]
    fn fit_within_never_upscales() {
        assert_eq!(fit_within(100, 100, 320, 480), (100, 100));
        assert_eq!(fit_within(640, 960, 320, 480), (320, 480));
        assert_eq!(fit_within(1000, 100, 320, 480), (320, 32));
    }
}
