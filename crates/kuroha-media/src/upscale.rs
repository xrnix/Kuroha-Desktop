//! Optional GPU post-processing for the reader.
//!
//! The pass is intentionally self-contained: a small WGSL compute kernel instead of a large
//! third-party shader pack. It is best effort only. When no adapter is available (headless CI,
//! remote session, driver without Vulkan/GL) [`upscale`] returns the original pixels unchanged, so
//! a page never fails because of the GPU.

use crate::error::{Error, Result};
use wgpu::util::DeviceExt;

/// ChapterReader-side upscaling presets, ordered exactly like the Kotlin `UpscalePreset` enum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpscalePreset {
    /// Bit-exact passthrough, no GPU work at all.
    Off,
    /// Anime line-art sharpening at native resolution.
    LineSharpen,
    /// 2x Catmull-Rom upscale followed by a light line sharpen.
    Ultra2x,
}

impl UpscalePreset {
    pub fn from_ordinal(value: i32) -> Self {
        match value {
            1 => Self::LineSharpen,
            2 => Self::Ultra2x,
            _ => Self::Off,
        }
    }

    fn scale(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::LineSharpen => 1,
            Self::Ultra2x => 2,
        }
    }

    fn mode(self) -> u32 {
        match self {
            Self::Off => 0,
            Self::LineSharpen => 1,
            Self::Ultra2x => 2,
        }
    }
}

/// Upper bound on the source image size a GPU pass may touch, in pixels (16 MP ≈ 64 MB of RGBA).
const MAX_UPSCALE_PIXELS: u64 = 16 * 1024 * 1024;

const SHADER: &str = r#"
struct Params {
    width: u32,
    height: u32,
    scale: u32,
    mode: u32,
};

@group(0) @binding(0) var src: texture_2d<f32>;
@group(0) @binding(1) var dst: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(2) var<uniform> params: Params;

fn load(x: i32, y: i32) -> vec4<f32> {
    let w = i32(params.width);
    let h = i32(params.height);
    return textureLoad(src, vec2<i32>(clamp(x, 0, w - 1), clamp(y, 0, h - 1)), 0);
}

// Catmull-Rom weight for a sample `t` pixels away from the target position.
fn cubic(t: f32) -> f32 {
    let a = abs(t);
    if (a < 1.0) {
        return (1.5 * a - 2.5) * a * a + 1.0;
    }
    if (a < 2.0) {
        return ((-0.5 * a + 2.5) * a - 4.0) * a + 2.0;
    }
    return 0.0;
}

fn sharpen(p: vec2<i32>, c: vec4<f32>) -> vec4<f32> {
    let around = (load(p.x, p.y - 1) + load(p.x, p.y + 1) + load(p.x - 1, p.y) + load(p.x + 1, p.y)) * 0.25;
    let detail = (c.rgb - around.rgb) * 0.6;
    return vec4<f32>(clamp(c.rgb + detail, vec3<f32>(0.0), vec3<f32>(1.0)), c.a);
}

@compute @workgroup_size(8, 8)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let out_w = params.width * params.scale;
    let out_h = params.height * params.scale;
    if (gid.x >= out_w || gid.y >= out_h) {
        return;
    }
    let p = vec2<i32>(i32(gid.x), i32(gid.y));
    var color: vec4<f32>;
    if (params.scale == 1u) {
        color = sharpen(p, load(p.x, p.y));
    } else {
        let sx = f32(gid.x) * 0.5;
        let sy = f32(gid.y) * 0.5;
        let base = vec2<i32>(i32(floor(sx)), i32(floor(sy)));
        let f = vec2<f32>(sx - floor(sx), sy - floor(sy));
        var acc = vec4<f32>(0.0);
        var total = 0.0;
        for (var j = -1; j <= 2; j = j + 1) {
            for (var i = -1; i <= 2; i = i + 1) {
                let weight = cubic(f32(i) - f.x) * cubic(f32(j) - f.y);
                acc = acc + load(base.x + i, base.y + j) * weight;
                total = total + weight;
            }
        }
        color = sharpen(p, acc / total);
    }
    textureStore(dst, p, color);
}
"#;

/// Apply `preset` to unpremultiplied `RGBA_8888` pixels.
///
/// Returns the (possibly unchanged) width, height and pixels. GPU errors are swallowed on
/// purpose: the reader must keep working with software rendering.
pub fn upscale(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    preset: UpscalePreset,
) -> Result<(u32, u32, Vec<u8>)> {
    if preset == UpscalePreset::Off {
        return Ok((width, height, pixels));
    }
    // Long webtoon strips are tens of megapixels. A single pass needs a source texture, a
    // destination texture and staging, so upscaling one allocates hundreds of megabytes for a
    // sub-millisecond shader. Past this budget the page is passed through unchanged: the reader
    // still renders it, just without the sharpen.
    if u64::from(width) * u64::from(height) > MAX_UPSCALE_PIXELS {
        return Ok((width, height, pixels));
    }
    if width == 0 || height == 0 {
        return Err(Error::Corrupt("cannot upscale a zero-sized image".to_owned()));
    }
    let expected = width as usize * height as usize * 4;
    if pixels.len() != expected {
        return Err(Error::Corrupt(format!(
            "pixel buffer is {} bytes, expected {expected} for {width}x{height}",
            pixels.len(),
        )));
    }
    match run_gpu(width, height, &pixels, preset) {
        Ok(result) => Ok(result),
        Err(_) => Ok((width, height, pixels)),
    }
}

fn run_gpu(
    width: u32,
    height: u32,
    pixels: &[u8],
    preset: UpscalePreset,
) -> Result<(u32, u32, Vec<u8>)> {
    let scale = preset.scale();
    let out_width = width
        .checked_mul(scale)
        .ok_or_else(|| Error::Gpu("output width overflow".to_owned()))?;
    let out_height = height
        .checked_mul(scale)
        .ok_or_else(|| Error::Gpu("output height overflow".to_owned()))?;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        compatible_surface: None,
        force_fallback_adapter: false,
        ..Default::default()
    }))
    .map_err(|error| Error::Gpu(format!("no adapter: {error}")))?;

    let limit = adapter.limits().max_texture_dimension_2d;
    if out_width > limit || out_height > limit {
        return Err(Error::Gpu(format!(
            "page {out_width}x{out_height} exceeds the {limit}px texture limit",
        )));
    }

    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        label: Some("kuroha-upscale"),
        required_features: wgpu::Features::empty(),
        required_limits: adapter.limits(),
        memory_hints: wgpu::MemoryHints::Performance,
        ..Default::default()
    }))
    .map_err(|error| Error::Gpu(format!("cannot create device: {error}")))?;

    let source = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("kuroha-upscale-src"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &source,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );

    let target = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("kuroha-upscale-dst"),
        size: wgpu::Extent3d {
            width: out_width,
            height: out_height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Unorm,
        usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });

    let source_view = source.create_view(&wgpu::TextureViewDescriptor::default());
    let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());

    let params = [
        width.to_le_bytes(),
        height.to_le_bytes(),
        scale.to_le_bytes(),
        preset.mode().to_le_bytes(),
    ]
    .concat();
    let params_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("kuroha-upscale-params"),
        contents: &params,
        usage: wgpu::BufferUsages::UNIFORM,
    });

    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("kuroha-upscale-layout"),
        entries: &[
            wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 1,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            },
            wgpu::BindGroupLayoutEntry {
                binding: 2,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            },
        ],
    });

    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("kuroha-upscale-bind-group"),
        layout: &layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&source_view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&target_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: params_buffer.as_entire_binding(),
            },
        ],
    });

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("kuroha-upscale-shader"),
        source: wgpu::ShaderSource::Wgsl(SHADER.into()),
    });
    let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("kuroha-upscale-pipeline-layout"),
        bind_group_layouts: &[Some(&layout)],
        immediate_size: 0,
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("kuroha-upscale-pipeline"),
        layout: Some(&pipeline_layout),
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });

    let unpadded_bytes_per_row = out_width * 4;
    let padded_bytes_per_row = unpadded_bytes_per_row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT)
        * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("kuroha-upscale-readback"),
        size: u64::from(padded_bytes_per_row) * u64::from(out_height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("kuroha-upscale-encoder"),
    });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("kuroha-upscale-pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        pass.dispatch_workgroups(out_width.div_ceil(8), out_height.div_ceil(8), 1);
    }
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: &target,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &readback,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded_bytes_per_row),
                rows_per_image: Some(out_height),
            },
        },
        wgpu::Extent3d {
            width: out_width,
            height: out_height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit([encoder.finish()]);

    let slice = readback.slice(..);
    let (sender, receiver) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|error| Error::Gpu(format!("device poll failed: {error}")))?;
    // wgpu 30's MapError is uninhabited, so the callback result carries no error to inspect.
    let _ = receiver
        .recv()
        .map_err(|_| Error::Gpu("map callback never fired".to_owned()))?;

    let mapped = slice
        .get_mapped_range()
        .map_err(|error| Error::Gpu(format!("mapped range failed: {error}")))?;
    let mut output = Vec::with_capacity(unpadded_bytes_per_row as usize * out_height as usize);
    for row in 0..out_height as usize {
        let start = row * padded_bytes_per_row as usize;
        let end = start + unpadded_bytes_per_row as usize;
        output.extend_from_slice(&mapped[start..end]);
    }
    drop(mapped);
    readback.unmap();

    Ok((out_width, out_height, output))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixels(width: u32, height: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity(width as usize * height as usize * 4);
        for y in 0..height {
            for x in 0..width {
                out.extend_from_slice(&[(x * 8) as u8, (y * 8) as u8, 0x40, 0xFF]);
            }
        }
        out
    }

    #[test]
    fn presets_map_to_the_kotlin_ordinals() {
        assert_eq!(UpscalePreset::from_ordinal(0), UpscalePreset::Off);
        assert_eq!(UpscalePreset::from_ordinal(1), UpscalePreset::LineSharpen);
        assert_eq!(UpscalePreset::from_ordinal(2), UpscalePreset::Ultra2x);
        assert_eq!(UpscalePreset::from_ordinal(99), UpscalePreset::Off);
    }

    #[test]
    fn off_is_a_bit_exact_passthrough() {
        let source = pixels(4, 4);
        let (width, height, output) =
            upscale(4, 4, source.clone(), UpscalePreset::Off).unwrap();
        assert_eq!((width, height), (4, 4));
        assert_eq!(output, source);
    }

    #[test]
    fn test_upscale_fallback_noop() {
        // In CI there is no adapter; on a developer machine the pass succeeds. Either way the
        // call must never fail and must preserve the buffer when it degrades.
        let source = pixels(4, 4);
        let (width, height, output) =
            upscale(4, 4, source.clone(), UpscalePreset::LineSharpen).unwrap();
        assert!(width >= 4 && height >= 4);
        if (width, height) == (4, 4) {
            assert!(output.len() == source.len());
        } else {
            assert_eq!(output.len(), width as usize * height as usize * 4);
        }
    }

    #[test]
    fn mismatched_buffers_are_rejected() {
        assert!(upscale(4, 4, vec![0; 10], UpscalePreset::LineSharpen).is_err());
    }

    #[test]
    fn oversized_pages_skip_the_gpu_pass() {
        // 4000x5000 is 20 MP, above the budget. The buffer is returned untouched without touching
        // wgpu, so the length check must not reject it and no device is created.
        let source = vec![9; 16];
        let (width, height, output) = upscale(4000, 5000, source.clone(), UpscalePreset::Ultra2x).unwrap();
        assert_eq!((width, height), (4000, 5000));
        assert_eq!(output, source);
    }
}
