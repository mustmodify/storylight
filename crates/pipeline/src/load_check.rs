//! The load check (#1158): an Intel UHD 630 showed pictures speckled with solid blocks, by chance, after loading them. It could
//! not be reproduced anywhere else, so the check runs on the PC that has the fault: it loads one picture [`LOADS`] times each way,
//! reads every load back with a shader and compares it with the processor's own arithmetic. The answer is counts and block
//! positions only.
//!
//! Four ways: the working image and the first picture as the app loads them now (storage buffers), and each as it was loaded
//! before (8-bit textures filled by `write_texture`), as controls. Old bad and new clean on that PC is the proof of cause and
//! cure; old clean too means the check cannot see the fault.
//!
//! Then noise (#1161), whatever the photo, copied into an 8-bit texture without storage usage and with it. That PC measured that
//! format clean since, so these four lines are expected clean there; the control that must be able to go wrong is [`check_shapes`]'.
//! Neither is how the app loads anything now.
//!
//! Then the shapes of the app's own uploads ([`check_shapes`]), each made where a larger noise texture was just freed.
//!
//! The caller runs it on a thread of its own: it makes its own offscreen viewports (so the first load of each path is on a
//! device just made) and waits for the GPU.

use std::collections::BTreeSet;

use anyhow::{anyhow, Result};

use crate::{allocate_texture, band_rows, deep, guarded, masks, mip0_view, source_codes, DecodedImage, Samples, TextureFormat, Viewport};

/// Loads each way.
pub const LOADS: usize = 10;
/// A pixel is bad when a channel is further than this from the processor's value, in codes of 255 as the screen would show it
/// (sRGB). The GPU's `pow` is not the processor's to the bit: on the cards we have it is within one half-float step, under a
/// tenth of a code. A speckle is a solid block tens of codes off.
pub const TOLERANCE_CODES: f32 = 2.0;
/// The speckles seen are blocks this size; bad pixels are reported as blocks of it.
pub const BLOCK: (u32, u32) = (8, 4);
/// Block positions kept for each load; the count is of all of them.
pub const POSITIONS: usize = 12;

/// What one load came out as.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Load {
    pub bad_pixels: u64,
    pub bad_blocks: u64,
    /// The top-left pixel of the first bad blocks, down then across.
    pub positions: Vec<(u32, u32)>,
    /// The furthest any channel of any pixel was, in codes.
    pub worst: f32,
}

/// The bad pixels of one load as they are found.
#[derive(Default)]
struct Tally {
    bad_pixels: u64,
    blocks: BTreeSet<(u32, u32)>, // (row, column), so they list down then across
    worst: f32,
}

impl Tally {
    fn add(&mut self, x: u32, y: u32, off: f32) {
        // a NaN is as far off as can be, not nothing
        let off = if off.is_nan() { f32::MAX } else { off };
        self.worst = self.worst.max(off);
        if off > TOLERANCE_CODES {
            self.bad_pixels += 1;
            self.blocks.insert((y / BLOCK.1, x / BLOCK.0));
        }
    }

    fn done(self) -> Load {
        Load {
            bad_pixels: self.bad_pixels,
            bad_blocks: self.blocks.len() as u64,
            positions: self.blocks.iter().take(POSITIONS).map(|&(row, col)| (col * BLOCK.0, row * BLOCK.1)).collect(),
            worst: self.worst,
        }
    }
}

/// Each `(x, y, codes off)` as one load's tally: the arithmetic of the count, for its test.
#[cfg(test)]
pub(crate) fn tally_for_test(pixels: &[(u32, u32, f32)]) -> Load {
    let mut t = Tally::default();
    for &(x, y, off) in pixels {
        t.add(x, y, off);
    }
    t.done()
}

/// The ways a picture is loaded, in the order [`run`] answers them: the four of the photo, the noise of [`NOISE`], then [`check_shapes`]'.
pub const WAYS: [&str; 12] = [
    "picture, as loaded now",
    "picture, old way",
    "first picture, as loaded now",
    "first picture, old way",
    "noise 1019x1049, copied without storage usage",
    "noise 1019x1049, copied with storage usage",
    "noise 1024x1024, copied without storage usage",
    "noise 1024x1024, copied with storage usage",
    "after a freed texture: control, can fail",
    "after a freed texture: mask layers",
    "after a freed texture: sensor plane",
    "after a freed texture: denoise band filled twice",
];
/// The sizes of the noise: each was wrong in 20 of 20 copies without storage usage on the PC that speckles.
pub const NOISE: [(u32, u32); 2] = [(1019, 1049), (1024, 1024)];

#[derive(Debug, Clone, PartialEq)]
pub struct Way {
    pub name: &'static str,
    pub loads: Vec<Load>,
}

impl Way {
    /// The loads that had a bad pixel, numbered from 1.
    pub fn bad_loads(&self) -> Vec<usize> {
        self.loads.iter().enumerate().filter(|(_, l)| l.bad_pixels > 0).map(|(i, _)| i + 1).collect()
    }

    pub fn worst(&self) -> f32 {
        self.loads.iter().fold(0.0, |m, l| m.max(l.worst))
    }

    /// "picture, old way: bad 2 of 10 (loads 1, 4); worst 212.0 codes".
    pub fn summary(&self) -> String {
        let bad = self.bad_loads();
        let which = if bad.is_empty() { String::new() } else { format!(" (loads {})", bad.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(", ")) };
        format!("{}: bad {} of {}{which}; worst {:.2} codes", self.name, bad.len(), self.loads.len(), self.worst())
    }

    /// One line for each bad load: counts and block positions, nothing about the picture.
    pub fn details(&self) -> Vec<String> {
        self.loads
            .iter()
            .enumerate()
            .filter(|(_, l)| l.bad_pixels > 0)
            .map(|(i, l)| {
                let at = l.positions.iter().map(|(x, y)| format!("{x},{y}")).collect::<Vec<_>>().join(" ");
                format!("{}: load {}: {} bad pixels in {} blocks, at {at}", self.name, i + 1, l.bad_pixels, l.bad_blocks)
            })
            .collect()
    }
}

/// The screen's value of a linear one, in codes.
fn shown(v: f32) -> f32 {
    let v = v.max(0.0);
    255.0 * if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
}

/// What the processor makes of pixel `i` of `d`: linear light, alpha 0..1.
fn want_linear(d: &DecodedImage, i: usize) -> [f32; 4] {
    let srgb = |c: f32| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
    let decode = |c: [f32; 4]| [srgb(c[0]), srgb(c[1]), srgb(c[2]), c[3]];
    match &d.samples {
        Samples::Rgba8(px) => decode(std::array::from_fn(|k| px[4 * i + k] as f32 / 255.0)),
        Samples::Rgba16(px) => decode(std::array::from_fn(|k| px[4 * i + k] as f32 / 65535.0)),
        Samples::LinearF16(px) => std::array::from_fn(|k| half::f16::from_bits(px[4 * i + k]).to_f32()),
    }
}

/// How far a pixel of the working image is from the processor's, in codes.
fn off_linear(got: [f32; 4], want: [f32; 4]) -> f32 {
    let off = [shown(got[0]) - shown(want[0]), shown(got[1]) - shown(want[1]), shown(got[2]) - shown(want[2]), 255.0 * (got[3] - want[3])];
    off.iter().fold(0.0, |m, v| if v.is_nan() { v.abs() } else if m.is_nan() { m } else { f32::max(m, v.abs()) })
}

/// The first picture's bytes for `d`: its pixels at 8 bits.
fn first_picture(d: &DecodedImage) -> Vec<u8> {
    match &d.samples {
        Samples::Rgba8(px) => px.clone(),
        Samples::Rgba16(px) => px.iter().map(|&v| ((v as u32 + 128) / 257) as u8).collect(),
        Samples::LinearF16(px) => px
            .iter()
            .enumerate()
            .map(|(i, &v)| {
                let v = half::f16::from_bits(v).to_f32().clamp(0.0, 1.0);
                (if i % 4 == 3 { 255.0 * v } else { shown(v) } + 0.5) as u8
            })
            .collect(),
    }
}

/// Read `texture`'s mip 0 with a shader, a band at a time, and hand each pixel to `each(x, y, value)`.
fn read_back(vp: &Viewport, reader: &wgpu::ComputePipeline, texture: &wgpu::Texture, each: &mut dyn FnMut(u32, u32, [f32; 4])) -> Result<()> {
    read_raw(vp, reader, &mip0_view(texture), (texture.width(), texture.height()), 8, &mut |x, y, p| {
        each(x, y, std::array::from_fn(|k| half::f16::from_bits(u16::from_le_bytes([p[2 * k], p[2 * k + 1]])).to_f32()));
    })
}

/// [`read_back`] of any view: `reader` writes `out` bytes a pixel, and `each(x, y, bytes)` gets them.
fn read_raw(vp: &Viewport, reader: &wgpu::ComputePipeline, view: &wgpu::TextureView, (w, h): (u32, u32), out: u32, each: &mut dyn FnMut(u32, u32, &[u8])) -> Result<()> {
    let (device, queue) = (&vp.device, &vp.queue);
    let rows = band_rows((w * out) as usize, h);
    let size = rows as u64 * w as u64 * out as u64;
    let buffer = |usage| device.create_buffer(&wgpu::BufferDescriptor { label: Some("check-read"), size, usage, mapped_at_creation: false });
    let packed = buffer(wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC);
    let back = buffer(wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ);
    let band = device.create_buffer(&wgpu::BufferDescriptor { label: Some("check-band"), size: 16, usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("check-read"),
        layout: &reader.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(view) },
            wgpu::BindGroupEntry { binding: 1, resource: packed.as_entire_binding() },
            wgpu::BindGroupEntry { binding: 2, resource: band.as_entire_binding() },
        ],
    });
    for first in (0..h).step_by(rows as usize) {
        let n = rows.min(h - first);
        queue.write_buffer(&band, 0, bytemuck::bytes_of(&[first, n, 0u32, 0u32]));
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(reader);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), n.div_ceil(16), 1);
        }
        encoder.copy_buffer_to_buffer(&packed, 0, &back, 0, size);
        queue.submit([encoder.finish()]);
        let slice = back.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        device.poll(wgpu::PollType::Wait).map_err(|e| anyhow!("gpu poll failed: {e:?}"))?;
        rx.recv().map_err(|e| anyhow!("readback never answered: {e}"))??;
        {
            let data = slice.get_mapped_range();
            for (i, p) in data[..n as usize * w as usize * out as usize].chunks_exact(out as usize).enumerate() {
                each(i as u32 % w, first + i as u32 / w, p);
            }
        }
        back.unmap();
    }
    Ok(())
}

/// The old upload of a picture into `texture`: each band in an integer texture filled by `write_texture` (the control; see
/// convert_texture.wgsl).
pub(crate) fn convert_through_texture(vp: &Viewport, pipeline: &wgpu::ComputePipeline, texture: &wgpu::Texture, d: &DecodedImage) -> Result<()> {
    let (w, h) = (d.w, d.h);
    let (top, pixel, bytes) = source_codes(d)?;
    let row_bytes = (w * pixel) as usize;
    let rows = band_rows(row_bytes, h);
    let format = if top == 255 { TextureFormat::Rgba8Uint } else { TextureFormat::Rgba16Uint };
    let band = allocate_texture(&vp.device, "check-source-band", w, rows, 1, format, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST)
        .map_err(|e| anyhow!("the GPU refused the band: {e}"))?;
    let (band_view, dst_view) = (band.create_view(&Default::default()), mip0_view(texture));
    let bind = vp.device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("check-convert"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&band_view) },
            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&dst_view) },
            wgpu::BindGroupEntry { binding: 2, resource: vp.convert.band_buf.as_entire_binding() },
        ],
    });
    for first in (0..h).step_by(rows as usize) {
        let n = rows.min(h - first);
        vp.queue.write_texture(
            band.as_image_copy(),
            &bytes[first as usize * row_bytes..(first + n) as usize * row_bytes],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * pixel), rows_per_image: Some(n) },
            wgpu::Extent3d { width: w, height: n, depth_or_array_layers: 1 },
        );
        vp.queue.write_buffer(&vp.convert.band_buf, 0, bytemuck::bytes_of(&[first, n, top]));
        vp.run_band(pipeline, &bind, w, n);
    }
    Ok(())
}

/// The old first picture: the bytes copied into an 8-bit texture. `extra` is usage it did not have, for the noise's clean half.
pub(crate) fn preview_through_texture(vp: &Viewport, rgba: &[u8], w: u32, h: u32, extra: wgpu::TextureUsages) -> Result<wgpu::Texture> {
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST | extra;
    let texture = allocate_texture(&vp.device, "check-preview", w, h, 1, TextureFormat::Rgba8Unorm, usage)
        .map_err(|e| anyhow!("the GPU refused the first picture: {e}"))?;
    vp.queue.write_texture(
        texture.as_image_copy(),
        rgba,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 4), rows_per_image: Some(h) },
        wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
    );
    Ok(texture)
}

fn working_texture(vp: &Viewport, w: u32, h: u32) -> Result<wgpu::Texture> {
    allocate_texture(&vp.device, "check-working", w, h, 1, TextureFormat::Rgba16Float, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING)
        .map_err(|e| anyhow!("the GPU refused the {w}x{h} working image: {e}"))
}

/// `texture`, read back, against the bytes `rgba` it was given.
fn count_bytes(vp: &Viewport, reader: &wgpu::ComputePipeline, texture: &wgpu::Texture, rgba: &[u8]) -> Result<Load> {
    let w = texture.width();
    let mut tally = Tally::default();
    read_back(vp, reader, texture, &mut |x, y, got| {
        let at = 4 * (y * w + x) as usize;
        let off = (0..4).map(|k| (255.0 * got[k] - rgba[at + k] as f32).abs()).fold(0.0, f32::max);
        tally.add(x, y, off);
    })?;
    Ok(tally.done())
}

/// Made-up bytes that differ from pixel to pixel and from load to load.
pub(crate) fn noise(w: u32, h: u32, seed: u32) -> Vec<u8> {
    (0..w * h * 4).map(|i| (i.wrapping_add(seed.wrapping_mul(w * h * 4)).wrapping_mul(2_654_435_761) >> 24) as u8).collect()
}

/// The noise of [`NOISE`] on a device of its own, in [`WAYS`]' order: at each size without storage usage, then with it.
fn check_noise(loads: usize) -> Result<Vec<Vec<Load>>> {
    let vp = Viewport::new_offscreen(64, 64, TextureFormat::Rgba8Unorm)?;
    let reader = crate::compute_pipeline(&vp.device, "check-read", include_str!("shaders/check_read.wgsl"), "read");
    let mut ways = Vec::new();
    for (w, h) in NOISE {
        for extra in [wgpu::TextureUsages::empty(), wgpu::TextureUsages::STORAGE_BINDING] {
            let mut found = Vec::with_capacity(loads);
            for n in 0..loads {
                let bytes = noise(w, h, n as u32);
                let texture = preview_through_texture(&vp, &bytes, w, h, extra)?;
                found.push(count_bytes(&vp, &reader, &texture, &bytes)?);
            }
            ways.push(found);
        }
    }
    if let Some(why) = vp.lost() {
        return Err(anyhow!("the GPU stopped during the check: {why}"));
    }
    Ok(ways)
}

/// The shapes of the app's own uploads the other PC has not tried (#1161), each made right after a larger noise texture of its format was freed, on a
/// device of its own, in [`WAYS`]' order: a control that goes wrong there (rgba16uint without storage usage), layers filled one at a time as the masks'
/// rasters are, one plane filled once as the sensor's is, and one deep-denoise band filled twice. Read by a shader, as the app reads them.
fn check_shapes(loads: usize) -> Result<Vec<Vec<Load>>> {
    let vp = Viewport::new_offscreen(64, 64, TextureFormat::Rgba8Unorm)?;
    let float = crate::compute_pipeline(&vp.device, "check-read", include_str!("shaders/check_read.wgsl"), "read");
    let uint = crate::compute_pipeline(&vp.device, "check-read-uint", include_str!("shaders/check_read_uint.wgsl"), "read");
    let mut ways = vec![Vec::with_capacity(loads); 4];
    for n in 0..loads as u32 {
        let seed = 100 + 8 * n;

        leave_noise(&vp, TextureFormat::Rgba16Uint, 8, [1024, 1024, 1], seed)?;
        let size = [512, 512, 1];
        let control = control_texture(&vp, size)?;
        let sent = fill(&vp, &control, 8, size, seed + 1);
        ways[0].push(count_uint(&vp, &uint, &control, 4, &sent)?);

        let size = [masks::RASTER_SIZE, masks::RASTER_SIZE, masks::MAX_RASTERS as u32];
        leave_noise(&vp, TextureFormat::R8Unorm, 1, [2048, 2048, 4], seed + 2)?;
        let layers = layered_texture(&vp, size)?;
        let sent = fill(&vp, &layers, 1, size, seed + 3);
        ways[1].push(count_layers(&vp, &float, &layers, &sent)?);

        let size = [1536, 1024, 1];
        leave_noise(&vp, TextureFormat::R16Uint, 2, [2048, 2048, 1], seed + 4)?;
        let plane = plane_texture(&vp, size)?;
        let sent = fill(&vp, &plane, 2, size, seed + 5);
        ways[2].push(count_uint(&vp, &uint, &plane, 1, &sent)?);

        let size = [3000, deep::BAND_ROWS, 1];
        leave_noise(&vp, TextureFormat::Rgba16Uint, 8, [3000, 3 * deep::BAND_ROWS, 1], seed + 6)?;
        let band = band_texture(&vp, size)?;
        fill(&vp, &band, 8, size, seed + 7);
        finish(&vp)?;
        let sent = fill(&vp, &band, 8, size, seed + 8);
        ways[3].push(count_uint(&vp, &uint, &band, 4, &sent)?);
    }
    if let Some(why) = vp.lost() {
        return Err(anyhow!("the GPU stopped during the check: {why}"));
    }
    Ok(ways)
}

/// Wait until the card has done what it was handed.
fn finish(vp: &Viewport) -> Result<()> {
    vp.queue.submit([]);
    vp.device.poll(wgpu::PollType::Wait).map_err(|e| anyhow!("gpu poll failed: {e:?}"))?;
    Ok(())
}

fn made(vp: &Viewport, label: &str, format: TextureFormat, size: [u32; 3], usage: wgpu::TextureUsages) -> Result<wgpu::Texture> {
    guarded(&vp.device, || {
        vp.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: size[0], height: size[1], depth_or_array_layers: size[2] },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    })
    .map_err(|e| anyhow!("the GPU refused {label}: {e}"))
}

/// A larger texture of noise, filled, waited for and freed: what is left where the next one is made.
fn leave_noise(vp: &Viewport, format: TextureFormat, texel: u32, size: [u32; 3], seed: u32) -> Result<()> {
    let texture = made(vp, "check-left", format, size, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST)?;
    fill(vp, &texture, texel, size, seed);
    finish(vp)
}

fn control_texture(vp: &Viewport, size: [u32; 3]) -> Result<wgpu::Texture> {
    made(vp, "check-control", TextureFormat::Rgba16Uint, size, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST)
}

/// Made as `rasters_texture` makes the masks'.
fn layered_texture(vp: &Viewport, size: [u32; 3]) -> Result<wgpu::Texture> {
    made(vp, "check-layers", TextureFormat::R8Unorm, size, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST)
}

/// Made as `load_decoded` makes the sensor's plane.
fn plane_texture(vp: &Viewport, size: [u32; 3]) -> Result<wgpu::Texture> {
    made(vp, "check-plane", TextureFormat::R16Uint, size, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST)
}

/// Made as `stage_band` makes `deep-band-camera`.
fn band_texture(vp: &Viewport, size: [u32; 3]) -> Result<wgpu::Texture> {
    made(vp, "check-band-twice", TextureFormat::Rgba16Uint, size, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_DST)
}

/// Noise into every layer of `texture`, a `write_texture` each, `texel` bytes a pixel; answers what was sent.
fn fill(vp: &Viewport, texture: &wgpu::Texture, texel: u32, [w, h, layers]: [u32; 3], seed: u32) -> Vec<u8> {
    let layer = (w * h * texel) as usize;
    let sent = noise(layer as u32 * layers / 4, 1, seed);
    for z in 0..layers {
        vp.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: 0, z }, aspect: wgpu::TextureAspect::All },
            &sent[z as usize * layer..][..layer],
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * texel), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
    }
    sent
}

/// An integer texture of `channels` 16-bit channels, read back, against what it was given: a pixel with any other value is bad.
fn count_uint(vp: &Viewport, reader: &wgpu::ComputePipeline, texture: &wgpu::Texture, channels: usize, sent: &[u8]) -> Result<Load> {
    let w = texture.width();
    let mut tally = Tally::default();
    read_raw(vp, reader, &mip0_view(texture), (w, texture.height()), 16, &mut |x, y, got| {
        let at = 2 * channels * (y * w + x) as usize;
        let same = (0..channels).all(|k| got[4 * k..4 * k + 2] == sent[at + 2 * k..at + 2 * k + 2] && got[4 * k + 2..4 * k + 4] == [0, 0]);
        tally.add(x, y, if same { 0.0 } else { 255.0 });
    })?;
    Ok(tally.done())
}

/// An 8-bit one-channel texture of layers, against what it was given. A bad block's row counts on through the layers.
fn count_layers(vp: &Viewport, reader: &wgpu::ComputePipeline, texture: &wgpu::Texture, sent: &[u8]) -> Result<Load> {
    let (w, h) = (texture.width(), texture.height());
    let mut tally = Tally::default();
    for z in 0..texture.depth_or_array_layers() {
        let view = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2), base_array_layer: z, array_layer_count: Some(1), ..Default::default() });
        read_raw(vp, reader, &view, (w, h), 8, &mut |x, y, got| {
            let got = half::f16::from_bits(u16::from_le_bytes([got[0], got[1]])).to_f32();
            let want = sent[(w * (h * z + y) + x) as usize];
            tally.add(x, h * z + y, (255.0 * got - want as f32).abs());
        })?;
    }
    Ok(tally.done())
}

/// One device's loads: the working image then the first picture, the old way or the current one.
fn check_path(d: &DecodedImage, old: bool, loads: usize) -> Result<[Vec<Load>; 2]> {
    let vp = Viewport::new_offscreen(64, 64, TextureFormat::Rgba8Unorm)?;
    vp.check_fits(d.w, d.h)?;
    let (w, h) = (d.w, d.h);
    let reader = crate::compute_pipeline(&vp.device, "check-read", include_str!("shaders/check_read.wgsl"), "read");
    let converter = old.then(|| crate::compute_pipeline(&vp.device, "check-convert", include_str!("shaders/convert_texture.wgsl"), "convert"));
    let mut pictures = Vec::with_capacity(loads);
    for _ in 0..loads {
        let texture = working_texture(&vp, w, h)?;
        match &converter {
            Some(p) => convert_through_texture(&vp, p, &texture, d)?,
            None => vp.convert_into(&texture, d)?,
        }
        let mut tally = Tally::default();
        read_back(&vp, &reader, &texture, &mut |x, y, got| tally.add(x, y, off_linear(got, want_linear(d, (y * w + x) as usize))))?;
        pictures.push(tally.done());
    }
    let rgba = first_picture(d);
    let mut firsts = Vec::with_capacity(loads);
    for _ in 0..loads {
        let texture = if old { preview_through_texture(&vp, &rgba, w, h, wgpu::TextureUsages::empty())? } else { vp.upload_preview(&rgba, w, h).map_err(|e| anyhow!("{e}"))? };
        firsts.push(count_bytes(&vp, &reader, &texture, &rgba)?);
    }
    if let Some(why) = vp.lost() {
        return Err(anyhow!("the GPU stopped during the check: {why}"));
    }
    Ok([pictures, firsts])
}

/// Run the check on `d`, `loads` times each way (the app asks for [`LOADS`]). Answers in [`WAYS`]' order.
pub fn run(d: &DecodedImage, loads: usize) -> Result<Vec<Way>> {
    source_codes(d)?;
    let [now, first_now] = check_path(d, false, loads)?;
    let [old, first_old] = check_path(d, true, loads)?;
    let found = [now, old, first_now, first_old].into_iter().chain(check_noise(loads)?).chain(check_shapes(loads)?);
    Ok(WAYS.iter().zip(found).map(|(&name, loads)| Way { name, loads }).collect())
}
