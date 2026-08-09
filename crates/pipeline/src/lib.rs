//! Storylight image pipeline — Phase 0 walking skeleton.
//!
//! Scope: decode a raw file (rawler), quick half-size CPU demosaic into a
//! linear-light f16 texture, then GPU exposure/contrast + display on a native
//! window surface. GPU demosaic and the full op graph replace the CPU path in
//! later phases; the seam being proven here is raw → texture → shader → HWND.

use std::num::NonZeroIsize;
use std::path::Path;
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use half::f16;
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
};

/// The Basic-panel edit state. All fields are the UI's own units (mostly
/// -100..100 or -1..1); the shader does the scaling. Only the per-pixel ops
/// live here — Texture/Clarity/Dehaze and Detail need neighbour passes and are
/// added when those passes exist.
#[derive(Clone, Copy, Debug)]
pub struct PipelineParams {
    pub exposure_ev: f32, // EV, roughly -5..5
    pub contrast: f32,    // -1..1
    pub temp: f32,        // -1..1  (warmer positive)
    pub tint: f32,        // -1..1  (magenta positive)
    pub highlights: f32,  // -1..1
    pub shadows: f32,     // -1..1
    pub whites: f32,      // -1..1
    pub blacks: f32,      // -1..1
    pub vibrance: f32,    // -1..1
    pub saturation: f32,  // -1..1
    // Parametric tone curve regions, -1..1
    pub curve_highlights: f32,
    pub curve_lights: f32,
    pub curve_darks: f32,
    pub curve_shadows: f32,
    // Vignette
    pub vignette_amount: f32,   // -1..1 (negative darkens)
    pub vignette_midpoint: f32, // 0..1
    pub vignette_feather: f32,  // 0..1
    pub vignette_roundness: f32, // -1..1
    // Grain
    pub grain_amount: f32, // 0..1
    pub grain_size: f32,   // 0..1
}

impl Default for PipelineParams {
    fn default() -> Self {
        Self {
            exposure_ev: 0.0,
            contrast: 0.0,
            temp: 0.0,
            tint: 0.0,
            highlights: 0.0,
            shadows: 0.0,
            whites: 0.0,
            blacks: 0.0,
            vibrance: 0.0,
            saturation: 0.0,
            curve_highlights: 0.0,
            curve_lights: 0.0,
            curve_darks: 0.0,
            curve_shadows: 0.0,
            vignette_amount: 0.0,
            vignette_midpoint: 0.5,
            vignette_feather: 0.5,
            vignette_roundness: 0.0,
            grain_amount: 0.0,
            grain_size: 0.25,
        }
    }
}

pub struct RenderStats {
    pub cpu_encode_ms: f32,
}

struct ImagePlane {
    texture: wgpu::Texture,
    width: u32,
    height: u32,
    /// EXIF-style orientation code; 6 and 8 mean the displayed image is rotated
    /// a quarter turn, so its display aspect is the inverse of the stored one.
    orientation: u32,
}

pub struct Viewport {
    surface: wgpu::Surface<'static>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params_buf: wgpu::Buffer,
    bind_group: Option<wgpu::BindGroup>,
    image: Option<ImagePlane>,
    pub params: PipelineParams,
    /// Human-readable GPU adapter description, e.g. "NVIDIA GeForce RTX 2060
    /// (Dx12, DiscreteGpu)". Surfaced so the shell can log the hardware once.
    pub adapter_info: String,
    /// True when wgpu fell back to a CPU/software adapter — a slow path worth a
    /// warning in the logs.
    pub is_software: bool,
}

impl Viewport {
    /// Create a viewport rendering to a native Win32 window.
    ///
    /// # Safety contract
    /// `hwnd` must be a valid window handle that outlives this Viewport.
    pub fn new(hwnd: isize, width: u32, height: u32) -> Result<Self> {
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            ..Default::default()
        });

        let raw_window = RawWindowHandle::Win32(Win32WindowHandle::new(
            NonZeroIsize::new(hwnd).ok_or_else(|| anyhow!("null hwnd"))?,
        ));
        let raw_display = RawDisplayHandle::Windows(WindowsDisplayHandle::new());
        // SAFETY: caller guarantees hwnd validity/lifetime (see doc comment).
        let surface = unsafe {
            instance.create_surface_unsafe(wgpu::SurfaceTargetUnsafe::RawHandle {
                raw_display_handle: raw_display,
                raw_window_handle: raw_window,
            })?
        };

        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .context("no suitable GPU adapter")?;

        let info = adapter.get_info();
        let adapter_info = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
        let is_software = matches!(info.device_type, wgpu::DeviceType::Cpu);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("storylight-device"),
            ..Default::default()
        }))?;

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::AutoNoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 1,
        };
        surface.configure(&device, &config);

        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("display"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/display.wgsl").into()),
        });

        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("display-bind"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
            ],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("display-layout"),
            bind_group_layouts: &[&bind_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("display-pipeline"),
            layout: Some(&layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(),
            multiview: None,
            cache: None,
        });

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("display-sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("params"),
            size: 96, // 6 * vec4<f32>
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Ok(Self {
            surface,
            device,
            queue,
            config,
            pipeline,
            bind_layout,
            sampler,
            params_buf,
            bind_group: None,
            image: None,
            params: PipelineParams::default(),
            adapter_info,
            is_software,
        })
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        self.surface.configure(&self.device, &self.config);
    }

    /// Drop the current image so the next render shows only the background.
    /// Also resets edits, since they belong to the image that just left.
    pub fn clear(&mut self) {
        self.image = None;
        self.bind_group = None;
        self.params = PipelineParams::default();
    }

    /// Decode a raw file and upload it as the working image.
    /// Returns (width, height) of the working image.
    pub fn load_image(&mut self, path: &Path) -> Result<(u32, u32)> {
        let raw = rawler::decode_file(path)
            .with_context(|| format!("failed to decode {}", path.display()))?;
        // The RawImage's own `orientation` is Normal for CR3 (and others); the
        // real EXIF orientation lives in the decoder's metadata, so read it the
        // same way the import grid does. Falls back to 1 (no rotation).
        let orientation = exif_orientation(path).unwrap_or(1);

        let (rgb, w, h) = demosaic_half(&raw)?;

        // f32 → f16 for a filterable linear texture.
        let mut pixels: Vec<f16> = Vec::with_capacity(rgb.len() / 3 * 4);
        for px in rgb.chunks_exact(3) {
            pixels.push(f16::from_f32(px[0]));
            pixels.push(f16::from_f32(px[1]));
            pixels.push(f16::from_f32(px[2]));
            pixels.push(f16::from_f32(1.0));
        }

        let texture = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("working-image"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice(&pixels),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 8),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );

        let view = texture.create_view(&Default::default());
        self.bind_group = Some(self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("display-bind"),
            layout: &self.bind_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: self.params_buf.as_entire_binding() },
            ],
        }));
        self.image = Some(ImagePlane { texture, width: w, height: h, orientation });
        Ok((w, h))
    }

    /// Render with current params. Returns CPU-side encode+submit time in ms
    /// (the latency the user feels between slider and screen, minus GPU time,
    /// which at this resolution is negligible).
    pub fn render(&mut self) -> Result<RenderStats> {
        let start = Instant::now();

        // Letterbox: uv span the image occupies inside the viewport.
        let (sx, sy) = match &self.image {
            Some(img) => {
                // A quarter turn swaps the displayed dimensions.
                let rotated = matches!(img.orientation, 5 | 6 | 7 | 8);
                let (dw, dh) = if rotated {
                    (img.height as f32, img.width as f32)
                } else {
                    (img.width as f32, img.height as f32)
                };
                let img_aspect = dw / dh;
                let vp_aspect = self.config.width as f32 / self.config.height as f32;
                if img_aspect > vp_aspect {
                    (1.0, vp_aspect / img_aspect)
                } else {
                    (img_aspect / vp_aspect, 1.0)
                }
            }
            None => (1.0, 1.0),
        };
        let orient = self.image.as_ref().map(|i| i.orientation).unwrap_or(1) as f32;
        let p = &self.params;
        // Six vec4s, matching the shader's Params layout exactly.
        let data: [f32; 24] = [
            // ev_contrast
            p.exposure_ev, p.contrast, sx, sy,
            // orient_wb_sat
            orient, p.temp, p.tint, p.saturation,
            // vib_tone
            p.vibrance, p.highlights, p.shadows, p.whites,
            // blacks_curve
            p.blacks, p.curve_highlights, p.curve_lights, p.curve_darks,
            // curve_vig
            p.curve_shadows, p.vignette_amount, p.vignette_midpoint, p.vignette_feather,
            // vig_grain
            p.vignette_roundness, p.grain_amount, p.grain_size, 0.0,
        ];
        self.queue.write_buffer(&self.params_buf, 0, bytemuck::cast_slice(&data));

        let frame = match self.surface.get_current_texture() {
            Ok(f) => f,
            Err(_) => {
                self.surface.configure(&self.device, &self.config);
                self.surface.get_current_texture()?
            }
        };
        let view = frame.texture.create_view(&Default::default());
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("display"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color { r: 0.055, g: 0.055, b: 0.062, a: 1.0 }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            if let Some(bg) = &self.bind_group {
                pass.set_pipeline(&self.pipeline);
                pass.set_bind_group(0, bg, &[]);
                pass.draw(0..3, 0..1);
            }
        }
        self.queue.submit([encoder.finish()]);
        frame.present();

        Ok(RenderStats { cpu_encode_ms: start.elapsed().as_secs_f32() * 1000.0 })
    }
}

/// Quick half-resolution demosaic: each Bayer 2×2 quad becomes one linear RGB
/// pixel (R, mean of the two Gs, B), black-level subtracted, white-balanced,
/// normalized to [0,1]. Placeholder until the WGSL demosaic lands.
/// Public so slcli can reuse it for contact-sheet thumbnails.
/// EXIF orientation (1..8) read from the raw's metadata. The RawImage's own
/// `orientation` field is unreliable (Normal on CR3), so go through the decoder.
fn exif_orientation(path: &Path) -> Option<u32> {
    let input = std::io::BufReader::new(std::fs::File::open(path).ok()?);
    let mut rf = rawler::RawFile::new(path, input);
    let dec = rawler::get_decoder(&mut rf).ok()?;
    let md = dec.raw_metadata(&mut rf, Default::default()).ok()?;
    md.exif.orientation.map(|o| o as u32)
}

pub fn demosaic_half(raw: &rawler::RawImage) -> Result<(Vec<f32>, u32, u32)> {
    use rawler::RawImageData;

    // Borrow the integer data (the common case) instead of cloning ~90MB of
    // sensor data per open; only float raws (rare) pay for a conversion.
    let converted: Vec<u16>;
    let data: &[u16] = match &raw.data {
        RawImageData::Integer(d) => &d[..],
        RawImageData::Float(d) => {
            converted = d.iter().map(|f| *f as u16).collect();
            &converted[..]
        }
    };

    let full_w = raw.width;
    let full_h = raw.height;
    let w = (full_w / 2) as u32;
    let h = (full_h / 2) as u32;

    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    let range = (white - black).max(1.0);

    // White balance from camera as-shot multipliers, normalized to green.
    let wb = raw.wb_coeffs;
    let g = if wb[1].is_finite() && wb[1] > 0.0 { wb[1] } else { 1.0 };
    let (wr, wg, wb_) = (
        if wb[0].is_finite() && wb[0] > 0.0 { wb[0] / g } else { 2.0 },
        1.0,
        if wb[2].is_finite() && wb[2] > 0.0 { wb[2] / g } else { 1.5 },
    );

    // CFA pattern offsets for R and B within the 2x2 quad (RGGB default).
    let cfa = raw.camera.cfa.to_string();
    let (r_off, b_off) = match cfa.as_str() {
        "BGGR" => ((1usize, 1usize), (0usize, 0usize)),
        "GRBG" => ((0, 1), (1, 0)),
        "GBRG" => ((1, 0), (0, 1)),
        _ => ((0, 0), (1, 1)), // RGGB
    };

    let mut out = vec![0f32; (w * h * 3) as usize];
    let norm = |v: u16| ((v as f32 - black) / range).max(0.0);

    for y in 0..h as usize {
        for x in 0..w as usize {
            let x0 = x * 2;
            let y0 = y * 2;
            let px = |dx: usize, dy: usize| data[(y0 + dy) * full_w + (x0 + dx)];

            let r = norm(px(r_off.0, r_off.1));
            let b = norm(px(b_off.0, b_off.1));
            // The two greens are the other two positions of the quad.
            let mut gsum = 0.0f32;
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                if (dx, dy) != r_off && (dx, dy) != b_off {
                    gsum += norm(px(dx, dy));
                }
            }
            let gval = gsum * 0.5;

            let i = (y * w as usize + x) * 3;
            out[i] = (r * wr).min(1.0);
            out[i + 1] = (gval * wg).min(1.0);
            out[i + 2] = (b * wb_).min(1.0);
        }
    }

    Ok((out, w, h))
}
