//! Storylight image pipeline.
//!
//! The photo path from file to screen, on the GPU (wgpu): decode a raw (rawler) or a JPEG/TIFF/PNG, upload the Bayer plane, demosaic
//! it with the camera profile into a linear-light f16 working image (`demosaic.wgsl`, `color`, `dcp`), then the develop passes
//! (`pipeline_common.wgsl`: tone, colour, local contrast; `DenoisePass`; the default look in `base_tone`) and the display pass
//! (`display.wgsl`: crop, rotation, zoom panes) onto a native window surface, or into an image for export and the analysis.
//! `Viewport` is the window; `PipelineParams` is what an edit becomes.

pub mod acr3_curve;
pub mod dxc;
pub mod auto;
pub mod auto_texture;
pub mod base_tone;
pub mod lr_tone;
pub mod color;
pub mod dcp;
pub mod deep;
pub mod dngpack;
pub mod fills;
pub mod hdr;
pub mod hdr_regions;
pub mod hsl_grade;
pub mod lens;
pub mod load_check;
pub mod lensfun;
pub mod look;
pub mod masks;
pub mod noise;
pub mod spot_guides;
pub mod rcd;
pub mod smooth;
mod cancel;
pub mod rawread;
pub(crate) mod wb;

pub use cancel::{CancelFlag, Cancelled};
/// The texture format an offscreen viewport draws into (`Viewport::new_offscreen`).
pub use wgpu::TextureFormat;

/// The thread priority functions: the one copy is in `storylight-threads` (#983 D2b); library had its own.
pub use storylight_threads::{lower_current_thread_priority, restore_current_thread_priority};

use std::num::NonZeroIsize;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{anyhow, Context, Result};
use raw_window_handle::{
    RawDisplayHandle, RawWindowHandle, Win32WindowHandle, WindowsDisplayHandle,
};

/// The most Texture's amount can be: the slider's +500 (#799, JW 159). 1 (+100) is Lightroom's +100; above it the strength climbs straight to what
/// Storylight's +100 was before #823, at +500. The shader's `TEXTURE_MAX` is the same number (a test pins it).
pub const TEXTURE_MAX: f32 = 5.0;

/// An edit as the passes read it: the Develop sliders' values, mapped from the UI's units by `apply_edit` (the app) to the
/// ranges the shaders use. Texture/Clarity/Dehaze are the local-contrast ops: they read the working image's GPU mip chain (built
/// once per `load_image`) as a real neighbour-pixel blur, not a per-pixel fake. Noise reduction is `DenoisePass`, a pass of its
/// own before the display; sharpening reads the pixel's neighbours in display.wgsl.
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
    pub texture: f32,     // -1..TEXTURE_MAX (+500 on the slider), fine-radius local contrast; 1 is Lightroom's +100
    pub clarity: f32,     // -1..1, wide-radius, midtone-weighted local contrast
    pub dehaze: f32,      // -1..1, deepen and clean (+) / add haze (-), plus local contrast
    pub dehaze_adaptive: f32, // -1..1, "Encrisp" — per-pixel dark-channel-prior-style dehaze
    /// Trained denoise Amount (#1067), 0..1: how much of the cleaned picture is mixed into the plain one (1 = the cleaned picture alone, as before
    /// Amount existed). Not a shader uniform: it decides what the working image and the 100 % window hold (see `DeepMix`).
    pub deep_amount: f32,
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
    // Capture sharpening (Lightroom's Detail panel, in its units scaled down)
    pub sharpen_amount: f32,  // 0..1.5 (Lightroom's 0..150)
    pub sharpen_radius: f32,  // photosites, 0.5..3
    pub sharpen_masking: f32, // 0..1: 0 sharpens everywhere, 1 only strong edges
    // Noise reduction (Lightroom's Luminance / Color, scaled down)
    pub noise_luminance: f32, // 0..1: edge-preserving smoothing of brightness
    pub noise_color: f32,     // 0..1: smoothing of colour, brightness kept
    // HSL (the colour mixer, #79): Lightroom's eight bands (red, orange, yellow, green, aqua, blue, purple, magenta), each -1..1 (its -100..100 over 100)
    pub hsl_hue: [f32; 8],
    pub hsl_sat: [f32; 8],
    pub hsl_lum: [f32; 8],
    // Colour grading (#79): the wheels in the order shadows, midtones, highlights, global. Hue 0..360 (the wheel's own hue), saturation 0..1, luminance -1..1;
    // Blending 0..1 (Lightroom's 0..100 over 100, default 0.5) and Balance -1..1.
    pub grading_hue: [f32; 4],
    pub grading_sat: [f32; 4],
    pub grading_lum: [f32; 4],
    pub grading_blending: f32,
    pub grading_balance: f32,
    // ---- Geometry (crop / straighten / flip) ----------------------------
    // The crop is an origin+size rect in **display space** — the image after
    // EXIF orientation, so (0,0,1,1) is always the whole picture the user sees
    // regardless of how the camera wrote it. Straighten rotates the content
    // *under* that rect, which is why the rect stays put while the photo turns.
    pub crop_x: f32, // 0..1
    pub crop_y: f32,
    pub crop_w: f32, // 0..1, fraction of the display width
    pub crop_h: f32,
    pub straighten: f32, // degrees, -45..45 (positive = content turns clockwise, as Lightroom's Crop Angle)
    /// Quarter-turns clockwise the user added on top of the EXIF orientation,
    /// 0..3. Composed with it via [`compose_quarter_turns`] rather than applied
    /// separately, so it stays free (a UV swizzle) exactly like EXIF rotation.
    pub rotate_quarters: i32,
    pub flip_h: bool,
    pub flip_v: bool,
    /// Which composition guide the crop tool draws: 0 thirds, 1 golden, 2
    /// diagonals, 3 off. Packed into the geometry flags, not its own row.
    pub crop_guide: u32,
    /// Draw the crop tool's guides (dimmed surround, border, handles) and show
    /// the **whole** frame rather than only the crop. Transient UI state, not
    /// part of the saved edit.
    pub crop_overlay: bool,
}

/// Compose `quarters` clockwise quarter-turns onto an EXIF orientation (1..8),
/// returning the EXIF orientation that produces the same picture.
///
/// EXIF's eight orientations are the dihedral group of the square, so a user
/// rotation is a group element, not an extra transform: composing means the
/// shader still does one UV swizzle and a quarter turn still costs nothing.
/// The two cycles under a 90° clockwise turn are 1→6→3→8 (the rotations) and
/// 2→7→4→5 (the mirrored ones).
pub fn compose_quarter_turns(orientation: u32, quarters: i32) -> u32 {
    const ROT_CW: [u32; 9] = [1, 6, 7, 8, 5, 2, 3, 4, 1];
    let mut o = if (1..=8).contains(&orientation) { orientation } else { 1 };
    for _ in 0..quarters.rem_euclid(4) {
        o = ROT_CW[o as usize];
    }
    o
}

/// What a quarter turn of the picture changes in an edit (#1164): the crop's insets (left, top, right, bottom), the user's quarter turns and the two flips.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Turn {
    pub crop: [f32; 4],
    pub quarters: i32,
    pub flip_h: bool,
    pub flip_v: bool,
}

impl Turn {
    /// The edit that shows the picture 90 degrees clockwise (`dir` > 0) or anticlockwise from what `self` shows. The one rule for Develop's
    /// turn buttons and the Rotate rows of the menus.
    pub fn turned(self, dir: i32) -> Turn {
        let [l, t, r, b] = self.crop;
        let crop = if dir > 0 { [b, l, t, r] } else { [t, r, b, l] };
        // The flips are of the picture as turned, so a quarter turn of a flipped picture takes the flip to the other axis.
        Turn { crop, quarters: (self.quarters + if dir > 0 { 1 } else { -1 }).rem_euclid(4), flip_h: self.flip_v, flip_v: self.flip_h }
    }
}

/// The crop rect actually sampled, after straighten has been allowed to shrink
/// it. Returned by [`PipelineParams::effective_crop`] so the shader, the
/// letterbox maths and the UI all agree on one answer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EffectiveCrop {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl PipelineParams {
    /// The crop rect shrunk (and re-centred) so that, once rotated by
    /// `straighten`, it still lies entirely inside the image — the behaviour
    /// every editor has, where straightening eats a little of the frame.
    ///
    /// `aspect` is the image's **display** aspect (width / height after EXIF
    /// orientation), because the rotation is only correct in a square space.
    ///
    /// The shrink is the classic largest-inscribed-rect bound: a rect of
    /// `w × h` rotated by θ needs `w·cosθ + h·sinθ` of width and
    /// `w·sinθ + h·cosθ` of height, so scale down by whichever of those two
    /// budgets is tighter. The centre is then clamped so that rotated bounding
    /// box fits — without which an off-centre crop could still walk off the
    /// edge and sample background.
    pub fn effective_crop(&self, aspect: f32) -> EffectiveCrop {
        let a = aspect.max(1e-6);
        let th = self.straighten.to_radians().abs();
        let (s, c) = (th.sin(), th.cos());

        // Work in a square space where x is multiplied by the aspect, so a
        // rotation is a rotation and not a shear.
        let (pw, ph) = ((self.crop_w * a).max(1e-6), self.crop_h.max(1e-6));
        let (iw, ih) = (a, 1.0_f32);

        let need_w = pw * c + ph * s;
        let need_h = pw * s + ph * c;
        let f = (iw / need_w).min(ih / need_h).min(1.0);
        let (pw, ph) = (pw * f, ph * f);

        // Clamp the centre so the rotated AABB stays inside the image.
        let (half_w, half_h) = ((pw * c + ph * s) * 0.5, (pw * s + ph * c) * 0.5);
        let cx = (self.crop_x + self.crop_w * 0.5) * a;
        let cy = self.crop_y + self.crop_h * 0.5;
        let cx = cx.clamp(half_w, (iw - half_w).max(half_w));
        let cy = cy.clamp(half_h, (ih - half_h).max(half_h));

        let (w, h) = (pw / a, ph);
        EffectiveCrop { x: cx / a - w * 0.5, y: cy - h * 0.5, w, h }
    }
}

impl PipelineParams {
    /// The HSL and colour grading panels as the shader's and the CPU twin's one value (#79).
    pub fn hsl_grade(&self) -> hsl_grade::HslGrade {
        hsl_grade::HslGrade {
            hue: self.hsl_hue,
            sat: self.hsl_sat,
            lum: self.hsl_lum,
            wheel_hue: self.grading_hue,
            wheel_sat: self.grading_sat,
            wheel_lum: self.grading_lum,
            blending: self.grading_blending,
            balance: self.grading_balance,
        }
    }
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
            texture: 0.0,
            clarity: 0.0,
            dehaze: 0.0,
            dehaze_adaptive: 0.0,
            deep_amount: 1.0,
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
            sharpen_amount: 0.0,
            sharpen_radius: 1.0,
            sharpen_masking: 0.0,
            noise_luminance: 0.0,
            noise_color: 0.0,
            hsl_hue: [0.0; 8],
            hsl_sat: [0.0; 8],
            hsl_lum: [0.0; 8],
            grading_hue: [0.0; 4],
            grading_sat: [0.0; 4],
            grading_lum: [0.0; 4],
            grading_blending: 0.5,
            grading_balance: 0.0,
            crop_x: 0.0,
            crop_y: 0.0,
            crop_w: 1.0,
            crop_h: 1.0,
            straighten: 0.0,
            rotate_quarters: 0,
            flip_h: false,
            flip_v: false,
            crop_overlay: false,
            crop_guide: 0,
        }
    }
}

/// The display shader's mapping from frame space (what a pane's `window` is
/// in) to the working image's texture coordinates: crop, straighten, flips,
/// then the orientation swizzle. Mirrors `fs_main` in display.wgsl, so Rust
/// can tell which part of the image a pane shows.
struct FrameGeometry {
    crop: EffectiveCrop,
    cos: f32,
    sin: f32,
    aspect: f32,
    cropping: bool,
    flip_h: bool,
    flip_v: bool,
    orientation: u32,
    /// The lens correction the shader applies last, on the oriented coordinate.
    lens: Option<lens::LensCorrection>,
}

/// The cos and sin the display and histogram shaders (and [`FrameGeometry`]) rotate the sampling coordinate by for
/// a straighten of `degrees`. The coordinate turns the opposite way to the picture, so the sine is negated: a
/// positive straighten turns the picture clockwise, as Lightroom's Crop Angle does (#738).
fn straighten_cos_sin(degrees: f32) -> (f32, f32) {
    let th = degrees.to_radians();
    (th.cos(), -th.sin())
}

impl FrameGeometry {
    /// `aspect` is the image's display aspect and `orientation` the composed
    /// one, exactly as `render` hands them to the shader.
    fn new(p: &PipelineParams, aspect: f32, orientation: u32, lens: Option<lens::LensCorrection>) -> Self {
        let (cos, sin) = straighten_cos_sin(p.straighten);
        FrameGeometry {
            crop: p.effective_crop(aspect),
            cos,
            sin,
            aspect: aspect.max(1e-6),
            cropping: p.crop_overlay,
            flip_h: p.flip_h,
            flip_v: p.flip_v,
            orientation,
            lens,
        }
    }

    fn to_image(&self, t: [f32; 2]) -> [f32; 2] {
        let c = &self.crop;
        let centre = [c.x + c.w * 0.5, c.y + c.h * 0.5];
        let d = if self.cropping {
            [t[0] - centre[0], t[1] - centre[1]]
        } else {
            [(t[0] - 0.5) * c.w, (t[1] - 0.5) * c.h]
        };
        let q = [d[0] * self.aspect, d[1]];
        let q = [q[0] * self.cos - q[1] * self.sin, q[0] * self.sin + q[1] * self.cos];
        let mut uv = [centre[0] + q[0] / self.aspect, centre[1] + q[1]];
        if self.flip_h {
            uv[0] = 1.0 - uv[0];
        }
        if self.flip_v {
            uv[1] = 1.0 - uv[1];
        }
        let [x, y] = uv;
        let oriented = match self.orientation {
            2 => [1.0 - x, y],
            3 => [1.0 - x, 1.0 - y],
            4 => [x, 1.0 - y],
            5 => [y, x],
            6 => [y, 1.0 - x],
            7 => [1.0 - y, 1.0 - x],
            8 => [1.0 - y, x],
            _ => [x, y],
        };
        match &self.lens {
            Some(l) => l.source_uv(oriented),
            None => oriented,
        }
    }

    /// The part of the working image (origin + size, 0..1) a frame-space
    /// window shows: the bounding box of its border, which for a straightened
    /// photo includes the slivers the rotation brings in at the sides.
    fn image_rect(&self, win: [f32; 4]) -> [f32; 4] {
        let [x, y, w, h] = win;
        // A lens correction bends the window's straight edges, so an edge's middle
        // can reach further than its corners: probe along the border then.
        let steps = if self.lens.is_some() { 16 } else { 1 };
        let mut border = Vec::new();
        for i in 0..=steps {
            let f = i as f32 / steps as f32;
            border.extend([[x + w * f, y], [x + w * f, y + h], [x, y + h * f], [x + w, y + h * f]]);
        }
        let corners: Vec<[f32; 2]> = border.into_iter().map(|t| self.to_image(t)).collect();
        let lo = |i: usize| corners.iter().map(|c| c[i]).fold(f32::INFINITY, f32::min).clamp(0.0, 1.0);
        let hi = |i: usize| corners.iter().map(|c| c[i]).fold(f32::NEG_INFINITY, f32::max).clamp(0.0, 1.0);
        [lo(0), lo(1), hi(0) - lo(0), hi(1) - lo(1)]
    }
}

/// Photosites past the visible area that any pixel shown can reach: the
/// colour noise reduction's widest ring (two taps 5 apart), sharpening's
/// largest radius (3) and a bilinear tap (16 in all), and RCD's own reach
/// (`rcd::FOOTPRINT`), because the window's outermost RCD-footprint rim is
/// Malvar-He-Cutler. A window always keeps this much beyond what is visible,
/// however deep the zoom, so no tap is clamped at the window's own edge and none
/// reads the rim.
const WINDOW_PAD: f32 = 16.0 + rcd::FOOTPRINT as f32;

/// `r` (origin + size, 0..1) in photosites over `extent`, grown by `margin`
/// of its size on each side plus `WINDOW_PAD`, and clipped to the sensor.
/// None when nothing is left.
fn sensor_rect(r: [f32; 4], extent: [u32; 2], margin: f32) -> Option<[u32; 4]> {
    if r[2] <= 0.0 || r[3] <= 0.0 {
        return None;
    }
    let [ew, eh] = extent.map(|e| e as f32);
    let (mx, my) = (r[2] * ew * margin + WINDOW_PAD, r[3] * eh * margin + WINDOW_PAD);
    let x0 = (r[0] * ew - mx).floor().max(0.0);
    let y0 = (r[1] * eh - my).floor().max(0.0);
    let x1 = ((r[0] + r[2]) * ew + mx).ceil().min(ew);
    let y1 = ((r[1] + r[3]) * eh + my).ceil().min(eh);
    (x1 > x0 && y1 > y0).then(|| [x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32])
}

fn area(r: [u32; 4]) -> u64 {
    r[2] as u64 * r[3] as u64
}

/// The full-resolution window to build for `need` (0..1 over the working
/// image): `DETAIL_MARGIN` to spare on each side, shrunk so the window fits
/// `cap` photosites. None if even `DETAIL_MIN_MARGIN` won't fit.
fn detail_rect(need: [f32; 4], extent: [u32; 2], cap: u64) -> Option<[u32; 4]> {
    let needed = sensor_rect(need, extent, 0.0)?;
    // A margin m on each side grows the area by (1 + 2m)²; 0.95 leaves room
    // for sensor_rect's rounding and its WINDOW_PAD.
    let fits = (((cap as f64 / area(needed) as f64).sqrt() - 1.0) / 2.0 * 0.95) as f32;
    let margin = fits.min(DETAIL_MARGIN);
    if margin < DETAIL_MIN_MARGIN {
        return None;
    }
    let rect = sensor_rect(need, extent, margin)?;
    (area(rect) <= cap).then_some(rect)
}

/// A `w`×`h` Rgba16Float texture for a full-resolution window, or None if the
/// GPU refuses it (see [`allocate_image`]).
/// The one-texel stand-in for "no base plane": log2 luminance -1000 (a half float, 0xE3D0), which
/// pipeline_common.wgsl reads as none.
fn rasters_texture(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mask-rasters"),
        size: wgpu::Extent3d { width: masks::RASTER_SIZE, height: masks::RASTER_SIZE, depth_or_array_layers: masks::MAX_RASTERS as u32 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
    (texture, view)
}

/// The hi tier of the masks' rasters (#861): [`masks::HI_LAYERS`] layers of [`masks::HI_RASTER_SIZE`] square, one byte a texel (8 MB). A raster
/// is kept in a layer's top left corner at its own size.
fn hi_rasters_texture(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mask-rasters-hi"),
        size: wgpu::Extent3d { width: masks::HI_RASTER_SIZE, height: masks::HI_RASTER_SIZE, depth_or_array_layers: masks::HI_LAYERS as u32 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor { dimension: Some(wgpu::TextureViewDimension::D2Array), ..Default::default() });
    (texture, view)
}

/// The fade field's texture: [`masks::FADE_SIZE`] square, one byte a texel, all clear (#855).
fn fade_texture(device: &wgpu::Device) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("mask-fade"),
        size: wgpu::Extent3d { width: masks::FADE_SIZE, height: masks::FADE_SIZE, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Unorm,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let view = texture.create_view(&Default::default());
    (texture, view)
}

/// Lightroom's measured slider effects (`lr_tone`, #543) as a texture the display and histogram shaders read with
/// `textureLoad`: one f32 per texel, [`lr_tone::TABLE_WIDTH`] wide, the five tables stacked. A table in the shader's
/// own text (five arrays of 99 floats) cost the histogram shader two more seconds to compile.
fn lr_table_view(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let texels = lr_tone::table_texels();
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("lr-tone-table"),
        size: wgpu::Extent3d { width: lr_tone::TABLE_WIDTH, height: lr_tone::TABLE_HEIGHT, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R32Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&texels),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(lr_tone::TABLE_WIDTH * 4), rows_per_image: Some(lr_tone::TABLE_HEIGHT) },
        wgpu::Extent3d { width: lr_tone::TABLE_WIDTH, height: lr_tone::TABLE_HEIGHT, depth_or_array_layers: 1 },
    );
    texture.create_view(&Default::default())
}

fn no_base_view(device: &wgpu::Device, queue: &wgpu::Queue) -> wgpu::TextureView {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("no-base"),
        size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba16Float,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let texel: [u16; 4] = [0xE3D0, 0, 0, 0x3C00];
    queue.write_texture(
        texture.as_image_copy(),
        bytemuck::cast_slice(&texel),
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(8), rows_per_image: Some(1) },
        wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
    );
    texture.create_view(&Default::default())
}

fn allocate_window(device: &wgpu::Device, w: u32, h: u32) -> Option<wgpu::Texture> {
    allocate_image(device, w, h, 1)
}

/// The noise table's grain with the cleaned share taken out (#1067): none left at Amount 1, all of it at 0.
fn deep_grain(table: noise::NoiseTable, amount: f32) -> noise::NoiseTable {
    let keep = (1.0 - amount).clamp(0.0, 1.0);
    noise::NoiseTable { spread: table.spread.map(|v| v * keep) }
}

/// A `w` x `h` Rgba16Uint texture for the cleaned camera RGB of the working image as half-float bit patterns (#1067): written a band at a time,
/// read by `mix_develop_cs`. One mip.
fn allocate_clean(device: &wgpu::Device, w: u32, h: u32) -> Option<wgpu::Texture> {
    allocate_texture(device, "deep-clean-camera", w, h, 1, wgpu::TextureFormat::Rgba16Uint, wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_DST).ok()
}

/// Build `texture`'s mip chain, levels 1..`levels`, each a box-downsample of
/// the one before (mipgen.wgsl): real neighbour averaging, which the display
/// samples at fit view and Texture/Clarity/Dehaze read as their blur.
/// Submitted, not waited on.
fn build_mips(
    device: &wgpu::Device,
    mipgen: &MipGenPass,
    texture: &wgpu::Texture,
    w: u32,
    h: u32,
    levels: u32,
    queue: &wgpu::Queue,
) {
    let level_view = |level: u32| {
        texture.create_view(&wgpu::TextureViewDescriptor {
            base_mip_level: level,
            mip_level_count: Some(1),
            ..Default::default()
        })
    };
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("mipgen") });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("mipgen"), timestamp_writes: None });
        pass.set_pipeline(&mipgen.pipeline);
        for level in 1..levels {
            let (src, dst) = (level_view(level - 1), level_view(level));
            let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("mipgen-bind"),
                layout: &mipgen.bind_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&src) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&dst) },
                ],
            });
            let (lw, lh) = (w >> level, h >> level);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(lw.max(1).div_ceil(16), lh.max(1).div_ceil(16), 1);
        }
    }
    queue.submit([encoder.finish()]);
}

/// A `w`×`h` Rgba16Float texture of `mips` mip levels for a copy of the
/// working image or a full-resolution window, or None if the GPU refuses it
/// (see [`allocate_texture`]); the caller shows what it has instead.
fn allocate_image(device: &wgpu::Device, w: u32, h: u32, mips: u32) -> Option<wgpu::Texture> {
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
    allocate_texture(device, "detail-image", w, h, mips, wgpu::TextureFormat::Rgba16Float, usage)
        .inspect_err(|e| eprintln!("full-resolution window {w}x{h} not allocated, showing the working image: {e}"))
        .ok()
}

/// Run `f` with the device's out-of-memory and validation errors caught here
/// instead of raised as uncaptured errors, which mark the whole viewport lost
/// (`Viewport::lost`): Err with the GPU's reason if either fired. What `f` made
/// is not to be used then.
fn guarded<T>(device: &wgpu::Device, f: impl FnOnce() -> T) -> Result<T, String> {
    device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
    device.push_error_scope(wgpu::ErrorFilter::Validation);
    let made = f();
    let invalid = pollster::block_on(device.pop_error_scope());
    let out_of_memory = pollster::block_on(device.pop_error_scope());
    match invalid.or(out_of_memory) {
        Some(e) => Err(e.to_string()),
        None => Ok(made),
    }
}

/// A `w`×`h` texture, or the GPU's reason for refusing it (out of memory, or
/// past its size limits) — instead of wgpu's default of panicking on an
/// uncaptured error. The scopes are checked before the texture is used
/// anywhere: an invalid texture in a bind group would raise a second error,
/// outside them.
fn allocate_texture(
    device: &wgpu::Device,
    label: &str,
    w: u32,
    h: u32,
    mips: u32,
    format: wgpu::TextureFormat,
    usage: wgpu::TextureUsages,
) -> Result<wgpu::Texture, String> {
    guarded(device, || {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: mips,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats: &[],
        })
    })
}

/// How the file's pixels go to the GPU: the largest code (0: half floats of linear light, #545), the bytes a pixel, and the bytes.
fn source_codes(d: &DecodedImage) -> Result<(u32, u32, &[u8])> {
    let (top, pixel, bytes): (u32, u32, &[u8]) = match &d.samples {
        Samples::Rgba8(px) => (255, 4, px.as_slice()),
        Samples::Rgba16(px) => (65535, 8, bytemuck::cast_slice::<u16, u8>(px)),
        Samples::LinearF16(px) => (0, 8, bytemuck::cast_slice::<u16, u8>(px)),
    };
    let want = d.w as usize * pixel as usize * d.h as usize;
    anyhow::ensure!(bytes.len() == want, "a {}x{} image takes {want} bytes of pixels, not {}", d.w, d.h, bytes.len());
    Ok((top, pixel, bytes))
}

/// Rows of `row_bytes` that one upload band holds, of `h`.
fn band_rows(row_bytes: usize, h: u32) -> u32 {
    (CONVERT_BAND_BYTES / row_bytes).clamp(1, h as usize) as u32
}

/// A storage buffer to put a band of source rows in, or the GPU's reason for refusing it.
fn upload_buffer(device: &wgpu::Device, label: &str, size: u64) -> Result<wgpu::Buffer, String> {
    guarded(device, || {
        device.create_buffer(&wgpu::BufferDescriptor { label: Some(label), size, usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false })
    })
}

/// Storage-texture bindings need a single-mip view.
fn mip0_view(texture: &wgpu::Texture) -> wgpu::TextureView {
    texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level: 0, mip_level_count: Some(1), ..Default::default() })
}

/// Whether the current full-resolution window `have` can serve `need`: it
/// covers it, and is no more than four times its area. Zooming in a level
/// quarters the area needed, so this rebuilds a smaller window on each zoom
/// in, while a pan (same area) keeps reusing it.
fn reuse_window(have: [u32; 4], need: [u32; 4]) -> bool {
    contains(have, need) && area(need) * 4 >= area(have)
}

/// True for a plain 2×2 Bayer mosaic: one red, one blue and two green
/// photosites, repeating every two. The full-resolution pass (Malvar-He-Cutler)
/// is only correct for that; X-Trans, four-colour and monochrome sensors keep
/// the working image at every zoom.
fn is_bayer_2x2(cfa: &rawler::CFA) -> bool {
    if cfa.width == 0 || !cfa.is_rgb() {
        return false;
    }
    let mut count = [0; 3];
    for (row, col) in [(0, 0), (0, 1), (1, 0), (1, 1)] {
        match cfa.color_at(row, col) {
            c @ 0..=2 => count[c] += 1,
            _ => return false,
        }
    }
    // The pattern is stored repeated over 48×48, so any period shows up here.
    count == [1, 2, 1] && (0..48).all(|r| (0..48).all(|c| cfa.color_at(r, c) == cfa.color_at(r % 2, c % 2)))
}

/// Whether `STORYLIGHT_GPU` asks for Windows' software adapter (WARP): a test and dev switch (#1087), so the render suite can run on a machine with no
/// usable GPU. It changes no default: unset, the app and the tests pick the best adapter as before.
pub fn wants_software_adapter(value: Option<&str>) -> bool {
    value.is_some_and(|v| v.eq_ignore_ascii_case("warp"))
}

fn software_adapter_requested() -> bool {
    wants_software_adapter(std::env::var("STORYLIGHT_GPU").ok().as_deref())
}

/// Refuse a raw this build cannot demosaic correctly, with a message that says why (#426). The working image
/// collapses 2x2 quads that hold one red, two green and one blue; on an X-Trans (6x6), four-colour or monochrome
/// sensor that is a wrong picture at every zoom, so none is made. (The camera's embedded preview still shows in the
/// Library; only the Develop decode is refused.)
fn check_supported_sensor(cpp: usize, cfa: &rawler::CFA, camera: &str) -> Result<()> {
    if cpp != 1 {
        return Err(anyhow!("Storylight can't develop this camera's raw files yet ({camera}): unsupported raw layout, {cpp} components per pixel (expected a Bayer mosaic)"));
    }
    if !is_bayer_2x2(cfa) {
        let what = if cfa.width == 0 {
            "a monochrome or colour-filter-less"
        } else if !cfa.is_rgb() {
            "a four-colour"
        } else if cfa.width == 6 && cfa.height == 6 {
            "an X-Trans"
        } else {
            "a non-Bayer"
        };
        return Err(anyhow!(
            "Storylight can't develop this camera's raw files yet ({camera}): this is {what} raw ({}x{} colour pattern), and Storylight can only develop plain Bayer sensors for now",
            cfa.width,
            cfa.height
        ));
    }
    Ok(())
}

fn contains(outer: [u32; 4], inner: [u32; 4]) -> bool {
    outer[0] <= inner[0]
        && outer[1] <= inner[1]
        && outer[0] + outer[2] >= inner[0] + inner[2]
        && outer[1] + outer[3] >= inner[1] + inner[3]
}

fn union_rect(a: [f32; 4], b: [f32; 4]) -> [f32; 4] {
    let (x0, y0) = (a[0].min(b[0]), a[1].min(b[1]));
    let (x1, y1) = ((a[0] + a[2]).max(b[0] + b[2]), (a[1] + a[3]).max(b[1] + b[3]));
    [x0, y0, x1 - x0, y1 - y0]
}

/// What a frame cost on this thread, split where the time can go (#920): the whole call, and of it the wait for the window's next
/// texture (the previous frame's GPU work, with a frame latency of 1), the queue submits, and the present. Encoding is the rest.
#[derive(Clone, Copy, Debug, Default)]
pub struct RenderStats {
    pub cpu_encode_ms: f32,
    pub acquire_ms: f32,
    pub submit_ms: f32,
    pub present_ms: f32,
}

/// Timing splits from `load_image`, for the shell's perf log lines.
pub struct LoadStats {
    /// The profile this render used, and every profile available for the
    /// camera — so the UI can populate a picker without decoding twice.
    pub profile: String,
    pub profiles_available: Vec<String>,
    /// True when the DCP index was still being built at open time, so
    /// `profiles_available` holds only the camera's own profile. The UI asks
    /// again (`dcp::for_camera`, off the open path) to fill the picker.
    pub profiles_pending: bool,
    /// "Make Model" as the DCP index keys it — what to ask with.
    pub camera_model: String,
    pub width: u32,
    pub height: u32,
    /// Full sensor dimensions, before the half-resolution demosaic. The working
    /// texture is half of these, so a crop size readout that spoke in working
    /// pixels would understate the real output by 2x in each axis. (A
    /// non-raw's own size; larger than width/height only if it was shrunk to
    /// the GPU limit.)
    pub full_width: u32,
    pub full_height: u32,
    /// EXIF orientation (1..8) the image will be displayed with, before any
    /// user quarter-turn. The shell reports the display aspect from it so the
    /// crop tool can map a pointer position inside the letterboxed viewport.
    pub orientation: u32,
    pub decode_ms: f32,
    pub demosaic_ms: f32,
    pub upload_ms: f32,
    pub mipgen_ms: f32,
    /// Time spent resolving the colour profile (DCP index lookup + any chosen
    /// profile parse). Was an untimed gap that hid the bulk of a 70 s freeze;
    /// timed now so a future slow open names it instead of "shader compile".
    pub profile_ms: f32,
}

/// The CPU-decoded half of a raw load — everything `Viewport::decode_raw`
/// produces before any GPU work (the Bayer plane, dimensions, the demosaic
/// uniform + look table, orientation, and profile metadata). Owned and `Send`,
/// so it can be produced on a background thread and kept in the decode store,
/// then uploaded by `Viewport::load_decoded` when the user actually opens the
/// frame. This is the unit the decode store keeps. Fields are private — callers
/// treat it as an opaque, cacheable token. Note: holds the full-res Bayer plane
/// (~93 MB for a 45 MP sensor), so cache it in tight bounds.
pub struct DecodedRaw {
    bayer: Vec<u16>,
    full_w: u32,
    full_h: u32,
    w: u32,
    h: u32,
    uniform: DemosaicUniform,
    /// A plain 2×2 Bayer mosaic (`is_bayer_2x2`): only then is the Bayer plane
    /// kept for full-resolution zoom.
    bayer_2x2: bool,
    look_data: Vec<f32>,
    orientation: u32,
    profile_name: String,
    profiles_available: Vec<String>,
    profiles_pending: bool,
    /// Rendered with the camera's matrix only because the profile index wasn't
    /// ready and the default profile couldn't be found without it.
    provisional: bool,
    /// Gets the default look (base_tone.rs): the profile has no tone curve of
    /// its own.
    base_look: bool,
    camera_model: String,
    /// The as-shot light in Kelvin ([`auto::shot_kelvin`] of [`color::daylight_weight`]), for Auto WB (#739).
    shot_k: f32,
    /// The as-shot and the grey-world light, read once with the decode (#1069); `None` for a camera or frame that cannot tell.
    wb_lights: Option<(f32, f32)>,
    decode_ms: f32,
    profile_ms: f32,
    /// What counting the clipped photosites needs ([`DecodedRaw::clip_inputs`]):
    /// the clip point of red, green and blue, the image's crop `[x, y, w, h]` on the plane, and the
    /// 2 x 2 colour pattern, `None` for an integer plane that isn't a 2 x 2
    /// mosaic or a float raw.
    white: [u32; 3],
    crop: [usize; 4],
    pattern: Option<[[usize; 2]; 2]>,
}

/// What a decode's `profile` argument asks for: whether the camera's own matrix was asked for by name, and the DCP asked
/// for by name, if any. The default profile, Adobe Standard, asked for by name is not "a named DCP": it is what no name
/// gets, so it is `None` here and goes the way of the default, which never waits for the profile index (#346).
pub(crate) fn profile_request(profile: Option<&str>) -> (bool, Option<&str>) {
    let camera_by_name = profile == Some(color::CAMERA_NEUTRAL);
    let wanted = profile.filter(|n| *n != color::CAMERA_NEUTRAL && *n != color::DEFAULT_PROFILE);
    (camera_by_name, wanted)
}

/// Whether a raw developed through prof gets the default look: only when the
/// profile has no tone curve of its own (that one is applied in the demosaic).
fn gets_base_look(prof: &color::ColorProfile) -> bool {
    prof.look.as_ref().map_or(true, |l| l.tone_curve.is_none())
}

impl DecodedRaw {
    /// The sensor frame the deep-denoise cache holds, in photosites: the extent `demosaic_window` and `demosaic_strip` address (2w x 2h).
    pub fn frame_extent(&self) -> (u32, u32) {
        (self.w * 2, self.h * 2)
    }

    /// Not one to cache: a later decode, once the profile index is ready, may
    /// use a different profile.
    pub fn is_provisional(&self) -> bool {
        self.provisional
    }

    /// The sensor plane for counting clipped photosites (the library's
    /// `count_clipped`): `(plane, width, height, crop [x, y, w, h], white
    /// level, 2 x 2 colour pattern)`. `None` when it isn't an integer 2 x 2
    /// Bayer plane.
    pub fn clip_inputs(&self) -> Option<(&[u16], usize, usize, [usize; 4], [u32; 3], [[usize; 2]; 2])> {
        Some((&self.bayer, self.full_w as usize, self.full_h as usize, self.crop, self.white, self.pattern?))
    }

    /// #933 (the mean restore): the Bayer plane as the sensor recorded it, for a worker that wants the SIGNED values (the demosaic floors every
    /// photosite at zero after the black level, which biases a shadow's mean upward): `(samples, width, height, black, 1 / range, red site, blue site)`
    /// with the sites as `(x, y)` in a 2 x 2 cell. `None` for a mosaic that is not a plain 2 x 2 Bayer of integers.
    pub fn signed_mosaic(&self) -> Option<(&[u16], usize, usize, f32, f32, (usize, usize), (usize, usize))> {
        if !self.bayer_2x2 || self.uniform.black_range[2] > 0.5 {
            return None;
        }
        let u = &self.uniform;
        let site = |v: u32| ((v & 1) as usize, (v >> 1) as usize);
        Some((&self.bayer, self.full_w as usize, self.full_h as usize, u.black_range[0], u.black_range[1], site(u.cfa_dims[0]), site(u.cfa_dims[1])))
    }

    /// Heap bytes held: the Bayer plane and the look table (the rest is a few
    /// hundred bytes).
    pub fn bytes(&self) -> usize {
        self.bayer.len() * std::mem::size_of::<u16>() + self.look_data.len() * std::mem::size_of::<f32>()
    }
}

/// The samples of a [`DecodedImage`], as the file's decoder gave them. A bit
/// depth is a variant, so adding one changes no signature.
pub enum Samples {
    /// 8 bits a channel, sRGB-encoded, straight alpha, RGBA order.
    Rgba8(Vec<u8>),
    /// 16 bits a channel, sRGB-encoded, straight alpha, RGBA order: a 16-bit
    /// file as stored, or a float one clamped to 0..1.
    Rgba16(Vec<u16>),
    /// Half floats (their bits) of LINEAR light in the working primaries (sRGB's), alpha 1, RGBA order, unclamped above
    /// 1: a Lightroom HDR DNG, which is scene-linear to begin with (#545).
    LinearF16(Vec<u16>),
}

/// The CPU-decoded half of a non-raw load (a JPEG, TIFF or PNG): everything
/// `Viewport::decode_rgb_image` produces before any GPU work, the counterpart
/// of [`DecodedRaw`]. Owned and `Send`, so it can be made on a background
/// thread and kept in the decode store, then converted and uploaded by
/// `Viewport::load_decoded_image` when the frame is opened. Plain data: the
/// samples are the file's pixels as stored (shrunk if the file was wider than
/// the GPU takes), not turned by `orientation`.
pub struct DecodedImage {
    pub samples: Samples,
    /// The size of `samples`.
    pub w: u32,
    pub h: u32,
    /// The size of the file, which is `w` x `h` unless it was shrunk to fit
    /// the GPU's texture limit.
    pub full_w: u32,
    pub full_h: u32,
    /// EXIF orientation (1..8) the image is displayed with, as the caller read
    /// it from the file. The shader turns the image; nothing here does.
    pub orientation: u32,
    pub decode_ms: f32,
}

impl DecodedImage {
    /// Heap bytes held: the samples.
    pub fn bytes(&self) -> usize {
        match &self.samples {
            Samples::Rgba8(px) => px.len(),
            Samples::Rgba16(px) | Samples::LinearF16(px) => px.len() * std::mem::size_of::<u16>(),
        }
    }
}

/// What an open decodes to: a raw's Bayer plane or a non-raw's pixels. The
/// decode store (the app's wanted list) holds these, and the render thread
/// uploads them (`Viewport::load_decoded`, `Viewport::load_decoded_image`).
/// Cloning shares the decode.
#[derive(Clone)]
pub enum Decoded {
    Raw(std::sync::Arc<DecodedRaw>),
    Image(std::sync::Arc<DecodedImage>),
}

impl Decoded {
    /// Heap bytes held, which the decode store is bounded by.
    pub fn bytes(&self) -> usize {
        match self {
            Decoded::Raw(r) => r.bytes(),
            Decoded::Image(i) => i.bytes(),
        }
    }
}

/// The picker's list: the camera's own profile first, then every DCP for the
/// camera by name.
pub fn profile_names(available: std::collections::HashMap<String, std::path::PathBuf>) -> Vec<String> {
    let mut names: Vec<String> =
        std::iter::once(color::CAMERA_NEUTRAL.to_string()).chain(available.into_keys()).collect();
    names[1..].sort();
    names
}

/// How the full-resolution window (the 100% view, and a full-size export) turns the mosaic into colour (#711, #76).
/// `Rcd` is cleaner at fine detail and edges with less false colour, and a little slower; both are one dispatch chain on
/// the GPU. A float mosaic (an HDR merge) is always `Mhc`: it holds scene light past 1.0, which RCD's 0..1 maths would clip.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum DemosaicMethod {
    #[default]
    Mhc,
    Rcd,
}

/// Uniform for one band of the RCD passes — must match `RcdParams` in demosaic.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct RcdUniform {
    band: [u32; 4], // the band's first row (window-relative), its height, the window's width and height
    own: [u32; 4],  // the first band row written, one past the last
    scale: [f32; 4],
}

/// The matched sharpening after RCD (`rcd::match_sharpen`, radius `MATCH_SIGMA` 0.6 in the shader), **off: 0** (Tech Lead,
/// board 900, #711). The #76 gate measured RCD 3-6% softer than Malvar-He-Cutler on the demosaic alone, and 0.5 was fitted
/// to put that back (at 0.5 the gate's sharp measure was 0.988 to 0.998 at ISO 10000 and 1.002 to 1.011 at ISO 160). But
/// that was measured before the colour matrix and the tone curve; measured through the real pipeline (board 874) RCD is
/// not softer in the output (sharp ratio to MHC 0.99-1.02 with no match), and 0.5 over-sharpens and adds noise in flat
/// areas. Not 0.1 either: nothing measured asks for it. The pass and its amount stay, for measuring; an amount of 0 skips it
/// (`match_sharpen` returns at once, the shader copies the pixel through).
pub const RCD_MATCH_AMOUNT: f32 = 0.0;

/// Floats of intermediate storage a band of RCD may use: five f32 buffers of `RCD_BAND_PX` photosites each (about 40 MB).
const RCD_BAND_PX: u64 = 2_000_000;

/// RCD's reach in photosites (`rcd::FOOTPRINT`): a band is cut with this many rows more at each side so its own rows are
/// exact; a window's rim this wide is Malvar-He-Cutler.
const RCD_FOOTPRINT: u32 = rcd::FOOTPRINT as u32;

/// The compute pipelines of the RCD passes (group 0 as the demosaic's, group 1 the band's buffers). Built the first time
/// a window asks for RCD, so a session that never does pays nothing.
struct RcdPass {
    layout: wgpu::BindGroupLayout,
    prep: wgpu::ComputePipeline,
    dir: wgpu::ComputePipeline,
    green: wgpu::ComputePipeline,
    diag: wgpu::ComputePipeline,
    across: wgpu::ComputePipeline,
    atgreen: wgpu::ComputePipeline,
    assemble: wgpu::ComputePipeline,
    matched: wgpu::ComputePipeline,
}

impl RcdPass {
    fn new(device: &wgpu::Device, group0: &wgpu::BindGroupLayout) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("demosaic-rcd"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/demosaic.wgsl").into()),
        });
        let storage = |binding: u32| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: false }, has_dynamic_offset: false, min_binding_size: None },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("demosaic-rcd-bind"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                storage(1),
                storage(2),
                storage(3),
                storage(4),
                storage(5),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("demosaic-rcd-layout"),
            bind_group_layouts: &[group0, &layout],
            push_constant_ranges: &[],
        });
        let pipe = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pl),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        Self {
            layout,
            prep: pipe("rcd_prep_cs"),
            dir: pipe("rcd_dir_cs"),
            green: pipe("rcd_green_cs"),
            diag: pipe("rcd_diag_cs"),
            across: pipe("rcd_across_cs"),
            atgreen: pipe("rcd_atgreen_cs"),
            assemble: pipe("rcd_assemble_cs"),
            matched: pipe("rcd_match_cs"),
        }
    }
}

/// The window's bands: (first row, one past the last row) of the rows each band writes, so that a band with
/// `RCD_FOOTPRINT` rows more each side fits `RCD_BAND_PX` photosites at a window `w` wide.
fn rcd_bands(w: u32, h: u32, budget: u64) -> Vec<(u32, u32)> {
    let rows = ((budget / w.max(1) as u64) as u32).saturating_sub(2 * RCD_FOOTPRINT).max(16);
    (0..h).step_by(rows as usize).map(|y| (y, (y + rows).min(h))).collect()
}

/// The RCD passes over the window `rect`, a band of rows at a time (`rcd_bands`), into the window's texture (bound in
/// `bind`, group 0). The intermediate buffers are made for this window and go with it.
fn encode_rcd(device: &wgpu::Device, queue: &wgpu::Queue, demosaic: &DemosaicPass, encoder: &mut wgpu::CommandEncoder, bind: &wgpu::BindGroup, u: &DemosaicUniform, rect: [u32; 4], budget: u64) {
    let pass = demosaic.rcd.get_or_init(|| RcdPass::new(device, &demosaic.bind_layout));
    let (w, h) = (rect[2], rect[3]);
    let bands = rcd_bands(w, h, budget);
    let rows = bands.iter().map(|&(a, b)| b - a).max().unwrap_or(0) + 2 * RCD_FOOTPRINT;
    let bytes = (w as u64 * rows as u64 * 4).max(16);
    let buf = |label: &str| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE,
            mapped_at_creation: false,
        })
    };
    let (cfa, vh, tmp, g, x) = (buf("rcd-cfa"), buf("rcd-vh"), buf("rcd-tmp"), buf("rcd-green"), buf("rcd-x"));
    // the white balance gains over the largest, so the white balanced mosaic stays inside 0..1 (as RCD wants)
    let k = u.wb[0].max(u.wb[1]).max(u.wb[2]).max(1e-6);
    let scale = [u.wb[0] / k, u.wb[1] / k, u.wb[2] / k, RCD_MATCH_AMOUNT];
    for (r0, r1) in bands {
        let y0 = r0.saturating_sub(RCD_FOOTPRINT);
        let y1 = (r1 + RCD_FOOTPRINT).min(h);
        let params = RcdUniform { band: [y0, y1 - y0, w, h], own: [r0 - y0, r1 - y0, 0, 0], scale };
        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("rcd-params"),
            size: std::mem::size_of::<RcdUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&params_buf, 0, bytemuck::bytes_of(&params));
        let band_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("rcd-band"),
            layout: &pass.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: cfa.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 2, resource: vh.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: tmp.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: g.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: x.as_entire_binding() },
            ],
        });
        for pipeline in [&pass.prep, &pass.dir, &pass.green, &pass.diag, &pass.across, &pass.atgreen, &pass.assemble, &pass.matched] {
            let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("demosaic-rcd"), timestamp_writes: None });
            cp.set_pipeline(pipeline);
            cp.set_bind_group(0, bind, &[]);
            cp.set_bind_group(1, &band_bind, &[]);
            cp.dispatch_workgroups(w.div_ceil(16), (y1 - y0).div_ceil(16), 1);
        }
    }
}

/// Uniform for the demosaic compute pass — must match `DemosaicParams` in
/// demosaic.wgsl (sixteen 16-byte rows, 256 bytes total).
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DemosaicUniform {
    wb: [f32; 4],          // premultiplied gains (wr, 1.0, wb, 0)
    black_range: [f32; 4], // x = black level, y = 1.0 / range, z = 1 when the mosaic holds half floats
    cfa_dims: [u32; 4],    // x = r_off packed (x | y<<1), y = b_off packed, z = half_w, w = half_h
    cam_to_srgb: [[f32; 4]; 3], // camera RGB -> linear sRGB, row-per-slot
    cam_to_pp: [[f32; 4]; 3],   // the look path: camera RGB -> reference space
    pp_to_srgb: [[f32; 4]; 3],
    hsm_dims: [u32; 4],  // hue, sat, value, offset into the look buffer
    look_dims: [u32; 4],
    curve: [u32; 4],     // point count, offset, has_look, w = 1: store the normalised camera RGB, not the developed pixel (#933)
    window: [u32; 4],    // demosaic_full_cs: sensor window origin + size
}

/// How the Color slider (0..1) becomes the denoise pass's colour mix:
/// `min(1, c · MIX)`. Calibrated against Lightroom on an R5 at ISO 800
/// (`lightroom_detail_comparison`): Lightroom's 25 leaves fine colour speckle
/// at 0.0033, our full mix over neighbours one photosite apart at 0.0036, so
/// 25 is the full mix. Above it, wider rings of taps fade in continuously
/// (`DenoisePass::shape`), for blotches wider than a photosite.
const COLOR_NR_MIX: f32 = 4.0;

/// Our sharpening Amount for Lightroom's: the unsharp mask here (applied to
/// encoded brightness, as Lightroom's is) needs 5.5 times Lightroom's number to
/// match it. Measured on an R5 raw at Radius 1 (`lightroom_detail_comparison`)
/// against Lightroom's 40 on edge crispness and on grain together.
const SHARPEN_GAIN: f32 = 5.5;

/// Uniform for the noise-reduction pass — must match `DenoiseParams` in
/// denoise.wgsl.
#[repr(C)]
#[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
struct DenoiseUniform {
    amounts: [f32; 4], // luminance, colour mix, ring-3 and ring-5 weights
    dims: [u32; 4],    // image size in texels
    site: [f32; 4],    // photosites per texel (1, or 2 for a raw's working image)
    spread0: [f32; 4], // the photo's noise per brightness band (noise.rs), bands 0-3
    spread1: [f32; 4], // bands 4-7
}

/// Noise reduction for the full-resolution window (denoise.wgsl): reads the
/// demosaiced window, writes the denoised one the display shader samples.
struct DenoisePass {
    pipeline: wgpu::ComputePipeline,
    bind_layout: wgpu::BindGroupLayout,
    params_buf: wgpu::Buffer,
}

impl DenoisePass {
    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("denoise"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/denoise.wgsl").into()),
        });
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("denoise-bind"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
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
                        format: wgpu::TextureFormat::Rgba16Float,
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
        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("denoise-layout"),
            bind_group_layouts: &[&bind_layout],
            push_constant_ranges: &[],
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("denoise-pipeline"),
            layout: Some(&layout),
            module: &shader,
            entry_point: Some("denoise_cs"),
            compilation_options: Default::default(),
            cache: None,
        });
        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("denoise-params"),
            size: std::mem::size_of::<DenoiseUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { pipeline, bind_layout, params_buf }
    }

    /// The shader's (luminance, colour mix, colour tap spacing) for the
    /// sliders (luminance, colour; 0..1, Lightroom's 0..100 scaled).
    fn shape(amounts: [f32; 2]) -> [f32; 4] {
        let c = amounts[1];
        // The wider rings fade in over 25..60 (3 apart) and 60..100 (5 apart).
        let ring3 = ((c - 0.25) / 0.35).clamp(0.0, 1.0);
        let ring5 = ((c - 0.6) / 0.4).clamp(0.0, 1.0);
        [amounts[0], (c * COLOR_NR_MIX).min(1.0), ring3, ring5]
    }

    /// Denoise `src` into `dst` (same size) with `amounts` (luminance, colour).
    /// Submitted, not waited on.
    #[allow(clippy::too_many_arguments)]
    fn run(&self, device: &wgpu::Device, queue: &wgpu::Queue, src: &wgpu::Texture, dst: &wgpu::Texture, amounts: [f32; 2], site: f32, noise: &noise::NoiseTable) {
        self.run_shaped(device, queue, src, dst, Self::shape(amounts), site, noise);
    }

    #[allow(clippy::too_many_arguments)]
    fn run_shaped(&self, device: &wgpu::Device, queue: &wgpu::Queue, src: &wgpu::Texture, dst: &wgpu::Texture, s: [f32; 4], site: f32, noise: &noise::NoiseTable) {
        let (w, h) = (src.width(), src.height());
        let sp = noise.spread;
        let u = DenoiseUniform {
            amounts: s,
            dims: [w, h, 0, 0],
            site: [site, 0.0, 0.0, 0.0],
            spread0: [sp[0], sp[1], sp[2], sp[3]],
            spread1: [sp[4], sp[5], sp[6], sp[7]],
        };
        queue.write_buffer(&self.params_buf, 0, bytemuck::bytes_of(&u));
        // Level 0 of each: a storage binding can't span several mips, and the
        // working image's copy has a chain (rebuilt after this pass).
        let level0 = wgpu::TextureViewDescriptor { base_mip_level: 0, mip_level_count: Some(1), ..Default::default() };
        let src_view = src.create_view(&level0);
        let dst_view = dst.create_view(&level0);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("denoise-bind"),
            layout: &self.bind_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&src_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&dst_view) },
                wgpu::BindGroupEntry { binding: 2, resource: self.params_buf.as_entire_binding() },
            ],
        });
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("denoise") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("denoise"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
        }
        queue.submit([encoder.finish()]);
    }
}

struct DemosaicPass {
    pipeline: wgpu::ComputePipeline,
    /// `demosaic_full_cs`: a window of the sensor at full resolution.
    full_pipeline: wgpu::ComputePipeline,
    /// `develop_cs`: normalised camera RGB texels (half-float bits in an Rgba16Uint texture) developed as a window is (#933).
    develop_pipeline: wgpu::ComputePipeline,
    /// `mix_develop_cs` (#1067): the plain camera RGB and the cleaned camera RGB mixed by Amount, then developed.
    mix_pipeline: wgpu::ComputePipeline,
    mix_layout: wgpu::BindGroupLayout,
    bind_layout: wgpu::BindGroupLayout,
    params_buf: wgpu::Buffer,
    /// Hue/sat map, look table and tone curve, packed end to end. Grown on
    /// demand; a one-float placeholder when no profile has a look, because a
    /// zero-sized storage binding is invalid.
    look_buf: wgpu::Buffer,
    look_len: usize,
    rcd: std::cell::OnceCell<RcdPass>,
}

/// Flatten a profile's look into the buffer layout the shader indexes, and the
/// dims/offsets that tell it where each piece is.
///
/// Offsets are in f32 units, not bytes — the shader reads `array<f32>`.
fn pack_look(profile: &color::ColorProfile) -> (Vec<f32>, DemosaicUniform) {
    let mut u = <DemosaicUniform as bytemuck::Zeroable>::zeroed();
    u.cam_to_srgb = profile.to_uniform_rows();
    let Some(look) = &profile.look else { return (Vec::new(), u) };

    let rows = |m: &[[f32; 3]; 3]| {
        [
            [m[0][0], m[0][1], m[0][2], 0.0],
            [m[1][0], m[1][1], m[1][2], 0.0],
            [m[2][0], m[2][1], m[2][2], 0.0],
        ]
    };
    u.cam_to_pp = rows(&look.cam_to_prophoto);
    u.pp_to_srgb = rows(&look.prophoto_to_srgb);
    u.curve[2] = 1; // has_look

    let mut data: Vec<f32> = Vec::new();
    if let Some(t) = &look.hue_sat_map {
        u.hsm_dims = [t.dims[0] as u32, t.dims[1] as u32, t.dims[2] as u32, data.len() as u32];
        data.extend_from_slice(&t.data);
    }
    if let Some(t) = &look.look_table {
        u.look_dims = [t.dims[0] as u32, t.dims[1] as u32, t.dims[2] as u32, data.len() as u32];
        data.extend_from_slice(&t.data);
    }
    if let Some(c) = &look.tone_curve {
        u.curve[0] = c.len() as u32;
        u.curve[1] = data.len() as u32;
        data.extend(c.iter().flat_map(|p| [p[0], p[1]]));
    }
    (data, u)
}

impl DemosaicPass {
    /// Make sure the look buffer can hold `data`, reallocating when a profile
    /// with bigger tables arrives, and upload it.
    fn upload_look(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, data: &[f32]) {
        let want = data.len().max(1);
        if want > self.look_len {
            self.look_buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("demosaic-look"),
                size: (want * 4) as u64,
                usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.look_len = want;
        }
        if !data.is_empty() {
            queue.write_buffer(&self.look_buf, 0, bytemuck::cast_slice(data));
        }
    }

    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("demosaic"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/demosaic.wgsl").into()),
        });

        let base_entries = [
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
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
                        format: wgpu::TextureFormat::Rgba16Float,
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
                // The profile's tables. Read-only storage rather than 3D
                // textures on purpose: we index it manually, so there is no
                // dependence on a sampler's filtering precision, which varies
                // between vendors and would make GPU/CPU parity untestable.
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
        ];
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("demosaic-bind"), entries: &base_entries });
        // #1067: the same four bindings and the plain camera RGB (a float texture read by `textureLoad`)
        let mut mix_entries = base_entries.to_vec();
        mix_entries.push(wgpu::BindGroupLayoutEntry {
            binding: 4,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        });
        let mix_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("demosaic-mix-bind"), entries: &mix_entries });
        let mix_pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("demosaic-mix-layout"),
            bind_group_layouts: &[&mix_layout],
            push_constant_ranges: &[],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("demosaic-layout"),
            bind_group_layouts: &[&bind_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("demosaic-pipeline"),
            layout: Some(&layout),
            module: &shader,
            entry_point: Some("demosaic_half_cs"),
            compilation_options: Default::default(),
            cache: None,
        });
        let full_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("demosaic-full-pipeline"),
            layout: Some(&layout),
            module: &shader,
            entry_point: Some("demosaic_full_cs"),
            compilation_options: Default::default(),
            cache: None,
        });
        let develop_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("demosaic-develop-pipeline"),
            layout: Some(&layout),
            module: &shader,
            entry_point: Some("develop_cs"),
            compilation_options: Default::default(),
            cache: None,
        });

        let mix_pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("demosaic-mix-pipeline"),
            layout: Some(&mix_pipeline_layout),
            module: &shader,
            entry_point: Some("mix_develop_cs"),
            compilation_options: Default::default(),
            cache: None,
        });

        let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("demosaic-params"),
            size: std::mem::size_of::<DemosaicUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        // A storage binding may not be zero-sized, so start with a single
        // float; `ensure_look` grows it when a profile with tables arrives.
        let look_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("demosaic-look"),
            size: 4,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Self { pipeline, full_pipeline, develop_pipeline, mix_pipeline, mix_layout, bind_layout, params_buf, look_buf, look_len: 1, rcd: std::cell::OnceCell::new() }
    }
}

/// Box-downsample compute pass: builds the working image's mip chain one
/// level at a time (mip 0 comes from the demosaic pass). Read as a real blur
/// via `textureSampleLevel` for Texture/Clarity/Dehaze.
struct MipGenPass {
    pipeline: wgpu::ComputePipeline,
    bind_layout: wgpu::BindGroupLayout,
}

impl MipGenPass {
    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("mipgen"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/mipgen.wgsl").into()),
        });

        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("mipgen-bind"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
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
                        format: wgpu::TextureFormat::Rgba16Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
            ],
        });

        let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("mipgen-layout"),
            bind_group_layouts: &[&bind_layout],
            push_constant_ranges: &[],
        });

        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("mipgen-pipeline"),
            layout: Some(&layout),
            module: &shader,
            entry_point: Some("mipgen_cs"),
            compilation_options: Default::default(),
            cache: None,
        });

        Self { pipeline, bind_layout }
    }
}

/// The edge-aware base plane's compute passes (guided.wgsl; #650): a self-guided filter of the
/// working image's log luminance, so Highlights and Shadows can weigh a pixel by its local
/// brightness without a halo at a hard edge.
struct BasePass {
    /// luma, box_h, box_v, ab, final.
    pipelines: [wgpu::ComputePipeline; 5],
    layout: wgpu::BindGroupLayout,
    out_layout: wgpu::BindGroupLayout,
}

impl BasePass {
    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("guided"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/guided.wgsl").into()),
        });
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("guided-bind"),
            entries: &[
                tex(0),
                tex(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba32Float,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
            ],
        });
        let out_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("guided-out"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::COMPUTE,
                ty: wgpu::BindingType::StorageTexture {
                    access: wgpu::StorageTextureAccess::WriteOnly,
                    format: wgpu::TextureFormat::Rgba16Float,
                    view_dimension: wgpu::TextureViewDimension::D2,
                },
                count: None,
            }],
        });
        let plain = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("guided-layout"),
            bind_group_layouts: &[&layout],
            push_constant_ranges: &[],
        });
        let last = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("guided-final-layout"),
            bind_group_layouts: &[&layout, &out_layout],
            push_constant_ranges: &[],
        });
        let make = |entry: &str, pipeline_layout: &wgpu::PipelineLayout| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(pipeline_layout),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipelines = [
            make("luma_cs", &plain),
            make("box_h_cs", &plain),
            make("box_v_cs", &plain),
            make("ab_cs", &plain),
            make("final_cs", &last),
        ];
        Self { pipelines, layout, out_layout }
    }
}

/// The edge-aware base plane of a photo (#650): log2 luminance, one texel to the working image's
/// 2^k texels, the red channel of an Rgba16Float texture the display and histogram sample.
struct BasePlane {
    /// Never read directly (the bind groups hold the live reference); kept as the owner.
    #[allow(dead_code)]
    texture: wgpu::Texture,
    view: wgpu::TextureView,
}

/// The plane's longest side, at most: a mip level of the working image at or under it is filtered.
const BASE_MAX_SIDE: u32 = 1024;
/// The filter's box radius as a fraction of the plane's long side (LightCraft: sigma 1.5% of the long edge).
const BASE_RADIUS_FRAC: f32 = 0.015;
/// The filter's epsilon in EV squared (LightCraft's 0.35): smaller keeps more edges, larger blurs more.
const BASE_EPS: f32 = 0.35;

/// Build the edge-aware base plane of `image` (the working image with its mips built): the
/// self-guided filter of its log luminance on the first mip level of at most [`BASE_MAX_SIDE`]
/// pixels. Submitted, not waited on. None if the GPU refuses a plane.
fn build_base(device: &wgpu::Device, queue: &wgpu::Queue, pass: &BasePass, image: &wgpu::Texture, w: u32, h: u32) -> Option<BasePlane> {
    let levels = image.mip_level_count();
    let k = (0..levels).find(|k| (w >> k).max(h >> k) <= BASE_MAX_SIDE).unwrap_or(levels.saturating_sub(1));
    let (bw, bh) = ((w >> k).max(1), (h >> k).max(1));
    let radius = ((bw.max(bh) as f32 * BASE_RADIUS_FRAC).round() as u32).clamp(2, 32);
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING;
    let scratch = |label: &str, w, h| allocate_texture(device, label, w, h, 1, wgpu::TextureFormat::Rgba32Float, usage).ok();
    let (t0, t1, t2) = (scratch("base-0", bw, bh)?, scratch("base-1", bw, bh)?, scratch("base-2", bw, bh)?);
    let dummy = scratch("base-dummy", 1, 1)?;
    let out = allocate_texture(device, "base-plane", bw, bh, 1, wgpu::TextureFormat::Rgba16Float, usage).ok()?;
    let view = |t: &wgpu::Texture| t.create_view(&Default::default());
    let (v0, v1, v2, vd, vout) = (view(&t0), view(&t1), view(&t2), view(&dummy), view(&out));
    let level = image.create_view(&wgpu::TextureViewDescriptor { base_mip_level: k, mip_level_count: Some(1), ..Default::default() });

    let uniform = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("base-params"),
        size: 32,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let words: [u32; 8] = [bw, bh, radius, 0, BASE_EPS.to_bits(), 0, 0, 0];
    queue.write_buffer(&uniform, 0, bytemuck::cast_slice(&words));

    let out_bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("guided-out"),
        layout: &pass.out_layout,
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&vout) }],
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("guided") });
    // (pipeline, source, second source, destination): one compute pass each, so a plane written by
    // one step is read by the next in a usage scope of its own.
    let steps: [(usize, &wgpu::TextureView, &wgpu::TextureView, &wgpu::TextureView); 7] = [
        (0, &level, &level, &v0), // (L, L*L)
        (1, &v0, &v0, &v1),       // box, across
        (2, &v1, &v1, &v2),       // box, down: (mean L, mean L*L)
        (3, &v2, &v2, &v1),       // a, b
        (1, &v1, &v1, &v2),
        (2, &v2, &v2, &v1),       // (mean a, mean b)
        (4, &v1, &v0, &vd),       // base = mean a * L + mean b, into the plane
    ];
    for (index, src, src2, dst) in steps {
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("guided-bind"),
            layout: &pass.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(src) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(src2) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(dst) },
                wgpu::BindGroupEntry { binding: 3, resource: uniform.as_entire_binding() },
            ],
        });
        let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("guided"), timestamp_writes: None });
        cp.set_pipeline(&pass.pipelines[index]);
        cp.set_bind_group(0, &bind, &[]);
        if index == 4 {
            cp.set_bind_group(1, &out_bind, &[]);
        }
        cp.dispatch_workgroups(bw.div_ceil(8), bh.div_ceil(8), 1);
    }
    queue.submit([encoder.finish()]);
    let texture = out;
    let view = texture.create_view(&Default::default());
    Some(BasePlane { texture, view })
}

// ---- Smooth's field (#907) ------------------------------------------------------------------------------------

/// The side of the field's square grid, in texels: the whole picture, stretched to it (`smooth::sigma_texels` works out the sigmas per axis).
const SMOOTH_SIDE: u32 = 256;
/// Bytes between the per-step parameter slots of [`SmoothPass`] (a dynamic uniform offset must be a multiple of 256).
const SMOOTH_SLOT: u64 = 256;
/// Steps of the field's build (smooth.wgsl): the input, the blurs of the first broad level and of the 8 px level, the lit test, two more blur pairs, the final.
const SMOOTH_STEPS: u64 = 11;

/// The compute passes that build Smooth's field into the viewport's plane (smooth.wgsl; smooth.rs is its CPU twin). Made the first time a mask has Smooth.
struct SmoothPass {
    layout: wgpu::BindGroupLayout,
    /// input, blur, lit, final.
    pipelines: [wgpu::ComputePipeline; 4],
    /// rgba32float scratch planes of the grid's size: A (input), T (a blur's first half), C (first broad level), D (8 px blur), E (lit), F (broad), G (feather).
    scratch: Vec<wgpu::TextureView>,
    /// 1 x 1 textures for the bindings a step does not use (the layout has every entry for every step).
    dummy_read: wgpu::TextureView,
    dummy_write32: wgpu::TextureView,
    dummy_write16: wgpu::TextureView,
    uniform: wgpu::Buffer,
}

impl SmoothPass {
    fn new(device: &wgpu::Device) -> Option<Self> {
        let c = wgpu::ShaderStages::COMPUTE;
        let d2 = wgpu::TextureViewDimension::D2;
        let tex = |binding: u32, filterable: bool, dim: wgpu::TextureViewDimension| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: c,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable }, view_dimension: dim, multisampled: false },
            count: None,
        };
        let storage = |binding: u32, format| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: c,
            ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format, view_dimension: d2 },
            count: None,
        };
        let uniform_entry = |binding: u32, dynamic: bool| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: c,
            ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: dynamic, min_binding_size: None },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("smooth-bind"),
            entries: &[
                tex(0, true, d2),
                wgpu::BindGroupLayoutEntry { binding: 1, visibility: c, ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering), count: None },
                uniform_entry(2, false),
                tex(5, true, d2),
                uniform_entry(6, false),
                tex(7, true, wgpu::TextureViewDimension::D2Array),
                tex(11, true, wgpu::TextureViewDimension::D2Array),
                tex(8, false, d2),
                tex(20, false, d2),
                tex(21, false, d2),
                tex(22, false, d2),
                storage(23, wgpu::TextureFormat::Rgba32Float),
                storage(24, wgpu::TextureFormat::Rgba16Float),
                uniform_entry(25, true),
            ],
        });
        let source = format!("{}\n{}", include_str!("shaders/pipeline_common.wgsl"), include_str!("shaders/smooth.wgsl"));
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("smooth"), source: wgpu::ShaderSource::Wgsl(source.into()) });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("smooth-layout"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let make = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pl),
                module: &shader,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let pipelines = [make("smooth_input_cs"), make("smooth_blur_cs"), make("smooth_lit_cs"), make("smooth_final_cs")];
        let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING;
        let plane = |label: &str, side: u32, format| allocate_texture(device, label, side, side, 1, format, usage).ok().map(|t| t.create_view(&Default::default()));
        let mut scratch = Vec::new();
        for i in 0..7 {
            scratch.push(plane(&format!("smooth-{i}"), SMOOTH_SIDE, wgpu::TextureFormat::Rgba32Float)?);
        }
        let uniform = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("smooth-params"),
            size: SMOOTH_SLOT * SMOOTH_STEPS,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        Some(Self {
            layout,
            pipelines,
            scratch,
            dummy_read: plane("smooth-dummy-read", 1, wgpu::TextureFormat::Rgba32Float)?,
            dummy_write32: plane("smooth-dummy-write32", 1, wgpu::TextureFormat::Rgba32Float)?,
            dummy_write16: plane("smooth-dummy-write16", 1, wgpu::TextureFormat::Rgba16Float)?,
            uniform,
        })
    }
}

/// What a Smooth build reads of the viewport.
struct SmoothInputs<'a> {
    image: &'a wgpu::TextureView,
    sampler: &'a wgpu::Sampler,
    params: &'a wgpu::Buffer,
    base: &'a wgpu::TextureView,
    masks: &'a wgpu::Buffer,
    rasters: &'a wgpu::TextureView,
    rasters_hi: &'a wgpu::TextureView,
    lr: &'a wgpu::TextureView,
    /// The working image's size and mip count: a grid texel's input is read at the mip whose texel is as big.
    width: u32,
    height: u32,
    mips: u32,
}

/// The plane Smooth's field is written into: the grid's side, rgba16float, red = log2 of the broad luminance, green = the feathered weight; all zero = none.
/// The blend of a fill patch over the pixels under it (fills.wgsl). Made the first time a photo has a fill.
struct FillPass {
    pipeline: wgpu::ComputePipeline,
    layout: wgpu::BindGroupLayout,
}

impl FillPass {
    fn new(device: &wgpu::Device) -> Self {
        let tex = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Texture { sample_type: wgpu::TextureSampleType::Float { filterable: false }, view_dimension: wgpu::TextureViewDimension::D2, multisampled: false },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("fills-layout"),
            entries: &[
                tex(0),
                tex(1),
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture { access: wgpu::StorageTextureAccess::WriteOnly, format: wgpu::TextureFormat::Rgba16Float, view_dimension: wgpu::TextureViewDimension::D2 },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
            ],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("fills"), source: wgpu::ShaderSource::Wgsl(include_str!("shaders/fills.wgsl").into()) });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("fills-layout"), bind_group_layouts: &[&layout], push_constant_ranges: &[] });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("fills"),
            layout: Some(&pl),
            module: &shader,
            entry_point: Some("fills_blend_cs"),
            compilation_options: Default::default(),
            cache: None,
        });
        FillPass { pipeline, layout }
    }
}

/// What `set_fills` wrote into the working image: the patches (kept to draw into a 100 % window as it is built) and, for each, a
/// copy of the pixels it covered before, to put back.
struct AppliedFills {
    key: u64,
    patches: Vec<fills::FillPatch>,
    saved: Vec<(u32, u32, wgpu::Texture)>,
}

/// One readback of [`Viewport::crop_unedited`], waiting for the GPU on the crop worker's thread.
struct CropJob {
    device: wgpu::Device,
    buffer: wgpu::Buffer,
    /// Kept alive until the copy is done.
    scratch: wgpu::Texture,
    w: u32,
    h: u32,
    padded: u32,
    done: Box<dyn FnOnce(Result<(u32, u32, Vec<f32>)>) + Send>,
}

/// The one long-lived thread that waits for crops' readbacks (#913 3b-2), so the render thread never does and no thread is made per crop.
fn crop_worker() -> &'static std::sync::mpsc::Sender<CropJob> {
    static WORKER: std::sync::OnceLock<std::sync::mpsc::Sender<CropJob>> = std::sync::OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<CropJob>();
        storylight_threads::spawn_named("fill-crop", storylight_threads::Kind::Infrastructure, storylight_threads::Prio::Normal, move || {
                for job in rx {
                    let CropJob { device, buffer, scratch, w, h, padded, done } = job;
                    let answer = (|| -> Result<(u32, u32, Vec<f32>)> {
                        let slice = buffer.slice(..);
                        let (tx, rx) = std::sync::mpsc::channel();
                        slice.map_async(wgpu::MapMode::Read, move |r| {
                            let _ = tx.send(r);
                        });
                        device.poll(wgpu::PollType::Wait).map_err(|e| anyhow!("gpu poll failed: {e:?}"))?;
                        rx.recv().map_err(|e| anyhow!("readback never answered: {e}"))??;
                        let data = slice.get_mapped_range();
                        let mut rgb = Vec::with_capacity(w as usize * h as usize * 3);
                        for y in 0..h as usize {
                            let texels: &[half::f16] = bytemuck::cast_slice(&data[y * padded as usize..y * padded as usize + w as usize * 8]);
                            for p in texels.chunks_exact(4) {
                                rgb.extend([p[0].to_f32(), p[1].to_f32(), p[2].to_f32()]);
                            }
                        }
                        drop(data);
                        buffer.unmap();
                        Ok((w, h, rgb))
                    })();
                    drop(scratch);
                    // a caller's closure that panics must not end the one thread every later crop needs
                    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || done(answer)));
                }
            })
            .expect("the crop worker thread starts");
        tx
    })
}

/// A `w` x `h` Rgba16Float texture that can be copied from and to, read by a shader. It allows storage, which nothing
/// binds: without it an Intel UHD 630 can lose blocks of what is copied in (#1161).
fn fill_scratch(device: &wgpu::Device, label: &str, w: u32, h: u32, format: wgpu::TextureFormat) -> Option<wgpu::Texture> {
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST;
    allocate_texture(device, label, w, h, 1, format, usage).ok()
}

fn smooth_plane(device: &wgpu::Device) -> Option<(wgpu::Texture, wgpu::TextureView)> {
    let usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC; // (COPY_SRC: the tests read the field back)
    let t = allocate_texture(device, "smooth-plane", SMOOTH_SIDE, SMOOTH_SIDE, 1, wgpu::TextureFormat::Rgba16Float, usage).ok()?;
    let v = t.create_view(&Default::default());
    Some((t, v))
}

/// One step of the field's build.
struct SmoothStep {
    pipeline: usize,
    read: [Option<usize>; 3],
    write: Option<usize>,
    axis: u32,
    replicate: u32,
    sigma: (f32, f32),
}

/// Build the field of the masks held by the viewport into `plane` (submitted, not waited on): smooth.wgsl's steps, in smooth.rs's order.
fn build_smooth(device: &wgpu::Device, queue: &wgpu::Queue, pass: &SmoothPass, plane: &wgpu::TextureView, inp: &SmoothInputs) {
    let aspect = inp.width as f32 / inp.height.max(1) as f32;
    let side = SMOOTH_SIDE as usize;
    let sl = smooth::sigma_texels(smooth::SIGMA_LARGE, side, side, aspect);
    let sf = smooth::sigma_texels(smooth::SIGMA_FEATHER, side, side, aspect);
    let sn = smooth::sigma_texels(smooth::SIGMA_LIT, side, side, aspect);
    let lod = (inp.width.max(inp.height) as f32 / SMOOTH_SIDE as f32).max(1.0).log2().min(inp.mips.saturating_sub(1) as f32);
    let (a, t, c, d, e, f, g) = (0usize, 1usize, 2usize, 3usize, 4usize, 5usize, 6usize);
    let blur = |src: usize, dst: usize, axis: u32, replicate: u32, sigma: (f32, f32)| SmoothStep { pipeline: 1, read: [Some(src), None, None], write: Some(dst), axis, replicate, sigma };
    let steps = [
        SmoothStep { pipeline: 0, read: [None, None, None], write: Some(a), axis: 0, replicate: 0, sigma: (0.0, 0.0) },
        blur(a, t, 0, 0, sl),
        blur(t, c, 1, 0, sl),
        blur(a, t, 0, 1, sn),
        blur(t, d, 1, 1, sn),
        SmoothStep { pipeline: 2, read: [Some(a), Some(c), Some(d)], write: Some(e), axis: 0, replicate: 0, sigma: (0.0, 0.0) },
        blur(e, t, 0, 0, sl),
        blur(t, f, 1, 0, sl),
        blur(e, t, 0, 1, sf),
        blur(t, g, 1, 1, sf),
        SmoothStep { pipeline: 3, read: [Some(f), Some(g), Some(a)], write: None, axis: 0, replicate: 0, sigma: (0.0, 0.0) },
    ];
    debug_assert_eq!(steps.len() as u64, SMOOTH_STEPS);
    let mut words = vec![0u32; (SMOOTH_SLOT * SMOOTH_STEPS / 4) as usize];
    for (i, s) in steps.iter().enumerate() {
        let at = i * (SMOOTH_SLOT / 4) as usize;
        let row: [u32; 12] = [
            SMOOTH_SIDE, SMOOTH_SIDE, s.axis, s.replicate, s.sigma.0.to_bits(), s.sigma.1.to_bits(), lod.to_bits(),
            smooth::LIT_DROP_EV.to_bits(), smooth::WEIGHT_MIN.to_bits(), 0, 0, 0,
        ];
        words[at..at + 12].copy_from_slice(&row);
    }
    queue.write_buffer(&pass.uniform, 0, bytemuck::cast_slice(&words));
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("smooth") });
    for (i, s) in steps.iter().enumerate() {
        let read = |k: usize| s.read[k].map_or(&pass.dummy_read, |ix| &pass.scratch[ix]);
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("smooth-bind"),
            layout: &pass.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(inp.image) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(inp.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: inp.params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(inp.base) },
                wgpu::BindGroupEntry { binding: 6, resource: inp.masks.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(inp.rasters) },
                wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(inp.rasters_hi) },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(inp.lr) },
                wgpu::BindGroupEntry { binding: 20, resource: wgpu::BindingResource::TextureView(read(0)) },
                wgpu::BindGroupEntry { binding: 21, resource: wgpu::BindingResource::TextureView(read(1)) },
                wgpu::BindGroupEntry { binding: 22, resource: wgpu::BindingResource::TextureView(read(2)) },
                wgpu::BindGroupEntry { binding: 23, resource: wgpu::BindingResource::TextureView(s.write.map_or(&pass.dummy_write32, |ix| &pass.scratch[ix])) },
                wgpu::BindGroupEntry { binding: 24, resource: wgpu::BindingResource::TextureView(if s.write.is_none() { plane } else { &pass.dummy_write16 }) },
                wgpu::BindGroupEntry {
                    binding: 25,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &pass.uniform, offset: 0, size: std::num::NonZeroU64::new(48) }),
                },
            ],
        });
        let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("smooth"), timestamp_writes: None });
        cp.set_pipeline(&pass.pipelines[s.pipeline]);
        cp.set_bind_group(0, &bind, &[(i as u64 * SMOOTH_SLOT) as u32]);
        cp.dispatch_workgroups(SMOOTH_SIDE.div_ceil(8), SMOOTH_SIDE.div_ceil(8), 1);
    }
    queue.submit([encoder.finish()]);
}

/// Compute pass that turns a non-raw image's pixels into the working image's
/// linear light (convert.wgsl), a band of rows at a time: the sRGB curve is
/// applied on the GPU, not by a table on the render thread. The source is a
/// storage buffer of integers, 8 or 16 bits a channel.
struct ConvertPass {
    pipeline: wgpu::ComputePipeline,
    /// The first picture's copy into its texture (preview.wgsl, #1158).
    preview: wgpu::ComputePipeline,
    /// Which rows of the working image the band being converted lands on, and
    /// the largest code of the source (`Band` in convert.wgsl).
    band_buf: wgpu::Buffer,
}

impl ConvertPass {
    fn new(device: &wgpu::Device) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("convert"),
            source: wgpu::ShaderSource::Wgsl(include_str!("shaders/convert.wgsl").into()),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("convert-pipeline"),
            layout: None,
            module: &shader,
            entry_point: Some("convert"),
            compilation_options: Default::default(),
            cache: None,
        });
        let band_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("convert-band"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let preview = compute_pipeline(device, "preview-upload", include_str!("shaders/preview.wgsl"), "preview");
        Self { pipeline, preview, band_buf }
    }
}

/// A compute pipeline with the layout its shader implies.
fn compute_pipeline(device: &wgpu::Device, label: &str, wgsl: &'static str, entry: &str) -> wgpu::ComputePipeline {
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some(label), source: wgpu::ShaderSource::Wgsl(wgsl.into()) });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some(label),
        layout: None,
        module: &module,
        entry_point: Some(entry),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// The most source bytes one band of a non-raw upload holds (256 rows of a
/// 45 MP JPEG): what one upload holds at a time, whatever the size of
/// the image.
const CONVERT_BAND_BYTES: usize = 8 * 1024 * 1024;

/// 256 buckets x 4 channels (R, G, B, luma), matching histogram.wgsl's
/// `buckets` storage buffer layout exactly.
#[derive(Clone)]
pub struct HistogramData {
    pub r: [u32; 256],
    pub g: [u32; 256],
    pub b: [u32; 256],
    pub luma: [u32; 256],
    /// The Color Mixer's eight band sums (256 = a whole pixel's weight) and then the pixels counted, scaled like the buckets; all 0 unless the read
    /// asked for them (#1081).
    pub bands: [u32; 9],
}

/// The histogram's counters: 4 x 256 for the channels, then the 8 band sums and the pixel count of the Color Mixer's pies (#1081), padded to 1040.
const HIST_BUCKETS: usize = 1040;

struct HistogramPass {
    /// Filled by the thread `new` starts: FXC takes seconds to compile the whole grading chain
    /// (8 s in release, #598), which would otherwise hold up the first photo.
    pipeline: std::sync::Arc<std::sync::OnceLock<wgpu::ComputePipeline>>,
    bind_layout: wgpu::BindGroupLayout,
    buckets_buf: wgpu::Buffer,
    staging_buf: wgpu::Buffer,
}

impl HistogramPass {
    fn new(device: &wgpu::Device) -> Self {
        let bind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("histogram-bind"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: false },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                // The edge-aware base plane, as the display's binding 5.
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // The masks, as the display's binding 6.
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                // The mask rasters, as the display's binding 7.
                wgpu::BindGroupLayoutEntry {
                    binding: 7,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                // The hi tier of the mask rasters (#861), as the display's binding 11.
                wgpu::BindGroupLayoutEntry {
                    binding: 11,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                // Lightroom's measured slider effects (`lr_tone`), read with textureLoad.
                wgpu::BindGroupLayoutEntry {
                    binding: 8,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                // Smooth's field (#907), as the display's binding 10.
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });

        // The compile runs on its own thread; `histogram()` says it is not ready until it lands.
        let pipeline = std::sync::Arc::new(std::sync::OnceLock::new());
        {
            let (device, bind_layout, pipeline) = (device.clone(), bind_layout.clone(), pipeline.clone());
            storylight_threads::spawn_named("histogram-pipeline", storylight_threads::Kind::Infrastructure, storylight_threads::Prio::Normal, move || {
                    let t = std::time::Instant::now();
                    let _ = pipeline.set(histogram_pipeline(&device, &bind_layout));
                    report_stage(&InitStage { name: "histogram pipeline compile (own thread)".into(), ms: t.elapsed().as_secs_f64() * 1000.0 });
                    // Say so (#627), so a caller that was refused waits for this instead of asking again on a timer.
                    if let Some(hook) = HISTOGRAM_READY.get() {
                        hook();
                    }
                })
                .expect("spawn the histogram pipeline thread");
        }

        let bytes = (HIST_BUCKETS * std::mem::size_of::<u32>()) as u64;
        let buckets_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("histogram-buckets"),
            size: bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let staging_buf = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("histogram-staging"),
            size: bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });

        Self { pipeline, bind_layout, buckets_buf, staging_buf }
    }
}

static HISTOGRAM_READY: std::sync::OnceLock<Box<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();

/// Registers what is done when a viewport's histogram shader has finished compiling on its own thread (#627): the app publishes
/// `histogram.ready`. Once per process; a second call is ignored. A viewport made before it is called never says so (its
/// shader may already be done: `histogram()` answers then).
pub fn set_histogram_ready_hook(hook: impl Fn() + Send + Sync + 'static) {
    let _ = HISTOGRAM_READY.set(Box::new(hook));
}

/// The histogram's compute pipeline: `bind_layout` is `HistogramPass`'s.
fn histogram_pipeline(device: &wgpu::Device, bind_layout: &wgpu::BindGroupLayout) -> wgpu::ComputePipeline {
    // pipeline_common.wgsl declares bindings 0-2 (img, sampler, params);
    // this adds binding 3, the atomic bucket array it writes into.
    let source = format!(
        "{}\n{}",
        include_str!("shaders/pipeline_common.wgsl"),
        include_str!("shaders/histogram.wgsl"),
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("histogram"),
        source: wgpu::ShaderSource::Wgsl(source.into()),
    });
    let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("histogram-layout"),
        bind_group_layouts: &[bind_layout],
        push_constant_ranges: &[],
    });
    device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("histogram-pipeline"),
        layout: Some(&layout),
        module: &shader,
        entry_point: Some("histogram_cs"),
        compilation_options: Default::default(),
        cache: None,
    })
}

/// How many mip levels to build for the working image (levels 0..8): enough
/// for Clarity's wide-radius blur (sampled at LOD 5) to follow the screen, capped
/// so a huge image doesn't pay for levels nothing samples. The display reads
/// Texture and Clarity `view_lod` levels above their own (pipeline_common.wgsl)
/// and a read above the top level stays at level 8, so Clarity follows the screen
/// while the picture is shown up to 8x smaller than the working image, and
/// Texture (LOD 2) up to 64x smaller. The levels above 5 are a few thousand
/// pixels in all.
const MIP_LEVELS: u32 = 9;

fn mip_count_for(w: u32, h: u32) -> u32 {
    let max_by_size = 32 - w.min(h).max(1).leading_zeros(); // 1 + floor(log2(min dim))
    MIP_LEVELS.min(max_by_size.max(1))
}

/// Floats in the display/histogram `Params` uniform (`pipeline_common.wgsl`):
/// thirty-two vec4s (the HSL and grading rows, `hsl_grade::HslGrade::rows`, are eleven of them, after the sharpening row; the last five are the lens
/// correction, `lens::LensCorrection::rows`).
const PARAMS_FLOATS: usize = 100 + hsl_grade::ROW_FLOATS;
/// What shows around the photo and between panes, linear: Develop's own dark grey, unless a background colour is chosen (#1185).
pub const SURROUND: [f32; 3] = [0.055, 0.055, 0.062];

/// How far past the visible area a full-resolution window reaches on each
/// side, as a fraction of that area: room to pan before it is rebuilt.
const DETAIL_MARGIN: f32 = 0.125;

/// The most photosites a full-resolution window may hold: 24 MP, ~192 MB as
/// Rgba16Float. Near it the margin shrinks to fit (`detail_rect`).
const DETAIL_MAX_PX: u64 = 24_000_000;

/// The least margin a window is built with. With less, a pan of a few
/// photosites would leave it and rebuild it every frame; a pane that can't
/// have this much under the cap (a big display barely past 1:1 on a 45 MP
/// raw) shows the working image, which is close to 1:1 there anyway.
const DETAIL_MIN_MARGIN: f32 = 0.03;

/// One rectangle of the viewport and the part of the photo it shows — the zoom
/// trail's building block. With no panes the viewport is one pane showing the
/// whole frame, which is how it has always rendered.
///
/// All three rects are origin + size, normalised: `rect` over the viewport,
/// `window` and `outline` over the output frame (the crop, or the whole image
/// while the crop tool is open).
#[derive(Clone, Debug, PartialEq)]
pub struct Pane {
    pub rect: [f32; 4],
    pub window: [f32; 4],
    /// The area the next zoom level shows, outlined on this pane; None for none.
    pub outline: Option<[f32; 4]>,
    /// Text for a band along the bottom of the pane (the piece's size, e.g.
    /// "4096 × 2732"). Digits, '×'/'x' and spaces only — the shader's font has
    /// nothing else — and at most [`LABEL_MAX`] characters.
    pub label: Option<String>,
    /// Device pixels per font pixel; the band is [`LABEL_BAND_UNITS`] of them tall.
    pub label_px: f32,
    /// The zoom percentage (#624) and, after it, a word on how much detail the picture holds (#958: '824% · full res', 'preview ▸ full res…'),
    /// drawn over the picture in the pane's bottom-right corner on a dim backing: digits, lowercase letters, 'R' and the symbols of
    /// [`badge_code`], at most [`BADGE_MAX`] characters. None for none. The photo is a native window above the page, so no page element
    /// can sit over it; this is drawn by the display shader, in the pane's own draw.
    pub badge: Option<String>,
    /// Device pixels per font pixel of the badge's text (the digits are seven of them tall).
    pub badge_px: f32,
}

impl Pane {
    const FULL: Pane = Pane {
        rect: [0.0, 0.0, 1.0, 1.0],
        window: [0.0, 0.0, 1.0, 1.0],
        outline: None,
        label: None,
        label_px: 0.0,
        badge: None,
        badge_px: 0.0,
    };
}

/// A developed frame for the file: 8-bit RGB, rows top to bottom.
pub struct ExportImage {
    pub w: u32,
    pub h: u32,
    pub rgb: Vec<u8>,
    /// Where the time went, for the stages example and the task's log.
    pub times: ExportTimes,
}

impl ExportImage {
    /// Err when the picture is entirely black (every byte 0) at any size worth a picture: a GPU that did not draw comes back as zeros
    /// and says Ok (#858), and a black file or tile written as if it were the photo is worse than an error. The callers decide what a
    /// black result means: for a tile or a still it is always the bug; for a file the photo may really be black (a lens-cap frame),
    /// which the caller checks against the frame's own thumbnail.
    pub fn ensure_drawn(&self) -> Result<()> {
        if (self.w as usize) * (self.h as usize) >= 256 && self.rgb.iter().all(|&v| v == 0) {
            anyhow::bail!("the picture came back entirely black: the GPU did not draw it");
        }
        Ok(())
    }
}

/// Time spent by an export, summed over its tiles (milliseconds), and the slowest tile: a tile
/// must stay well under the GPU driver's 2 s timeout.
#[derive(Clone, Copy, Debug, Default)]
pub struct ExportTimes {
    pub tiles: usize,
    /// Drawing a tile: the full-resolution window (demosaic, denoise) and the display pass.
    pub render_ms: f64,
    /// Waiting for the GPU to finish and copying the tile back to memory.
    pub readback_ms: f64,
    /// The slowest tile, draw plus readback.
    pub slowest_tile_ms: f64,
    /// Shrinking the whole picture to the size asked for, after the tiles (set by the caller that does it; 0 when none was done).
    pub shrink_ms: f64,
}

/// Pixels of context an export tile draws beyond its own edges. None are needed: the
/// full-resolution window already pads every window by `WINDOW_PAD`, so no tap is clamped at
/// a tile's edge (measured: tiles of 256 to 1741 pixels, margin 0 and 16, all within one
/// level of the one-piece render on a noise raw with every edit). The export takes a margin
/// anyway, for an edit that someday reads further.
pub const EXPORT_TILE_MARGIN: u32 = 0;

/// The texture an offscreen viewport draws into.
fn offscreen_target(device: &wgpu::Device, config: &wgpu::SurfaceConfiguration) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("offscreen-target"),
        size: wgpu::Extent3d { width: config.width, height: config.height, depth_or_array_layers: 1 },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: config.format,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    })
}

/// Glyphs a pane label can hold (two floats of six 4-bit codes).
pub const LABEL_MAX: usize = 12;
/// Label band height in font pixels: 7 for the glyphs, 2 above and below.
pub const LABEL_BAND_UNITS: f32 = 11.0;

/// Glyphs a badge can hold: twelve floats of four 6-bit codes (24 bits each, which an f32 holds exactly).
pub const BADGE_MAX: usize = 48;

/// The badge font's code for a character: 0-9 digits, 10 '×', 11 space, 12 '%', 13 '.', 14 '·', 15 '▸', 16 '…', 17 '(', 18 ')', 19 'R',
/// 20-45 'a'-'z', 46 '+', 47 '-'. (63 ends the text.) None for a character the font lacks: it is drawn as a space (display.wgsl's FONT).
fn badge_code(ch: char) -> Option<u32> {
    Some(match ch {
        '0'..='9' => ch as u32 - '0' as u32,
        '×' => 10,
        ' ' => 11,
        '%' => 12,
        '.' => 13,
        '·' => 14,
        '▸' => 15,
        '…' => 16,
        '(' => 17,
        ')' => 18,
        'R' => 19,
        'a'..='z' => 20 + (ch as u32 - 'a' as u32),
        '+' => 46,
        '-' => 47,
        _ => return None,
    })
}

/// What the zoom badge says after the percent (#958). 'preview' means the rendered level of the picture (the working image, as in
/// full view's chip), not the preview view. One place for the words, so they are changed in one.
pub const BADGE_FULL_RES: &str = " · full res";
pub const BADGE_LOADING: &str = " · preview ▸ full res…";
/// The raw window was refused (the GPU could not hold it). No button: the photo is a native window over the page and takes no page
/// clicks, so zooming again is the retry (Tech Lead, #958).
pub const BADGE_FAILED: &str = " · preview (zoom again to retry)";

/// The badge's text for a picture the full-resolution window should be showing: the percent and the word for the window's state.
/// `enlarged`: this pane is shown past the working image; `have_window`: the window is built; `refused`: the GPU refused one.
fn badge_text(percent: &str, enlarged: bool, have_window: bool, refused: bool) -> String {
    let word = match (enlarged, have_window, refused) {
        (false, _, _) => "",
        (true, true, _) => BADGE_FULL_RES,
        (true, false, true) => BADGE_FAILED,
        (true, false, false) => BADGE_LOADING,
    };
    format!("{percent}{word}")
}

/// Pack a badge's text into the shader's six-bit glyph codes, four to a float, [`BADGE_MAX`] at most (the rest cut), 63 after the last.
fn encode_badge(text: &str) -> [f32; 12] {
    let mut codes = [63u32; BADGE_MAX];
    for (slot, ch) in codes.iter_mut().zip(text.chars()) {
        *slot = badge_code(ch).unwrap_or(11);
    }
    let mut out = [0.0f32; 12];
    for (i, f) in out.iter_mut().enumerate() {
        *f = codes[i * 4..i * 4 + 4].iter().enumerate().fold(0u32, |acc, (j, c)| acc | (c << (6 * j))) as f32;
    }
    out
}

/// Pack a label into the shader's glyph codes: 0-9 digits, 10 '×', 11 space,
/// 12 '%', 13 '.', 15 end. Six codes per float, 4 bits each — 24 bits, which an f32 holds
/// exactly. Anything the font lacks becomes a space; past LABEL_MAX is cut.
fn encode_label(text: &str) -> [f32; 2] {
    let mut codes = [15u32; LABEL_MAX];
    for (slot, ch) in codes.iter_mut().zip(text.chars()) {
        *slot = match ch {
            '0'..='9' => ch as u32 - '0' as u32,
            '×' | 'x' | 'X' => 10,
            '%' => 12,
            '.' => 13,
            _ => 11,
        };
    }
    let pack = |cs: &[u32]| cs.iter().enumerate().fold(0u32, |acc, (i, c)| acc | (c << (4 * i))) as f32;
    [pack(&codes[..6]), pack(&codes[6..])]
}

/// What one draw of the display shader shows, beyond the photo's own params.
struct PaneUniform {
    view: [f32; 4],
    outline: [f32; 4],
    /// x, y: packed glyphs; z: px per font pixel; w: 1 = draw the label band, 2 = a photo draw with the zoom percentage over it.
    label: [f32; 4],
    /// The label band, in framebuffer px.
    band: [f32; 4],
    /// Where the full-resolution window sits on the working image (origin +
    /// size, 0..1); size zero = this draw uses the working image alone.
    detail: [f32; 4],
    /// The badge's glyphs (#958): [`encode_badge`], read when `label.w` is 2.
    badge: [f32; 12],
}

impl PaneUniform {
    const WHOLE: PaneUniform = PaneUniform {
        view: [0.0, 0.0, 1.0, 1.0],
        outline: [0.0; 4],
        label: [0.0; 4],
        band: [0.0; 4],
        detail: [0.0; 4],
        badge: [0.0; 12],
    };
}

struct ImagePlane {
    /// Never read directly — the display bind group holds the live reference —
    /// but kept as the explicit owner.
    #[allow(dead_code)]
    texture: wgpu::Texture,
    /// Every mip of `texture`, for rebuilding the display bind group when the
    /// full-resolution window changes.
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    /// EXIF-style orientation code; 6 and 8 mean the displayed image is rotated
    /// a quarter turn, so its display aspect is the inverse of the stored one.
    orientation: u32,
    /// A raw's Bayer plane and the uniform that develops it, kept on the GPU
    /// so a zoomed-in view can be demosaiced at full resolution. None for a
    /// non-raw, which is already full resolution.
    sensor: Option<(wgpu::Texture, DemosaicUniform)>,
    /// Decoded from a raw: the working image is half resolution, two
    /// photosites per texel. False for a JPEG/TIFF/PNG, one pixel per texel.
    raw: bool,
    /// Shown with the default look (base_tone.rs): a raw whose profile has no
    /// tone curve of its own. A JPEG was finished by whatever made it.
    base_look: bool,
    /// With noise reduction on, the working image denoised (with its own
    /// mips, so fit view stays smooth), what the display shows outside a
    /// full-resolution window: every zoom below the window, and every zoom of
    /// a JPEG/TIFF/PNG or a non-Bayer raw, which have no window. The pyramid
    /// Texture/Clarity/Dehaze read stays the original.
    denoised: Option<Denoised>,
    /// How noisy the photo is (noise.rs), measured once when it was loaded from its as-shot pixels, before any Develop
    /// slider, and used by every noise-reduction pass over it: the working image's, the 100 % window's and the export's.
    noise: noise::NoiseTable,
    /// The edge-aware base plane Highlights and Shadows weigh a pixel by (#650); None when it
    /// could not be made (the display weighs the pixel by itself, as before).
    base: Option<BasePlane>,
}

/// A denoised copy, and the noise reduction (luminance, colour) it was made
/// with, so a noise slider re-runs only the pass, into the same texture.
struct Denoised {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    noise: [f32; 2],
}

/// Part of the sensor demosaiced at full resolution, for panes that show the
/// photo bigger than the half-resolution working image. `rect` is in
/// photosites over the 2·width × 2·height extent the working image covers.
struct Detail {
    /// The window as demosaiced.
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    /// With noise reduction on, the window denoised, which is what the display
    /// samples; `texture` is kept so a noise slider re-runs only the pass.
    denoised: Option<Denoised>,
    /// The GPU refused the denoised copy for this window: it shows as
    /// demosaiced, and the copy isn't tried again until the window is rebuilt.
    denoise_refused: bool,
    rect: [u32; 4],
    /// How it was demosaiced: a change of the method builds it again.
    method: DemosaicMethod,
    /// The deep-denoised texels of this window (#933): not asked for yet or not ready, or being written into a new texture a band a frame.
    deep: DeepWindow,
    /// The Amount (#1067) the window was last made with, once the deep texels are in it; None before.
    mixed: Option<f32>,
}

/// Where the working image's deep-denoised texels stand.
enum DeepBase {
    Off,
    Waiting,
    Uploading(deep::BandUpload),
    /// A raw's working image (#1067): the source's camera RGB goes into `BandUpload::texture` as it is (half-float bits), and the plain demosaic's
    /// camera RGB is here; when the last band is in, both are kept (`DeepMix`) and mixed into the working image by Amount.
    UploadingMix(deep::BandUpload, wgpu::Texture),
}

/// The working image while a deep source is in (#1067), for a raw: the plain demosaic's camera RGB and the cleaned camera RGB, both at the working
/// image's size and kept, so that a move of Amount mixes them again into the working image's own texture (`Viewport::apply_deep_mix`). The mix is on
/// normalised camera RGB, before white balance, the highlight reconstruction and the profile (`mix_develop_cs`).
struct DeepMix {
    /// Rgba16Float, signed, as the plain demosaic makes it with `curve.w == 1`.
    plain: wgpu::Texture,
    /// Rgba16Uint: the source's half-float bit patterns, as they came.
    clean: wgpu::Texture,
    /// The Amount the working image's texture holds now.
    amount: f32,
}

/// How long Amount must stay where it is before the 100 % window is made again with it (the working image follows at once, a frame a move).
const DEEP_STILL: Duration = Duration::from_millis(150);
/// Two Amounts closer than this are the same one.
const DEEP_AMOUNT_EPS: f32 = 1.0 / 512.0;

/// Where a window's deep-denoised texels stand.
enum DeepWindow {
    /// No source, or the window is already the denoised one: nothing to do.
    Off,
    /// The source did not have them yet: ask again next frame.
    Waiting,
    /// Being written into a second texture; the first stays on screen until the last band. With Amount under 1 (#1067) the plain demosaic's camera
    /// RGB of the window is the second field, and bands are mixed with it; the third is the Amount the bands are made with.
    Uploading(deep::BandUpload, Option<wgpu::Texture>, f32),
}

impl Detail {
    /// What the display shader samples for this window.
    fn shown(&self) -> &wgpu::TextureView {
        self.denoised.as_ref().map_or(&self.view, |d| &d.view)
    }
}

/// The display shader, its bind group layout and its render pipeline. Free of
/// any window so a test can build exactly what `Viewport::new` builds.
fn display_pipeline(device: &wgpu::Device, format: wgpu::TextureFormat) -> (wgpu::BindGroupLayout, wgpu::RenderPipeline) {
    // pipeline_common.wgsl holds the shared colour-grading math; it's
    // concatenated onto both this and histogram.wgsl's compute shader so
    // the two can never drift apart (see HistogramPass::new).
    let display_source = format!(
        "{}\n{}",
        include_str!("shaders/pipeline_common.wgsl"),
        include_str!("shaders/display.wgsl"),
    );
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("display"),
        source: wgpu::ShaderSource::Wgsl(display_source.into()),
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
            // The full-resolution window (`Detail`), or a 1×1 stand-in.
            wgpu::BindGroupLayoutEntry {
                binding: 3,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            // The working image's pixels as shown: denoised when noise
            // reduction is on (`ImagePlane::denoised`), else binding 0 again.
            wgpu::BindGroupLayoutEntry {
                binding: 4,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            // The edge-aware base plane (`ImagePlane::base`), or the stand-in.
            wgpu::BindGroupLayoutEntry {
                binding: 5,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            // The masks (`masks::pack`).
            wgpu::BindGroupLayoutEntry {
                binding: 6,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                count: None,
            },
            // The masks' rasters (`Viewport::set_mask_raster`).
            wgpu::BindGroupLayoutEntry {
                binding: 7,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            // The hi tier of the masks' rasters (#861).
            wgpu::BindGroupLayoutEntry {
                binding: 11,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2Array,
                    multisampled: false,
                },
                count: None,
            },
            // Lightroom's measured slider effects (`lr_tone`), read with textureLoad.
            wgpu::BindGroupLayoutEntry {
                binding: 8,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: false },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            // How dark each place goes while a small selection is shown (masks.rs fade_field): the display's alone (#855).
            wgpu::BindGroupLayoutEntry {
                binding: 9,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
                count: None,
            },
            // Smooth's field (#907), read by graded_color: the histogram and the export see it too.
            wgpu::BindGroupLayoutEntry {
                binding: 10,
                visibility: wgpu::ShaderStages::FRAGMENT,
                ty: wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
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
    (bind_layout, pipeline)
}

/// What a shown mask selects, measured by [`Viewport::mask_coverage`].
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MaskCoverage {
    /// The strongest alpha anywhere in the frame, 0..1.
    pub max: f32,
    /// The share of the frame's pixels where the alpha is over half, 0..1.
    pub share_over_half: f32,
}

pub struct Viewport {
    /// The window's surface; None for an offscreen viewport ([`Viewport::new_offscreen`]).
    surface: Option<wgpu::Surface<'static>>,
    /// What an offscreen viewport draws into (`config`'s size and format).
    offscreen: Option<wgpu::Texture>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    config: wgpu::SurfaceConfiguration,
    pipeline: wgpu::RenderPipeline,
    bind_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    params_buf: wgpu::Buffer,
    demosaic: DemosaicPass,
    denoise: DenoisePass,
    mipgen: MipGenPass,
    convert: ConvertPass,
    /// The histogram's compute pipeline. Compiling it takes 8 of the 9.5 s a release build
    /// spends making a device (FXC optimises the whole grading shader), so an offscreen
    /// viewport, which never draws a histogram, does not make one.
    histogram: Option<HistogramPass>,
    bind_group: Option<wgpu::BindGroup>,
    histogram_bind_group: Option<wgpu::BindGroup>,
    image: Option<ImagePlane>,
    detail: Option<Detail>,
    /// The area (photosites) of a full-resolution window the GPU refused for
    /// this image. Windows at least this big are not tried again until a new
    /// image loads; smaller ones (zoomed further in) still are.
    detail_refused: Option<u64>,
    /// How the full-resolution window is demosaiced (#711): the 100% view in Develop, and an export from this viewport
    /// take it from the app's settings. A change builds the window again.
    pub demosaic_method: DemosaicMethod,
    /// The GPU refused the working image's denoised copy for this photo: it
    /// shows without noise reduction, and the copy isn't tried again (every
    /// frame) until another photo loads.
    denoise_refused: bool,
    /// Bound in the detail slot when there is no full-resolution window.
    no_detail: wgpu::TextureView,
    /// Bound in the base-plane slot when there is none: one texel holding -1000 (log2 luminance),
    /// which the shader reads as "no base".
    no_base: wgpu::TextureView,
    base_pass: BasePass,
    /// Whether a loading photo gets an edge-aware base plane (#650). On; a test turns it off to
    /// compare with weighing each pixel by itself.
    pub edge_aware: bool,
    /// The photo's masks (#147): local adjustments weighted by a per-pixel alpha. Set with the edit.
    pub masks: Vec<masks::Mask>,
    /// The mask the display draws as a red overlay, counting from 1 (0 = none). View state, not part
    /// of the edit.
    pub mask_overlay: u32,
    /// How the overlay is drawn (#855): [`masks::OVERLAY_HEAT`] and [`masks::OVERLAY_DESATURATE`] bits. 0 = the plain red the overlay
    /// has always been. View state, like `mask_overlay`.
    pub mask_overlay_style: u32,
    /// The Color Mixer band (1-based, 0 = none) whose colour the photo shows by dimming the rest (#1081): view state, like `mask_overlay`.
    pub band_overlay: u32,
    /// The masks, packed ([`masks::pack`]); a uniform of its own, binding 6 of the display and
    /// histogram groups.
    masks_buf: wgpu::Buffer,
    /// The Remove tool's guides packed (`spot_guides::pack`), empty for none: written into the mask buffer's tail for the live draw only (#913).
    spot_guides: Vec<f32>,
    /// The masks' rasters: [`masks::MAX_RASTERS`] layers of [`masks::RASTER_SIZE`] square, one byte each.
    rasters_tex: wgpu::Texture,
    rasters_view: wgpu::TextureView,
    /// The hi tier of the rasters (#861): [`masks::HI_LAYERS`] layers of [`masks::HI_RASTER_SIZE`] square, a raster at its own size in the corner.
    rasters_hi_tex: wgpu::Texture,
    rasters_hi_view: wgpu::TextureView,
    /// Which raster layers are in the hi tier: slot, and the raster's own width and height (what `masks::pack_tiered` writes).
    raster_hi: masks::HiSlots,
    /// How dark each place goes while the shown mask is a small selection ([`masks::fade_field`]), written by [`Viewport::mask_coverage`];
    /// `mask_fade_for` is the mask (counting from 1) it was measured for, 0 = none, so a field never fades another mask's photo.
    fade_tex: wgpu::Texture,
    fade_view: wgpu::TextureView,
    mask_fade_for: u32,
    /// Smooth's field (#907): written by `update_smooth` when a mask has Smooth, all zero (no effect) otherwise. The plane stays one size, for every photo.
    #[allow(dead_code)]
    smooth_tex: wgpu::Texture,
    smooth_view: wgpu::TextureView,
    /// The compute passes that write it, made the first time they are needed (None: not yet, or the GPU refused).
    smooth_pass: Option<SmoothPass>,
    /// Remove's fills (#913): the blend pass (made with the first fill) and what is written into the working image now.
    fill_pass: Option<FillPass>,
    fills: Option<AppliedFills>,
    /// Where the deep-denoised frame comes from (#933 S2), if this photo has one, and how far the working image has taken it.
    deep: Option<std::sync::Arc<dyn deep::DeepSource>>,
    deep_base: DeepBase,
    /// The working image IS the denoised one now (its swap is done), so a fill drawn over it gets no grain from the photo's noise table: the
    /// grain the table describes is gone from the picture (#933 with #913, the Tech Lead's 3559 (c)). False again when the source is changed
    /// or taken away and when a photo is loaded.
    deep_in_use: bool,
    /// The plain and the cleaned camera RGB of the working image while Amount can move (#1067); None for a non-raw and before the first swap.
    deep_mix: Option<DeepMix>,
    /// The Amount last seen, and when it last moved: the 100 % window is made again with it once it has held for [`DEEP_STILL`].
    deep_target: f32,
    deep_target_at: Instant,
    /// Set while `settle_deep` runs (an export, a tile): no waiting for Amount to hold.
    deep_force: bool,
    /// The camera-RGB staging texture the bands are written into before `develop_cs` develops them: one band tall, the window's width.
    deep_staging: Option<wgpu::Texture>,
    /// What the plane was last built for (masks, exposure, orientation, rasters, image); None: it must be built before the next draw that needs it.
    smooth_key: Option<u64>,
    /// The plane holds a field (some mask had Smooth when it was built), so it is cleared when none has.
    smooth_live: bool,
    /// Lightroom's measured slider effects ([`lr_table_view`]).
    lr_view: wgpu::TextureView,
    /// What is on each raster layer, by the name the caller gave it (an empty one: nothing).
    raster_tags: Vec<String>,
    /// Progressive open (#128): the camera's embedded preview, shown instantly
    /// while the full raw decode runs behind it, then dropped once the real
    /// render replaces it. Already oriented, so it displays with no transform.
    preview_bind_group: Option<wgpu::BindGroup>,
    preview_dims: Option<(u32, u32)>,
    show_preview: bool,
    /// The open raw's as-shot light in Kelvin (None for a picture that is not a raw): what Auto WB pulls from (#739).
    shot_kelvin: Option<f32>,
    /// The open raw's as-shot and grey-world light in Kelvin, when both can be told (#1069): what Auto's white balance blends.
    wb_lights: Option<(f32, f32)>,
    pub params: PipelineParams,
    /// The lens profile's correction for the open photo (#604); a property of
    /// the photo, not an edit, so it is not in `params`. The caller sets it after
    /// each open ([`Viewport::set_lens_correction`]); an open clears it.
    lens: Option<lens::LensCorrection>,
    /// The share of the window's width and height the next frames are drawn at, then scaled up to it (#1170); 1 = full size. View
    /// state for a drag on a slow card: only `render` (the window) reads it, never an export, a thumbnail, a tile or a measurement.
    draft: f32,
    surround: [f32; 3],
    drew_small: bool,
    draft_target: Option<wgpu::Texture>,
    upscale: Option<(wgpu::RenderPipeline, wgpu::Sampler)>,
    /// The zoom trail's panes (view state, not an edit). Empty = one pane
    /// showing the whole frame. Laid out by the UI (`develop.js`), which also
    /// hit-tests clicks against them.
    pub panes: Vec<Pane>,
    /// Human-readable GPU adapter description, e.g. "NVIDIA GeForce RTX 2060
    /// (Dx12, DiscreteGpu)". Surfaced so the shell can log the hardware once.
    pub adapter_info: String,
    /// True when wgpu fell back to a CPU/software adapter — a slow path worth a
    /// warning in the logs.
    pub is_software: bool,
    /// What each stage of this viewport's start-up cost (#969); [`init_report`] says it as one line.
    pub init_stages: Vec<InitStage>,
    /// The wall time of the whole start-up, ms.
    pub init_total_ms: f64,
    /// Set by the device-lost and uncaptured-error callbacks: see
    /// [`Viewport::lost`].
    lost: std::sync::Arc<std::sync::Mutex<Option<String>>>,
}

/// One stage of a viewport's start-up and what it cost (#969, JW 2026-11-21: "can we cache / generate once?"; viewport init was 4.6 s at his
/// launch, and nothing said where it went).
#[derive(Clone, Debug, PartialEq)]
pub struct InitStage {
    pub name: String,
    pub ms: f64,
}

static INIT_STAGE_HOOK: std::sync::OnceLock<Box<dyn Fn(&InitStage) + Send + Sync>> = std::sync::OnceLock::new();

/// Registers what is done with each start-up stage the moment it is timed (the app writes one perf line per stage). Once per process; it
/// is also called from the histogram pipeline's own thread when that compile ends, which is later than `Viewport::new` returns.
pub fn set_init_stage_hook(hook: impl Fn(&InitStage) + Send + Sync + 'static) {
    let _ = INIT_STAGE_HOOK.set(Box::new(hook));
}

fn report_stage(stage: &InitStage) {
    if let Some(hook) = INIT_STAGE_HOOK.get() {
        hook(stage);
    }
}

/// What the app does on each thread that builds a pass during a viewport's start-up: it returns a guard that is dropped when the thread is
/// done (the app lowers the thread's priority while the splash is up, so the splash's animation is drawn first: #969).
static INIT_WORKER_HOOK: std::sync::OnceLock<Box<dyn Fn() -> Box<dyn std::any::Any> + Send + Sync>> = std::sync::OnceLock::new();

pub fn set_init_worker_hook(hook: impl Fn() -> Box<dyn std::any::Any> + Send + Sync + 'static) {
    let _ = INIT_WORKER_HOOK.set(Box::new(hook));
}

/// Runs `f` as a named start-up stage on this thread and says what it cost.
fn staged<T>(name: &str, f: impl FnOnce() -> T) -> (T, InitStage) {
    let t = std::time::Instant::now();
    let v = f();
    let stage = InitStage { name: name.to_string(), ms: t.elapsed().as_secs_f64() * 1000.0 };
    report_stage(&stage);
    (v, stage)
}

/// [`staged`] on a worker thread of the start-up, under the app's worker hook (below normal priority while the splash is up).
fn staged_worker<T>(name: &str, f: impl FnOnce() -> T) -> (T, InitStage) {
    let _guard = INIT_WORKER_HOOK.get().map(|h| h());
    staged(name, f)
}

/// A scoped thread's result; its panic, if it had one, goes on up this thread (the render thread's keeper survives it).
fn join_scoped<T>(h: std::thread::ScopedJoinHandle<'_, T>) -> T {
    h.join().unwrap_or_else(|p| std::panic::resume_unwind(p))
}

/// Times a viewport's start-up stage by stage: each `lap` is the time since the one before.
struct StageClock {
    begin: std::time::Instant,
    last: std::time::Instant,
    stages: Vec<InitStage>,
}

impl StageClock {
    fn start() -> Self {
        let now = std::time::Instant::now();
        Self { begin: now, last: now, stages: Vec::new() }
    }

    /// Adds stages that were timed elsewhere (on other threads), without reporting them again.
    fn add(&mut self, stage: InitStage) {
        self.stages.push(stage);
    }

    fn lap(&mut self, name: &str) {
        let now = std::time::Instant::now();
        let stage = InitStage { name: name.to_string(), ms: now.duration_since(self.last).as_secs_f64() * 1000.0 };
        self.last = now;
        report_stage(&stage);
        self.stages.push(stage);
    }
}

/// The stages as one line, in the style of the catalog's open steps: `viewport init: adapter 12 ms / device 40 ms / ... / total 4600 ms`.
/// `total_ms` is the wall time: the passes are built at the same time (#969), so it is less than the stages added up.
pub fn init_report(stages: &[InitStage], total_ms: f64) -> String {
    let parts: Vec<String> = stages.iter().map(|s| format!("{} {:.0} ms", s.name, s.ms)).collect();
    format!("viewport init: {} / total {:.0} ms (wall, the passes run side by side)", parts.join(" / "), total_ms)
}

impl Viewport {
    /// Create a viewport rendering to a native Win32 window.
    ///
    /// # Safety contract
    /// `hwnd` must be a valid window handle that outlives this Viewport.
    pub fn new(hwnd: isize, width: u32, height: u32) -> Result<Self> {
        let mut clock = StageClock::start();
        let instance = dxc::dx12_instance(); // DX12, DXC when a verified pair is found, no DEBUG shader flags (dxc.rs, #969)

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

        clock.lap("instance + surface");
        Self::with_gpu(instance, Some(surface), width, height, wgpu::TextureFormat::Bgra8Unorm, true, clock)
    }

    /// A viewport with no window, drawing into a texture of its own (`format`: Rgba8Unorm
    /// for an 8-bit export), on a GPU device of its own: what an export renders with
    /// (docs/design/export.md). It is the Develop view, so what it draws is what Develop
    /// shows at the same pane. Fails, never panics, when the GPU cannot give a device.
    pub fn new_offscreen(width: u32, height: u32, format: wgpu::TextureFormat) -> Result<Self> {
        let mut clock = StageClock::start();
        let instance = dxc::dx12_instance(); // DX12, DXC when a verified pair is found, no DEBUG shader flags (dxc.rs, #969)
        clock.lap("instance + surface");
        Self::with_gpu(instance, None, width, height, format, false, clock)
    }

    /// A probe's viewport (#969): offscreen, on an instance with the given flags, so the debug layer's cost can be told from the compiler's.
    #[cfg(test)]
    fn offscreen_with_flags(width: u32, height: u32, format: wgpu::TextureFormat, flags: wgpu::InstanceFlags) -> Result<Self> {
        let mut clock = StageClock::start();
        // DX12: HDR output's colour space is DXGI-only in wgpu; Vulkan measured 0.65 s / 14 ms warm, kept in reserve (#969).
        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12,
            flags,
            backend_options: wgpu::BackendOptions { dx12: wgpu::Dx12BackendOptions { shader_compiler: dxc::dx12_compiler() }, ..Default::default() },
        });
        clock.lap("instance + surface");
        Self::with_gpu(instance, None, width, height, format, true, clock)
    }

    fn with_gpu(
        instance: wgpu::Instance,
        surface: Option<wgpu::Surface<'static>>,
        width: u32,
        height: u32,
        offscreen_format: wgpu::TextureFormat,
        with_histogram: bool,
        mut clock: StageClock,
    ) -> Result<Self> {
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: surface.as_ref(),
            force_fallback_adapter: software_adapter_requested(),
        }))
        .context("no suitable GPU adapter")?;

        clock.lap("adapter");
        let info = adapter.get_info();
        let adapter_info = format!("{} ({:?}, {:?})", info.name, info.backend, info.device_type);
        let is_software = matches!(info.device_type, wgpu::DeviceType::Cpu);

        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("storylight-device"),
            // Default limits cap 2D textures at 8192; a 45 MP Bayer plane is
            // 8280 px wide. 16384 is guaranteed on every DX12 FL11.0 adapter;
            // using_resolution keeps a software (WARP) adapter working.
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: 16384,
                ..Default::default()
            }
            .using_resolution(adapter.limits()),
            ..Default::default()
        }))?;

        clock.lap("device");
        // Trouble from here on is recorded, not panicked on: a lost device (a
        // driver reset) or an uncaptured error (a failed configure, a
        // validation error) leaves this viewport unable to draw, and the owner
        // replaces it (`lost`). The first reason is kept.
        let lost: std::sync::Arc<std::sync::Mutex<Option<String>>> = Default::default();
        let note = {
            let lost = lost.clone();
            move |why: String| {
                if let Ok(mut l) = lost.lock() {
                    l.get_or_insert(why);
                }
            }
        };
        {
            let note = note.clone();
            device.on_uncaptured_error(Box::new(move |e| note(format!("GPU error: {e}"))));
        }
        device.set_device_lost_callback(move |reason, msg| note(format!("device lost ({reason:?}): {msg}")));

        let (format, alpha_mode) = match &surface {
            Some(surface) => {
                let caps = surface.get_capabilities(&adapter);
                let format = caps
                    .formats
                    .iter()
                    .copied()
                    .find(|f| !f.is_srgb())
                    .or_else(|| caps.formats.first().copied())
                    .ok_or_else(|| anyhow!("the GPU offers no format for this window"))?;
                (format, caps.alpha_modes[0])
            }
            None => (offscreen_format, wgpu::CompositeAlphaMode::Opaque),
        };
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: width.max(1),
            height: height.max(1),
            present_mode: wgpu::PresentMode::AutoNoVsync,
            alpha_mode,
            view_formats: vec![],
            desired_maximum_frame_latency: 1,
        };
        let offscreen = match &surface {
            Some(surface) => {
                surface.configure(&device, &config);
                None
            }
            None => Some(offscreen_target(&device, &config)),
        };

        clock.lap("surface configure");

        // The passes' shaders compile at the same time (#969): each on its own thread, so the launch costs about its slowest, not their sum.
        // The creating thread builds the display pipeline and the buffers meanwhile. Nothing here touches the window's or the page's thread:
        // this runs on the render thread, which was waiting on all of it anyway.
        let (main_part, (demosaic, denoise, mipgen, convert, histogram, base_pass)) = std::thread::scope(|scope| {
            let h_demosaic = scope.spawn(|| staged_worker("demosaic pass", || DemosaicPass::new(&device)));
            let h_denoise = scope.spawn(|| staged_worker("denoise pass", || DenoisePass::new(&device)));
            let h_mip = scope.spawn(|| staged_worker("mip pass", || MipGenPass::new(&device)));
            let h_convert = scope.spawn(|| staged_worker("convert pass", || ConvertPass::new(&device)));
            let h_hist = with_histogram.then(|| scope.spawn(|| staged_worker("histogram pass (its compile runs on its own thread)", || HistogramPass::new(&device))));
            let h_base = scope.spawn(|| staged_worker("base pass", || BasePass::new(&device)));
            let main_part = (|| -> Result<_> {
                let ((bind_layout, pipeline), display_stage) = staged("display pipeline", || display_pipeline(&device, format));
                let (resources, buffers_stage) = staged("buffers and textures", || -> Result<_> {
                    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
                        label: Some("display-sampler"),
                        mag_filter: wgpu::FilterMode::Linear,
                        min_filter: wgpu::FilterMode::Linear,
                        // Linear mip filtering: `textureSampleLevel(.., lod)` at a
                        // fractional LOD blends between mip levels, which is what makes
                        // the Texture/Clarity/Dehaze blur samples smooth rather than
                        // stepping visibly between pyramid levels.
                        mipmap_filter: wgpu::FilterMode::Linear,
                        ..Default::default()
                    });

                    let params_buf = device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("params"),
                        size: PARAMS_FLOATS as u64 * 4,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });

                    let masks_buf = device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("masks"),
                        size: (masks::BUFFER_FLOATS * 4) as u64,
                        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    });
                    queue.write_buffer(&masks_buf, 0, bytemuck::cast_slice(&masks::pack(&[])));
                    let (rasters_tex, rasters_view) = rasters_texture(&device);
                    let (rasters_hi_tex, rasters_hi_view) = hi_rasters_texture(&device);
                    let (fade_tex, fade_view) = fade_texture(&device);
                    let (smooth_tex, smooth_view) = smooth_plane(&device).ok_or_else(|| anyhow!("the GPU refused Smooth's plane"))?;
                    let lr_view = lr_table_view(&device, &queue);
                    Ok((sampler, params_buf, masks_buf, rasters_tex, rasters_view, rasters_hi_tex, rasters_hi_view, fade_tex, fade_view, smooth_tex, smooth_view, lr_view))
                });
                Ok((bind_layout, pipeline, resources?, display_stage, buffers_stage))
            })();
            let passes = (join_scoped(h_demosaic), join_scoped(h_denoise), join_scoped(h_mip), join_scoped(h_convert), h_hist.map(join_scoped), join_scoped(h_base));
            (main_part, passes)
        });
        let (bind_layout, pipeline, resources, display_stage, buffers_stage) = main_part?;
        let (sampler, params_buf, masks_buf, rasters_tex, rasters_view, rasters_hi_tex, rasters_hi_view, fade_tex, fade_view, smooth_tex, smooth_view, lr_view) = resources;
        // the stages in the order of the report (each was already reported as it ended)
        clock.add(display_stage);
        clock.add(buffers_stage);
        let (demosaic, s1) = demosaic;
        let (denoise, s2) = denoise;
        let (mipgen, s3) = mipgen;
        let (convert, s4) = convert;
        let (histogram, s5) = match histogram {
            Some((h, st)) => (Some(h), Some(st)),
            None => (None, None),
        };
        let (base_pass, s6) = base_pass;
        for st in [Some(s1), Some(s2), Some(s3), Some(s4), s5, Some(s6)].into_iter().flatten() {
            clock.add(st);
        }
        let no_detail = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("no-detail"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let no_base = no_base_view(&device, &queue);

        Ok(Self {
            init_total_ms: clock.begin.elapsed().as_secs_f64() * 1000.0,
            init_stages: clock.stages,
            lost,
            surface,
            offscreen,
            device,
            queue,
            config,
            pipeline,
            bind_layout,
            sampler,
            params_buf,
            demosaic,
            denoise,
            mipgen,
            convert,
            histogram,
            bind_group: None,
            histogram_bind_group: None,
            image: None,
            detail: None,
            detail_refused: None,
            demosaic_method: DemosaicMethod::Mhc,
            denoise_refused: false,
            no_detail,
            no_base,
            base_pass,
            edge_aware: true,
            masks: Vec::new(),
            mask_overlay: 0,
            mask_overlay_style: 0,
            band_overlay: 0,
            masks_buf,
            spot_guides: Vec::new(),
            rasters_tex,
            rasters_view,
            rasters_hi_tex,
            rasters_hi_view,
            raster_hi: [None; masks::MAX_RASTERS],
            fade_tex,
            fade_view,
            smooth_tex,
            smooth_view,
            smooth_pass: None,
            fill_pass: None,
            fills: None,
            deep: None,
            deep_base: DeepBase::Off,
            deep_in_use: false,
            deep_mix: None,
            deep_target: 1.0,
            deep_target_at: Instant::now(),
            deep_force: false,
            deep_staging: None,
            smooth_key: None,
            smooth_live: false,
            mask_fade_for: 0,
            lr_view,
            raster_tags: vec![String::new(); masks::MAX_RASTERS],
            preview_bind_group: None,
            preview_dims: None,
            show_preview: false,
            shot_kelvin: None,
            wb_lights: None,
            params: PipelineParams::default(),
            lens: None,
            draft: 1.0,
            surround: SURROUND,
            drew_small: false,
            draft_target: None,
            upscale: None,
            panes: Vec::new(),
            adapter_info,
            is_software,
        })
    }

    /// Why this viewport can no longer draw, if it can't: its GPU device was
    /// lost (a driver reset, the GPU removed) or hit an error wgpu would
    /// otherwise panic on. It must be replaced.
    pub fn lost(&self) -> Option<String> {
        self.lost.lock().ok().and_then(|l| l.clone())
    }

    /// The most pixels a texture of this GPU may have along a side. A photo is
    /// shown whole in one texture, so it must fit: `decode_rgb_image` shrinks a
    /// non-raw that does not, and a raw wider than this is refused (its Bayer
    /// plane cannot be resampled).
    pub fn max_texture_side(&self) -> u32 {
        self.device.limits().max_texture_dimension_2d
    }

    /// Refuse a `w`×`h` texture the GPU's limit rules out, before any is made.
    /// What the user reads after "Open failed:".
    fn check_fits(&self, w: u32, h: u32) -> Result<()> {
        let limit = self.max_texture_side();
        if w > limit || h > limit {
            anyhow::bail!("{w}x{h} is too wide for this GPU (limit {limit})");
        }
        Ok(())
    }

    /// True while the embedded preview is on screen (open_preview ran and the
    /// full render hasn't replaced it yet). Lets `open_image` skip its blanking
    /// clear so the preview stays up during the decode.
    pub fn showing_preview(&self) -> bool {
        self.show_preview
    }

    /// True when the loaded image was decoded from a raw. A raw gets capture
    /// sharpening by default; a JPEG/TIFF/PNG was finished (and usually
    /// sharpened) by whatever made it, so it gets none.
    pub fn is_raw(&self) -> bool {
        self.image.as_ref().is_some_and(|i| i.raw)
    }

    pub fn resize(&mut self, width: u32, height: u32) {
        self.config.width = width.max(1);
        self.config.height = height.max(1);
        match &self.surface {
            Some(surface) => surface.configure(&self.device, &self.config),
            None => self.offscreen = Some(offscreen_target(&self.device, &self.config)),
        }
    }

    /// The size in pixels of the frame an export covers: the loaded image's full resolution
    /// (a raw's sensor photosites; the working image's own size when there is no
    /// full-resolution window to be had: a non-raw, a non-Bayer raw), cropped and turned as
    /// Develop shows it. None with no image.
    pub fn export_frame_size(&self) -> Option<(u32, u32)> {
        let (w, h) = self.export_frame_exact()?;
        Some((w.round().max(1.0) as u32, h.round().max(1.0) as u32))
    }

    /// [`Viewport::export_frame_size`] before rounding: the frame's real size in output
    /// pixels. Tiles are placed against this, so every output pixel lands where the same
    /// pixel of the whole frame would (a crop is a fraction of the photo, rarely a whole
    /// number of pixels).
    fn export_frame_exact(&self) -> Option<(f32, f32)> {
        let img = self.image.as_ref()?;
        let (w, h) = match &img.sensor {
            Some((tex, _)) => (tex.width(), tex.height()),
            None => (img.width, img.height),
        };
        let o = compose_quarter_turns(img.orientation, self.params.rotate_quarters);
        let (dw, dh) = if matches!(o, 5 | 6 | 7 | 8) { (h, w) } else { (w, h) };
        let c = self.params.effective_crop(dw as f32 / dh.max(1) as f32);
        Some((dw as f32 * c.w, dh as f32 * c.h))
    }

    /// Bytes of GPU memory this viewport's device has allocated (textures and buffers), when
    /// the driver reports it: what a second viewport costs beside Develop's.
    pub fn gpu_memory_bytes(&self) -> Option<u64> {
        self.device.generate_allocator_report().map(|r| r.total_allocated_bytes)
    }

    /// The offscreen target's pixels as tightly packed rows (4 bytes a pixel, or 8 for a
    /// half-float format), the whole target.
    fn read_offscreen(&self) -> Result<Vec<u8>> {
        let tex = self.offscreen.as_ref().ok_or_else(|| anyhow!("not an offscreen viewport"))?;
        let bpp = tex.format().block_copy_size(None).unwrap_or(4);
        let (w, h) = (tex.width(), tex.height());
        let row = w * bpp;
        let padded = (row + 255) & !255;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("export-readback"),
            size: (padded * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("export-readback") });
        encoder.copy_texture_to_buffer(
            tex.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &buffer,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        self.device.poll(wgpu::PollType::Wait).map_err(|e| anyhow!("gpu poll failed: {e:?}"))?;
        rx.recv().map_err(|e| anyhow!("readback never answered: {e}"))??;
        let data = slice.get_mapped_range();
        let mut out = Vec::with_capacity((row * h) as usize);
        for y in 0..h as usize {
            out.extend_from_slice(&data[y * padded as usize..y * padded as usize + row as usize]);
        }
        drop(data);
        buffer.unmap();
        Ok(out)
    }

    /// The photo's noise table (noise.rs), read from sixteen strips of the working image's mip 0 as it was developed: before any
    /// Develop slider, so Exposure and the tone sliders cannot change it. `site` is the photosites a texel averages (2 for a
    /// raw's working image, 1 for a finished image). A readback that fails gives an ordinary frame's table, which is what the
    /// old fixed tolerance was.
    fn measure_noise(&self, texture: &wgpu::Texture, w: u32, h: u32, site: f32) -> noise::NoiseTable {
        const STRIP: u32 = 18;
        const STRIPS: u32 = 16;
        if h < STRIP * 2 || w < STRIP {
            return noise::NoiseTable::default();
        }
        let n = STRIPS.min(h / STRIP);
        let padded = (w * 8 + 255) & !255; // Rgba16Float: 8 bytes a texel
        let strip_bytes = (padded * STRIP) as u64;
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("noise-strips"),
            size: strip_bytes * n as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("noise-strips") });
        for i in 0..n {
            let y = if n == 1 { 0 } else { (h - STRIP) * i / (n - 1) };
            encoder.copy_texture_to_buffer(
                wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d { x: 0, y, z: 0 }, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyBufferInfo {
                    buffer: &buffer,
                    layout: wgpu::TexelCopyBufferLayout { offset: i as u64 * strip_bytes, bytes_per_row: Some(padded), rows_per_image: Some(STRIP) },
                },
                wgpu::Extent3d { width: w, height: STRIP, depth_or_array_layers: 1 },
            );
        }
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        if self.device.poll(wgpu::PollType::Wait).is_err() || !matches!(rx.recv(), Ok(Ok(()))) {
            return noise::NoiseTable::default();
        }
        let data = slice.get_mapped_range();
        let mut luma = Vec::with_capacity((w * STRIP * n) as usize);
        for row in 0..(STRIP * n) as usize {
            let (strip, j) = (row / STRIP as usize, row % STRIP as usize);
            let start = strip as u64 * strip_bytes + j as u64 * padded as u64;
            let texels: &[half::f16] = bytemuck::cast_slice(&data[start as usize..start as usize + w as usize * 8]);
            luma.extend(texels.chunks_exact(4).map(|p| 0.2126 * p[0].to_f32() + 0.7152 * p[1].to_f32() + 0.0722 * p[2].to_f32()));
        }
        drop(data);
        buffer.unmap();
        noise::measure_strips(&luma, w as usize, (STRIP * n) as usize, STRIP as usize, site)
    }

    /// Render the developed frame at full size, `tile` pixels square at a time, each tile
    /// drawn as the Develop view of that part of the frame at 1:1 (one pane whose window is
    /// the tile plus `margin` pixels of context, so the full-resolution window and every
    /// tap sees what the whole-frame view would), and return it as 8-bit RGB. `progress` is
    /// asked before each tile with (tiles done, tiles in all); returning false cancels with
    /// [`Cancelled`]. For an offscreen 8-bit viewport ([`Viewport::new_offscreen`]).
    ///
    /// An export that the GPU did not draw is an error, never a black picture that reports success (#858): the GPU's validation and
    /// out-of-memory errors during it are caught here and a viewport already marked lost refuses (nothing is written by the callers
    /// on an Err). Whether an entirely black result is believable is the caller's call ([`ExportImage::ensure_drawn`]): a lens-cap
    /// frame is black.
    pub fn export_rgb8(&mut self, tile: u32, margin: u32, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<ExportImage> {
        let held = std::mem::take(&mut self.spot_guides); // an export draws with `render`: the Remove tool's guides are for the live window only (#913)
        let out = self.export_rgb8_held(tile, margin, progress);
        self.spot_guides = held;
        out
    }

    fn export_rgb8_held(&mut self, tile: u32, margin: u32, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<ExportImage> {
        self.gpu_ok()?;
        let device = self.device.clone();
        let img = guarded(&device, || self.export_rgb8_unchecked(tile, margin, progress)).map_err(|e| anyhow!("the GPU failed while exporting: {e}"))??;
        self.gpu_ok()?;
        Ok(img)
    }

    /// Err when this viewport's GPU device was lost or reported an error it could not recover from ([`Viewport::lost`]): nothing it
    /// draws can be trusted (#858).
    fn gpu_ok(&self) -> Result<()> {
        match self.lost() {
            Some(why) => Err(anyhow!("the GPU is not working ({why}); nothing was drawn")),
            None => Ok(()),
        }
    }

    fn export_rgb8_unchecked(&mut self, tile: u32, margin: u32, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<ExportImage> {
        let (fw, fh) = self.export_frame_size().ok_or_else(|| anyhow!("no image is loaded"))?;
        let (exact_w, exact_h) = self.export_frame_exact().ok_or_else(|| anyhow!("no image is loaded"))?;
        anyhow::ensure!(self.offscreen.is_some(), "an export needs an offscreen viewport");
        let tile = tile.clamp(1, self.max_texture_side().saturating_sub(2 * margin).max(1));
        let side = tile + 2 * margin;
        if self.config.width != side || self.config.height != side {
            self.resize(side, side);
        }
        let bpp = self.offscreen.as_ref().map_or(4, |t| t.format().block_copy_size(None).unwrap_or(4)) as usize;
        anyhow::ensure!(bpp == 4, "export_rgb8 needs an 8-bit target");
        let (cols, rows) = (fw.div_ceil(tile), fh.div_ceil(tile));
        let total = (cols * rows) as usize;
        let mut rgb = vec![0u8; fw as usize * fh as usize * 3];
        self.panes.clear();
        let mut done = 0usize;
        let mut times = ExportTimes { tiles: total, ..Default::default() };
        // a deep-denoised export: the working image is the denoised one before any tile is drawn (the fills and every tap read it)
        self.settle_deep()?;
        for ty in 0..rows {
            for tx in 0..cols {
                if !progress(done, total) {
                    self.panes.clear();
                    return Err(anyhow::Error::new(Cancelled));
                }
                let (x0, y0) = (tx * tile, ty * tile);
                let (tw, th) = (tile.min(fw - x0), tile.min(fh - y0));
                let (wx0, wy0) = (x0.saturating_sub(margin), y0.saturating_sub(margin));
                let (wx1, wy1) = ((x0 + tw + margin).min(fw), (y0 + th + margin).min(fh));
                let (ww, wh) = (wx1 - wx0, wy1 - wy0);
                let (vw, vh) = (side as f32, side as f32);
                self.panes = vec![Pane {
                    rect: [0.0, 0.0, ww as f32 / vw, wh as f32 / vh],
                    window: [wx0 as f32 / exact_w, wy0 as f32 / exact_h, ww as f32 / exact_w, wh as f32 / exact_h],
                    outline: None,
                    label: None,
                    label_px: 0.0,
                    badge: None,
                    badge_px: 0.0,
                }];
                let t_render = Instant::now();
                self.render()?;
                // a new 100 % window was built by that draw (waiting for the denoised texels): settle it and draw the tile again over it
                if self.deep.is_some() && !self.deep_settled() {
                    self.settle_deep()?;
                    self.render()?;
                }
                let render_ms = t_render.elapsed().as_secs_f64() * 1e3;
                let t_read = Instant::now();
                let pixels = self.read_offscreen()?;
                let read_ms = t_read.elapsed().as_secs_f64() * 1e3;
                times.render_ms += render_ms;
                times.readback_ms += read_ms;
                times.slowest_tile_ms = times.slowest_tile_ms.max(render_ms + read_ms);
                let (ix, iy) = ((x0 - wx0) as usize, (y0 - wy0) as usize);
                for row in 0..th as usize {
                    let src = ((iy + row) * side as usize + ix) * 4;
                    let dst = ((y0 as usize + row) * fw as usize + x0 as usize) * 3;
                    for px in 0..tw as usize {
                        rgb[dst + px * 3..dst + px * 3 + 3].copy_from_slice(&pixels[src + px * 4..src + px * 4 + 3]);
                    }
                }
                done += 1;
            }
        }
        self.panes.clear();
        progress(total, total);
        Ok(ExportImage { w: fw, h: fh, rgb, times })
    }

    /// One window of the developed frame at 1:1, as the full-resolution export draws that part:
    /// `win` is (x, y, w, h) as fractions of the frame ([`Viewport::export_frame_size`]), so the
    /// picture is the window's pixels in whole photosites (rounded outward). It is a single tile
    /// of [`Viewport::export_rgb8`] with no margin: what a zoomed view at 100% and beyond shows
    /// (full-view, #636). For an offscreen 8-bit viewport; refused when the window is larger than
    /// the GPU's texture side.
    pub fn export_window_rgb8(&mut self, win: [f32; 4]) -> Result<ExportImage> {
        let held = std::mem::take(&mut self.spot_guides); // never in the 100% window either (#913)
        let out = self.export_window_rgb8_held(win);
        self.spot_guides = held;
        out
    }

    fn export_window_rgb8_held(&mut self, win: [f32; 4]) -> Result<ExportImage> {
        let (fw, fh) = self.export_frame_size().ok_or_else(|| anyhow!("no image is loaded"))?;
        let (exact_w, exact_h) = self.export_frame_exact().ok_or_else(|| anyhow!("no image is loaded"))?;
        anyhow::ensure!(self.offscreen.is_some(), "an export needs an offscreen viewport");
        anyhow::ensure!(win.iter().all(|v| v.is_finite()) && win[2] > 0.0 && win[3] > 0.0, "the window {win:?} is empty");
        let (x0, y0) = ((win[0].clamp(0.0, 1.0) * fw as f32).floor() as u32, (win[1].clamp(0.0, 1.0) * fh as f32).floor() as u32);
        let (x1, y1) = (
            (((win[0] + win[2]).clamp(0.0, 1.0)) * fw as f32).ceil() as u32,
            (((win[1] + win[3]).clamp(0.0, 1.0)) * fh as f32).ceil() as u32,
        );
        let (x0, y0) = (x0.min(fw.saturating_sub(1)), y0.min(fh.saturating_sub(1)));
        let (w, h) = ((x1.min(fw)).saturating_sub(x0).max(1), (y1.min(fh)).saturating_sub(y0).max(1));
        anyhow::ensure!(w <= self.max_texture_side() && h <= self.max_texture_side(), "a {w}x{h} window is too big for this GPU");
        let bpp = self.offscreen.as_ref().map_or(4, |t| t.format().block_copy_size(None).unwrap_or(4));
        anyhow::ensure!(bpp == 4, "export_window_rgb8 needs an 8-bit target");
        if self.config.width != w || self.config.height != h {
            self.resize(w, h);
        }
        self.panes = vec![Pane {
            rect: [0.0, 0.0, 1.0, 1.0],
            window: [x0 as f32 / exact_w, y0 as f32 / exact_h, w as f32 / exact_w, h as f32 / exact_h],
            outline: None,
            label: None,
            label_px: 0.0,
            badge: None,
            badge_px: 0.0,
        }];
        let t_render = Instant::now();
        self.render()?;
        // a deep-denoised photo: that draw built a new 100 % window that waits for the denoised texels (#1039): settle it and draw again over it,
        // as the tiles of `export_rgb8` do
        if self.deep.is_some() && !self.deep_settled() {
            self.settle_deep()?;
            self.render()?;
        }
        let render_ms = t_render.elapsed().as_secs_f64() * 1e3;
        let t_read = Instant::now();
        let pixels = self.read_offscreen()?;
        let readback_ms = t_read.elapsed().as_secs_f64() * 1e3;
        self.panes.clear();
        let rgb: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let times = ExportTimes { tiles: 1, render_ms, readback_ms, slowest_tile_ms: render_ms + readback_ms, ..Default::default() };
        Ok(ExportImage { w, h, rgb, times })
    }

    /// The developed frame at a size that fits `long_edge` pixels on its long side (never
    /// larger than the frame itself), drawn in one pass from the working image: the Develop view
    /// zoomed to fit, no full-resolution window and no tiles. What a web album wants: about the
    /// time of one Develop frame, not of a 45 MP export. For an offscreen 8-bit viewport.
    ///
    /// A windowed viewport (Develop's) has no offscreen target, so it draws into a temporary one: its surface, size and panes are
    /// set aside for the draw and put back after, success or not (#852). The draw is the same pass into the same format, so the
    /// pixels equal an offscreen viewport's.
    ///
    /// Checked like [`Viewport::export_rgb8`] (#858): a GPU error during it or a lost device is an Err.
    pub fn export_fit_rgb8(&mut self, long_edge: u32) -> Result<ExportImage> {
        let held = std::mem::take(&mut self.spot_guides); // nor in a thumbnail or a fit render (#913)
        let out = self.export_fit_rgb8_held(long_edge);
        self.spot_guides = held;
        out
    }

    fn export_fit_rgb8_held(&mut self, long_edge: u32) -> Result<ExportImage> {
        self.gpu_ok()?;
        let device = self.device.clone();
        let img = guarded(&device, || self.export_fit_rgb8_inner(long_edge)).map_err(|e| anyhow!("the GPU failed while drawing the fit picture: {e}"))??;
        self.gpu_ok()?;
        Ok(img)
    }

    fn export_fit_rgb8_inner(&mut self, long_edge: u32) -> Result<ExportImage> {
        if self.offscreen.is_none() && self.surface.is_some() {
            let surface = self.surface.take();
            let config = self.config.clone();
            let panes = std::mem::take(&mut self.panes);
            let r = self.export_fit_rgb8_offscreen(long_edge);
            self.offscreen = None;
            self.surface = surface;
            self.config = config;
            self.panes = panes;
            if let Some(surface) = &self.surface {
                surface.configure(&self.device, &self.config);
            }
            // the surface's order is BGRA; the export is RGB
            let mut img = r?;
            if matches!(self.config.format, wgpu::TextureFormat::Bgra8Unorm | wgpu::TextureFormat::Bgra8UnormSrgb) {
                for p in img.rgb.chunks_exact_mut(3) {
                    p.swap(0, 2);
                }
            }
            return Ok(img);
        }
        self.export_fit_rgb8_offscreen(long_edge)
    }

    fn export_fit_rgb8_offscreen(&mut self, long_edge: u32) -> Result<ExportImage> {
        let (fw, fh) = self.export_frame_size().ok_or_else(|| anyhow!("no image is loaded"))?;
        if self.offscreen.is_none() {
            self.offscreen = Some(offscreen_target(&self.device, &self.config));
        }
        anyhow::ensure!(self.offscreen.is_some(), "an export needs an offscreen viewport");
        let bpp = self.offscreen.as_ref().map_or(4, |t| t.format().block_copy_size(None).unwrap_or(4));
        anyhow::ensure!(bpp == 4, "export_fit_rgb8 needs an 8-bit target");
        let scale = (long_edge.max(1) as f64 / fw.max(fh) as f64).min(1.0);
        let (w, h) = (((fw as f64 * scale).round() as u32).max(1), ((fh as f64 * scale).round() as u32).max(1));
        anyhow::ensure!(w <= self.max_texture_side() && h <= self.max_texture_side(), "{w}x{h} is too big for this GPU");
        if self.config.width != w || self.config.height != h {
            self.resize(w, h);
        }
        self.panes.clear();
        let t_render = Instant::now();
        self.render()?;
        let render_ms = t_render.elapsed().as_secs_f64() * 1e3;
        let t_read = Instant::now();
        let pixels = self.read_offscreen()?;
        let readback_ms = t_read.elapsed().as_secs_f64() * 1e3;
        let rgb: Vec<u8> = pixels.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
        let times = ExportTimes { tiles: 1, render_ms, readback_ms, slowest_tile_ms: render_ms + readback_ms, ..Default::default() };
        Ok(ExportImage { w, h, rgb, times })
    }

    /// The Remove tool's guides (#913): draw these spots' outlines over the live picture (`selected` as the chosen one); an empty list takes them away. View state
    /// like [`Viewport::show_mask`], and never in an export: the guides are written into the mask buffer only for a live draw and cleared again after it.
    pub fn set_spot_guides(&mut self, guides: &[spot_guides::Guide], selected: Option<usize>) {
        self.spot_guides = if guides.is_empty() { Vec::new() } else { spot_guides::pack(guides, selected) };
    }

    /// Whether any guide is to be drawn (a render is wanted when this changes).
    pub fn has_spot_guides(&self) -> bool {
        !self.spot_guides.is_empty()
    }

    fn write_spot_guides(&self, previewing: bool) {
        if !self.spot_guides.is_empty() && !previewing {
            self.queue.write_buffer(&self.masks_buf, (masks::SPOT_GUIDES_AT * 4) as u64, bytemuck::cast_slice(&self.spot_guides));
        }
    }

    fn clear_spot_guides(&self) {
        if !self.spot_guides.is_empty() {
            self.queue.write_buffer(&self.masks_buf, (masks::SPOT_GUIDES_AT * 4) as u64, bytemuck::cast_slice(&[0.0f32; 4]));
        }
    }

    /// Show where Color Mixer band `band` (1 to 8, 0 = none) is in the photo (#1081).
    pub fn show_band(&mut self, band: u32) {
        self.band_overlay = band.min(8);
    }

    /// Show mask `which` (counting from 1, 0 = none). A different mask starts with no fade until its own coverage is measured, so one
    /// mask's field never darkens another's photo (#855).
    pub fn show_mask(&mut self, which: u32) {
        if which != self.mask_overlay {
            self.mask_fade_for = 0;
        }
        self.mask_overlay = which;
    }

    /// How much of the photo the shown mask (`mask_overlay`) selects, measured once on a small render of its alpha (96 px on the long
    /// edge, the frame as Develop shows it): the strongest alpha anywhere and the share of pixels over half strength. Both 0 for no
    /// shown mask or one that selects nothing: what the panel says 'no match' from, and what a small selection is told by (#855).
    pub fn mask_coverage(&mut self) -> Result<MaskCoverage> {
        if self.mask_overlay == 0 || self.image.is_none() {
            self.mask_fade_for = 0;
            return Ok(MaskCoverage::default());
        }
        let style = self.mask_overlay_style;
        self.mask_overlay_style = masks::OVERLAY_ALPHA_ONLY;
        let shot = self.export_fit_rgb8(96);
        self.mask_overlay_style = style;
        let shot = shot?;
        let n = (shot.rgb.len() / 3).max(1);
        let (mut max, mut over) = (0u8, 0usize);
        for p in shot.rgb.chunks_exact(3) {
            max = max.max(p[0]);
            over += (p[0] > 127) as usize;
        }
        let cov = MaskCoverage { max: max as f32 / 255.0, share_over_half: over as f32 / n as f32 };
        // The same readback decides the fade: a small selection (and a selection at all) darkens the rest of the photo by the distance
        // from it; anything else fades nothing (#855 slice 2).
        if cov.max >= 0.01 && cov.share_over_half < masks::SMALL_SELECTION {
            let alpha: Vec<u8> = shot.rgb.chunks_exact(3).map(|p| p[0]).collect();
            let field = masks::fade_field(&alpha, shot.w, shot.h);
            let sz = masks::FADE_SIZE;
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: &self.fade_tex, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                &field,
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(sz), rows_per_image: Some(sz) },
                wgpu::Extent3d { width: sz, height: sz, depth_or_array_layers: 1 },
            );
            self.mask_fade_for = self.mask_overlay;
        } else {
            self.mask_fade_for = 0;
        }
        Ok(cov)
    }

    /// Masks `which` (counting from 1) each drawn small for its card's thumbnail (#865): the same 96 px render of the alpha alone that
    /// [`Viewport::mask_coverage`] reads, one per mask, as `(which, w, h, alpha)` with white = selected. For the masks the CPU cannot draw
    /// (a brightness or colour rule reads the photo's own pixels). The shown mask, its style and its fade are put back as they were.
    pub fn mask_thumbs(&mut self, which: &[u32]) -> Result<Vec<(u32, u32, u32, Vec<u8>)>> {
        if self.image.is_none() {
            return Ok(Vec::new());
        }
        let (overlay, style) = (self.mask_overlay, self.mask_overlay_style);
        self.mask_overlay_style = masks::OVERLAY_ALPHA_ONLY;
        let mut out = Vec::with_capacity(which.len());
        let mut failed = None;
        let n_masks = self.masks.len();
        for &i in which.iter().filter(|&&i| i >= 1 && i as usize <= n_masks) {
            self.mask_overlay = i;
            match self.export_fit_rgb8(96) {
                Ok(shot) => out.push((i, shot.w, shot.h, shot.rgb.chunks_exact(3).map(|p| p[0]).collect())),
                Err(e) => {
                    failed = Some(e);
                    break;
                }
            }
        }
        self.mask_overlay = overlay;
        self.mask_overlay_style = style;
        match failed {
            Some(e) => Err(e),
            None => Ok(out),
        }
    }

    /// Drop the current image so the next render shows only the background.
    /// Also resets edits, since they belong to the image that just left.
    pub fn clear(&mut self) {
        self.image = None;
        self.lens = None;
        self.detail = None;
        self.detail_refused = None;
        self.denoise_refused = false;
        self.bind_group = None;
        self.histogram_bind_group = None;
        self.preview_bind_group = None;
        self.preview_dims = None;
        self.show_preview = false;
        self.params = PipelineParams::default();
        self.panes.clear();
    }

    /// Show the camera's embedded preview (oriented RGBA8, `w`×`h`) instantly,
    /// while a full raw decode runs behind it — the fast half of a progressive
    /// open (#128). The texture holds the bytes' own values (no sRGB decode) so
    /// the display shader blits them straight through, bypassing the grading
    /// math (the preview is the camera's own render, not a linear working
    /// image). `load_image_with` clears `show_preview` when the real render is
    /// ready, so the preview is only ever visible until then. The bind group is
    /// the texture's one holder: dropping it there frees the texture.
    /// A picture the GPU will not take is not shown, and the reason comes back for the app to log. The viewport stays
    /// usable: the screen is its background until the working image arrives.
    pub fn load_preview(&mut self, rgba: &[u8], w: u32, h: u32) -> Result<(), String> {
        let texture = self.upload_preview(rgba, w, h)?;
        let view = texture.create_view(&Default::default());
        self.preview_bind_group = Some(self.display_bind(&view, &view, &self.no_detail, &self.no_base));
        self.preview_dims = Some((w, h));
        self.show_preview = true;
        Ok(())
    }

    /// The display shader's bind group: the image (whose mips are the
    /// Texture/Clarity/Dehaze pyramid), its sampler, the params, the
    /// full-resolution window (`no_detail` when there is none), and the
    /// working image's pixels as shown (`image` again unless denoised).
    fn display_bind(&self, image: &wgpu::TextureView, pixels: &wgpu::TextureView, detail: &wgpu::TextureView, base: &wgpu::TextureView) -> wgpu::BindGroup {
        self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("display-bind"),
            layout: &self.bind_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(image) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: self.params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(detail) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(pixels) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(base) },
                wgpu::BindGroupEntry { binding: 6, resource: self.masks_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&self.rasters_view) },
                wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&self.rasters_hi_view) },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&self.lr_view) },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(&self.fade_view) },
                wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&self.smooth_view) },
            ],
        })
    }

    /// Rebuild the display bind group from what is held now: the image, its
    /// denoised copy if any, and the window (as shown) if any.
    fn rebind(&mut self) {
        let Some(img) = &self.image else { return };
        let pixels = img.denoised.as_ref().map_or(&img.view, |d| &d.view);
        let detail = self.detail.as_ref().map_or(&self.no_detail, |d| d.shown());
        let base = img.base.as_ref().map_or(&self.no_base, |b| &b.view);
        self.bind_group = Some(self.display_bind(&img.view, pixels, detail, base));
    }

    /// With noise reduction on, keep the working image's denoised copy in
    /// step with the sliders: made on the first change, re-run into the same
    /// texture (and its mips rebuilt) on later ones, dropped when noise
    /// reduction goes off. ~14 ms on the GPU for an R5's 11.6 MP working image,
    /// only when a noise slider moves or a photo opens. If the GPU refuses the
    /// copy, the photo shows without noise reduction rather than failing.
    fn ensure_denoised(&mut self) {
        let noise = [self.params.noise_luminance, self.params.noise_color];
        let Some(img) = &mut self.image else { return };
        if noise == [0.0, 0.0] {
            let had = img.denoised.take().is_some();
            if had {
                self.rebind();
            }
            return;
        }
        if img.denoised.as_ref().is_some_and(|d| d.noise == noise) {
            return;
        }
        let mips = img.texture.mip_level_count();
        let fresh = img.denoised.is_none();
        if fresh {
            if self.denoise_refused {
                return;
            }
            let Some(texture) = allocate_image(&self.device, img.width, img.height, mips) else {
                self.denoise_refused = true;
                return;
            };
            let view = texture.create_view(&Default::default());
            img.denoised = Some(Denoised { texture, view, noise });
        }
        let d = img.denoised.as_mut().expect("made above");
        d.noise = noise;
        self.denoise.run(&self.device, &self.queue, &img.texture, &d.texture, noise, if img.raw { 2.0 } else { 1.0 }, &img.noise);
        build_mips(&self.device, &self.mipgen, &d.texture, img.width, img.height, mips, &self.queue);
        // A re-run writes into the same texture, which the bind group holds.
        if fresh {
            self.rebind();
        }
    }

    /// The same for the full-resolution window: its denoised copy made,
    /// re-run or dropped to follow the sliders. A refused copy leaves the
    /// window shown as demosaiced.
    fn denoise_window(&mut self, noise: [f32; 2]) {
        let table = self.image.as_ref().map_or_else(noise::NoiseTable::default, |i| i.noise);
        let Some(d) = &mut self.detail else { return };
        if noise == [0.0, 0.0] {
            let had = d.denoised.take().is_some();
            if had {
                self.rebind();
            }
            return;
        }
        if d.denoised.as_ref().is_some_and(|x| x.noise == noise) {
            return;
        }
        let fresh = d.denoised.is_none();
        if fresh {
            if d.denoise_refused {
                return;
            }
            let Some(texture) = allocate_window(&self.device, d.rect[2], d.rect[3]) else {
                d.denoise_refused = true;
                return;
            };
            let view = texture.create_view(&Default::default());
            d.denoised = Some(Denoised { texture, view, noise });
        }
        let out = d.denoised.as_mut().expect("made above");
        out.noise = noise;
        self.denoise.run(&self.device, &self.queue, &d.texture, &out.texture, noise, 1.0, &table);
        if fresh {
            self.rebind();
        }
    }

    /// Make sure the sensor area under `need` (0..1 over the working image)
    /// is demosaiced at full resolution, and return the window's rect in the
    /// same units for the display shader.
    ///
    /// The current window is kept while it covers `need` and is not more than
    /// four times bigger than it (`reuse_window`); otherwise it is freed first
    /// and a new one is built (`detail_rect`). None — show the working image —
    /// for a non-Bayer or non-raw image, an empty area, a window that would not
    /// fit `DETAIL_MAX_PX` with room to pan, or an allocation the GPU refuses
    /// (remembered in `detail_refused`, so it is not retried every frame).
    fn ensure_detail(&mut self, need: [f32; 4]) -> Option<[f32; 4]> {
        let img = self.image.as_ref()?;
        let (bayer, uniform) = img.sensor.clone()?;
        let extent = [img.width * 2, img.height * 2];
        let needed = sensor_rect(need, extent, 0.0)?;
        let noise = [self.params.noise_luminance, self.params.noise_color];
        let method = self.demosaic_method;
        let rect = if self.detail.as_ref().is_some_and(|d| reuse_window(d.rect, needed) && d.method == method) {
            self.denoise_window(noise);
            self.detail.as_ref().expect("checked above").rect
        } else {
            if self.drop_detail() {
                // wgpu frees a dropped texture only once it has retired the
                // submissions that used it. A non-blocking poll retires the
                // finished ones, so the old window is usually gone before the
                // new one is made. Not a wait: a stall here holds up the render
                // thread's next frame (CONTRIBUTING 6b), and if the last frame
                // is still on the GPU the old window outlives it by that frame.
                let _ = self.device.poll(wgpu::PollType::Poll);
            }
            // The cap counts the window once, so it — and noise reduction
            // with it — starts at the same zoom whether noise reduction is on
            // or off. With it on the window is held twice (as demosaiced, and
            // denoised), up to ~2 × 192 MB.
            let rect = detail_rect(need, extent, DETAIL_MAX_PX)?;
            if self.detail_refused.is_some_and(|px| area(rect) >= px) {
                return None;
            }
            let Some(texture) = self.demosaic_window(&bayer, uniform, rect, method) else {
                self.detail_refused = Some(area(rect));
                return None;
            };
            self.fills_into_window(&texture, rect, None);
            let view = texture.create_view(&Default::default());
            let deep = if self.deep.is_some() { DeepWindow::Waiting } else { DeepWindow::Off };
            self.detail = Some(Detail { texture, view, denoised: None, denoise_refused: false, rect, method, deep, mixed: None });
            self.denoise_window(noise);
            self.rebind();
            rect
        };
        let [ew, eh] = extent.map(|e| e as f32);
        Some([rect[0] as f32 / ew, rect[1] as f32 / eh, rect[2] as f32 / ew, rect[3] as f32 / eh])
    }

    /// Drop the full-resolution window, if any, and rebind the working image
    /// alone. True if there was one. Called once nothing on screen is enlarged
    /// past the working image, and before a new window is built.
    fn drop_detail(&mut self) -> bool {
        if self.detail.take().is_none() {
            return false;
        }
        self.rebind();
        true
    }

    /// Demosaic `rect` (photosites: origin + size) of the Bayer plane at full
    /// resolution into a new texture. Submitted, not waited on: the queue runs
    /// it before the render pass that samples it. None if the GPU cannot
    /// allocate the texture; the caller shows the working image instead,
    /// rather than wgpu's default of panicking on an uncaptured error.
    fn demosaic_window(&self, bayer: &wgpu::Texture, uniform: DemosaicUniform, rect: [u32; 4], method: DemosaicMethod) -> Option<wgpu::Texture> {
        self.demosaic_window_as(bayer, uniform, rect, method, false)
    }

    /// [`Self::demosaic_window`], or with `camera` the normalised camera RGB instead of the developed pixels (see `finish` in demosaic.wgsl).
    fn demosaic_window_as(&self, bayer: &wgpu::Texture, uniform: DemosaicUniform, rect: [u32; 4], method: DemosaicMethod, camera: bool) -> Option<wgpu::Texture> {
        let texture = allocate_window(&self.device, rect[2], rect[3])?;
        let mut u = DemosaicUniform { window: rect, ..uniform };
        u.curve[3] = camera as u32;
        self.queue.write_buffer(&self.demosaic.params_buf, 0, bytemuck::bytes_of(&u));
        let bayer_view = bayer.create_view(&Default::default());
        let out_view = texture.create_view(&Default::default());
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("demosaic-full-bind"),
            layout: &self.demosaic.bind_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&bayer_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&out_view) },
                wgpu::BindGroupEntry { binding: 2, resource: self.demosaic.params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.demosaic.look_buf.as_entire_binding() },
            ],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("demosaic-full") });
        let float_raw = u.black_range[2] > 0.5;
        let min_side = 2 * RCD_FOOTPRINT + 1;
        if method == DemosaicMethod::Rcd && !float_raw && rect[2] >= min_side && rect[3] >= min_side {
            encode_rcd(&self.device, &self.queue, &self.demosaic, &mut encoder, &bind, &u, rect, RCD_BAND_PX);
        } else {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("demosaic-full"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.demosaic.full_pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(rect[2].div_ceil(16), rect[3].div_ceil(16), 1);
        }
        self.queue.submit([encoder.finish()]);
        Some(texture)
    }

    /// #933 S4a: demosaic `rect` (photosites of the 2w x 2h frame: x, y, w, h) with the SAME shader and method Develop's 100% window uses, but stopping
    /// before the colour chain: the NORMALISED CAMERA RGB (black-subtracted, white = 1, no white balance, no profile), linear f32, `w * h * 3`. That is
    /// the deep-denoise model's input (the wrapper applies the as-shot white balance and the sRGB curve itself). [`Self::develop_strip`] turns
    /// the answer back into what the window holds. The texture is freed at once. BLOCKS the calling thread until the GPU is done: never the render
    /// thread; the task takes its GPU permit around this call. None for an empty/outside rect, no raw loaded, or no memory for the strip.
    pub fn demosaic_strip(&self, rect: [u32; 4]) -> Option<Vec<f32>> {
        let img = self.image.as_ref()?;
        let (bayer, uniform) = img.sensor.clone()?;
        let extent = [img.width * 2, img.height * 2];
        if rect[2] == 0 || rect[3] == 0 || rect[0] + rect[2] > extent[0] || rect[1] + rect[3] > extent[1] {
            return None;
        }
        let texture = self.demosaic_window_as(&bayer, uniform, rect, self.demosaic_method, true)?;
        self.read_texels_f32(&texture)
    }

    /// #933 S4a2: camera RGB texels (`w * h * 3` linear f32, what [`Self::demosaic_strip`] gives, denoised or not) developed exactly as the 100%
    /// window's own demosaic develops them (white balance, highlight reconstruction, profile, look), read back as linear sRGB f32 `w * h * 3`:
    /// the space the cache holds and the window and the working image are drawn from. Blocks like `demosaic_strip`. None if no raw is loaded
    /// (its colour profile is the one used) or the GPU has no memory for it.
    pub fn develop_strip(&self, camera: &[f32], w: u32, h: u32) -> Option<Vec<f32>> {
        let img = self.image.as_ref()?;
        let (_, uniform) = img.sensor.clone()?;
        if w == 0 || h == 0 || camera.len() != w as usize * h as usize * 3 {
            return None;
        }
        let mut bits = Vec::with_capacity(w as usize * h as usize * 4);
        for p in camera.chunks_exact(3) {
            bits.extend([half::f16::from_f32(p[0]).to_bits(), half::f16::from_f32(p[1]).to_bits(), half::f16::from_f32(p[2]).to_bits(), 0]);
        }
        let input = self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("deep-strip-camera"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &input, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            bytemuck::cast_slice(&bits),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        let output = allocate_window(&self.device, w, h)?;
        let mut u = DemosaicUniform { window: [0, 0, w, h], ..uniform };
        u.curve[3] = 0;
        self.queue.write_buffer(&self.demosaic.params_buf, 0, bytemuck::bytes_of(&u));
        let (in_view, out_view) = (input.create_view(&Default::default()), output.create_view(&Default::default()));
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("deep-develop-bind"),
            layout: &self.demosaic.bind_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&in_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&out_view) },
                wgpu::BindGroupEntry { binding: 2, resource: self.demosaic.params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.demosaic.look_buf.as_entire_binding() },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("deep-develop") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("deep-develop"), timestamp_writes: None });
            pass.set_pipeline(&self.demosaic.develop_pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
        }
        self.queue.submit([encoder.finish()]);
        self.read_texels_f32(&output)
    }

    /// The as-shot white-balance multipliers (red, green = 1, blue) of the open raw, the file's own, never the user's; None when no raw is open.
    pub fn as_shot_wb(&self) -> Option<[f32; 3]> {
        let (_, u) = self.image.as_ref()?.sensor.clone()?;
        let g = u.wb[1];
        (g.is_finite() && g > 0.0).then(|| [u.wb[0] / g, 1.0, u.wb[2] / g])
    }

    /// Read an Rgba16Float texture back as RGB f32 (`w * h * 3`), waiting for the GPU. None if the map fails.
    fn read_texels_f32(&self, texture: &wgpu::Texture) -> Option<Vec<f32>> {
        let (w, h) = (texture.width(), texture.height());
        let padded = (w * 8).next_multiple_of(256);
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("deep-strip-readback"),
            size: padded as u64 * h as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("deep-strip-readback") });
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let slice = buffer.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |r| {
            let _ = tx.send(r);
        });
        if self.device.poll(wgpu::PollType::Wait).is_err() || !matches!(rx.recv(), Ok(Ok(()))) {
            return None;
        }
        let data = slice.get_mapped_range();
        let mut out = Vec::with_capacity(w as usize * h as usize * 3);
        for y in 0..h as usize {
            let line = &data[y * padded as usize..y * padded as usize + w as usize * 8];
            let texels: &[half::f16] = bytemuck::cast_slice(line);
            for p in texels.chunks_exact(4) {
                out.extend([p[0].to_f32(), p[1].to_f32(), p[2].to_f32()]);
            }
        }
        drop(data);
        buffer.unmap();
        Some(out)
    }

    /// Decode a raw file, upload the Bayer plane, and demosaic it on the GPU
    /// into the working image texture. Returns per-stage timings.
    /// Load with the default profile: the camera's Adobe Standard (with the default
    /// look) when it is installed, else the camera's own measured matrix.
    pub fn load_image(&mut self, path: &Path) -> Result<LoadStats> {
        self.load_image_with(path, None)
    }

    /// Decode a raw to a `DecodedRaw` — the CPU half of a load (rawler decode +
    /// orientation + colour-profile resolution), ~800 ms and no GPU. Takes no
    /// `&self`, so a worker can decode a frame *ahead* of the open and hand the
    /// result to `load_decoded`.
    ///
    /// `mapped` picks how the file is read. True: rawler maps the file and reads
    /// it as it decodes, which nothing can interrupt. False: the file is read
    /// here in 10 MiB chunks (a CR3 only where the decode touches it, see
    /// [`rawread`]) and `cancel` is looked at between the chunks. Either way
    /// `cancel` is looked at between the stages, and a CR3's decompress looks at
    /// it once per decoded line (rawler's `CancellationToken`), so a
    /// decode whose flag is set returns `Err(Cancelled)` within a line of it.
    pub fn decode_raw(path: &Path, profile: Option<&str>, cancel: &CancelFlag, mapped: bool) -> Result<DecodedRaw> {
        let (raw, orientation, decode_ms) = Self::read_raw(path, cancel, mapped)?;
        Self::finish_raw(raw, orientation, profile, decode_ms, cancel)
    }

    /// [`Viewport::decode_raw`] for a file that may not be a mosaic: a Lightroom HDR DNG (three float samples a pixel,
    /// scene-linear, #545) comes back as a [`DecodedImage`] of linear light, which the open shows as a finished image; any
    /// other raw as [`Decoded::Raw`], exactly as `decode_raw` makes it. `max_side` is the GPU's texture limit
    /// ([`Viewport::max_texture_side`]): a wider linear picture is shrunk to it.
    pub fn decode_photo(
        path: &Path,
        profile: Option<&str>,
        cancel: &CancelFlag,
        mapped: bool,
        max_side: u32,
    ) -> Result<Decoded> {
        let (raw, orientation, decode_ms) = Self::read_raw(path, cancel, mapped)?;
        if is_linear_rgb(&raw) {
            let t = Instant::now();
            let image = linear_image(raw, orientation, max_side, cancel)?;
            return Ok(Decoded::Image(std::sync::Arc::new(DecodedImage {
                decode_ms: decode_ms + t.elapsed().as_secs_f32() * 1000.0,
                ..image
            })));
        }
        Self::finish_raw(raw, orientation, profile, decode_ms, cancel).map(|d| Decoded::Raw(std::sync::Arc::new(d)))
    }

    /// rawler's read of the file: the image, its EXIF orientation and the milliseconds it took.
    fn read_raw(path: &Path, cancel: &CancelFlag, mapped: bool) -> Result<(rawler::RawImage, u32, f32)> {
        let t = Instant::now();
        // Corrupt/zeroed-header files make rawler read bogus dimensions and attempt
        // a multi-GB allocation that ABORTS the process (uncatchable) — refuse any
        // file that isn't a recognizable raw container up front (#127 poison file: a
        // zeroed-header .CR2 tried a 48 GiB alloc). The check is ingest's, one for all.
        if !storylight_ingest::looks_like_raw(path) {
            anyhow::bail!("unrecognizable or corrupt raw header: {}", path.display());
        }
        // The RawImage's own `orientation` is Normal for CR3 (and others); the
        // real EXIF orientation lives in the decoder's metadata, so read it the
        // same way the import grid does. Falls back to 1 (no rotation).
        let (raw, orientation) = if mapped {
            let source = rawler::rawsource::RawSource::new(path)
                .with_context(|| format!("failed to open {}", path.display()))?;
            let (raw, exif) = rawread::decode_source(&source, cancel)
                .with_context(|| format!("failed to decode {}", path.display()))?;
            (raw, exif.orientation.map_or(1, |o| o as u32))
        } else {
            let (raw, exif) = rawread::decode_chunked(path, cancel)?;
            (raw, exif.orientation.map_or(1, |o| o as u32))
        };
        let decode_ms = t.elapsed().as_secs_f32() * 1000.0;
        Ok((raw, orientation, decode_ms))
    }

    /// The half of [`Viewport::decode_raw`] after rawler: the crop to the visible
    /// frame, the colour profile and the packing of the plane.
    fn finish_raw(
        mut raw: rawler::RawImage,
        orientation: u32,
        profile: Option<&str>,
        decode_ms: f32,
        cancel: &CancelFlag,
    ) -> Result<DecodedRaw> {
        use rawler::RawImageData;
        cancel.check()?;

        // The compute pass reads a single-component Bayer mosaic; a linear-DNG
        // style RGB raw (cpp > 1) would demosaic to garbage, and so would a sensor
        // whose pattern is not a plain 2x2 Bayer one.
        check_supported_sensor(raw.cpp, &raw.camera.cfa, &format!("{} {}", raw.clean_make, raw.clean_model))?;

        // The picture, not the whole sensor: its masked optical-black border (about
        // 160 columns and 122 rows on an R5) is cropped away before anything reads
        // the plane (#219).
        crop_to_visible_frame(&mut raw);
        let full_w = raw.width as u32;
        let full_h = raw.height as u32;
        let w = full_w / 2;
        let h = full_h / 2;

        // The default profile is Adobe Standard when it is installed for this
        // camera: it is Lightroom's own default and what JW's sidecars name.
        // Otherwise, and whenever "Camera" is asked for by name, the camera's
        // own measured matrix.
        let t_profile = Instant::now();
        let model = format!("{} {}", raw.clean_make, raw.clean_model);
        let (camera_by_name, wanted) = profile_request(profile);
        // Only a named DCP waits for the index. The default takes whatever the
        // index has *now*, and before the startup scan finishes it reads the
        // camera's Adobe Standard directly (one file), so no open waits for the
        // scan (see `dcp::for_camera_if_ready`). The picker learns the rest
        // later via `profiles_pending`. Adobe Standard asked for by name is the
        // default (`profile_request`), so a photo whose stored edit says so does
        // not wait either (#346).
        let (available, profiles_pending) = if wanted.is_some() {
            (dcp::for_camera(&model), false)
        } else {
            match dcp::for_camera_if_ready(&model) {
                Some(a) => (a, false),
                None => (Default::default(), true),
            }
        };
        let name = wanted.or((!camera_by_name).then_some(color::DEFAULT_PROFILE));
        let path_for = |n: &str| {
            available.get(n).cloned().or_else(|| {
                (profiles_pending && n == color::DEFAULT_PROFILE).then(|| dcp::adobe_standard_direct(&model)).flatten()
            })
        };
        // Blended between the DCP's tungsten and daylight calibrations for the
        // shot's light, as the DNG spec does.
        let daylight = color::daylight_weight(&raw);
        let shot_k = auto::shot_kelvin(daylight);
        let wb_lights = wb::lights_of(&raw);
        let chosen = name.and_then(|n| {
            let d = dcp::read(&path_for(n)?).ok()?;
            color::ColorProfile::from_dcp_for_light(&d, daylight)
        });
        // The camera's matrix only because the profile couldn't be found yet:
        // the next open, once the index is ready, may well differ, so this
        // decode is not one to keep (`DecodedRaw::is_provisional`).
        let provisional = chosen.is_none() && name.is_some() && profiles_pending;
        let prof = chosen.unwrap_or_else(|| color::camera_neutral(&raw));
        // The look's tone: Lightroom's default (base_tone.rs) unless the
        // profile carries a tone curve of its own, which the demosaic already
        // applies. Camera Standard and the other camera-matching profiles do;
        // Adobe Standard and the camera's matrix don't.
        let base_look = gets_base_look(&prof);
        let profile_names = profile_names(available);
        let profile_ms = t_profile.elapsed().as_secs_f32() * 1000.0;
        let (look_data, _) = pack_look(&prof);
        let uniform = demosaic_uniform(&raw, w, h, &prof);
        let bayer_2x2 = is_bayer_2x2(&raw.camera.cfa);
        let white = rawread::clip_points(&raw); // the clip counts of Develop's decode use the real top, as the raw check does (#1000)
        let crop = raw
            .crop_area
            .or(raw.active_area)
            .map(|r| [r.p.x, r.p.y, r.d.w, r.d.h])
            .unwrap_or([0, 0, raw.width, raw.height]);
        let cfa = &raw.camera.cfa;
        let pattern = (cfa.width == 2 && cfa.height == 2 && matches!(raw.data, RawImageData::Integer(_)))
            .then(|| [[cfa.color_at(0, 0), cfa.color_at(0, 1)], [cfa.color_at(1, 0), cfa.color_at(1, 1)]]);
        // Own the Bayer plane by moving it out of `raw` (done last, after the
        // borrows above) so it costs a move, not a 93 MB clone.
        let bayer: Vec<u16> = match raw.data {
            RawImageData::Integer(d) => d,
            // A merged float DNG: half floats (11 bits of precision at any
            // brightness, up to 65504), so the mosaic stays 16 bits a site on the GPU
            // and the demosaic reads it back (`black_range.z`).
            RawImageData::Float(d) => d.iter().map(|f| half::f16::from_f32(*f).to_bits()).collect(),
        };
        Ok(DecodedRaw {
            bayer,
            full_w,
            full_h,
            w,
            h,
            uniform,
            bayer_2x2,
            look_data,
            orientation,
            profile_name: prof.name.clone(),
            profiles_available: profile_names,
            profiles_pending,
            provisional,
            base_look,
            camera_model: model,
            shot_k,
            wb_lights,
            decode_ms,
            profile_ms,
            white,
            crop,
            pattern,
        })
    }

    /// The most a non-raw file may decode to (its pixels, as the decoder will
    /// hold them); a bigger one is refused before it is decoded.
    const MAX_DECODE_BYTES: u64 = 1 << 30;

    /// The decoder for the file at `path`, its codecs held to an allocation
    /// limit of half as much again as `max_decode_bytes`: the pixels, and room
    /// beside them for what a codec holds while it decodes (a PNG's inflated
    /// profile, a TIFF's strip). The crate's default (half a gigabyte) would
    /// refuse a big panorama before `decode_rgb_image`'s own check could say
    /// why. No limit at all would let a poisoned file allocate until the
    /// process aborts, which `catch_unwind` cannot catch. The codec is the
    /// extension's, as with `image::open`; the content is not sniffed.
    fn open_decoder(path: &Path, max_decode_bytes: u64) -> image::ImageResult<impl image::ImageDecoder> {
        let mut reader = image::ImageReader::open(path)?;
        let mut limits = image::Limits::default();
        limits.max_alloc = Some(max_decode_bytes + max_decode_bytes / 2);
        reader.limits(limits);
        reader.into_decoder()
    }

    /// Decode a non-raw image (JPEG/PNG/TIFF — phone photos, exports) to a
    /// `DecodedImage` — the CPU half of a load, no GPU. Takes no `&self`, so a
    /// background thread can decode it (on open, or ahead of the user opening
    /// it) and hand the result to `load_decoded_image`.
    ///
    /// `orientation` is the file's EXIF orientation, read by the caller
    /// (`ingest::orientation_of`; this crate has no EXIF reader, and rawler
    /// reads none from a JPEG). It is only recorded: `image` does not turn
    /// the pixels and neither does this, since the shader turns the picture.
    ///
    /// The pixels keep their depth: a file of 16 bits a channel (or a float
    /// one, clamped to 0..1) is `Samples::Rgba16`, anything else `Rgba8`.
    /// Colours are taken as sRGB; embedded profiles are ignored. A file whose
    /// longer side is over `max_side` (the GPU's texture limit,
    /// [`Viewport::max_texture_side`]) is shrunk to it, keeping its shape, and
    /// `full_w`/`full_h` still say its own size. A file that would decode to
    /// over a gigabyte is refused before it is decoded.
    ///
    /// `cancel` is looked at once, after the file's header is read and before
    /// the decode; a flag that is set by then returns `Err(Cancelled)`. The
    /// decode itself is one call into the `image` crate, which nothing can
    /// interrupt.
    pub fn decode_rgb_image(path: &Path, orientation: u32, max_side: u32, cancel: &CancelFlag) -> Result<DecodedImage> {
        use image::ImageDecoder;
        let t = Instant::now();
        let failed = || format!("failed to decode image {}", path.display());
        let decoder = Self::open_decoder(path, Self::MAX_DECODE_BYTES).with_context(failed)?;
        let (full_w, full_h) = decoder.dimensions();
        if full_w == 0 || full_h == 0 {
            anyhow::bail!("image has zero dimensions: {}", path.display());
        }
        let decoded = decoder.total_bytes();
        if decoded > Self::MAX_DECODE_BYTES {
            anyhow::bail!(
                "{full_w}x{full_h} is too large to open ({} MB decoded, the limit is {} MB)",
                decoded >> 20,
                Self::MAX_DECODE_BYTES >> 20
            );
        }
        cancel.check()?;
        let mut img = image::DynamicImage::from_decoder(decoder).with_context(failed)?;
        if full_w.max(full_h) > max_side {
            // Shrunk in the file's own depth, before the copy to RGBA.
            let scale = max_side as f64 / full_w.max(full_h) as f64;
            let side = |full: u32| ((full as f64 * scale).round() as u32).clamp(1, max_side);
            img = img.resize_exact(side(full_w), side(full_h), image::imageops::FilterType::Triangle);
        }
        let (w, h) = (img.width(), img.height());
        let color = img.color();
        let samples = if color.bytes_per_pixel() / color.channel_count() > 1 {
            Samples::Rgba16(img.into_rgba16().into_raw())
        } else {
            Samples::Rgba8(img.into_rgba8().into_raw())
        };
        Ok(DecodedImage {
            samples,
            w,
            h,
            full_w,
            full_h,
            orientation,
            decode_ms: t.elapsed().as_secs_f32() * 1000.0,
        })
    }

    /// Decode a raw and load it — the ~800 ms decode then the fast GPU upload, with a
    /// named profile. `None` means the default profile (see `load_image`);
    /// `Some("Camera neutral")` is the camera's own measured matrix; a name that
    /// isn't installed falls back to the default rather than failing the open, since
    /// a missing profile should not stop someone looking at their photo.
    ///
    /// Also reports which profiles this camera has, so the UI can offer them
    /// without a second decode.
    pub fn load_image_with(&mut self, path: &Path, profile: Option<&str>) -> Result<LoadStats> {
        let d = Self::decode_raw(path, profile, &CancelFlag::default(), true)?;
        self.load_decoded(&d)
    }

    /// GPU half of a load: upload the already-decoded Bayer plane and demosaic
    /// it into the working image. Fast (~60 ms) — with the wanted list the frame
    /// the user opens has usually already been through `decode_raw`.
    /// The open raw's as-shot light in Kelvin, or None for a picture that is not a raw (Auto WB, #739).
    pub fn as_shot_kelvin(&self) -> Option<f32> {
        self.shot_kelvin
    }

    /// The open raw's as-shot and grey-world light in Kelvin (#1069), or None for a picture that is not a raw or a camera that cannot tell: what Auto's
    /// white balance blends (`auto::wb_target`).
    pub fn wb_lights(&self) -> Option<(f32, f32)> {
        self.wb_lights
    }

    pub fn load_decoded(&mut self, d: &DecodedRaw) -> Result<LoadStats> {
        let (full_w, full_h, w, h, orientation) = (d.full_w, d.full_h, d.w, d.h, d.orientation);
        self.check_fits(full_w, full_h)?;
        self.shot_kelvin = Some(d.shot_k);
        self.wb_lights = d.wb_lights;
        let decode_ms = d.decode_ms;
        let profile_ms = d.profile_ms;

        // The full-resolution Bayer plane. For a 2×2 Bayer sensor it stays on
        // the GPU with the image (~93 MB for 45 MP) so a zoomed-in view can
        // demosaic its window at full resolution without decoding the file
        // again; otherwise it is dropped once the working image is built.
        let t = Instant::now();
        let refused = |e: String| anyhow!("the GPU refused the {full_w}x{full_h} sensor plane: {e}");
        let bayer_tex = allocate_texture(
            &self.device,
            "bayer-plane",
            full_w,
            full_h,
            1,
            wgpu::TextureFormat::R16Uint,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        )
        .map_err(refused)?;
        guarded(&self.device, || {
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &bayer_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                bytemuck::cast_slice::<u16, u8>(&d.bayer),
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(full_w * 2),
                    rows_per_image: Some(full_h),
                },
                wgpu::Extent3d { width: full_w, height: full_h, depth_or_array_layers: 1 },
            )
        })
        .map_err(refused)?;
        let upload_ms = t.elapsed().as_secs_f32() * 1000.0;

        let mip_levels = mip_count_for(w, h);
        let texture = allocate_texture(
            &self.device,
            "working-image",
            w,
            h,
            mip_levels,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        )
        .map_err(|e| anyhow!("the GPU refused the {w}x{h} working image: {e}"))?;

        // Only now, with every allocation that can be refused behind us: the
        // look table and uniform are shared with the photo already open, whose
        // zoomed-in window demosaics with them.
        self.demosaic.upload_look(&self.device, &self.queue, &d.look_data);
        self.queue.write_buffer(&self.demosaic.params_buf, 0, bytemuck::bytes_of(&d.uniform));

        let t = Instant::now();
        let bayer_view = bayer_tex.create_view(&Default::default());
        // Storage-texture bindings need a single-mip view; mip 0 is the
        // demosaic's write target, the rest come from the mipgen pass below.
        let mip_store_view = |level: u32| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                base_mip_level: level,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let mip0_store_view = mip_store_view(0);
        let compute_bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("demosaic-bind"),
            layout: &self.demosaic.bind_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&bayer_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&mip0_store_view) },
                wgpu::BindGroupEntry { binding: 2, resource: self.demosaic.params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.demosaic.look_buf.as_entire_binding() },
            ],
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("demosaic") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("demosaic"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.demosaic.pipeline);
            pass.set_bind_group(0, &compute_bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
        }
        self.queue.submit([encoder.finish()]);
        self.device
            .poll(wgpu::PollType::Wait)
            .map_err(|e| anyhow!("gpu poll failed: {e:?}"))?;
        let demosaic_ms = t.elapsed().as_secs_f32() * 1000.0;

        // Build the blur pyramid: each level is a box-downsample of the one
        // before it, real neighbour-pixel averaging (not a per-pixel fake).
        // Cheap relative to the demosaic — each level is a quarter the pixels
        // of the last — so it runs unconditionally rather than depending on
        // whether Texture/Clarity/Dehaze are non-zero this frame.
        let t = Instant::now();
        build_mips(&self.device, &self.mipgen, &texture, w, h, mip_levels, &self.queue);
        self.device
            .poll(wgpu::PollType::Wait)
            .map_err(|e| anyhow!("gpu poll failed: {e:?}"))?;
        let mipgen_ms = t.elapsed().as_secs_f32() * 1000.0;
        let base = if self.edge_aware { build_base(&self.device, &self.queue, &self.base_pass, &texture, w, h) } else { None };

        // Full view spans every mip — the display shader samples any LOD
        // from it via `textureSampleLevel`.
        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let base_view = base.as_ref().map_or(&self.no_base, |b| &b.view);
        self.bind_group = Some(self.display_bind(&view, &view, &self.no_detail, base_view));
        self.smooth_key = None; // a new image: the field is built again if a mask needs it
        self.fills = None; // the fills belonged to the photo before: the new one gets its own (set_fills)
        self.deep = None; // and so did the deep-denoised frame
        self.deep_staging = None;
        self.deep_mix = None;
        self.deep_base = DeepBase::Off;
        self.deep_in_use = false;
        self.histogram_bind_group = self.histogram.as_ref().map(|hp| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("histogram-bind"),
                layout: &hp.bind_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    wgpu::BindGroupEntry { binding: 2, resource: self.params_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: hp.buckets_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(base_view) },
                    wgpu::BindGroupEntry { binding: 6, resource: self.masks_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&self.rasters_view) },
                wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&self.rasters_hi_view) },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&self.lr_view) },
                wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&self.smooth_view) },
                ],
            })
        });
        self.lens = None;
        // Two photosites a texel: the working image averages each 2 x 2 quad.
        let noise = self.measure_noise(&texture, w, h, 2.0);
        self.image = Some(ImagePlane {
            texture,
            view,
            width: w,
            height: h,
            orientation,
            sensor: d.bayer_2x2.then(|| (bayer_tex, d.uniform)),
            raw: true,
            base_look: d.base_look,
            denoised: None,
            noise,
            base,
        });
        self.detail = None;
        self.detail_refused = None;
        self.denoise_refused = false;
        // The full render is ready — retire the embedded preview and free its
        // (up to ~45 MP) texture. The next render paints the real image.
        self.show_preview = false;
        self.preview_bind_group = None;
        self.preview_dims = None;
        Ok(LoadStats {
            profile: d.profile_name.clone(),
            profiles_available: d.profiles_available.clone(),
            profiles_pending: d.profiles_pending,
            camera_model: d.camera_model.clone(),
            width: w,
            height: h,
            orientation: d.orientation,
            full_width: d.full_w,
            full_height: d.full_h,
            decode_ms,
            demosaic_ms,
            upload_ms,
            mipgen_ms,
            profile_ms,
        })
    }

    /// GPU half of a non-raw load: convert the decoded samples to linear light
    /// and write them into the working image, so it edits through the same GPU
    /// pipeline as a raw. The raw path demosaics a Bayer plane into a
    /// linear-light f16 texture; here the sRGB samples are uploaded as stored
    /// and a compute pass ([`ConvertPass`]) writes them to mip 0, and then they
    /// run through the same mip-chain + bind-group tail. Raw-only steps (white
    /// balance from the CFA, the camera colour profile) don't apply — the file
    /// is already a finished RGB image — so exposure/contrast/tone/clarity/crop
    /// act on it; WB does not.
    ///
    /// The upload and the convert are submitted from the calling thread
    /// (`upload_ms` in the stats is how long that takes; the GPU finishes behind
    /// it, and the wait for that is in `mipgen_ms`, with the mip chain's); the
    /// decode behind `d` did not. A photo too big for the GPU is refused before
    /// anything is made (`check_fits`), and a texture the GPU will not give
    /// leaves the viewport whole, with the error returned.
    pub fn load_decoded_image(&mut self, d: &DecodedImage) -> Result<LoadStats> {
        let (w, h, orientation) = (d.w, d.h, d.orientation);
        self.check_fits(w, h)?;
        self.shot_kelvin = None;
        self.wb_lights = None;
        let decode_ms = d.decode_ms;
        let t = Instant::now();
        let mip_levels = mip_count_for(w, h);
        // STORAGE for the convert (and the mipgen pass) to write; TEXTURE for
        // display sampling (COPY_SRC for the noise measure).
        let texture = allocate_texture(
            &self.device,
            "working-image",
            w,
            h,
            mip_levels,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
        )
        .map_err(|e| anyhow!("the GPU refused the {w}x{h} working image: {e}"))?;
        self.convert_into(&texture, d)?;
        let upload_ms = t.elapsed().as_secs_f32() * 1000.0;

        // Mip chain — identical to the raw path; mip 0 is the converted RGB.
        let t = Instant::now();
        build_mips(&self.device, &self.mipgen, &texture, w, h, mip_levels, &self.queue);
        self.device
            .poll(wgpu::PollType::Wait)
            .map_err(|e| anyhow!("gpu poll failed: {e:?}"))?;
        let mipgen_ms = t.elapsed().as_secs_f32() * 1000.0;
        let base = if self.edge_aware { build_base(&self.device, &self.queue, &self.base_pass, &texture, w, h) } else { None };

        let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
        let base_view = base.as_ref().map_or(&self.no_base, |b| &b.view);
        self.bind_group = Some(self.display_bind(&view, &view, &self.no_detail, base_view));
        self.smooth_key = None; // a new image: the field is built again if a mask needs it
        self.fills = None; // the fills belonged to the photo before: the new one gets its own (set_fills)
        self.deep = None; // and so did the deep-denoised frame
        self.deep_staging = None;
        self.deep_mix = None;
        self.deep_base = DeepBase::Off;
        self.deep_in_use = false;
        self.histogram_bind_group = self.histogram.as_ref().map(|hp| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("histogram-bind"),
                layout: &hp.bind_layout,
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&view) },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&self.sampler) },
                    wgpu::BindGroupEntry { binding: 2, resource: self.params_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 3, resource: hp.buckets_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(base_view) },
                    wgpu::BindGroupEntry { binding: 6, resource: self.masks_buf.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&self.rasters_view) },
                wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&self.rasters_hi_view) },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&self.lr_view) },
                wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&self.smooth_view) },
                ],
            })
        });
        self.lens = None;
        let noise = self.measure_noise(&texture, w, h, 1.0);
        self.image = Some(ImagePlane {
            texture,
            view,
            width: w,
            height: h,
            orientation,
            sensor: None,
            raw: false,
            base_look: false,
            denoised: None,
            noise,
            base,
        });
        self.detail = None;
        self.detail_refused = None;
        self.denoise_refused = false;
        self.show_preview = false;
        self.preview_bind_group = None;
        self.preview_dims = None;
        Ok(LoadStats {
            profile: "sRGB".to_string(),
            profiles_available: Vec::new(),
            profiles_pending: false,
            camera_model: String::new(),
            width: w,
            height: h,
            orientation,
            // The file's own size: the working texture is the whole image,
            // but smaller than the file if it was shrunk to fit the GPU.
            full_width: d.full_w,
            full_height: d.full_h,
            decode_ms,
            demosaic_ms: 0.0,
            upload_ms,
            mipgen_ms,
            profile_ms: 0.0,
        })
    }

    /// Write `d`'s pixels into `texture`'s mip 0 as linear light. Submitted, not
    /// waited on: the queue runs it before whatever is submitted next. The
    /// pixels go up as stored, as integers, a band of rows at a time through one
    /// small storage buffer, and the convert pass writes each band into place
    /// before the next goes up, so neither a copy of the image in another format
    /// nor a staging copy of all of it is ever held. A buffer and not a texture:
    /// see convert.wgsl (#1158).
    fn convert_into(&self, texture: &wgpu::Texture, d: &DecodedImage) -> Result<()> {
        let (w, h) = (d.w, d.h);
        let (top, pixel, bytes) = source_codes(d)?;
        let row_bytes = (w * pixel) as usize;
        let rows = band_rows(row_bytes, h);
        let refused = |e: String| anyhow!("the GPU refused the {w}x{h} image: {e}");
        let band = upload_buffer(&self.device, "convert-source-band", rows as u64 * row_bytes as u64).map_err(refused)?;
        let dst_view = mip0_view(texture);
        guarded(&self.device, || {
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("convert-bind"),
                layout: &self.convert.pipeline.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: band.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&dst_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: self.convert.band_buf.as_entire_binding() },
                ],
            });
            // Queue writes and submits happen in the order made: each band's
            // pixels and row numbers are in place before its pass, and the
            // next band's after it.
            for first in (0..h).step_by(rows as usize) {
                let n = rows.min(h - first);
                self.queue.write_buffer(&band, 0, &bytes[first as usize * row_bytes..(first + n) as usize * row_bytes]);
                self.queue.write_buffer(&self.convert.band_buf, 0, bytemuck::bytes_of(&[first, n, top]));
                self.run_band(&self.convert.pipeline, &bind, w, n);
            }
        })
        .map_err(refused)?;
        Ok(())
    }

    /// One compute pass over a band `w` wide and `n` rows tall, in its own submit. Nothing waits for it.
    fn run_band(&self, pipeline: &wgpu::ComputePipeline, bind: &wgpu::BindGroup, w: u32, n: u32) {
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("band") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("band"), timestamp_writes: None });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), n.div_ceil(16), 1);
        }
        self.queue.submit([encoder.finish()]);
    }

    /// A texture holding the RGBA8 picture `rgba` (`w`x`h`), for the display shader to blit: put up through a storage buffer and
    /// a compute pass, because a 4-byte-a-pixel texture filled by a copy speckled on an Intel UHD 630 (#1158). Half float holds
    /// every 8-bit code closely enough that the screen gets the same 8 bits. This runs on the render thread: it records and
    /// submits, and MUST NOT wait for the GPU (no poll here; the error scopes answer at once).
    fn upload_preview(&self, rgba: &[u8], w: u32, h: u32) -> Result<wgpu::Texture, String> {
        let row_bytes = w as usize * 4;
        if w == 0 || h == 0 || rgba.len() != row_bytes * h as usize {
            return Err(format!("a {w}x{h} picture does not take {} bytes", rgba.len()));
        }
        let rows = band_rows(row_bytes, h);
        let texture = allocate_texture(
            &self.device,
            "preview-image",
            w,
            h,
            1,
            wgpu::TextureFormat::Rgba16Float,
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING,
        )?;
        let band = upload_buffer(&self.device, "preview-source-band", rows as u64 * row_bytes as u64)?;
        let dst_view = mip0_view(&texture);
        guarded(&self.device, || {
            let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("preview-upload-bind"),
                layout: &self.convert.preview.get_bind_group_layout(0),
                entries: &[
                    wgpu::BindGroupEntry { binding: 0, resource: band.as_entire_binding() },
                    wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&dst_view) },
                    wgpu::BindGroupEntry { binding: 2, resource: self.convert.band_buf.as_entire_binding() },
                ],
            });
            for first in (0..h).step_by(rows as usize) {
                let n = rows.min(h - first);
                self.queue.write_buffer(&band, 0, &rgba[first as usize * row_bytes..(first + n) as usize * row_bytes]);
                self.queue.write_buffer(&self.convert.band_buf, 0, bytemuck::bytes_of(&[first, n, 0u32]));
                self.run_band(&self.convert.preview, &bind, w, n);
            }
        })?;
        Ok(texture)
    }

    /// Wait until the GPU has finished everything submitted so far. A frame's `render()` returns once its work is
    /// submitted; this is what makes a timing include the GPU (a measurement aid: the app never waits here).
    pub fn wait_gpu(&self) -> Result<()> {
        self.device.poll(wgpu::PollType::Wait).map(|_| ()).map_err(|e| anyhow!("gpu poll failed: {e:?}"))
    }

    /// Call `done` once the card has finished everything submitted so far (#1170). It is called from whichever thread next polls the
    /// device ([`Viewport::poll_card`]); this never waits.
    pub fn on_card_done(&self, done: Box<dyn FnOnce() + Send>) {
        self.queue.on_submitted_work_done(done);
    }

    /// Run the callbacks of work the card has finished, without waiting for any that it has not.
    pub fn poll_card(&self) {
        let _ = self.device.poll(wgpu::PollType::Poll);
    }

    /// Render with current params. Returns CPU-side encode+submit time in ms
    /// (the latency the user feels between slider and screen, minus GPU time,
    /// which at this resolution is negligible).
    pub fn render(&mut self) -> Result<RenderStats> {
        let start = Instant::now();

        // While the embedded preview is up, blit it (already oriented, so
        // orientation 1); otherwise the full working image, rotated in-shader.
        let previewing = self.show_preview && self.preview_bind_group.is_some();
        let (dw, dh, orient) = if previewing {
            let (w, h) = self.preview_dims.unwrap_or((1, 1));
            (w as f32, h as f32, 1.0_f32)
        } else {
            match &self.image {
                Some(img) => {
                    // The user's quarter-turns fold into the EXIF orientation,
                    // so there is still exactly one swizzle to apply.
                    let o = compose_quarter_turns(img.orientation, self.params.rotate_quarters);
                    // A quarter turn swaps the displayed dimensions.
                    let rotated = matches!(o, 5 | 6 | 7 | 8);
                    let (dw, dh) = if rotated {
                        (img.height as f32, img.width as f32)
                    } else {
                        (img.width as f32, img.height as f32)
                    };
                    (dw, dh, o as f32)
                }
                None => (1.0, 1.0, 1.0),
            }
        };
        // Letterbox: uv span the *output frame* occupies inside the viewport.
        //
        // Normally the output frame is the crop, so a cropped photo fills the
        // viewport at its new aspect. While the crop tool is open it is the
        // whole image instead — the crop rectangle has to be visible with room
        // around it to drag, which is how every editor's crop mode behaves.
        // The embedded preview is never cropped (it is a straight blit).
        let img_aspect = dw / dh;
        let frame_aspect = if previewing || self.params.crop_overlay {
            img_aspect
        } else {
            let c = self.params.effective_crop(img_aspect);
            img_aspect * (c.w / c.h.max(1e-6))
        };

        let acquire_start = Instant::now();
        let frame = match &self.surface {
            Some(surface) => Some(match surface.get_current_texture() {
                Ok(f) => f,
                Err(_) => {
                    surface.configure(&self.device, &self.config);
                    surface.get_current_texture()?
                }
            }),
            None => None,
        };
        let acquire_ms = acquire_start.elapsed().as_secs_f32() * 1000.0;
        let mut submit_ms = 0.0_f32;
        let view = match (&frame, &self.offscreen) {
            (Some(f), _) => f.texture.create_view(&Default::default()),
            (None, Some(t)) => t.create_view(&Default::default()),
            (None, None) => anyhow::bail!("this viewport has neither a window nor a target"),
        };

        // One pass per pane. They share the one Params uniform, so each pane
        // writes it and submits before the next: a `write_buffer` is applied
        // ahead of the next `submit`, so every pane sees its own values. Three
        // panes is three tiny submits — the shader is the cost, not this.
        let (vw, vh) = (self.config.width as f32, self.config.height as f32);
        let panes = if self.panes.is_empty() { vec![Pane::FULL] } else { self.panes.clone() };
        // The output frame's width in working-image pixels, to tell how much a
        // pane enlarges the working image.
        let frame_px = if previewing || self.params.crop_overlay {
            dw
        } else {
            dw * self.params.effective_crop(img_aspect).w
        };
        let has_sensor = !previewing && self.image.as_ref().is_some_and(|i| i.sensor.is_some());
        // Noise reduction for everything shown outside a full-resolution
        // window (a no-op unless a noise slider moved or a photo opened).
        if !previewing {
            self.step_deep();
            self.ensure_denoised();
        }
        let geometry = FrameGeometry::new(&self.params, img_aspect, orient as u32, self.lens);
        // Each pane is one draw for its picture and, if labelled, one for the
        // label band under it: (viewport px, letterbox scale, uniform).
        let mut draws: Vec<([f32; 4], (f32, f32), PaneUniform)> = Vec::new();
        // Indices into `draws` of pictures shown bigger than the working
        // image, and the part of it (0..1) each one shows.
        let mut enlarged: Vec<(usize, [f32; 4])> = Vec::new();
        // The draws that carry a badge, with the percent the page sent: the word after it is settled once the window is.
        let mut badged: Vec<(usize, String)> = Vec::new();
        let mut magnified = false;
        for pane in &panes {
            let [rx, ry, rw, rh] = pane.rect;
            let (px, py) = ((rx * vw).round().max(0.0), (ry * vh).round().max(0.0));
            let pw = (rw * vw).round().min(vw - px);
            let ph = (rh * vh).round().min(vh - py);
            if pw < 1.0 || ph < 1.0 {
                continue;
            }
            let band = match &pane.label {
                Some(_) => (pane.label_px.max(1.0) * LABEL_BAND_UNITS).round().min(ph - 1.0).max(0.0),
                None => 0.0,
            };
            let ih = ph - band; // the picture's height, above the band
            // Letterbox: uv span the pane's window occupies inside the picture.
            let win = pane.window;
            let win_aspect = frame_aspect * win[2] / win[3].max(1e-6);
            let pane_aspect = pw / ih;
            let scale = if win_aspect > pane_aspect {
                (1.0, pane_aspect / win_aspect)
            } else {
                (win_aspect / pane_aspect, 1.0)
            };
            let outline = pane.outline.unwrap_or([0.0; 4]);
            // Screen pixels per working-image pixel across this pane. Past 1
            // the half-resolution image is being stretched, and the
            // full-resolution window takes over.
            let magnification = pw * scale.0 / (win[2] * frame_px).max(1e-6);
            magnified |= magnification >= 1.0;
            if has_sensor && magnification > 1.0 {
                enlarged.push((draws.len(), geometry.image_rect(win)));
            }
            let mut photo = PaneUniform { view: win, outline, ..PaneUniform::WHOLE };
            // The zoom percentage (#624): the shader draws it inside this pane's own draw, over the photo. The backing is the text and
            // one font pixel round it; the badge sits two font pixels in from the picture's bottom-right corner.
            if let (Some(text), true) = (pane.badge.as_deref().filter(|t| !t.is_empty()), pane.badge_px >= 1.0) {
                let (n, s) = (text.chars().count().min(BADGE_MAX) as f32, pane.badge_px);
                let (bw, bh) = ((n * 6.0 - 1.0) * s + 2.0 * s, 9.0 * s);
                let (bx, by) = ((px + pw - bw - 2.0 * s).max(px), (py + ih - bh - 2.0 * s).max(py));
                photo.label = [0.0, 0.0, s, 2.0];
                photo.band = [bx, by, bw, bh];
                photo.badge = encode_badge(text);
                badged.push((draws.len(), text.to_string()));
            }
            draws.push(([px, py, pw, ih], scale, photo));
            if let (Some(text), true) = (&pane.label, band >= 1.0) {
                let [a, b] = encode_label(text);
                draws.push((
                    [px, py + ih, pw, band],
                    (1.0, 1.0),
                    PaneUniform {
                        label: [a, b, pane.label_px.max(1.0), 1.0],
                        band: [px, py + ih, pw, band],
                        ..PaneUniform::WHOLE
                    },
                ));
            }
        }
        if enlarged.is_empty() {
            self.drop_detail();
        } else {
            let need = enlarged.iter().map(|(_, r)| *r).reduce(union_rect).unwrap_or([0.0; 4]);
            if let Some(rect) = self.ensure_detail(need) {
                for (i, _) in &enlarged {
                    draws[*i].2.detail = rect;
                }
            }
        }
        // The word after the percent, now that the window's state is known (a uniform update, nothing that waits). The badge's backing
        // grows with the text; the pane's own corner is where it sits.
        for (i, percent) in &badged {
            let (is_enlarged, have) = (enlarged.iter().any(|(e, _)| e == i), draws[*i].2.detail[2] > 0.0);
            let text = badge_text(percent, is_enlarged, have, self.detail_refused.is_some());
            let (draw_rect, uniform) = (draws[*i].0, &mut draws[*i].2);
            let s = uniform.label[2];
            let n = text.chars().count().min(BADGE_MAX) as f32;
            let (bw, bh) = ((n * 6.0 - 1.0) * s + 2.0 * s, 9.0 * s);
            let [px, py, pw, ph] = draw_rect;
            uniform.band = [(px + pw - bw - 2.0 * s).max(px), (py + ph - bh - 2.0 * s).max(py), bw, bh];
            uniform.badge = encode_badge(&text);
        }

        // #1170: a smaller frame while a slider is dragged on a slow card. Never for a picture shown at or past its own pixels.
        let draft = if magnified { 1.0 } else { self.draft };
        self.drew_small = draft < 1.0;
        let small = self.drew_small.then(|| self.draft_view(draft));
        if draft < 1.0 {
            for (rect, _, u) in &mut draws {
                *rect = rect.map(|v| (v * draft).floor());
                u.label[2] *= draft;
                u.band = u.band.map(|v| v * draft);
            }
        }
        let target = small.as_ref().unwrap_or(&view);
        let mut cleared = false;
        for ([px, py, pw, ph], (sx, sy), u) in &draws {
            let (px, py, pw, ph, sx, sy) = (*px, *py, (*pw).max(1.0), (*ph).max(1.0), *sx, *sy);
            self.write_params(orient, sx, sy, previewing, img_aspect, u);
            self.write_spot_guides(previewing);
            self.update_smooth();

            let mut encoder = self
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("frame") });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("display"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            // The first pass clears the whole surface (the gaps
                            // between panes included); later ones draw over it.
                            load: if !cleared {
                                wgpu::LoadOp::Clear(wgpu::Color { r: self.surround[0].into(), g: self.surround[1].into(), b: self.surround[2].into(), a: 1.0 })
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                });
                let bind = if previewing { self.preview_bind_group.as_ref() } else { self.bind_group.as_ref() };
                if let Some(bg) = bind {
                    pass.set_viewport(px, py, pw, ph, 0.0, 1.0);
                    pass.set_pipeline(&self.pipeline);
                    pass.set_bind_group(0, bg, &[]);
                    pass.draw(0..3, 0..1);
                }
            }
            let submit_start = Instant::now();
            self.queue.submit([encoder.finish()]);
            submit_ms += submit_start.elapsed().as_secs_f32() * 1000.0;
            cleared = true;
        }
        if let Some(small) = &small {
            let submit_start = Instant::now();
            self.upscale_to(small, &view);
            submit_ms += submit_start.elapsed().as_secs_f32() * 1000.0;
        }
        self.clear_spot_guides(); // queue-ordered after the draws above: nothing else (an export, a thumbnail, the 100% window) ever sees them
        let present_start = Instant::now();
        if let Some(frame) = frame {
            frame.present();
        }
        let present_ms = present_start.elapsed().as_secs_f32() * 1000.0;

        Ok(RenderStats { cpu_encode_ms: start.elapsed().as_secs_f32() * 1000.0, acquire_ms, submit_ms, present_ms })
    }

    /// The colour around the photo and between panes, linear; None = [`SURROUND`] (#1185). Drawn from the next frame.
    pub fn set_surround(&mut self, color: Option<[f32; 3]>) {
        self.surround = color.unwrap_or(SURROUND);
    }

    /// Draw the next frames at this share of the window's width and height (a quarter at least), scaled up (#1170). 1 = full size.
    pub fn set_draft(&mut self, scale: f32) {
        self.draft = scale.clamp(0.25, 1.0);
    }

    /// Whether the last frame `render` presented was a smaller one.
    pub fn drew_small(&self) -> bool {
        self.drew_small
    }

    /// The smaller target of this frame, made again only when its size or format changes.
    fn draft_view(&mut self, scale: f32) -> wgpu::TextureView {
        let mut config = self.config.clone();
        config.width = ((config.width as f32 * scale) as u32).max(1);
        config.height = ((config.height as f32 * scale) as u32).max(1);
        let fits = self.draft_target.as_ref().is_some_and(|t| t.width() == config.width && t.height() == config.height && t.format() == config.format);
        if !fits {
            self.draft_target = Some(self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("draft-target"),
                size: wgpu::Extent3d { width: config.width, height: config.height, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: config.format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }));
        }
        self.draft_target.as_ref().expect("just made").create_view(&Default::default())
    }

    /// The smaller frame stretched over the whole window.
    fn upscale_to(&mut self, small: &wgpu::TextureView, view: &wgpu::TextureView) {
        let (pipeline, sampler) = self.upscale.get_or_insert_with(|| {
            let module = self.device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("upscale"), source: wgpu::ShaderSource::Wgsl(include_str!("shaders/upscale.wgsl").into()) });
            let pipeline = self.device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("upscale"),
                layout: None,
                vertex: wgpu::VertexState { module: &module, entry_point: Some("vs"), compilation_options: Default::default(), buffers: &[] },
                fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some("fs"), compilation_options: Default::default(), targets: &[Some(self.config.format.into())] }),
                primitive: Default::default(),
                depth_stencil: None,
                multisample: Default::default(),
                multiview: None,
                cache: None,
            });
            let sampler = self.device.create_sampler(&wgpu::SamplerDescriptor { mag_filter: wgpu::FilterMode::Linear, min_filter: wgpu::FilterMode::Linear, ..Default::default() });
            (pipeline, sampler)
        });
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("upscale"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(small) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(sampler) },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("upscale") });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("upscale"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.draw(0..3, 0..1);
        }
        self.queue.submit([encoder.finish()]);
    }

    /// Set the lens correction for the open photo (#604), from the profile its
    /// lens matched ([`lens::LensCorrection::new`]); None for no correction.
    /// An open clears it, so call this after each one.
    pub fn set_lens_correction(&mut self, lens: Option<lens::LensCorrection>) {
        self.lens = lens;
    }

    /// [`Viewport::set_lens_correction`] from a matched profile, for the open
    /// photo's own shape (the texture's width over its height, as stored).
    pub fn set_lens_profile(&mut self, profile: Option<lensfun::LensProfile>) {
        self.lens = profile.zip(self.image.as_ref()).and_then(|(p, img)| {
            let aspect = img.width as f32 / (img.height as f32).max(1.0);
            lens::LensCorrection::new(&p.correction, p.lens_crop, p.camera_crop, aspect)
        });
    }

    /// The photo's noise as measured when it loaded (noise.rs): per photosite, per brightness band, before any slider. For grain that
    /// matches it (fills.rs). `None` with no photo loaded.
    pub fn noise_table(&self) -> Option<noise::NoiseTable> {
        self.image.as_ref().map(|i| i.noise)
    }

    /// The working image's size in pixels, its EXIF orientation, and how many photosites a pixel covers on a side (2 for a raw, 1 for
    /// a JPEG/TIFF/PNG): what the fills of a photo are made and drawn against.
    pub fn working_frame(&self) -> Option<(u32, u32, u32, f32)> {
        self.image.as_ref().map(|i| (i.width, i.height, i.orientation, if i.raw { 2.0 } else { 1.0 }))
    }

    /// Blend `r` (a rendered patch, in `target`'s own pixels) over `target`, whose pixels under it `saved` already holds a copy of.
    /// Recorded into `encoder`; the order of the encoder is the order of the writes.
    fn blend_fill(&self, encoder: &mut wgpu::CommandEncoder, target: &wgpu::Texture, saved: &wgpu::Texture, r: &fills::Rendered) {
        let Some(pass) = &self.fill_pass else { return };
        let Some(fill) = fill_scratch(&self.device, "fill-patch", r.w, r.h, wgpu::TextureFormat::Rgba32Float) else { return };
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &fill, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            bytemuck::cast_slice::<f32, u8>(&r.rgba),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(r.w * 16), rows_per_image: Some(r.h) },
            wgpu::Extent3d { width: r.w, height: r.h, depth_or_array_layers: 1 },
        );
        let origin = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fill-origin"),
            size: 16,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        self.queue.write_buffer(&origin, 0, bytemuck::bytes_of(&[r.x, r.y, 0u32, 0u32]));
        let out = target.create_view(&wgpu::TextureViewDescriptor { base_mip_level: 0, mip_level_count: Some(1), ..Default::default() });
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("fills-bind"),
            layout: &pass.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&saved.create_view(&Default::default())) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&fill.create_view(&Default::default())) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&out) },
                wgpu::BindGroupEntry { binding: 3, resource: origin.as_entire_binding() },
            ],
        });
        let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("fills"), timestamp_writes: None });
        cp.set_pipeline(&pass.pipeline);
        cp.set_bind_group(0, &bind, &[]);
        cp.dispatch_workgroups(r.w.div_ceil(8), r.h.div_ceil(8), 1);
    }

    /// Copy the `w` x `h` rectangle at (`x`, `y`) of `from` (mip 0) into a new scratch texture; `None` if the GPU refuses it.
    fn save_rect(&self, encoder: &mut wgpu::CommandEncoder, from: &wgpu::Texture, x: u32, y: u32, w: u32, h: u32) -> Option<wgpu::Texture> {
        let saved = fill_scratch(&self.device, "fill-saved", w, h, wgpu::TextureFormat::Rgba16Float)?;
        encoder.copy_texture_to_texture(
            wgpu::TexelCopyTextureInfo { texture: from, mip_level: 0, origin: wgpu::Origin3d { x, y, z: 0 }, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyTextureInfo { texture: &saved, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        Some(saved)
    }

    /// A part of the working image as it was developed, BEFORE any fill (#913) and before any Develop slider: `rect` is `[x, y, w, h]`
    /// of the stored frame (clipped to it), and the answer is `w * h * 3` linear floats (rgb, unclamped) through `done`. The render
    /// thread only records copies (the rectangle of mip 0, then the originals each applied fill saved put back over it, so a second
    /// spot never sees the first spot's fill) and starts the readback; a helper thread waits for the GPU and calls `done`, which is
    /// where the caller's own thread picks the answer up. `None` and `done` never called if there is no picture or the rectangle
    /// misses it.
    pub fn crop_unedited(&self, rect: [u32; 4], done: impl FnOnce(Result<(u32, u32, Vec<f32>)>) + Send + 'static) -> Option<()> {
        let img = self.image.as_ref()?;
        let (x0, y0) = (rect[0].min(img.width), rect[1].min(img.height));
        let (x1, y1) = ((rect[0] + rect[2]).min(img.width), (rect[1] + rect[3]).min(img.height));
        if x1 <= x0 || y1 <= y0 {
            return None;
        }
        let (w, h) = (x1 - x0, y1 - y0);
        let scratch = fill_scratch(&self.device, "fill-crop", w, h, wgpu::TextureFormat::Rgba16Float)?;
        let padded = (w * 8 + 255) & !255; // Rgba16Float: 8 bytes a texel
        let buffer = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("fill-crop-readback"),
            size: u64::from(padded) * u64::from(h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("fill-crop") });
        let copy = |encoder: &mut wgpu::CommandEncoder, from: &wgpu::Texture, fx: u32, fy: u32, tx: u32, ty: u32, cw: u32, ch: u32| {
            encoder.copy_texture_to_texture(
                wgpu::TexelCopyTextureInfo { texture: from, mip_level: 0, origin: wgpu::Origin3d { x: fx, y: fy, z: 0 }, aspect: wgpu::TextureAspect::All },
                wgpu::TexelCopyTextureInfo { texture: &scratch, mip_level: 0, origin: wgpu::Origin3d { x: tx, y: ty, z: 0 }, aspect: wgpu::TextureAspect::All },
                wgpu::Extent3d { width: cw, height: ch, depth_or_array_layers: 1 },
            );
        };
        copy(&mut encoder, &img.texture, x0, y0, 0, 0, w, h);
        if let Some(applied) = &self.fills {
            // the last applied saved a copy that may hold an earlier fill; the first saved the true original: put them back newest first
            for (sx, sy, saved) in applied.saved.iter().rev() {
                let (sw, sh) = (saved.width(), saved.height());
                let (ix0, iy0) = ((*sx).max(x0), (*sy).max(y0));
                let (ix1, iy1) = ((sx + sw).min(x1), (sy + sh).min(y1));
                if ix1 > ix0 && iy1 > iy0 {
                    copy(&mut encoder, saved, ix0 - sx, iy0 - sy, ix0 - x0, iy0 - y0, ix1 - ix0, iy1 - iy0);
                }
            }
        }
        encoder.copy_texture_to_buffer(
            scratch.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &buffer, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([encoder.finish()]);
        let job = CropJob { device: self.device.clone(), buffer, scratch, w, h, padded, done: Box::new(done) };
        crop_worker().send(job).ok()?;
        Some(())
    }

    /// Remove's fills (#913): write the patches of the photo's spots into the working image, before any tone or colour, replacing
    /// the ones written before (an empty list puts every pixel back as it was). `key` names the list (the app's hash of the spots
    /// and the photo): the same key again does nothing. The patches are made at the working image's resolution and drawn here at
    /// the working scale, with grain from the photo's noise table; a 100 % window gets the same patches drawn at its own scale as
    /// it is built (`ensure_detail`). Nothing is read back and nothing waits on the GPU: a few small copies and one blend per patch,
    /// then the mips and the base plane are made again, and the denoised copy and Smooth's field follow on the next frame.
    /// Returns how many patches were drawn.
    pub fn set_fills(&mut self, key: u64, patches: Vec<fills::FillPatch>) -> usize {
        if self.fills.as_ref().is_some_and(|f| f.key == key) || (self.fills.is_none() && patches.is_empty()) {
            return self.fills.as_ref().map_or(0, |f| f.saved.len());
        }
        let Some(img) = &self.image else { return 0 };
        if self.fill_pass.is_none() && !patches.is_empty() {
            self.fill_pass = Some(FillPass::new(&self.device));
        }
        let (w, h, orientation, site) = (img.width, img.height, img.orientation, if img.raw { 2.0 } else { 1.0 });
        // a denoised working image has none of the grain the table describes: the fill matches the picture, not the table
        // (#1067: with Amount under 1 a share of the noise is still there, so the grain is scaled by what is left)
        let table = if self.deep_in_use { deep_grain(img.noise.at_site(site), self.deep_mix.as_ref().map_or(1.0, |m| m.amount)) } else { img.noise.at_site(site) };
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("fills") });
        // put back what the last list covered, the last patch first (a later patch saved what an earlier one had written)
        if let Some(old) = self.fills.take() {
            for (x, y, saved) in old.saved.iter().rev() {
                let (sw, sh) = (saved.width(), saved.height());
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo { texture: saved, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
                    wgpu::TexelCopyTextureInfo { texture: &img.texture, mip_level: 0, origin: wgpu::Origin3d { x: *x, y: *y, z: 0 }, aspect: wgpu::TextureAspect::All },
                    wgpu::Extent3d { width: sw, height: sh, depth_or_array_layers: 1 },
                );
            }
        }
        let mut saved = Vec::new();
        let mut drawn = Vec::new();
        for patch in patches {
            let Some(r) = patch.render(orientation, w, h, &table) else { continue };
            let Some(before) = self.save_rect(&mut encoder, &img.texture, r.x, r.y, r.w, r.h) else { continue };
            self.blend_fill(&mut encoder, &img.texture, &before, &r);
            saved.push((r.x, r.y, before));
            drawn.push(patch);
        }
        self.queue.submit([encoder.finish()]);
        let n = saved.len();
        self.fills = Some(AppliedFills { key, patches: drawn, saved });
        // everything that reads the working image reads it again: the blur pyramid, the base plane, the denoised copy, Smooth's field
        let img = self.image.as_mut().expect("checked above");
        let levels = img.texture.mip_level_count();
        build_mips(&self.device, &self.mipgen, &img.texture, w, h, levels, &self.queue);
        if self.edge_aware {
            img.base = build_base(&self.device, &self.queue, &self.base_pass, &img.texture, w, h);
        }
        if let Some(d) = img.denoised.as_mut() {
            d.noise = [-1.0, -1.0]; // not the sliders' value: the next frame's ensure_denoised runs it again
        }
        self.smooth_key = None;
        // a window already built holds the photo as it was: drop it, and the next frame builds it again with the fills on it
        self.drop_detail();
        self.rebind();
        n
    }

    /// Give the viewport the deep-denoised frame of the open photo (or take it away with `None`): the working image and each 100% window then take
    /// their texels from it as the source has them ready, a band a frame ([`Viewport::step_deep`]). Taking it away does not put the demosaic back:
    /// the caller loads the photo again, which is the one way back (#933: switching Deep denoise off is a reload).
    pub fn set_deep_source(&mut self, source: Option<std::sync::Arc<dyn deep::DeepSource>>) {
        self.deep_base = if source.is_some() { DeepBase::Waiting } else { DeepBase::Off };
        self.deep_in_use = false; // until the new source's working image has swapped in
        self.deep_mix = None;
        if let Some(d) = self.detail.as_mut() {
            d.deep = if source.is_some() { DeepWindow::Waiting } else { DeepWindow::Off };
        }
        if source.is_none() {
            self.deep_staging = None;
        }
        self.deep = source;
    }

    /// Whether the working image and the window show the deep-denoised frame yet (false while a band upload is under way or the source is not ready).
    pub fn deep_settled(&self) -> bool {
        matches!(self.deep_base, DeepBase::Off)
            && self.detail.as_ref().map_or(true, |d| matches!(d.deep, DeepWindow::Off))
            && !self.deep_base_stale()
            && !self.deep_window_stale()
    }

    /// The Amount the sliders ask for now (0..1).
    fn deep_amount_now(&self) -> f32 {
        self.params.deep_amount.clamp(0.0, 1.0)
    }

    /// The working image holds another Amount than the one asked for (#1067).
    fn deep_base_stale(&self) -> bool {
        self.deep_mix.as_ref().is_some_and(|m| (m.amount - self.deep_amount_now()).abs() > DEEP_AMOUNT_EPS)
    }

    /// The 100 % window holds another Amount than the one asked for (#1067).
    fn deep_window_stale(&self) -> bool {
        self.deep_mix.is_some() && self.detail.as_ref().and_then(|d| d.mixed).is_some_and(|m| (m - self.deep_amount_now()).abs() > DEEP_AMOUNT_EPS)
    }

    /// Whether a frame is wanted though nothing was asked for: a band upload under way, or Amount waiting to hold still before the window is made
    /// again (#1067). Never true for a source that has not answered (that is the source's own wake), so a waiting photo does not spin the thread.
    pub fn deep_wants_frame(&self) -> bool {
        self.deep.is_some()
            && (matches!(self.deep_base, DeepBase::Uploading(..) | DeepBase::UploadingMix(..))
                || self.detail.as_ref().is_some_and(|d| matches!(d.deep, DeepWindow::Uploading(..)))
                || self.deep_base_stale()
                // a window whose texels the source has not given yet is the source's to wake (it would spin this thread)
                || (self.deep_window_stale() && !self.detail.as_ref().is_some_and(|d| matches!(d.deep, DeepWindow::Waiting))))
    }

    /// Finish the deep-denoised uploads at once, a band after a band, for a caller that is not a frame loop (an export, which draws a tile only when
    /// the texture it samples is the denoised one). Runs on the calling thread: never the render thread's frame (CONTRIBUTING 6b); a source that
    /// does not answer is an Err after the bands it would take, not a wait. Nothing to do without a source.
    pub fn settle_deep(&mut self) -> Result<()> {
        self.deep_force = true; // an export does not wait for Amount to hold still: it takes the one asked for now
        let r = self.settle_deep_inner();
        self.deep_force = false;
        r
    }

    fn settle_deep_inner(&mut self) -> Result<()> {
        if self.deep.is_none() {
            return Ok(());
        }
        let bands = |h: u32| h.div_ceil(deep::BAND_ROWS) as usize;
        let cap = 2 * (self.image.as_ref().map_or(0, |i| bands(i.height)) + self.detail.as_ref().map_or(0, |d| bands(d.rect[3]))) + 16;
        for _ in 0..cap {
            if self.deep_settled() {
                return Ok(());
            }
            self.step_deep();
            self.gpu_ok()?;
            let _ = self.device.poll(wgpu::PollType::Poll); // retire what is finished, so the submissions do not pile up
        }
        anyhow::ensure!(self.deep_settled(), "the denoised picture did not come in: its source did not answer");
        Ok(())
    }

    /// Whether the working image is now the deep-denoised one (false when the source was taken away, was not this photo's size, or has not come in).
    pub fn deep_base_applied(&self) -> bool {
        self.deep_in_use
    }

    /// One frame's share of the deep-denoised uploads: at most one band into each texture being filled, and the swap of a texture whose last
    /// band is in. Never waits, never reads a file.
    fn step_deep(&mut self) {
        let Some(src) = self.deep.clone() else { return };
        // #1067: Amount moved: the working image mixes again at once (one pass a frame); the window waits until Amount holds still
        let target = self.deep_amount_now();
        if (target - self.deep_target).abs() > DEEP_AMOUNT_EPS {
            self.deep_target = target;
            self.deep_target_at = Instant::now();
        }
        if matches!(self.deep_base, DeepBase::Off) && self.deep_base_stale() {
            self.apply_deep_mix();
        }
        // the 100% window first: its swap puts the deep texels BEFORE the fills (they draw over the denoised picture, not under it)
        let rect = self.detail.as_ref().map(|d| d.rect);
        if let (Some(rect), Some(state)) = (rect, self.detail.as_mut().map(|d| std::mem::replace(&mut d.deep, DeepWindow::Off))) {
            let next = match state {
                DeepWindow::Waiting => match src.window(rect) {
                    Some(data) => {
                        // #1067: under Amount 1 the window is mixed with the plain demosaic's camera RGB, made again from the sensor
                        let amount = self.deep_amount_now();
                        let plain = if self.deep_mix.is_some() && amount < 1.0 - DEEP_AMOUNT_EPS { self.plain_camera_window(rect) } else { None };
                        match allocate_window(&self.device, rect[2], rect[3]).and_then(|t| deep::BandUpload::new(t, data, rect[2], rect[3])) {
                            Some(up) => DeepWindow::Uploading(up, plain, amount),
                            None => {
                                // the GPU refused the second texture: the window stays as it is, and is not asked for again (no wake)
                                self.detail.as_mut().map(|d| d.mixed = None);
                                DeepWindow::Off
                            }
                        }
                    }
                    None => DeepWindow::Waiting,
                },
                DeepWindow::Uploading(mut up, plain, amount) => {
                    let (tex, w) = (up.texture.clone(), up.width());
                    let last = match &plain {
                        Some(plain) => up.step_with(|y0, rows, texels| self.mix_band(&tex, plain, w, y0, rows, texels, amount)),
                        None => up.step_with(|y0, rows, texels| self.develop_band(&tex, w, y0, rows, texels)),
                    };
                    if last {
                        self.swap_deep_window(up.texture, rect, amount);
                        if let Some(d) = self.detail.as_mut() {
                            d.mixed = Some(amount);
                        }
                        DeepWindow::Off
                    } else {
                        DeepWindow::Uploading(up, plain, amount)
                    }
                }
                // Amount moved since the window was made, and has held still (or an export asks): make it again, from the sensor and the source
                DeepWindow::Off if self.deep_window_stale() && (self.deep_force || self.deep_target_at.elapsed() >= DEEP_STILL) => DeepWindow::Waiting,
                DeepWindow::Off => DeepWindow::Off,
            };
            if let Some(d) = self.detail.as_mut() {
                if d.rect == rect {
                    d.deep = next;
                }
            }
        }
        let state = std::mem::replace(&mut self.deep_base, DeepBase::Off);
        self.deep_base = match state {
            DeepBase::Waiting => match (src.base(), self.image.as_ref()) {
                (Some((w, h, data)), Some(img)) if w == img.width && h == img.height => {
                    if let Some(plain) = self.plain_camera_base(w, h) {
                        // a raw (#1067): the source's camera RGB is kept as it comes, next to the plain demosaic's, and Amount mixes them
                        let clean = allocate_clean(&self.device, w, h);
                        match clean.and_then(|t| deep::BandUpload::new(t, data, w, h)) {
                            Some(up) => DeepBase::UploadingMix(up, plain),
                            None => DeepBase::Off,
                        }
                    } else {
                        let up = allocate_image(&self.device, w, h, img.texture.mip_level_count()).and_then(|t| deep::BandUpload::new(t, data, w, h));
                        up.map_or(DeepBase::Off, DeepBase::Uploading)
                    }
                }
                (Some(_), _) => DeepBase::Off, // not this photo's size: ignore it
                (None, _) => DeepBase::Waiting,
            },
            DeepBase::Uploading(mut up) => {
                let (tex, w) = (up.texture.clone(), up.width());
                    let last = up.step_with(|y0, rows, texels| self.develop_band(&tex, w, y0, rows, texels));
                if last {
                    self.swap_deep_base(up.texture);
                    DeepBase::Off
                } else {
                    DeepBase::Uploading(up)
                }
            }
            DeepBase::UploadingMix(mut up, plain) => {
                let (tex, w) = (up.texture.clone(), up.width());
                let last = up.step_with(|y0, rows, texels| self.write_clean_band(&tex, w, y0, rows, texels));
                if last {
                    self.deep_mix = Some(DeepMix { plain, clean: up.texture, amount: -1.0 });
                    self.apply_deep_mix();
                    DeepBase::Off
                } else {
                    DeepBase::UploadingMix(up, plain)
                }
            }
            DeepBase::Off => DeepBase::Off,
        };
    }

    /// Develop one band of camera-RGB texels (half-float bits, RGBA, `rows * w * 4` values) into rows `y0..y0 + rows` of `dst` with the open photo's
    /// own colour chain, as `develop_cs` does for a strip: one write of the band into a staging texture, one compute pass, one submit. Bounded: the
    /// band is at most [`deep::BAND_ROWS`] rows; nothing waits.
    fn develop_band(&mut self, dst: &wgpu::Texture, w: u32, y0: u32, rows: u32, texels: &[u16]) {
        let Some((_, uniform)) = self.image.as_ref().and_then(|i| i.sensor.clone()) else {
            // not a raw (a picture already in linear light): the band's colours are the picture's, copied as they are
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo { texture: dst, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: y0, z: 0 }, aspect: wgpu::TextureAspect::All },
                bytemuck::cast_slice(texels),
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(rows) },
                wgpu::Extent3d { width: w, height: rows, depth_or_array_layers: 1 },
            );
            return;
        };
        let staging = self.stage_band(w, rows, texels);
        let mut u = DemosaicUniform { window: [0, y0, w, rows], ..uniform };
        u.curve[3] = 0;
        self.queue.write_buffer(&self.demosaic.params_buf, 0, bytemuck::bytes_of(&u));
        let (in_view, out_view) = (staging.create_view(&Default::default()), dst.create_view(&wgpu::TextureViewDescriptor { mip_level_count: Some(1), ..Default::default() }));
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("deep-band-bind"),
            layout: &self.demosaic.bind_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&in_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&out_view) },
                wgpu::BindGroupEntry { binding: 2, resource: self.demosaic.params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.demosaic.look_buf.as_entire_binding() },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("deep-band-develop") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("deep-band-develop"), timestamp_writes: None });
            pass.set_pipeline(&self.demosaic.develop_pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), rows.div_ceil(16), 1);
        }
        self.queue.submit([encoder.finish()]);
    }

    /// The window's second texture is complete: the fills go onto it, it replaces the demosaiced one on screen, and the noise pass runs over it again.
    fn swap_deep_window(&mut self, texture: wgpu::Texture, rect: [u32; 4], amount: f32) {
        self.fills_into_window(&texture, rect, Some(amount));
        let Some(d) = self.detail.as_mut() else { return };
        d.view = texture.create_view(&Default::default());
        d.texture = texture;
        if let Some(n) = d.denoised.as_mut() {
            n.noise = [-1.0, -1.0]; // not the sliders' value: the next frame's denoise_window runs the pass over the new texels
        }
        self.rebind();
    }

    /// The working image's second texture is complete (mip 0 written): its pyramid is built, it replaces the demosaic, and everything made from the old
    /// one is made again. The fills' saved originals are the OLD texels: they are drawn again over the new ones, so taking a fill back gives the
    /// denoised picture.
    fn swap_deep_base(&mut self, texture: wgpu::Texture) {
        let Some(img) = self.image.as_mut() else { return };
        let (w, h) = (img.width, img.height);
        let levels = texture.mip_level_count();
        build_mips(&self.device, &self.mipgen, &texture, w, h, levels, &self.queue);
        img.view = texture.create_view(&Default::default());
        img.texture = texture;
        self.working_image_changed();
    }

    /// Everything made from the working image's texture is made again after its texels changed (a swap, or Amount mixing again in place): the base
    /// plane, the denoised copy (on the next frame), Smooth's field and the fills, which are drawn again onto the new texels. The mips are the caller's.
    fn working_image_changed(&mut self) {
        let Some(img) = self.image.as_mut() else { return };
        let (w, h) = (img.width, img.height);
        if self.edge_aware {
            img.base = build_base(&self.device, &self.queue, &self.base_pass, &img.texture, w, h);
        }
        if let Some(d) = img.denoised.as_mut() {
            d.noise = [-1.0, -1.0];
        }
        self.deep_in_use = true; // the fills below are drawn again over the denoised picture, without the table's grain
        self.smooth_key = None;
        let redo = self.fills.take().map(|f| (f.key, f.patches));
        if let Some((key, patches)) = redo {
            // set_fills puts back the saved originals of the list it replaces; there is none now, so they are not drawn onto the new texture
            self.set_fills(key, patches);
        }
        self.rebind();
    }

    /// The plain demosaic's camera RGB at the working image's size (`w` x `h`), for a raw: the same half-resolution demosaic the photo was opened with,
    /// asked for the camera RGB (`curve.w == 1`) instead of the developed pixels. None for a non-raw or a refused allocation.
    fn plain_camera_base(&self, w: u32, h: u32) -> Option<wgpu::Texture> {
        let (bayer, uniform) = self.image.as_ref()?.sensor.clone()?;
        let texture = allocate_image(&self.device, w, h, 1)?;
        let mut u = uniform;
        u.curve[3] = 1;
        self.queue.write_buffer(&self.demosaic.params_buf, 0, bytemuck::bytes_of(&u));
        let (bayer_view, out_view) = (bayer.create_view(&Default::default()), texture.create_view(&Default::default()));
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("demosaic-plain-camera-bind"),
            layout: &self.demosaic.bind_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&bayer_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&out_view) },
                wgpu::BindGroupEntry { binding: 2, resource: self.demosaic.params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.demosaic.look_buf.as_entire_binding() },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("demosaic-plain-camera") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("demosaic-plain-camera"), timestamp_writes: None });
            pass.set_pipeline(&self.demosaic.pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
        }
        self.queue.submit([encoder.finish()]);
        Some(texture)
    }

    /// The plain demosaic's camera RGB of the 100 % window `rect`, made again from the sensor (#1067).
    fn plain_camera_window(&self, rect: [u32; 4]) -> Option<wgpu::Texture> {
        let (bayer, uniform) = self.image.as_ref()?.sensor.clone()?;
        let method = self.detail.as_ref().map_or(self.demosaic_method, |d| d.method);
        self.demosaic_window_as(&bayer, uniform, rect, method, true)
    }

    /// Mix the plain and the cleaned camera RGB into the working image's own texture at the Amount asked for, then make everything made from it again.
    /// One pass over the working image, so at most one a frame (called from `step_deep`).
    fn apply_deep_mix(&mut self) {
        let amount = self.deep_amount_now();
        let (Some(mix), Some(img)) = (self.deep_mix.as_ref(), self.image.as_ref()) else { return };
        let Some((_, uniform)) = img.sensor.clone() else {
            // nothing to mix with: the amount is taken as made, so no frame is asked for again and again (the wake ends)
            if let Some(m) = self.deep_mix.as_mut() {
                m.amount = amount;
            }
            return;
        };
        let (w, h) = (img.width, img.height);
        let mut u = DemosaicUniform { window: [0, 0, w, h], ..uniform };
        u.curve[3] = 0;
        u.wb[3] = amount;
        self.queue.write_buffer(&self.demosaic.params_buf, 0, bytemuck::bytes_of(&u));
        let clean_view = mix.clean.create_view(&Default::default());
        let plain_view = mix.plain.create_view(&Default::default());
        let out_view = img.texture.create_view(&wgpu::TextureViewDescriptor { base_mip_level: 0, mip_level_count: Some(1), ..Default::default() });
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("deep-mix-bind"),
            layout: &self.demosaic.mix_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&clean_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&out_view) },
                wgpu::BindGroupEntry { binding: 2, resource: self.demosaic.params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.demosaic.look_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&plain_view) },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("deep-mix") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("deep-mix"), timestamp_writes: None });
            pass.set_pipeline(&self.demosaic.mix_pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
        }
        self.queue.submit([encoder.finish()]);
        let levels = img.texture.mip_level_count();
        build_mips(&self.device, &self.mipgen, &img.texture, w, h, levels, &self.queue);
        if let Some(m) = self.deep_mix.as_mut() {
            m.amount = amount;
        }
        self.working_image_changed();
    }

    /// One band of the source's camera RGB (half-float bits) into rows `y0..y0 + rows` of `dst` (an Rgba16Uint texture), as they are.
    fn write_clean_band(&self, dst: &wgpu::Texture, w: u32, y0: u32, rows: u32, texels: &[u16]) {
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: dst, mip_level: 0, origin: wgpu::Origin3d { x: 0, y: y0, z: 0 }, aspect: wgpu::TextureAspect::All },
            bytemuck::cast_slice(texels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(rows) },
            wgpu::Extent3d { width: w, height: rows, depth_or_array_layers: 1 },
        );
    }

    /// The staging texture for a band (`develop_band`, `mix_band`): the band's texels written into it, for a compute pass to read.
    fn stage_band(&mut self, w: u32, rows: u32, texels: &[u16]) -> wgpu::Texture {
        if self.deep_staging.as_ref().is_none_or(|t| t.width() != w) {
            self.deep_staging = Some(self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("deep-band-camera"),
                size: wgpu::Extent3d { width: w, height: deep::BAND_ROWS, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Uint,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            }));
        }
        let staging = self.deep_staging.clone().expect("made above");
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo { texture: &staging, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            bytemuck::cast_slice(texels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(rows) },
            wgpu::Extent3d { width: w, height: rows, depth_or_array_layers: 1 },
        );
        staging
    }

    /// [`Self::develop_band`] with the plain demosaic's camera RGB mixed in (#1067): the same band of the cleaned window, mixed with the same rows of
    /// `plain` by `amount` on camera RGB, then developed, into rows `y0..y0 + rows` of `dst`. One write, one pass, one submit; bounded, nothing waits.
    fn mix_band(&mut self, dst: &wgpu::Texture, plain: &wgpu::Texture, w: u32, y0: u32, rows: u32, texels: &[u16], amount: f32) {
        let Some((_, uniform)) = self.image.as_ref().and_then(|i| i.sensor.clone()) else { return };
        let staging = self.stage_band(w, rows, texels);
        let mut u = DemosaicUniform { window: [0, y0, w, rows], ..uniform };
        u.curve[3] = 0;
        u.wb[3] = amount;
        self.queue.write_buffer(&self.demosaic.params_buf, 0, bytemuck::bytes_of(&u));
        let (in_view, out_view, plain_view) =
            (staging.create_view(&Default::default()), dst.create_view(&wgpu::TextureViewDescriptor { mip_level_count: Some(1), ..Default::default() }), plain.create_view(&Default::default()));
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("deep-mix-band-bind"),
            layout: &self.demosaic.mix_layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&in_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&out_view) },
                wgpu::BindGroupEntry { binding: 2, resource: self.demosaic.params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: self.demosaic.look_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&plain_view) },
            ],
        });
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("deep-mix-band") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor { label: Some("deep-mix-band"), timestamp_writes: None });
            pass.set_pipeline(&self.demosaic.mix_pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(w.div_ceil(16), rows.div_ceil(16), 1);
        }
        self.queue.submit([encoder.finish()]);
    }

    /// Draw the fills into a freshly demosaiced 100 % window: `texture` covers `rect` (photosites: x, y, w, h) of the 2w x 2h frame.
    fn fills_into_window(&self, texture: &wgpu::Texture, rect: [u32; 4], deep: Option<f32>) {
        let (Some(fills), Some(img)) = (&self.fills, &self.image) else { return };
        if fills.patches.is_empty() || self.fill_pass.is_none() {
            return;
        }
        let (fw, fh) = (img.width * 2, img.height * 2);
        // `denoised`: the texture is the deep-denoised window, which has none of the grain the table describes (#933 with #913, 3559 (c))
        // `deep`: the texture is the deep-denoised window made with that Amount: the grain left is what the cleaned share did not take
        let table = if let Some(amount) = deep { deep_grain(img.noise.at_site(1.0), amount) } else { img.noise.at_site(1.0) };
        let mut encoder = self.device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("fills-window") });
        for patch in &fills.patches {
            let Some(r) = patch.render(img.orientation, fw, fh, &table).and_then(|r| r.clip(rect)) else { continue };
            let Some(before) = self.save_rect(&mut encoder, texture, r.x, r.y, r.w, r.h) else { continue };
            self.blend_fill(&mut encoder, texture, &before, &r);
        }
        self.queue.submit([encoder.finish()]);
    }

    /// Write the Params uniform (`PARAMS_FLOATS`) both `render` and `histogram` read.
    /// `sx`/`sy` (letterbox scale) and the zoom rows only matter to the
    /// display shader, but writing them here too costs nothing and keeps one
    /// shared uniform for both passes. The crop, straighten and flip rows are
    /// read by both: the histogram counts only the pixels inside the crop.
    ///
    /// `aspect` is the image's display aspect; the histogram passes the same
    /// composed orientation and aspect `render` does (it maps each pixel back
    /// into frame space to test it against the crop), with a unit letterbox.
    ///
    /// `u` is the zoom trail's per-draw part (window, outline, label band); the
    /// histogram passes `PaneUniform::WHOLE`.
    /// Put a model's raster (`w` x `h` bytes, row by row, over the EXIF-oriented picture) on layer `layer`
    /// of the masks' rasters, resampled to the layer's square. A `Kind::Raster { layer }` component reads it.
    /// `tag` names it (the caller's id), so [`Viewport::mask_raster_tag`] says what a layer holds.
    pub fn set_mask_raster(&mut self, layer: usize, tag: &str, w: u32, h: u32, alpha: &[u8]) {
        if layer >= masks::MAX_RASTERS || alpha.len() < (w as usize) * (h as usize) || w == 0 || h == 0 {
            return;
        }
        self.raster_tags[layer] = tag.to_string();
        // #861: a raster over 1024 on its long side (a precise-edges matte, stored 2048) is kept at its own size in the hi tier, when there is a
        // slot for it: no resample, bilinear in the shader as on the CPU. Over the tier's layers, or over its size, it is resampled to a 1024 layer.
        let hi_slot = if w.max(h) > masks::RASTER_SIZE && w.max(h) <= masks::HI_RASTER_SIZE {
            let taken: Vec<u32> = self.raster_hi.iter().enumerate().filter(|(l, _)| *l != layer).filter_map(|(_, s)| s.map(|(slot, _, _)| slot)).collect();
            (0..masks::HI_LAYERS as u32).find(|slot| !taken.contains(slot))
        } else {
            None
        };
        if let Some(slot) = hi_slot {
            self.raster_hi[layer] = Some((slot, w, h));
            self.queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.rasters_hi_tex,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x: 0, y: 0, z: slot },
                    aspect: wgpu::TextureAspect::All,
                },
                &alpha[..(w as usize) * (h as usize)],
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w), rows_per_image: Some(h) },
                wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            );
            return;
        }
        self.raster_hi[layer] = None;
        let n = masks::RASTER_SIZE;
        let mut out = vec![0u8; (n * n) as usize];
        for ty in 0..n {
            for tx in 0..n {
                let v = masks::sample_raster(w, h, alpha, [(tx as f32 + 0.5) / n as f32, (ty as f32 + 0.5) / n as f32]);
                out[(ty * n + tx) as usize] = (v * 255.0 + 0.5) as u8;
            }
        }
        self.queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.rasters_tex,
                mip_level: 0,
                origin: wgpu::Origin3d { x: 0, y: 0, z: layer as u32 },
                aspect: wgpu::TextureAspect::All,
            },
            &out,
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(n), rows_per_image: Some(n) },
            wgpu::Extent3d { width: n, height: n, depth_or_array_layers: 1 },
        );
    }

    /// The hi slot layer `layer`'s raster is kept in (#861), `None` when it is in the 1024 array (or nothing is there).
    pub fn mask_raster_slot(&self, layer: usize) -> Option<u32> {
        self.raster_hi.get(layer).copied().flatten().map(|(slot, _, _)| slot)
    }

    /// What layer `layer` of the masks' rasters holds, by the tag it was set with ("" when nothing).
    pub fn mask_raster_tag(&self, layer: usize) -> &str {
        self.raster_tags.get(layer).map_or("", |s| s.as_str())
    }

    /// Bring Smooth's field up to date (#907): built into the plane when a mask has Smooth and something it depends on changed (the masks, their rasters, the
    /// exposure, the orientation, the image), and cleared once when the last Smooth is turned off. Call after `write_params` (it reads the params and
    /// the masks as uploaded). Cheap when nothing changed, free when no mask has Smooth.
    fn update_smooth(&mut self) {
        let active = self.masks.iter().any(|m| m.local.smooth > 0.0);
        if !active && !self.smooth_live {
            return;
        }
        let Some(img) = &self.image else { return };
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for f in masks::pack(&self.masks) {
            f.to_bits().hash(&mut h);
        }
        // Temp and Tint too: smooth.wgsl reads the picture after white balance (#1079)
        (self.params.exposure_ev.to_bits(), self.params.temp.to_bits(), self.params.tint.to_bits(), self.params.rotate_quarters, img.width, img.height, img.orientation).hash(&mut h);
        self.raster_tags.hash(&mut h);
        let key = h.finish();
        if self.smooth_key == Some(key) {
            return;
        }
        if self.smooth_pass.is_none() {
            self.smooth_pass = SmoothPass::new(&self.device);
        }
        let Some(pass) = &self.smooth_pass else { return };
        let base = img.base.as_ref().map_or(&self.no_base, |b| &b.view);
        let inp = SmoothInputs {
            image: &img.view,
            sampler: &self.sampler,
            params: &self.params_buf,
            base,
            masks: &self.masks_buf,
            rasters: &self.rasters_view,
            rasters_hi: &self.rasters_hi_view,
            lr: &self.lr_view,
            width: img.width,
            height: img.height,
            mips: img.texture.mip_level_count(),
        };
        build_smooth(&self.device, &self.queue, pass, &self.smooth_view, &inp);
        self.smooth_key = Some(key);
        self.smooth_live = active;
    }

    fn write_params(&self, orient: f32, sx: f32, sy: f32, preview: bool, aspect: f32, u: &PaneUniform) {
        let (view, outline, label, band, detail, badge) = (u.view, u.outline, u.label, u.band, u.detail, u.badge);
        let p = &self.params;
        // One photosite (one pixel, for a non-raw) in texture coordinates,
        // which span the working image. Sharpening's radius is in photosites,
        // so it means the same at every zoom.
        let (site_u, site_v) = match &self.image {
            Some(img) => {
                let per_texel = if img.raw { 2.0 } else { 1.0 };
                (1.0 / (img.width as f32 * per_texel), 1.0 / (img.height as f32 * per_texel))
            }
            None => (0.0, 0.0),
        };
        let (radius_u, radius_v) = (p.sharpen_radius * site_u, p.sharpen_radius * site_v);
        // The embedded preview is the camera's finished JPEG: no sharpening.
        let sharpen_amount = if preview { 0.0 } else { p.sharpen_amount * SHARPEN_GAIN };
        // vig_misc.w is the preview flag: 1.0 makes the display shader blit the
        // (already-encoded) preview texture straight through, skipping grading.
        let preview_flag = if preview { 1.0 } else { 0.0 };
        // The embedded preview is the camera's own JPEG — already oriented, and
        // blitted straight through — so geometry must not touch it. Write the
        // identity instead of branching for it in the shader.
        let (crop, (cos, sin), flags) = if preview {
            (EffectiveCrop { x: 0.0, y: 0.0, w: 1.0, h: 1.0 }, (1.0, 0.0), 0)
        } else {
            (
                p.effective_crop(aspect),
                straighten_cos_sin(p.straighten),
                // geom.w packs flip H | flip V | crop guides on | the guide
                // (2 bits) | the default look for a raw (base_tone.rs).
                (p.flip_h as i32)
                    | ((p.flip_v as i32) << 1)
                    | ((p.crop_overlay as i32) << 2)
                    | (((p.crop_guide & 3) as i32) << 3)
                    | ((self.image.as_ref().is_some_and(|i| i.base_look) as i32) << 5),
            )
        };
        let data: [f32; PARAMS_FLOATS - lens::LENS_FLOATS - 8 - hsl_grade::ROW_FLOATS] = [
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
            // vig_misc: y is the histogram's sample stride (histogram.wgsl; `histogram_submit` writes it on every read, 0 here: no
            // draw reads it), z is whether a histogram read also sums the Color Mixer's bands (#1081; written like y, 0 here), kept so every later float stays at its position
            p.vignette_roundness, 0.0, 0.0, preview_flag,
            // tex_clarity_dehaze
            p.texture, p.clarity, p.dehaze, p.dehaze_adaptive,
            // crop (effective, i.e. already shrunk to survive the straighten)
            crop.x, crop.y, crop.w, crop.h,
            // geom: cos/sin of the straighten, display aspect, packed flags
            cos, sin, aspect, flags as f32,
            // view: the part of the frame this pane shows (zoom)
            view[0], view[1], view[2], view[3],
            // outline: the next zoom level's area, zw <= 0 for none
            outline[0], outline[1], outline[2], outline[3],
            // label: packed glyphs ×2, px per font pixel, label-band mode
            label[0], label[1], label[2], label[3],
            // band: the label band in framebuffer px
            band[0], band[1], band[2], band[3],
            // detail: the full-resolution window on the working image
            detail[0], detail[1], detail[2], detail[3],
            // sharpen: amount, radius in texture coordinates (u, v), masking
            sharpen_amount, radius_u, radius_v, p.sharpen_masking,
            // badge: the zoom badge's glyphs, six-bit codes four to a float (#958)
            badge[0], badge[1], badge[2], badge[3],
            badge[4], badge[5], badge[6], badge[7],
            badge[8], badge[9], badge[10], badge[11],
        ];
        // The lens rows go after the array: the preview is the camera's own
        // finished JPEG, which a profile must not touch.
        // HSL and colour grading (#79): eleven rows after the sharpening one, before the lens rows.
        let mut data = [data.as_slice(), &p.hsl_grade().rows(), &lens::LensCorrection::rows(if preview { None } else { self.lens.as_ref() })].concat();
        data.resize(PARAMS_FLOATS - 8, 0.0);
        // masks: how many, and the one drawn as an overlay (the camera's own preview has neither)
        let mask_count = if preview { 0 } else { self.masks.len().min(masks::MAX_MASKS) };
        // z, w: the picture's EXIF orientation and its aspect so oriented, the space the gradients are in:
        // the user's quarter-turns are NOT part of it, so a gradient stays on its content when the picture
        // is turned (#148).
        let (exif, exif_aspect) = match &self.image {
            Some(img) => {
                let odd = matches!(img.orientation, 5 | 6 | 7 | 8);
                let (w, h) = (img.width as f32, (img.height as f32).max(1.0));
                (img.orientation as f32, if odd { h / w.max(1.0) } else { w / h })
            }
            None => (1.0, 1.5),
        };
        data.extend_from_slice(&[mask_count as f32, if preview { 0.0 } else { (masks::overlay_block(&self.masks, self.mask_overlay) + 256 * (self.mask_overlay_style | if self.mask_overlay != 0 && self.mask_fade_for == self.mask_overlay { masks::OVERLAY_FADE } else { 0 })) as f32 + 65536.0 * self.band_overlay as f32 }, exif, exif_aspect]);
        let [r, g, b] = self.surround;
        data.extend_from_slice(&[r, g, b, 0.0]);
        self.queue.write_buffer(&self.params_buf, 0, bytemuck::cast_slice(&data));
        self.queue.write_buffer(&self.masks_buf, 0, bytemuck::cast_slice(&masks::pack_tiered(&self.masks, &self.raster_hi)));
    }

    /// Compute a 256-bucket RGB+luma histogram of the current image under the
    /// current params — the same `graded_color` pipeline `render` paints,
    /// minus the vignette (position-dependent, not part of the tonal edit),
    /// and counting only the pixels inside the crop. Blocks on GPU readback,
    /// so callers should throttle this (it's not meant to run every
    /// render-hot-path frame during a drag). Fails while the histogram shader is
    /// still compiling after the viewport was created (a few seconds at most): ask again.
    pub fn histogram(&mut self) -> Result<HistogramData> {
        if let Submitted::Answer(empty) = self.histogram_submit(1, false)? {
            return Ok(empty);
        }
        let hp = self.histogram.as_ref().ok_or_else(|| anyhow!("no histogram pass"))?;
        read_histogram(&self.device, &hp.staging_buf, 1)
    }

    /// The same read without the wait (#1024): the pass is recorded and submitted here, and the wait for the GPU and the copy out happen on
    /// the one histogram worker thread, which then calls `done` (on that thread; or at once, on this one, when there is nothing to read
    /// and the answer is the empty histogram). The render thread never sleeps on the GPU for it. The caller keeps ONE read out at a time:
    /// the staging buffer is shared, and a second submit while it is mapped would be a validation error.
    ///
    /// `sampled` (#1024 cut 2) counts one texel in every [`HISTOGRAM_SAMPLE_STRIDE`] x [`HISTOGRAM_SAMPLE_STRIDE`] block, a point sample of the
    /// full-size image, about 1/16 of the GPU work; the counts are scaled by the block's area, so a sampled and an exact histogram have the
    /// same total and scale. It is for the frames of a drag; a histogram at rest, the MCP tools and Auto read the exact one.
    pub fn histogram_start(&mut self, sampled: bool, bands: bool, done: Box<dyn FnOnce(Result<HistogramData>) + Send>) -> Result<()> {
        let scale = match self.histogram_submit(if sampled { HISTOGRAM_SAMPLE_STRIDE } else { 1 }, bands)? {
            Submitted::Answer(empty) => {
                done(Ok(empty));
                return Ok(());
            }
            Submitted::Read { scale } => scale,
        };
        let hp = self.histogram.as_ref().ok_or_else(|| anyhow!("no histogram pass"))?;
        let job = HistogramJob { device: self.device.clone(), staging: hp.staging_buf.clone(), scale, done };
        histogram_worker().send(job).map_err(|_| anyhow!("the histogram worker is gone"))
    }

    /// The first half of a histogram read: the params, the compute pass, the copy to the staging buffer, the submit. `Answer` is the result
    /// when there is nothing to read (no pass or no photo: zeros); `Read` means a read is on its way to the staging buffer, its counts to be
    /// multiplied by `scale`. The stride is written on EVERY read (1 for an exact one), never left to a later write. An image under 16 blocks
    /// wide or high is read exactly whatever was asked: it costs nothing, and a sample of it could land on no texel.
    fn histogram_submit(&mut self, stride: u32, bands: bool) -> Result<Submitted> {
        let stride = match &self.image {
            Some(img) if img.width.min(img.height) >= 16 * stride => stride,
            _ => 1,
        };
        // The params and Smooth's field first (the field is built with the viewport's own `&mut`): the histogram reads both as they are uploaded here.
        let prepared = self.image.as_ref().map(|img| {
            let orient = compose_quarter_turns(img.orientation, self.params.rotate_quarters);
            let (w, h) = (img.width as f32, img.height as f32);
            let (dw, dh) = if matches!(orient, 5 | 6 | 7 | 8) { (h, w) } else { (w, h) };
            (orient as f32, dw / dh.max(1e-6))
        });
        if let Some((orient, aspect)) = prepared {
            self.write_params(orient, 1.0, 1.0, false, aspect, &PaneUniform::WHOLE);
            // the sample stride, in vig_misc.y (byte 84): the next frame's write_params puts the 0 back, queue-ordered after this pass
            self.queue.write_buffer(&self.params_buf, 84, bytemuck::bytes_of(&(stride as f32)));
            // and in vig_misc.z (byte 88) whether the read also adds the Color Mixer's band sums (#1081); the next frame's write_params puts the 0 back
            self.queue.write_buffer(&self.params_buf, 88, bytemuck::bytes_of(&(bands as u32 as f32)));
            self.update_smooth();
        }
        let Some(hp) = &self.histogram else {
            return Ok(Submitted::Answer(HistogramData { r: [0; 256], g: [0; 256], b: [0; 256], luma: [0; 256], bands: [0; 9] }));
        };
        let Some(img) = &self.image else {
            return Ok(Submitted::Answer(HistogramData { r: [0; 256], g: [0; 256], b: [0; 256], luma: [0; 256], bands: [0; 9] }));
        };
        let Some(pipeline) = hp.pipeline.get() else {
            return Err(anyhow!("the histogram shader is still compiling"));
        };
        let (w, h) = (img.width, img.height);
        // The composed orientation and the real display aspect, not the raw
        // ones: the histogram now maps each pixel back into frame space to test
        // it against the crop (`inside_crop` in histogram.wgsl), and that
        // mapping is only correct with the same orientation and aspect `render`
        // uses. The letterbox scale still does not apply — a histogram does not
        // care how the frame is fitted into the viewport.
        let orient = compose_quarter_turns(img.orientation, self.params.rotate_quarters);
        let rotated = matches!(orient, 5 | 6 | 7 | 8);
        let (dw, dh) = if rotated { (h as f32, w as f32) } else { (w as f32, h as f32) };
        self.queue.write_buffer(&hp.buckets_buf, 0, &[0u8; HIST_BUCKETS * 4]);

        let Some(bg) = &self.histogram_bind_group else {
            return Ok(Submitted::Answer(HistogramData { r: [0; 256], g: [0; 256], b: [0; 256], luma: [0; 256], bands: [0; 9] }));
        };
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("histogram") });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("histogram"),
                timestamp_writes: None,
            });
            pass.set_pipeline(pipeline);
            pass.set_bind_group(0, bg, &[]);
            pass.dispatch_workgroups(w.div_ceil(16 * stride), h.div_ceil(16 * stride), 1);
        }
        encoder.copy_buffer_to_buffer(
            &hp.buckets_buf,
            0,
            &hp.staging_buf,
            0,
            (HIST_BUCKETS * std::mem::size_of::<u32>()) as u64,
        );
        self.queue.submit([encoder.finish()]);
        Ok(Submitted::Read { scale: stride * stride })
    }
}

/// What the first half of a histogram read left: the answer, or a read on its way.
enum Submitted {
    Answer(HistogramData),
    Read { scale: u32 },
}

/// A sampled histogram read counts one texel in every this many, each way (#1024): 16 times less GPU work.
pub const HISTOGRAM_SAMPLE_STRIDE: u32 = 4;

/// One histogram read waiting on the GPU (#1024): the device, the staging buffer the pass was copied to, and who to tell.
struct HistogramJob {
    device: wgpu::Device,
    staging: wgpu::Buffer,
    /// What the counts are multiplied by: the area of a sampled block (1 for an exact read).
    scale: u32,
    done: Box<dyn FnOnce(Result<HistogramData>) + Send>,
}

/// The one long-lived thread that waits for histogram readbacks, so the render thread never does and no thread is made per read.
fn histogram_worker() -> &'static std::sync::mpsc::Sender<HistogramJob> {
    static WORKER: std::sync::OnceLock<std::sync::mpsc::Sender<HistogramJob>> = std::sync::OnceLock::new();
    WORKER.get_or_init(|| {
        let (tx, rx) = std::sync::mpsc::channel::<HistogramJob>();
        storylight_threads::spawn_named("histogram-read", storylight_threads::Kind::Infrastructure, storylight_threads::Prio::Normal, move || {
            for job in rx {
                let HistogramJob { device, staging, scale, done } = job;
                let answer = read_histogram(&device, &staging, scale);
                // a caller's closure that panics must not end the one thread every later read needs
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || done(answer)));
            }
        });
        tx
    })
}

/// Wait for the GPU, then copy the 1024 buckets out of the staging buffer and unmap it.
fn read_histogram(device: &wgpu::Device, staging: &wgpu::Buffer, scale: u32) -> Result<HistogramData> {
    let slice = staging.slice(..);
    slice.map_async(wgpu::MapMode::Read, |_| {});
    device.poll(wgpu::PollType::Wait).map_err(|e| anyhow!("gpu poll failed: {e:?}"))?;
    let buckets: Vec<u32> = bytemuck::cast_slice::<u8, u32>(&slice.get_mapped_range()).iter().map(|n| n * scale).collect();
    staging.unmap();
    let mut out = HistogramData { r: [0; 256], g: [0; 256], b: [0; 256], luma: [0; 256], bands: [0; 9] };
    out.r.copy_from_slice(&buckets[0..256]);
    out.g.copy_from_slice(&buckets[256..512]);
    out.b.copy_from_slice(&buckets[512..768]);
    out.luma.copy_from_slice(&buckets[768..1024]);
    out.bands.copy_from_slice(&buckets[1024..1033]);
    Ok(out)
}

/// EXIF orientation (1..8) read from the raw's metadata. The RawImage's own
/// `orientation` field is unreliable (Normal on CR3), so go through the decoder.
/// Only the tests read it this way now; `decode_raw` takes the orientation from
/// the EXIF `decode_source` already read.
#[cfg(test)]
fn exif_orientation(path: &Path) -> Option<u32> {
    let rf = rawler::rawsource::RawSource::new(path).ok()?;
    let dec = rawler::get_decoder(&rf).ok()?;
    let md = dec.raw_metadata(&rf, &Default::default()).ok()?;
    md.exif.orientation.map(|o| o as u32)
}

/// Black/white levels, WB gains, and CFA offsets for the compute pass —
/// identical math to the CPU `demosaic_half` (normalization to green, NaN/zero
/// guards, RGGB fallbacks).
fn demosaic_uniform(
    raw: &rawler::RawImage,
    half_w: u32,
    half_h: u32,
    profile: &color::ColorProfile,
) -> DemosaicUniform {
    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    let range = (white - black).max(1.0);
    let wb = raw.wb_coeffs;
    let g = if wb[1].is_finite() && wb[1] > 0.0 { wb[1] } else { 1.0 };
    let wr = if wb[0].is_finite() && wb[0] > 0.0 { wb[0] / g } else { 2.0 };
    let wb_ = if wb[2].is_finite() && wb[2] > 0.0 { wb[2] / g } else { 1.5 };
    let (r_off, b_off) = cfa_quad_offsets(&raw.camera.cfa);
    let (_, mut u) = pack_look(profile);
    let gain = baseline_gain(raw);
    u.wb = [wr * gain, gain, wb_ * gain, 0.0];
    // A float raw's samples reach the GPU as half floats (`DecodedRaw::bayer`).
    let float = matches!(raw.data, rawler::RawImageData::Float(_)) as u32 as f32;
    // an R5's data is linear above its stated white (#1000): the clip test of highlight reconstruction starts at its real top instead
    let top = if float > 0.5 { 0.0 } else { rawread::top_in_units(&raw.camera.make, &raw.camera.model, white, black) };
    u.black_range = [black, 1.0 / range, float, top];
    u.cfa_dims = [r_off.0 | (r_off.1 << 1), b_off.0 | (b_off.1 << 1), half_w, half_h];
    u
}

/// A raw that is already a picture: three float samples a pixel of linear light, no mosaic. A Lightroom HDR DNG
/// (#545). Its numbers are the camera's own RGB (the file only labels them Rec.2020: the white balance and the camera's
/// matrix are still to apply), so it takes the same path to the working primaries as a demosaiced raw does.
fn is_linear_rgb(raw: &rawler::RawImage) -> bool {
    raw.cpp == 3
        && matches!(raw.data, rawler::RawImageData::Float(_))
        && matches!(raw.photometric, rawler::rawimage::RawPhotometricInterpretation::LinearRaw)
}

/// The picture of a linear RGB raw: its samples white-balanced as shot and taken through the camera's matrix to the
/// working primaries, as half floats, then shrunk to `max_side` if it is wider.
fn linear_image(raw: rawler::RawImage, orientation: u32, max_side: u32, cancel: &CancelFlag) -> Result<DecodedImage> {
    let (w, h) = (raw.width, raw.height);
    let white = raw.whitelevel.0.first().copied().unwrap_or(1).max(1) as f32;
    let gain = baseline_gain(&raw) / white;
    // The as-shot white balance (as `demosaic_uniform` reads it), then camera RGB to linear sRGB.
    let wb = raw.wb_coeffs;
    let g = if wb[1].is_finite() && wb[1] > 0.0 { wb[1] } else { 1.0 };
    let mult = |c: f32| if c.is_finite() && c > 0.0 { c / g } else { 1.0 };
    let (wr, wb_) = (mult(wb[0]), mult(wb[2]));
    let cam = color::camera_neutral(&raw).cam_to_srgb;
    let m = [
        [cam[0][0] * wr, cam[0][1], cam[0][2] * wb_],
        [cam[1][0] * wr, cam[1][1], cam[1][2] * wb_],
        [cam[2][0] * wr, cam[2][1], cam[2][2] * wb_],
    ];
    let rawler::RawImageData::Float(px) = raw.data else { unreachable!("is_linear_rgb checked") };
    anyhow::ensure!(px.len() == w * h * 3, "a {w}x{h} linear picture has {} samples, not {}", px.len(), w * h * 3);
    cancel.check()?;
    let (bits, ow, oh) = linear_f16(&px, w, h, &m, gain, max_side as usize);
    Ok(DecodedImage {
        samples: Samples::LinearF16(bits),
        w: ow as u32,
        h: oh as u32,
        full_w: w as u32,
        full_h: h as u32,
        orientation,
        decode_ms: 0.0,
    })
}

/// `px` (RGB floats, `w` x `h`) through the matrix `m` and times `gain`, written as RGBA half floats.
/// Light below zero (a lossy codec's ringing) is cut to zero. A side over `max_side` is shrunk by a whole factor, each
/// output pixel the mean of the light under it. Returns the bits and the size.
fn linear_f16(px: &[f32], w: usize, h: usize, m: &[[f32; 3]; 3], gain: f32, max_side: usize) -> (Vec<u16>, usize, usize) {
    use rayon::prelude::*;
    let k = w.max(h).div_ceil(max_side.max(1)).max(1);
    let (ow, oh) = (w.div_ceil(k), h.div_ceil(k));
    let mut out = vec![0u16; ow * oh * 4];
    out.par_chunks_mut(ow * 4).enumerate().for_each(|(oy, row)| {
        for (ox, o) in row.chunks_exact_mut(4).enumerate() {
            let mut sum = [0f32; 3];
            let (x0, y0) = (ox * k, oy * k);
            let (x1, y1) = ((x0 + k).min(w), (y0 + k).min(h));
            for y in y0..y1 {
                for x in x0..x1 {
                    let s = &px[(y * w + x) * 3..][..3];
                    for c in 0..3 {
                        sum[c] += (m[c][0] * s[0] + m[c][1] * s[1] + m[c][2] * s[2]).max(0.0);
                    }
                }
            }
            let scale = gain / ((x1 - x0) * (y1 - y0)) as f32;
            for c in 0..3 {
                o[c] = half::f16::from_f32((sum[c] * scale).min(65504.0)).to_bits();
            }
            o[3] = half::f16::ONE.to_bits();
        }
    });
    (out, ow, oh)
}

/// The gain a float raw's `BaselineExposure` (DNG tag 50730, in stops) asks for, as `rawread`
/// leaves the tag in `dng_tags`. A merged DNG is written divided by the merge's ceiling and says
/// by how much (`hdr::baseline_exposure`), so Develop and the CPU path read it back. Only a float
/// raw: an integer raw's baseline is already in the default look (base_tone.rs), and applying a
/// converted DNG's tag too would count it twice.
fn baseline_gain(raw: &rawler::RawImage) -> f32 {
    if !matches!(raw.data, rawler::RawImageData::Float(_)) {
        return iso_baseline_gain(raw);
    }
    raw.dng_tags
        .get(&50730)
        .and_then(|v| v.get_f32(0).ok().flatten())
        .filter(|s| s.is_finite())
        .map_or(1.0, |s| 2f32.powf(s.clamp(-16.0, 16.0)))
}

/// The gain an integer raw gets for its ISO (#544): `base_tone::iso_baseline_stops` as a factor, for the one camera it was
/// measured on, a Canon R5. 1.0 for any other camera, or when the decode found no ISO.
fn iso_baseline_gain(raw: &rawler::RawImage) -> f32 {
    if raw.clean_make != "Canon" || raw.clean_model != "EOS R5" {
        return 1.0;
    }
    raw.dng_tags
        .get(&rawread::ISO_TAG)
        .and_then(|v| v.get_f32(0).ok().flatten())
        .filter(|iso| iso.is_finite() && *iso > 0.0)
        .map_or(1.0, |iso| base_tone::iso_baseline_stops(iso).exp2())
}

/// (R, B) offsets within the top-left 2×2 Bayer quad, derived from the CFA
/// pattern itself (handles shifted pattern origins the four-string match
/// would miss). Falls back to RGGB positions if a color is absent.
fn cfa_quad_offsets(cfa: &rawler::CFA) -> ((u32, u32), (u32, u32)) {
    let mut r_off = (0u32, 0u32); // RGGB defaults
    let mut b_off = (1u32, 1u32);
    for dy in 0..2usize {
        for dx in 0..2usize {
            match cfa.color_at(dy, dx) {
                0 => r_off = (dx as u32, dy as u32), // CFAColor::RED
                2 => b_off = (dx as u32, dy as u32), // CFAColor::BLUE
                _ => {}
            }
        }
    }
    (r_off, b_off)
}

/// Which rectangle of a sensor plane is the picture: ingest's rule, one for the stored size and the working image (#1190).
pub(crate) use storylight_ingest::capture::picture_rect as visible_rect_of;

/// [`visible_rect_of`] for a decoded raw.
pub fn visible_rect(raw: &rawler::RawImage) -> [usize; 4] {
    visible_rect_of(raw.crop_area, raw.active_area, raw.width, raw.height)
}

/// `rect` of a row-major plane `full_w` wide, as its own plane.
fn crop_plane<T: Copy>(data: &[T], full_w: usize, rect: [usize; 4]) -> Vec<T> {
    let [x, y, w, h] = rect;
    let mut out = Vec::with_capacity(w * h);
    for row in y..y + h {
        out.extend_from_slice(&data[row * full_w + x..row * full_w + x + w]);
    }
    out
}

/// Crop a decoded raw, in place, to the picture ([`visible_rect`]): the sensor's
/// masked optical-black border no longer reaches the working image, the histogram,
/// the zoom window or the crop readout (#219). Its pattern is shifted to the new
/// origin, and its crop and active areas are cleared (the plane IS the frame now),
/// so cropping again does nothing.
pub fn crop_to_visible_frame(raw: &mut rawler::RawImage) {
    use rawler::RawImageData;
    let rect = visible_rect(raw);
    if raw.crop_area.is_none() && raw.active_area.is_none() && rect == [0, 0, raw.width, raw.height] {
        return;
    }
    let (x, y, w, h) = (rect[0], rect[1], rect[2], rect[3]);
    let full_w = raw.width;
    raw.data = match std::mem::replace(&mut raw.data, RawImageData::Integer(Vec::new())) {
        RawImageData::Integer(d) => RawImageData::Integer(crop_plane(&d, full_w, rect)),
        RawImageData::Float(d) => RawImageData::Float(crop_plane(&d, full_w, rect)),
    };
    raw.camera.cfa = raw.camera.cfa.shift(x, y);
    raw.width = w;
    raw.height = h;
    raw.crop_area = None;
    raw.active_area = None;
}

/// The (red, green, blue) of the 2x2 quad whose top-left is (`qx`, `qy`) in a plane
/// `stride` wide: red and blue at the quad offsets, green the mean of the other
/// two, each pixel first mapped through `norm`.
fn quad_rgb_with<T: Copy>(
    data: &[T],
    stride: usize,
    qx: usize,
    qy: usize,
    r_off: (usize, usize),
    b_off: (usize, usize),
    norm: impl Fn(T) -> f32,
) -> [f32; 3] {
    let px = |dx: usize, dy: usize| norm(data[(qy + dy) * stride + qx + dx]);
    let mut gsum = 0.0f32;
    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
        if (dx, dy) != r_off && (dx, dy) != b_off {
            gsum += px(dx, dy);
        }
    }
    [px(r_off.0, r_off.1), gsum * 0.5, px(b_off.0, b_off.1)]
}

/// [`quad_rgb_with`] on the raw values themselves.
#[cfg(test)]
fn quad_rgb(data: &[u16], stride: usize, qx: usize, qy: usize, r_off: (usize, usize), b_off: (usize, usize)) -> [f32; 3] {
    quad_rgb_with(data, stride, qx, qy, r_off, b_off, |v| v as f32)
}

fn smoothstep01(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Highlight reconstruction (the magenta-sky fix). On a Bayer sensor the green
/// channel clips first; white balance then boosts the still-valid red/blue
/// *above* green's clipped level, and a later per-channel clamp shows that
/// imbalance as magenta (verified against darktable / RawTherapee's docs, which
/// do this same reconstruction and run it here — before the colour profile,
/// while the clipping is still known).
///
/// The rule: lift each **clipped** channel toward the pixel's **brightest**
/// channel. `raw` is the pre-white-balance normalized quad (white level = 1.0),
/// so `smoothstep(0.95, 1.0, raw[c])` is how clipped channel `c` is; `cam` is the
/// same values after white balance. A blown *neutral* (all channels saturated)
/// has every channel lifted to the peak → grey, so it reads white instead of
/// magenta. A genuinely *coloured* clipped highlight has its clipped channel
/// already at the peak, so lifting it toward itself is a no-op and the hue
/// survives. Not a clamp: it never lowers a channel or pins the dark-channel
/// term, so dehaze and the clipping histogram are unaffected.
///
/// Mirrored exactly in `demosaic.wgsl`; the GPU/CPU parity tests enforce it.
pub(crate) fn reconstruct_highlights(cam: [f32; 3], raw: [f32; 3]) -> [f32; 3] {
    reconstruct_highlights_at(cam, raw, 1.0)
}

/// [`reconstruct_highlights`] with the clip point `top` in the same units as `raw` (1.0 = the stated white). A body whose data is linear above its stated white
/// (the R5, #1000) passes its real top, so a channel between the stated white and the top keeps its own value. A `top` not above 1.0 is 1.0.
pub(crate) fn reconstruct_highlights_at(cam: [f32; 3], raw: [f32; 3], top: f32) -> [f32; 3] {
    let top = if top > 1.0 { top } else { 1.0 };
    let peak = cam[0].max(cam[1]).max(cam[2]);
    let mut out = cam;
    for c in 0..3 {
        let w = smoothstep01(0.95 * top, top, raw[c]);
        out[c] = cam[c] * (1.0 - w) + peak * w;
    }
    out
}

/// Quick half-resolution demosaic: each Bayer 2×2 quad becomes one linear RGB
/// pixel (R, mean of the two Gs, B), black-level subtracted, white-balanced,
/// normalized to [0,1], through the camera's own matrix. The CPU path (slcli's
/// contact-sheet thumbnails, the parity tests); the viewport demosaics on the GPU.
pub fn demosaic_half(raw: &rawler::RawImage) -> Result<(Vec<f32>, u32, u32)> {
    demosaic_half_with(raw, &color::camera_neutral(raw))
}

/// As `demosaic_half`, with an explicit profile. The GPU path applies the same
/// matrix in `demosaic.wgsl`; both call through `ColorProfile::apply` so the
/// two cannot drift. `slcli` renders through here, so leaving it uncorrected
/// would mean the CLI and the app graded differently.
pub fn demosaic_half_with(
    raw: &rawler::RawImage,
    profile: &color::ColorProfile,
) -> Result<(Vec<f32>, u32, u32)> {
    use rawler::RawImageData;

    // The plane as it is: integer (the common case) or float (an HDR merge's
    // output, in units of the white level, with values above 1.0 its headroom).
    // Neither is copied.

    // The picture, not the whole sensor (#219): read through the visible rectangle
    // without copying, with the colour pattern shifted to its origin. A raw already
    // cropped by `crop_to_visible_frame` has the whole plane as its rectangle.
    let full_w = raw.width;
    let [ox, oy, crop_w, crop_h] = visible_rect(raw);
    let w = (crop_w / 2) as u32;
    let h = (crop_h / 2) as u32;

    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    let range = (white - black).max(1.0);
    let top = rawread::top_in_units(&raw.camera.make, &raw.camera.model, white, black); // #1000: the R5's real top, 0.0 for any other body

    // White balance from camera as-shot multipliers, normalized to green.
    let wb = raw.wb_coeffs;
    let g = if wb[1].is_finite() && wb[1] > 0.0 { wb[1] } else { 1.0 };
    let gain = baseline_gain(raw);
    let (wr, wg, wb_) = (
        if wb[0].is_finite() && wb[0] > 0.0 { wb[0] / g } else { 2.0 } * gain,
        gain,
        if wb[2].is_finite() && wb[2] > 0.0 { wb[2] / g } else { 1.5 } * gain,
    );

    // CFA pattern offsets for R and B within the 2x2 quad, derived the same way
    // as the GPU path. The string table this replaces had GRBG and GBRG
    // inverted — it named the blue site as red and vice versa, so those sensors
    // rendered with red and blue swapped on the CPU path (slcli). Invisible on
    // an RGGB Canon, wrong for everyone else. Deriving from `CFA::color_at`
    // also handles shifted pattern origins the four-case table could not.
    let (r_off, b_off) = cfa_quad_offsets(&raw.camera.cfa.shift(ox, oy));
    let (r_off, b_off) = (
        (r_off.0 as usize, r_off.1 as usize),
        (b_off.0 as usize, b_off.1 as usize),
    );

    let mut out = vec![0f32; (w * h * 3) as usize];
    let norm = |v: f32| ((v - black) / range).max(0.0);

    for y in 0..h as usize {
        for x in 0..w as usize {
            // The two greens are the other two positions of the quad.
            let [r, gval, b] = match &raw.data {
                RawImageData::Integer(d) => quad_rgb_with(d, full_w, ox + x * 2, oy + y * 2, r_off, b_off, |v| norm(v as f32)),
                RawImageData::Float(d) => quad_rgb_with(d, full_w, ox + x * 2, oy + y * 2, r_off, b_off, norm),
            };

            // White balance, highlight reconstruction, then the camera profile.
            // No clamp: the working buffer is f32 and the display/histogram
            // stages clamp for themselves, so clipping here would permanently
            // discard out-of-gamut saturated colour (and skew the histogram).
            // A float raw has no clipped sensor values to reconstruct: above 1.0
            // is recovered headroom, kept as it is.
            let i = (y * w as usize + x) * 3;
            let cam = if matches!(raw.data, RawImageData::Float(_)) {
                [r * wr, gval * wg, b * wb_]
            } else {
                reconstruct_highlights_at([r * wr, gval * wg, b * wb_], [r, gval, b], top)
            };
            let srgb = profile.apply(cam);
            out[i] = srgb[0];
            out[i + 1] = srgb[1];
            out[i + 2] = srgb[2];
        }
    }

    Ok((out, w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    mod lens_correction;
    mod color_mixer_shares;
    mod copy_usage;
    mod float_raw;
    mod load_check;
    mod look_fingerprint;
    mod non_raw_open;
    mod raw_reads;
    mod slider_strips;
    mod smooth_gpu;
    mod texture;

    // --- highlight reconstruction (the magenta-sky fix) ---------------------
    // Synthetic: exercise `reconstruct_highlights` directly, no raw file needed.
    // The `live-tests/` suite runs the same logic on real blown CR3/CR2 frames.

    #[test]
    fn highlight_reconstruction_neutralises_a_blown_neutral() {
        // A blown neutral sky: every raw channel saturates at the white level,
        // so after white balance they're unequal — the magenta case. It must
        // come back neutral (all channels equal).
        let wb = [1.9f32, 1.0, 1.5];
        let raw = [1.0f32, 1.0, 1.0]; // all clipped
        let cam = [raw[0] * wb[0], raw[1] * wb[1], raw[2] * wb[2]]; // (1.9, 1.0, 1.5)
        let out = reconstruct_highlights(cam, raw);
        let spread = out[0].max(out[1]).max(out[2]) - out[0].min(out[1]).min(out[2]);
        assert!(spread < 1e-4, "blown neutral not neutralised: {out:?} (spread {spread})");
    }

    #[test]
    fn highlight_reconstruction_corrects_a_green_first_clip() {
        // The realistic case: green clips first, red/blue are just under. After
        // WB that's a magenta cast; reconstruction pulls it back to near-neutral.
        let wb = [1.9f32, 1.0, 1.5];
        let raw = [0.62f32, 1.0, 0.78]; // green clipped, r/b still valid
        let cam = [raw[0] * wb[0], raw[1] * wb[1], raw[2] * wb[2]];
        assert!(cam[1] < cam[0] && cam[1] < cam[2], "setup: expected magenta pre-fix");
        let out = reconstruct_highlights(cam, raw);
        let spread = out[0].max(out[1]).max(out[2]) - out[0].min(out[1]).min(out[2]);
        assert!(spread < 0.05, "green-clip cast not corrected: {out:?} (spread {spread})");
    }

    #[test]
    fn highlight_reconstruction_keeps_a_coloured_highlight() {
        // A bright red specular: only red clips, and red is the brightest
        // channel — it must stay red. Reconstruction only lifts clipped channels
        // toward the peak, which for the peak itself is a no-op.
        let wb = [1.9f32, 1.0, 1.5];
        let raw = [1.0f32, 0.30, 0.20]; // only red clipped
        let cam = [raw[0] * wb[0], raw[1] * wb[1], raw[2] * wb[2]];
        let out = reconstruct_highlights(cam, raw);
        assert!(out[0] > out[1] && out[0] > out[2], "lost the red hue: {out:?}");
        assert!((out[0] - cam[0]).abs() < 1e-4, "peak channel should be untouched: {out:?}");
    }

    #[test]
    fn highlight_reconstruction_leaves_midtones_alone() {
        // Nothing near clipping: reconstruction is the identity.
        let cam = [0.4f32, 0.5, 0.45];
        let raw = [0.4f32, 0.5, 0.45];
        assert_eq!(reconstruct_highlights(cam, raw), cam);
    }

    #[test]
    fn quad_offsets_match_cfa_patterns() {
        // (pattern, expected r_off (x, y), expected b_off (x, y))
        let cases = [
            ("RGGB", (0, 0), (1, 1)),
            ("BGGR", (1, 1), (0, 0)),
            ("GRBG", (1, 0), (0, 1)),
            ("GBRG", (0, 1), (1, 0)),
        ];
        for (pat, r, b) in cases {
            let cfa = rawler::CFA::new(pat);
            let (r_off, b_off) = cfa_quad_offsets(&cfa);
            assert_eq!(r_off, r, "r_off for {pat}");
            assert_eq!(b_off, b, "b_off for {pat}");
            // The derivation must agree with the CFA's own color map.
            assert_eq!(cfa.color_at(r_off.1 as usize, r_off.0 as usize), 0, "RED for {pat}");
            assert_eq!(cfa.color_at(b_off.1 as usize, b_off.0 as usize), 2, "BLUE for {pat}");
        }
    }

    /// Headless device with the same limits load_image relies on.
    /// A test that needs a GPU found none. A skip: printed, and the test returns. With `STORYLIGHT_REQUIRE_GPU` set (the staging
    /// run sets it, CONTRIBUTING section 3) it is a FAILURE: a machine with no DX12 adapter must not report "ok" for tests that
    /// never ran (#349).
    /// How long a test waits for the GPU's answer: `secs` on a real adapter, six times that on the software one (STORYLIGHT_GPU=warp compiles and draws on
    /// the CPU), so a slow adapter is not a failure (#1087).
    /// Whether the tests run on the software adapter (STORYLIGHT_GPU=warp): exact pixels pinned from the reference GPU cannot hold there (#1087).
    pub(crate) fn on_software_adapter() -> bool {
        software_adapter_requested()
    }

    pub(crate) fn gpu_wait(secs: u64) -> std::time::Duration {
        std::time::Duration::from_secs(if software_adapter_requested() { secs * 6 } else { secs })
    }

    pub(crate) fn no_gpu(what: &str) {
        skip_or_fail(what, std::env::var("STORYLIGHT_REQUIRE_GPU").is_ok_and(|v| !v.is_empty() && v != "0"));
    }

    fn skip_or_fail(what: &str, required: bool) {
        if required {
            panic!("no {what}, and STORYLIGHT_REQUIRE_GPU is set: the GPU tests cannot be skipped on this machine");
        }
        eprintln!("skipping: no {what}");
    }

    /// #969: a viewport's start-up says where its time went, stage by stage, in the order the stages run, and as one line.
    #[test]
    fn the_report_names_each_stage_in_order_with_its_total() {
        let stages = [
            InitStage { name: "adapter".into(), ms: 12.4 },
            InitStage { name: "device".into(), ms: 40.0 },
            InitStage { name: "display pipeline".into(), ms: 2500.6 },
        ];
        assert_eq!(
            init_report(&stages, 2600.2),
            "viewport init: adapter 12 ms / device 40 ms / display pipeline 2501 ms / total 2600 ms (wall, the passes run side by side)"
        );
        assert_eq!(init_report(&[], 0.0), "viewport init:  / total 0 ms (wall, the passes run side by side)");
        let mut clock = StageClock::start();
        clock.lap("first");
        clock.lap("second");
        let names: Vec<&str> = clock.stages.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["first", "second"]);
        assert!(clock.stages.iter().all(|s| s.ms >= 0.0));
    }

    /// #969: the passes of a start-up are built side by side: three stages are all in flight at the same moment, each still named with
    /// its own cost (what the stage log shows). #978: that is asked of the stages themselves (each waits until the other two are in),
    /// not of the wall clock, which a busy machine stretches past any limit.
    #[test]
    fn staged_workers_run_side_by_side_and_each_names_its_cost() {
        let inside = std::sync::atomic::AtomicUsize::new(0);
        let peak = std::sync::atomic::AtomicUsize::new(0);
        let stages: Vec<InitStage> = std::thread::scope(|scope| {
            let hs: Vec<_> = ["a", "b", "c"]
                .into_iter()
                .map(|n| {
                    let (inside, peak) = (&inside, &peak);
                    scope.spawn(move || {
                        staged_worker(n, || {
                            use std::sync::atomic::Ordering::SeqCst;
                            peak.fetch_max(inside.fetch_add(1, SeqCst) + 1, SeqCst);
                            // stay until the other two are in too (side by side), or give up after 10 s (one after the other)
                            let t0 = std::time::Instant::now();
                            while inside.load(SeqCst) < 3 && t0.elapsed() < std::time::Duration::from_secs(10) {
                                std::thread::sleep(std::time::Duration::from_millis(1));
                            }
                            std::thread::sleep(std::time::Duration::from_millis(150));
                            inside.fetch_sub(1, SeqCst);
                        })
                        .1
                    })
                })
                .collect();
            hs.into_iter().map(join_scoped).collect()
        });
        assert_eq!(stages.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["a", "b", "c"]);
        assert!(stages.iter().all(|s| s.ms >= 140.0), "each stage names its own cost: {stages:?}");
        assert_eq!(peak.load(std::sync::atomic::Ordering::SeqCst), 3, "the three stages were not all in flight at once: they ran one after the other");
    }

    /// #969 probe, run by hand (`-- --ignored --nocapture`) with Storylight CLOSED: what the instance's debug flags cost a viewport's
    /// start-up, on this machine's own GPU. A debug build's default instance has the debug layer and unoptimised shader compiles on; a
    /// release build's does not. Alternates the two, so the first run's cold driver cache shows apart from the flags' own cost.
    #[test]
    #[ignore = "a probe: needs the GPU, prints timings; run by hand with Storylight closed"]
    fn probe_what_the_debug_flags_cost_the_viewports_start_up() {
        let release_like = wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL;
        let debugging = wgpu::InstanceFlags::debugging();
        for round in 1..=2 {
            for (name, flags) in [("release-like flags", release_like), ("debugging flags", debugging)] {
                let Ok(vp) = Viewport::offscreen_with_flags(64, 64, wgpu::TextureFormat::Rgba8Unorm, flags) else {
                    no_gpu("DX12 adapter");
                    return;
                };
                eprintln!("PROBE round {round} {name}: {}", init_report(&vp.init_stages, vp.init_total_ms));
            }
        }
    }

    /// #969: a real viewport (needs a GPU) records every stage of its start-up, the passes one by one, and the histogram's compile reports
    /// itself from its own thread when it ends.
    #[test]
    fn a_viewport_records_every_stage_of_its_start_up() {
        let seen = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
        {
            let seen = seen.clone();
            set_init_stage_hook(move |s| seen.lock().unwrap().push(s.name.clone()));
        }
        let Ok(vp) = Viewport::new_offscreen(64, 64, wgpu::TextureFormat::Rgba8Unorm) else {
            no_gpu("DX12 adapter");
            return;
        };
        let names: Vec<&str> = vp.init_stages.iter().map(|s| s.name.as_str()).collect();
        let want = ["instance + surface", "adapter", "device", "surface configure", "display pipeline", "buffers and textures", "demosaic pass", "denoise pass", "mip pass", "convert pass", "base pass"];
        let mut at = 0;
        for w in want {
            let i = names[at..].iter().position(|n| n.starts_with(w)).unwrap_or_else(|| panic!("no stage {w:?} (in order) in {names:?}"));
            at += i + 1;
        }
        // an offscreen viewport (an export's) never builds a histogram pass (`new_offscreen` passes with_histogram = false), so it has no such
        // stage; the old per-lap log recorded a 0 ms "histogram pass" for it that was not a pass at all. A viewport that has one logs it:
        assert!(!names.iter().any(|n| n.starts_with("histogram")), "no histogram stage on an offscreen viewport: {names:?}");
        let with_hist = Viewport::offscreen_with_flags(64, 64, wgpu::TextureFormat::Rgba8Unorm, wgpu::InstanceFlags::debugging()).expect("a second viewport");
        assert!(with_hist.init_stages.iter().any(|s| s.name.starts_with("histogram pass")), "a viewport that builds the histogram pass logs it");
        assert!(init_report(&vp.init_stages, vp.init_total_ms).contains("display pipeline"), "the report names the display pipeline");
        assert!(vp.init_stages.iter().all(|s| s.ms.is_finite() && s.ms >= 0.0));
        let sum: f64 = vp.init_stages.iter().map(|s| s.ms).sum();
        assert!(vp.init_total_ms <= sum + 50.0, "the wall time ({:.0} ms) is not more than the stages added up ({sum:.0} ms)", vp.init_total_ms);
        // the hook heard them too (it is once-per-process, so another test may have set it first: then only the report above is the pin)
        let heard = seen.lock().unwrap().clone();
        assert!(heard.is_empty() || heard.iter().any(|n| n == "adapter"), "{heard:?}");
    }

    /// #349: with the GPU required, a missing adapter fails the test instead of passing it; without, it is a skip.
    #[test]
    #[should_panic(expected = "STORYLIGHT_REQUIRE_GPU")]
    fn a_skipped_gpu_test_fails_when_the_gpu_is_required() {
        skip_or_fail("DX12 adapter", true);
    }

    #[test]
    fn a_skipped_gpu_test_is_a_skip_when_the_gpu_is_not_required() {
        skip_or_fail("DX12 adapter", false);
    }

    /// #1087: with STORYLIGHT_GPU=warp the adapter the tests get is the software one (a run without the switch checks nothing here).
    #[test]
    fn the_warp_switch_gives_the_software_adapter() {
        if !software_adapter_requested() {
            return;
        }
        let instance = dxc::dx12_instance();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: software_adapter_requested(),
        }))
        .expect("WARP is part of Windows: an adapter is always there");
        let info = adapter.get_info();
        assert!(matches!(info.device_type, wgpu::DeviceType::Cpu), "{info:?}");
    }

    fn gpu_device() -> Option<(wgpu::Device, wgpu::Queue)> {
        let instance = dxc::dx12_instance(); // DX12, DXC when a verified pair is found, no DEBUG shader flags (dxc.rs, #969)
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: None,
            force_fallback_adapter: software_adapter_requested(),
        }))
        .ok()?;
        pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("test-device"),
            required_limits: wgpu::Limits {
                max_texture_dimension_2d: 16384,
                ..Default::default()
            }
            .using_resolution(adapter.limits()),
            ..Default::default()
        }))
        .ok()
    }

    /// The display shader is only built by `Viewport::new`, which needs a real
    /// window, so a WGSL mistake in it used to surface only when the app
    /// opened Develop. Compile it here, the same way, and fail on any
    /// validation error.
    #[test]
    fn display_shader_compiles() {
        let Some((device, _queue)) = gpu_device() else {
            eprintln!("no GPU adapter; skipping");
            return;
        };
        let source = format!(
            "{}\n{}",
            include_str!("shaders/pipeline_common.wgsl"),
            include_str!("shaders/display.wgsl"),
        );
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let _ = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("display-test"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let err = pollster::block_on(device.pop_error_scope());
        assert!(err.is_none(), "display.wgsl failed to compile: {err:?}");
    }

    /// The display pipeline as `Viewport::new` builds it: every binding the
    /// shader declares must be in the layout with the matching type, or
    /// Develop fails to start.
    #[test]
    fn display_pipeline_matches_its_bind_layout() {
        let Some((device, _queue)) = gpu_device() else {
            eprintln!("no GPU adapter; skipping");
            return;
        };
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let _ = display_pipeline(&device, wgpu::TextureFormat::Bgra8Unorm);
        let err = pollster::block_on(device.pop_error_scope());
        assert!(err.is_none(), "display pipeline failed validation: {err:?}");
    }

    // Float positions in the Params uniform that the tests set:
    // `Viewport::write_params` packs the fields in the order the `Params`
    // struct in pipeline_common.wgsl declares them, four to a row. The
    // `each_*_index_*` tests pin most of them against the shader (the contrast
    // and orientation tests pin Contrast and Orientation);
    // `write_params_packs_*` pins all of them against `write_params`.
    const P_EXPOSURE: usize = 0;
    const P_CONTRAST: usize = 1;
    /// The EXIF orientation, 1..8.
    const P_ORIENTATION: usize = 4;
    const P_TEMP: usize = 5;
    const P_TINT: usize = 6;
    const P_SATURATION: usize = 7;
    const P_VIBRANCE: usize = 8;
    const P_HIGHLIGHTS: usize = 9;
    const P_SHADOWS: usize = 10;
    const P_WHITES: usize = 11;
    const P_BLACKS: usize = 12;
    const P_CURVE_HIGHLIGHTS: usize = 13;
    const P_CURVE_LIGHTS: usize = 14;
    const P_CURVE_DARKS: usize = 15;
    const P_CURVE_SHADOWS: usize = 16;
    const P_VIGNETTE_AMOUNT: usize = 17;
    const P_VIGNETTE_MIDPOINT: usize = 18;
    const P_VIGNETTE_FEATHER: usize = 19;
    const P_VIGNETTE_ROUNDNESS: usize = 20;
    // Floats 21 and 22 are unused padding; 23 is the preview flag.
    const P_TEXTURE: usize = 24;
    const P_CLARITY: usize = 25;
    const P_DEHAZE: usize = 26;
    /// The slider the UI calls Encrisp (`dehaze_adaptive` in the shader).
    const P_ENCRISP: usize = 27;

    /// Render the real display pipeline offscreen over a `w`×`h` grey image
    /// (one value per pixel), at 1:1, with every edit neutral except
    /// `sharpen` (amount, radius u, radius v, masking). Returns the linear
    /// value of each output pixel (the shader's sRGB encode undone). Not a
    /// raw, so no default look.
    fn render_grey(device: &wgpu::Device, queue: &wgpu::Queue, grey: &[f32], w: u32, h: u32, sharpen: [f32; 4]) -> Vec<f32> {
        render_grey_flags(device, queue, grey, w, h, sharpen, 0)
    }

    /// [`render_grey`] with the geometry flags (`geom.w`) set to `flags`.
    fn render_grey_flags(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        grey: &[f32],
        w: u32,
        h: u32,
        sharpen: [f32; 4],
        flags: i32,
    ) -> Vec<f32> {
        let rgb: Vec<[f32; 3]> = grey.iter().map(|&g| [g; 3]).collect();
        render_rgb_flags(device, queue, &rgb, w, h, sharpen, flags).into_iter().map(|p| p[0]).collect()
    }

    /// The same over a colour image: linear RGB in, linear RGB out.
    fn render_rgb_flags(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgb: &[[f32; 3]],
        w: u32,
        h: u32,
        sharpen: [f32; 4],
        flags: i32,
    ) -> Vec<[f32; 3]> {
        render_rgb_ev(device, queue, rgb, w, h, sharpen, flags, 0.0)
    }

    /// [`render_rgb_flags`] with Exposure at `ev` stops.
    #[allow(clippy::too_many_arguments)]
    fn render_rgb_ev(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgb: &[[f32; 3]],
        w: u32,
        h: u32,
        sharpen: [f32; 4],
        flags: i32,
        ev: f32,
    ) -> Vec<[f32; 3]> {
        render_rgb_with(device, queue, rgb, w, h, sharpen, flags, &[(P_EXPOSURE, ev)])
    }

    /// [`render_rgb_flags`] with any Params floats set: `overrides` are
    /// (float index, value) pairs written over the neutral Params, by the
    /// `P_*` positions above. The source is a single mip level, so Texture
    /// and Clarity do nothing here, Dehaze loses its local-contrast part (its
    /// pull-down and haze blend still run), and Encrisp's atmosphere and
    /// dark-channel estimates, which read blurred mip levels, come back as the
    /// pixel itself, so its pictures do not match the app.
    #[allow(clippy::too_many_arguments)]
    fn render_rgb_with(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgb: &[[f32; 3]],
        w: u32,
        h: u32,
        sharpen: [f32; 4],
        flags: i32,
        overrides: &[(usize, f32)],
    ) -> Vec<[f32; 3]> {
        render_rgb_shown(device, queue, rgb, w, h, (w, h), 1, sharpen, flags, overrides)
    }

    /// [`render_rgb_with`] over a picture with `levels` mip levels (a whole
    /// chain is `mip_count_for(w, h)`), drawn into an `out`-sized target so
    /// that it is shown minified, as in an easel smaller than the photo (or
    /// magnified, in a larger one). The picture fills the target, so `out` has
    /// the aspect of the picture as displayed: `h`/`w` when an orientation
    /// override (`P_ORIENTATION`) of 5 to 8 turns it.
    #[allow(clippy::too_many_arguments)]
    fn render_rgb_shown(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        rgb: &[[f32; 3]],
        w: u32,
        h: u32,
        out: (u32, u32),
        levels: u32,
        sharpen: [f32; 4],
        flags: i32,
        overrides: &[(usize, f32)],
    ) -> Vec<[f32; 3]> {
        let format = wgpu::TextureFormat::Rgba16Float;
        let (layout, pipeline) = display_pipeline(device, format);
        let texture = |label, usage, (tw, th): (u32, u32), mips| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d { width: tw, height: th, depth_or_array_layers: 1 },
                mip_level_count: mips,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage,
                view_formats: &[],
            })
        };
        let img = texture(
            "test-img",
            wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_DST,
            (w, h),
            levels,
        );
        let pixels: Vec<half::f16> =
            rgb.iter().flat_map(|&[r, g, b]| [r, g, b, 1.0]).map(half::f16::from_f32).collect();
        queue.write_texture(
            img.as_image_copy(),
            bytemuck::cast_slice(&pixels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        if levels > 1 {
            build_mips(device, &MipGenPass::new(device), &img, w, h, levels, queue);
        }
        let target = texture(
            "test-target",
            wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            out,
            1,
        );
        let no_base = no_base_view(device, queue);
        let no_rasters = rasters_texture(device);
        let no_rasters_hi = hi_rasters_texture(device);
        let no_lr = lr_table_view(device, queue);
        let no_fade = fade_texture(device).1;
        let no_masks = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-no-masks"),
            size: (masks::BUFFER_FLOATS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&no_masks, 0, bytemuck::cast_slice(&masks::pack(&[])));
        let no_detail = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("test-no-detail"),
                size: wgpu::Extent3d { width: 1, height: 1, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });

        // Neutral Params, row by row as in pipeline_common.wgsl.
        let mut p = [0.0f32; PARAMS_FLOATS];
        p[2..4].copy_from_slice(&[1.0, 1.0]); // letterbox scale: fill
        p[4] = 1.0; // orientation 1
        p[28..32].copy_from_slice(&[0.0, 0.0, 1.0, 1.0]); // crop: whole frame
        p[32..36].copy_from_slice(&[1.0, 0.0, out.0 as f32 / out.1 as f32, flags as f32]); // geom: no straighten
        p[36..40].copy_from_slice(&[0.0, 0.0, 1.0, 1.0]); // view: whole frame
        p[56..60].copy_from_slice(&sharpen);
        for &(index, value) in overrides {
            p[index] = value;
        }
        let params = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-params"),
            size: (PARAMS_FLOATS * 4) as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer(&params, 0, bytemuck::cast_slice(&p));
        let img_view = img.create_view(&Default::default());
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("test-display-bind"),
            layout: &layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&img_view) },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::Sampler(&sampler) },
                wgpu::BindGroupEntry { binding: 2, resource: params.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&no_detail) },
                wgpu::BindGroupEntry { binding: 4, resource: wgpu::BindingResource::TextureView(&img_view) },
                wgpu::BindGroupEntry { binding: 5, resource: wgpu::BindingResource::TextureView(&no_base) },
                wgpu::BindGroupEntry { binding: 6, resource: no_masks.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 7, resource: wgpu::BindingResource::TextureView(&no_rasters.1) },
                wgpu::BindGroupEntry { binding: 11, resource: wgpu::BindingResource::TextureView(&no_rasters_hi.1) },
                wgpu::BindGroupEntry { binding: 8, resource: wgpu::BindingResource::TextureView(&no_lr) },
                wgpu::BindGroupEntry { binding: 9, resource: wgpu::BindingResource::TextureView(&no_fade) },
                wgpu::BindGroupEntry { binding: 10, resource: wgpu::BindingResource::TextureView(&no_base) },
            ],
        });

        let (out_w, out_h) = out;
        let row_bytes = out_w * 8;
        let padded = (row_bytes + 255) & !255;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-readback"),
            size: (padded * out_h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let target_view = target.create_view(&Default::default());
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("test-display"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target_view,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::BLACK), store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            for _ in 0..TEST_DRAWS.with(|d| d.get()) {
                pass.draw(0..3, 0..1);
            }
        }
        encoder.copy_texture_to_buffer(
            target.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(out_h) },
            },
            wgpu::Extent3d { width: out_w, height: out_h, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map readback"));
        device.poll(wgpu::PollType::Wait).expect("poll");
        let mapped = slice.get_mapped_range();
        let mut shown = Vec::with_capacity((out_w * out_h) as usize);
        for y in 0..out_h {
            let row = &mapped[(y * padded) as usize..(y * padded + row_bytes) as usize];
            for px in bytemuck::cast_slice::<u8, half::f16>(row).chunks_exact(4) {
                let dec = |v: f32| if v <= 0.040_45 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
                shown.push([dec(px[0].to_f32()), dec(px[1].to_f32()), dec(px[2].to_f32())]);
            }
        }
        shown
    }

    /// Each `P_*` position above is the Params float the shader reads for its own
    /// slider (#504). The tests set floats by hand, so a position that is off by
    /// one, or a `Params` struct that was reordered, makes a test (or a
    /// `slider_strips` picture) move a neighbour's slider without anything failing.
    /// One row per slider: the amounts to try (what the UI sends, the slider
    /// over 100) and what that slider alone does to a linear colour, from the
    /// shader's maths. A row is drawn over the same probe colours with every
    /// other float neutral, and every probe has to come out as the row says: the
    /// slider moves the probes it acts on and leaves the rest alone, so a
    /// position that reaches a neighbour's float is wrong on some probe of its
    /// own row. Highlights and Whites overlap by design, so they are told apart
    /// by 0.5 (Whites does nothing there) and by their strengths. Dehaze and
    /// Encrisp are drawn at -100, where each blends towards its own haze colour;
    /// a single mip level makes Encrisp's atmosphere the pixel itself. Every
    /// wrong row is listed at once. Texture and Clarity have a table of their own
    /// below; Contrast and Orientation are pinned by the tests that draw them.
    #[test]
    fn each_params_index_moves_its_own_slider() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        type Colour = [f32; 3];
        struct Row {
            name: &'static str,
            index: usize,
            amounts: &'static [f32],
            /// The colour `c` as it comes out at `amount`, before the clamp to 0..1.
            want: fn(f32, Colour) -> Colour,
        }
        fn scale(c: Colour, g: Colour) -> Colour {
            [c[0] * g[0], c[1] * g[1], c[2] * g[2]]
        }
        fn toward(c: Colour, target: Colour, share: f32) -> Colour {
            [0, 1, 2].map(|k| c[k] + (target[k] - c[k]) * share)
        }
        // Each channel's distance from the colour's luma, times `k`: Saturation and
        // Vibrance, with a different `k`.
        fn about_luma(c: Colour, k: f32) -> Colour {
            let l = luma_of(c);
            c.map(|v| l + (v - l) * k)
        }
        // How much of the parametric curve's band (0 highlights, 1 lights, 2 darks,
        // 3 shadows) acts at luma `l`; `curve` is the colour with that band at `amount`.
        fn band(which: usize, l: f32) -> f32 {
            let l = l.clamp(0.0, 1.0);
            match which {
                0 => smoothstep01(0.6, 1.0, l),
                1 => smoothstep01(0.35, 0.65, l) * (1.0 - smoothstep01(0.65, 0.9, l)),
                2 => smoothstep01(0.0, 0.3, l) * (1.0 - smoothstep01(0.3, 0.6, l)),
                _ => 1.0 - smoothstep01(0.0, 0.35, l),
            }
        }
        fn curve(c: Colour, which: usize, amount: f32) -> Colour {
            c.map(|v| v * (0.8 * amount * band(which, luma_of(c))).exp2())
        }
        const BOTH: &[f32] = &[1.0, -1.0];
        let rows = [
            Row { name: "Exposure", index: P_EXPOSURE, amounts: BOTH, want: |a, c| c.map(|v| v * a.exp2()) },
            Row { name: "Temp", index: P_TEMP, amounts: BOTH, want: |a, c| scale(c, [1.0 + 0.3 * a, 1.0, 1.0 - 0.3 * a]) },
            Row { name: "Tint", index: P_TINT, amounts: BOTH, want: |a, c| scale(c, [1.0 + 0.045 * a, 1.0 - 0.3 * a, 1.0 + 0.045 * a]) },
            Row { name: "Saturation", index: P_SATURATION, amounts: BOTH, want: |a, c| about_luma(c, 1.0 + a) },
            Row {
                name: "Vibrance",
                index: P_VIBRANCE,
                amounts: BOTH,
                want: |a, c| {
                    let (hi, lo) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
                    let chroma = if hi > 1e-4 { (hi - lo) / hi } else { 0.0 };
                    about_luma(c, 1.0 + a * (1.0 - chroma))
                },
            },
            Row {
                name: "Highlights",
                index: P_HIGHLIGHTS,
                amounts: BOTH,
                want: |a, c| c.map(|v| v * (1.2 * a * smoothstep01(0.35, 1.0, luma_of(c))).exp2()),
            },
            Row {
                name: "Shadows",
                index: P_SHADOWS,
                amounts: BOTH,
                want: |a, c| c.map(|v| v * (1.2 * a * (1.0 - smoothstep01(0.0, 0.55, luma_of(c)))).exp2()),
            },
            Row {
                name: "Whites",
                index: P_WHITES,
                amounts: BOTH,
                want: |a, c| c.map(|v| v * (1.0 + 0.6 * a * smoothstep01(0.5, 1.0, luma_of(c)))),
            },
            Row {
                name: "Blacks",
                index: P_BLACKS,
                amounts: BOTH,
                want: |a, c| c.map(|v| v + 0.12 * a * (1.0 - smoothstep01(0.0, 0.35, luma_of(c)))),
            },
            Row { name: "Curve highlights", index: P_CURVE_HIGHLIGHTS, amounts: BOTH, want: |a, c| curve(c, 0, a) },
            Row { name: "Curve lights", index: P_CURVE_LIGHTS, amounts: BOTH, want: |a, c| curve(c, 1, a) },
            Row { name: "Curve darks", index: P_CURVE_DARKS, amounts: BOTH, want: |a, c| curve(c, 2, a) },
            Row { name: "Curve shadows", index: P_CURVE_SHADOWS, amounts: BOTH, want: |a, c| curve(c, 3, a) },
            Row { name: "Dehaze", index: P_DEHAZE, amounts: &[-1.0], want: |a, c| toward(c, [0.9, 0.92, 0.97], -0.35 * 0.22 * a) },
            Row {
                name: "Encrisp",
                index: P_ENCRISP,
                amounts: &[-1.0],
                want: |a, c| toward(c, c.map(|v| (1.35 * v).clamp(0.15, 1.0)), -0.5 * a),
            },
        ];

        // Black, greys from deep shadow to white (0.3 and 0.65 are where the curve's darks and
        // lights peak, 0.5 is where Highlights acts and Whites does not), a muted colour and
        // a fully saturated one (which Vibrance spares and Saturation does not).
        let probes: [Colour; 11] = [
            [0.0; 3],
            [0.02; 3],
            [0.05; 3],
            [0.18; 3],
            [0.3; 3],
            [0.5; 3],
            [0.65; 3],
            [0.8; 3],
            [1.0; 3],
            [0.3, 0.22, 0.18],
            [0.4, 0.0, 0.0],
        ];
        let show = |c: Colour| format!("({:.3}, {:.3}, {:.3})", c[0], c[1], c[2]);
        let render = |index: usize, amount: f32| {
            render_rgb_with(&device, &queue, &probes, probes.len() as u32, 1, [0.0; 4], 0, &[(index, amount)])
        };
        let mut wrong = Vec::new();
        for (c, got) in probes.iter().zip(render(P_EXPOSURE, 0.0)) {
            if (0..3).any(|k| (got[k] - c[k]).abs() > 1e-4 + 0.005 * c[k]) {
                wrong.push(format!("neutral Params: probe {} came out {}", show(*c), show(got)));
            }
        }
        for row in &rows {
            for &amount in row.amounts {
                let want: Vec<Colour> = probes.iter().map(|&c| (row.want)(amount, c).map(|v| v.clamp(0.0, 1.0))).collect();
                // A row that asks for no change anywhere would pass whatever it is wired to.
                if probes.iter().zip(&want).all(|(c, w)| (0..3).all(|k| (w[k] - c[k]).abs() <= 0.01)) {
                    wrong.push(format!("{} {amount:+}: the row asks for no change on any probe", row.name));
                    continue;
                }
                let got = render(row.index, amount);
                let off: Vec<usize> = (0..probes.len())
                    .filter(|&i| (0..3).any(|k| (got[i][k] - want[i][k]).abs() > 1e-4 + 0.005 * want[i][k]))
                    .collect();
                if let Some(&i) = off.first() {
                    wrong.push(format!(
                        "{} {amount:+} (float {}): {} of {} probes wrong, e.g. {} came out {}, wanted {}",
                        row.name,
                        row.index,
                        off.len(),
                        probes.len(),
                        show(probes[i]),
                        show(got[i]),
                        show(want[i]),
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "a Params float does not move its own slider:\n{}", wrong.join("\n"));
    }

    /// #616: a higher vignette Midpoint starts the shading farther from the centre, so it shades LESS of the frame (Lightroom's Midpoint;
    /// the row said "Spread, how far in the shading reaches", the opposite). Drawn on a flat grey, Amount -100: the share of pixels the
    /// shading touches, and the mean, at Midpoint 20 and 80 (Develop's 0 to 100 is the float's 0 to 1).
    #[test]
    fn a_higher_vignette_midpoint_shades_less_of_the_frame() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (side, grey) = (33u32, 0.4f32);
        let flat = vec![[grey; 3]; (side * side) as usize];
        let draw = |midpoint: f32| -> Vec<f32> {
            render_rgb_with(&device, &queue, &flat, side, side, [0.0; 4], 0, &[(P_VIGNETTE_AMOUNT, -1.0), (P_VIGNETTE_MIDPOINT, midpoint), (P_VIGNETTE_FEATHER, 0.5)])
                .into_iter()
                .map(|p| p[1])
                .collect()
        };
        let (low, high) = (draw(0.2), draw(0.8));
        let shaded = |v: &[f32]| v.iter().filter(|&&x| x < grey - 0.01).count();
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        assert!(shaded(&high) < shaded(&low), "Midpoint 80 shades fewer pixels than 20: {} against {}", shaded(&high), shaded(&low));
        assert!(mean(&high) > mean(&low), "...and leaves the frame lighter: mean {} against {}", mean(&high), mean(&low));
        assert!(shaded(&low) > 0 && (low[(side * side / 2) as usize] - grey).abs() < 0.01, "the shading is in the corners, the centre is untouched");
    }

    /// The four vignette floats each shape their own part of the vignette
    /// (#504). They need a picture of their own: the shading depends on where a
    /// pixel is, and with Amount at 0 nothing shows, so every row but the first
    /// two sets Amount to -100 as well. A flat grey 33×33 is drawn 1:1 for each
    /// row and compared, pixel by pixel, with the shading the shader gives. A
    /// row writes only the floats it needs (0 is the neutral value, and an
    /// unwritten float reads 0), and each slider's own value is one that makes
    /// the picture differ from the one without it, so a float that is not
    /// reached shows. Roundness at 0 is neutral, so it is tried at -100 and +100.
    #[test]
    fn each_vignette_index_shapes_its_own_part_of_the_vignette() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        // The factor the display shader gives the pixel at frame position `t` (0..1 across
        // and down) for [amount, midpoint, feather, roundness].
        fn shading(t: [f32; 2], s: [f32; 4]) -> f32 {
            let [amount, midpoint, feather, roundness] = s;
            let p = t.map(|v| (v - 0.5) * 2.0);
            let n = 4.0 - 2.0 * (roundness * 0.5 + 0.5).clamp(0.0, 1.0);
            let d = (p[0].abs().powf(n) + p[1].abs().powf(n)).powf(1.0 / n);
            let start = 0.2 + 1.2 * midpoint.clamp(0.0, 1.0);
            let soft = feather.max(0.01) * 0.9;
            1.0 + amount * smoothstep01(start - soft, start + soft, d)
        }
        // (row, the slider it is about: 0 Amount, 1 Midpoint, 2 Feather, 3 Roundness,
        // [amount, midpoint, feather, roundness])
        let rows: [(&str, usize, [f32; 4]); 8] = [
            ("Amount -100", 0, [-1.0, 0.0, 0.0, 0.0]),
            ("Amount +100", 0, [1.0, 0.0, 0.0, 0.0]),
            ("Midpoint 50", 1, [-1.0, 0.5, 0.0, 0.0]),
            ("Midpoint 75", 1, [-1.0, 0.75, 0.0, 0.0]),
            ("Feather 50", 2, [-1.0, 0.0, 0.5, 0.0]),
            ("Feather 100", 2, [-1.0, 0.0, 1.0, 0.0]),
            ("Roundness -100", 3, [-1.0, 1.0, 0.5, -1.0]),
            ("Roundness +100", 3, [-1.0, 1.0, 0.5, 1.0]),
        ];
        let indices = [P_VIGNETTE_AMOUNT, P_VIGNETTE_MIDPOINT, P_VIGNETTE_FEATHER, P_VIGNETTE_ROUNDNESS];
        let (side, grey) = (33u32, 0.4f32);
        let flat = vec![[grey; 3]; (side * side) as usize];
        let picture = |s: [f32; 4]| -> Vec<f32> {
            (0..side * side)
                .map(|i| grey * shading([((i % side) as f32 + 0.5) / side as f32, ((i / side) as f32 + 0.5) / side as f32], s))
                .collect()
        };
        let mut wrong = Vec::new();
        for (name, slider, s) in rows {
            let want = picture(s);
            let mut without = s;
            without[slider] = 0.0;
            if want.iter().zip(picture(without)).all(|(a, b)| (a - b).abs() <= 0.02) {
                wrong.push(format!("{name}: its own float changes nothing in the picture, so the row shows nothing"));
                continue;
            }
            let written: Vec<(usize, f32)> = (0..4).filter(|&k| s[k] != 0.0).map(|k| (indices[k], s[k])).collect();
            let got = render_rgb_with(&device, &queue, &flat, side, side, [0.0; 4], 0, &written);
            let off: Vec<usize> = (0..want.len()).filter(|&i| (got[i][1] - want[i]).abs() > 1e-4 + 0.005 * want[i]).collect();
            if let Some(&i) = off.first() {
                wrong.push(format!(
                    "{name}: {} of {} pixels are not the shader's shading, e.g. ({}, {}) came out {:.3}, wanted {:.3}",
                    off.len(),
                    want.len(),
                    i as u32 % side,
                    i as u32 / side,
                    got[i][1],
                    want[i],
                ));
            }
        }
        assert!(wrong.is_empty(), "a vignette float does not shape its own part of the vignette:\n{}", wrong.join("\n"));
    }

    /// Texture and Clarity read the mip chain, so they get a picture with one
    /// and a table of their own (#504). A 16×16 checkerboard of 0.25 and 0.35 is
    /// drawn 1:1 with its whole chain. Every level from the second up is the
    /// plain mean, 0.3, so each pixel's ratio to its blur is (pixel + 0.003) /
    /// (0.3 + 0.003) whichever level a slider reads, and Texture raises it to
    /// Texture's gain times the amount, Clarity to the amount times its midtone weight. The two
    /// sliders differ on every pixel, so a float that reaches the other (or
    /// Dehaze, which reads the same blur) is wrong.
    #[test]
    fn each_texture_and_clarity_index_moves_its_own_slider() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let side = 16u32;
        let rgb: Vec<[f32; 3]> = (0..side * side).map(|i| [if (i % side + i / side) % 2 == 0 { 0.25 } else { 0.35 }; 3]).collect();
        let ratio = |v: f32| (v + 0.003) / (0.3 + 0.003);
        // The weight Clarity gives a pixel: a triangle on the square root of its luma.
        let midtone = |v: f32| (1.0 - (2.0 * v.sqrt() - 1.0).abs()).clamp(0.0, 1.0);
        // (slider, its float, the power of the ratio per unit of amount at a pixel). Texture's two sides have a gain of their own (#799, #823).
        let neg_gain = crate::tests::texture::constant("TEXTURE_NEG_GAIN");
        let pos_gain = crate::tests::texture::constant("TEXTURE_GAIN");
        let rows: [(&str, usize, &dyn Fn(f32, f32) -> f32); 2] =
            [("Texture", P_TEXTURE, &|_, amount| if amount > 0.0 { pos_gain } else { neg_gain }), ("Clarity", P_CLARITY, &|v, _| midtone(v))];
        let mut wrong = Vec::new();
        for (name, index, power) in rows {
            for amount in [1.0f32, -1.0] {
                let levels = mip_count_for(side, side);
                let got = render_rgb_shown(&device, &queue, &rgb, side, side, (side, side), levels, [0.0; 4], 0, &[(index, amount)]);
                let want = |v: f32| v * ratio(v).powf(amount * power(v, amount));
                let off = rgb.iter().zip(&got).filter(|&(c, g)| (g[1] - want(c[1])).abs() > 1e-4 + 0.005 * want(c[1])).count();
                if off > 0 {
                    wrong.push(format!(
                        "{name} {amount:+} (float {index}): {off} of {} pixels wrong, 0.25 came out {:.3} (wanted {:.3}), \
                         0.35 came out {:.3} (wanted {:.3})",
                        rgb.len(),
                        got[0][1],
                        want(0.25),
                        got[1][1],
                        want(0.35),
                    ));
                }
            }
        }
        assert!(wrong.is_empty(), "a Texture or Clarity float does not move its own slider:\n{}", wrong.join("\n"));
    }

    /// `Viewport::write_params` puts each slider's float where its `P_*` position
    /// says (#504), so the pictures the tests above draw by those positions are
    /// the ones the app draws. The tests above pin the positions against the
    /// shader's `Params` struct; this pins them against what `write_params`
    /// writes. Each slider's field gets a value of its own (0.1, 0.2, ...) and
    /// the orientation, which is an argument, gets 3. A compute pass of the
    /// test's own then copies the uniform into a buffer that can be mapped, and
    /// every float has to be the value its position says, so a swapped pair and
    /// a changed expression (`p.texture * 2.0`) both show, with the values.
    #[test]
    fn write_params_packs_each_slider_at_its_p_position() {
        let Some(mut vp) = test_viewport(64, 64) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        let p = &mut vp.params;
        let sliders = [
            (P_EXPOSURE, "exposure_ev", &mut p.exposure_ev),
            (P_CONTRAST, "contrast", &mut p.contrast),
            (P_TEMP, "temp", &mut p.temp),
            (P_TINT, "tint", &mut p.tint),
            (P_SATURATION, "saturation", &mut p.saturation),
            (P_VIBRANCE, "vibrance", &mut p.vibrance),
            (P_HIGHLIGHTS, "highlights", &mut p.highlights),
            (P_SHADOWS, "shadows", &mut p.shadows),
            (P_WHITES, "whites", &mut p.whites),
            (P_BLACKS, "blacks", &mut p.blacks),
            (P_CURVE_HIGHLIGHTS, "curve_highlights", &mut p.curve_highlights),
            (P_CURVE_LIGHTS, "curve_lights", &mut p.curve_lights),
            (P_CURVE_DARKS, "curve_darks", &mut p.curve_darks),
            (P_CURVE_SHADOWS, "curve_shadows", &mut p.curve_shadows),
            (P_VIGNETTE_AMOUNT, "vignette_amount", &mut p.vignette_amount),
            (P_VIGNETTE_MIDPOINT, "vignette_midpoint", &mut p.vignette_midpoint),
            (P_VIGNETTE_FEATHER, "vignette_feather", &mut p.vignette_feather),
            (P_VIGNETTE_ROUNDNESS, "vignette_roundness", &mut p.vignette_roundness),
            (P_TEXTURE, "texture", &mut p.texture),
            (P_CLARITY, "clarity", &mut p.clarity),
            (P_DEHAZE, "dehaze", &mut p.dehaze),
            (P_ENCRISP, "dehaze_adaptive", &mut p.dehaze_adaptive),
        ];
        let mut want = vec![(P_ORIENTATION, "orientation", 3.0f32)];
        for (n, (index, name, field)) in sliders.into_iter().enumerate() {
            *field = 0.1 * (n + 1) as f32;
            want.push((index, name, *field));
        }
        vp.write_params(3.0, 1.0, 1.0, false, 1.0, &PaneUniform::WHOLE);

        let (device, queue) = (&vp.device, &vp.queue);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("test-params-copy"),
            source: wgpu::ShaderSource::Wgsl(
                "@group(0) @binding(0) var<uniform> p: array<vec4<f32>, 15>;
                 @group(0) @binding(1) var<storage, read_write> o: array<vec4<f32>, 15>;
                 @compute @workgroup_size(15)
                 fn main(@builtin(local_invocation_id) i: vec3<u32>) { o[i.x] = p[i.x]; }"
                    .into(),
            ),
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("test-params-copy"),
            layout: None,
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        let size = (PARAMS_FLOATS * 4) as u64;
        let copy = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-params-copy"),
            size,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-readback"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("test-params-copy"),
            layout: &pipeline.get_bind_group_layout(0),
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: vp.params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: copy.as_entire_binding() },
            ],
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&Default::default());
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &bind, &[]);
            pass.dispatch_workgroups(1, 1, 1);
        }
        encoder.copy_buffer_to_buffer(&copy, 0, &readback, 0, size);
        queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map readback"));
        device.poll(wgpu::PollType::Wait).expect("poll");
        let floats = bytemuck::cast_slice::<u8, f32>(&slice.get_mapped_range()[..]).to_vec();

        let wrong: Vec<String> = want
            .iter()
            .filter(|&&(index, _, value)| floats[index] != value)
            .map(|&(index, name, value)| format!("{name} was set to {value}, but float {index} reads {}", floats[index]))
            .collect();
        assert!(wrong.is_empty(), "write_params and the P_* positions disagree:\n{}", wrong.join("\n"));
    }

    /// Positive Dehaze is variant B, the relative veil (JW, 2026-08-30: "A and B
    /// are fine. I guess B."): the haze in a pixel is a share of its OWN darkest
    /// channel, so a neutral is darkened in proportion to its brightness, and
    /// white stays white. Variant A pulled a mid-grey 0.4 down to about 0.21 at
    /// +100; B takes it to about 0.17. (#364)
    #[test]
    fn positive_dehaze_clears_haze_as_a_share_of_each_pixels_own_darkest_channel() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let rgb: Vec<[f32; 3]> = [0.4f32, 1.0].iter().map(|&g| [g; 3]).collect();
        let out: Vec<f32> = render_rgb_with(&device, &queue, &rgb, 2, 1, [0.0; 4], 0, &[(P_DEHAZE, 1.0)])
            .iter()
            .map(|p| p[1])
            .collect();
        assert!((0.15..=0.19).contains(&out[0]), "a plain grey 0.4 at Dehaze +100 should come out near 0.17 (variant B), came out {}", out[0]);
        assert!(out[1] >= 0.97, "white stays white, came out {}", out[1]);
    }

    /// A raw's Highlights, Whites, Blacks, Shadows and Contrast are Lightroom's measured effect (`lr_tone`, #543),
    /// applied after the default look on what the screen shows: over grey pixels the shader moves each by what the
    /// table says at the grey's display level, within a level and a half. (Before, a raw's Highlights and Whites
    /// were fitted by eye to "+100 lifts the upper mids 20 to 45 levels"; Lightroom's own +80 is 13 to 21.) A plain
    /// picture (a JPEG) keeps its old maths exactly. All in display levels (0-255, sRGB), over single grey pixels.
    #[test]
    fn the_light_sliders_move_a_raw_as_lightroom_does_and_leave_a_jpeg_alone() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let scene = [0.05f32, 0.18, 0.3, 0.5, 0.7, 1.0];
        let rgb: Vec<[f32; 3]> = scene.iter().map(|&g| [g; 3]).collect();
        let level = |lin: f32| {
            let v = lin.clamp(0.0, 1.0);
            255.0 * if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
        };
        let shown = |flags: i32, over: &[(usize, f32)]| -> Vec<f32> {
            render_rgb_with(&device, &queue, &rgb, scene.len() as u32, 1, [0.0; 4], flags, over)
                .iter()
                .map(|p| level(p[1]))
                .collect()
        };
        let base = shown(32, &[]);
        let mut wrong = Vec::new();
        let sliders: [(&str, usize, &crate::lr_tone::Effect); 5] = [
            ("Blacks", P_BLACKS, &crate::lr_tone::BLACKS),
            ("Shadows", P_SHADOWS, &crate::lr_tone::SHADOWS),
            ("Highlights", P_HIGHLIGHTS, &crate::lr_tone::HIGHLIGHTS),
            ("Whites", P_WHITES, &crate::lr_tone::WHITES),
            ("Contrast", P_CONTRAST, &crate::lr_tone::CONTRAST),
        ];
        for (name, index, table) in sliders {
            for v in [-1.0f32, -0.5, 0.5, 1.0] {
                let got = shown(32, &[(index, v)]);
                for (i, g) in scene.iter().enumerate() {
                    // The table is read at the level the grey has without the slider; a grey the slider pushes
                    // into black or white is clipped, so its change is bounded by the room it has.
                    let want = table.at(v, base[i] / 255.0) * 255.0;
                    let want = want.clamp(-base[i], 255.0 - base[i]);
                    let d = got[i] - base[i];
                    if (d - want).abs() > 1.5 {
                        wrong.push(format!("{name} {v:+} at scene {g}: {d:+.1} levels, the table says {want:+.1}"));
                    }
                }
            }
        }
        // A plain picture (no default look): the old maths, unchanged.
        let ss = |a: f32, b: f32, x: f32| {
            let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let plain = |over: &[(usize, f32)]| shown(0, over);
        let hi_plain = plain(&[(P_HIGHLIGHTS, 1.0)]);
        let wh_plain = plain(&[(P_WHITES, 1.0)]);
        let old_h = level(0.5 * (1.2f32 * ss(0.35, 1.0, 0.5)).exp2());
        let old_w = level(0.7 * (1.0 + 0.6 * ss(0.5, 1.0, 0.7)));
        if (hi_plain[3] - old_h).abs() > 0.5 {
            wrong.push(format!("a plain picture's Highlights +100 at 0.5 is {:.1}, the old maths gives {old_h:.1}", hi_plain[3]));
        }
        if (wh_plain[4] - old_w).abs() > 0.5 {
            wrong.push(format!("a plain picture's Whites +100 at 0.7 is {:.1}, the old maths gives {old_w:.1}", wh_plain[4]));
        }
        assert!(wrong.is_empty(), "the Light sliders:
{}", wrong.join("
"));
    }

    thread_local! {
        /// How many times the test renderer draws the picture into its target (the last draw is what is read); more than one only to time a pass.
        static TEST_DRAWS: std::cell::Cell<u32> = const { std::cell::Cell::new(1) };
    }

    /// The uniform rows of [`hsl_grade::HslGrade`] as overrides of the test Params: they start at float 72, after the sharpening row and the badge glyphs (#958).
    fn hsl_overrides(g: &hsl_grade::HslGrade) -> Vec<(usize, f32)> {
        g.rows().iter().enumerate().map(|(i, v)| (72 + i, *v)).collect()
    }

    /// #79: the shader's HSL and colour grading is `HslGrade::apply`, for several panels and colours (display-linear, not a raw so nothing else
    /// moves them), and a panel with every value zero leaves the picture exactly as it was.
    #[test]
    fn the_gpu_hsl_and_grading_match_the_cpu_twin() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let rgb: Vec<[f32; 3]> = vec![
            [0.2, 0.05, 0.03], [0.5, 0.3, 0.1], [0.4, 0.4, 0.05], [0.1, 0.5, 0.1], [0.05, 0.4, 0.4], [0.05, 0.1, 0.6], [0.3, 0.05, 0.5], [0.5, 0.1, 0.4],
            [0.3, 0.3, 0.3], [0.04, 0.04, 0.04], [0.8, 0.75, 0.7], [0.18, 0.2, 0.17],
        ];
        let n = rgb.len() as u32;
        let mut panels: Vec<(&str, hsl_grade::HslGrade)> = Vec::new();
        let mut g = hsl_grade::HslGrade::default();
        g.hue = [0.6, -0.4, 0.5, -0.7, 0.3, 0.8, -0.5, 0.4];
        panels.push(("hue", g));
        let mut g = hsl_grade::HslGrade::default();
        g.sat = [0.3, -0.5, 0.4, -0.8, 0.2, -0.3, 0.5, -0.2];
        panels.push(("saturation", g));
        let mut g = hsl_grade::HslGrade::default();
        g.lum = [0.4, -0.3, 0.5, -0.6, 0.2, -0.8, 0.3, -0.4];
        panels.push(("luminance", g));
        let mut g = hsl_grade::HslGrade::default();
        g.wheel_hue = [210.0, 40.0, 330.0, 120.0];
        g.wheel_sat = [0.6, 0.4, 0.5, 0.2];
        g.wheel_lum = [-0.3, 0.2, 0.3, -0.1];
        g.blending = 0.7;
        g.balance = -0.3;
        panels.push(("wheels", g));
        let mut g = hsl_grade::HslGrade::default();
        g.hue[3] = 0.5;
        g.sat[5] = -0.4;
        g.lum[0] = 0.3;
        g.wheel_hue = [20.0, 0.0, 200.0, 300.0];
        g.wheel_sat = [0.0, 0.0, 0.4, 0.3];
        g.balance = 0.5;
        g.blending = 0.2;
        panels.push(("both", g));
        let mut wrong = Vec::new();
        let off = render_rgb_with(&device, &queue, &rgb, n, 1, [0.0; 4], 0, &[]);
        let zero = render_rgb_with(&device, &queue, &rgb, n, 1, [0.0; 4], 0, &hsl_overrides(&hsl_grade::HslGrade::default()));
        for i in 0..rgb.len() {
            if off[i] != zero[i] {
                wrong.push(format!("an untouched panel moved pixel {i}: {:?} to {:?}", off[i], zero[i]));
            }
        }
        for (name, g) in &panels {
            assert!(g.active(), "{name}");
            let got = render_rgb_with(&device, &queue, &rgb, n, 1, [0.0; 4], 0, &hsl_overrides(g));
            for (i, c) in rgb.iter().enumerate() {
                let want = g.apply(*c);
                for k in 0..3 {
                    let (a, b) = (got[i][k].clamp(0.0, 1.0), want[k].clamp(0.0, 1.0));
                    if (a - b).abs() > 0.01 + 0.02 * b {
                        wrong.push(format!("{name}, pixel {i} {c:?} channel {k}: gpu {a:.4}, cpu {b:.4}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "the GPU's HSL and grading against the CPU twin:\n{}", wrong.join("\n"));
    }

    /// #79 cost: the HSL and grading pass, measured as the wall time of a display render of a fit-view sized picture with a full panel against none
    /// (printed; the budget is 1 ms a frame and the whole render's setup is in both). Run with --nocapture to read it.
    #[test]
    #[ignore = "a measurement: run alone, `--ignored --test-threads 1 --nocapture`; beside other GPU tests its numbers mean nothing"]
    fn the_hsl_and_grading_pass_costs_little() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (w, h) = (1920u32, 1280u32);
        let rgb: Vec<[f32; 3]> = (0..w * h).map(|i| [0.1 + 0.5 * ((i % w) as f32 / w as f32), 0.2 + 0.3 * ((i / w) as f32 / h as f32), 0.15]).collect();
        let mut g = hsl_grade::HslGrade::default();
        g.hue = [0.3; 8];
        g.sat = [0.2; 8];
        g.lum = [0.1; 8];
        g.wheel_sat = [0.3; 4];
        g.wheel_hue = [10.0, 60.0, 200.0, 300.0];
        let on = hsl_overrides(&g);
        // One draw's GPU time: the render with 1 draw against the same render with 41, over 40 (the setup and the readback cancel).
        let one_draw = |over: &[(usize, f32)]| {
            let run = |draws: u32| {
                TEST_DRAWS.with(|d| d.set(draws));
                let _ = render_rgb_with(&device, &queue, &rgb, w, h, [0.0; 4], 0, over);
                let t = std::time::Instant::now();
                let mut best = f64::MAX;
                for _ in 0..3 {
                    let _ = render_rgb_with(&device, &queue, &rgb, w, h, [0.0; 4], 0, over);
                }
                best = best.min(t.elapsed().as_secs_f64() * 1000.0 / 3.0);
                best
            };
            let (few, many) = (run(1), run(41));
            TEST_DRAWS.with(|d| d.set(1));
            (many - few) / 40.0
        };
        let (a, b) = (one_draw(&[]), one_draw(&on));
        eprintln!("HSL cost: a draw takes {a:.3} ms without, {b:.3} ms with a full panel ({:+.3} ms) at {w}x{h}", b - a);
    }

    /// A raw's Vibrance and Saturation are Lightroom's measured change of HSV saturation (`lr_tone`, #543),
    /// applied after the default look: over coloured pixels of several saturations the shader moves the displayed
    /// saturation by what the table says at the saturation the pixel has without the slider, within 0.03; a
    /// pixel keeps its hue and its brightness.
    #[test]
    fn vibrance_and_saturation_move_a_raw_as_lightroom_does() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        // Scene colours from nearly grey to strongly coloured, at a middling brightness.
        let rgb: Vec<[f32; 3]> = vec![[0.18, 0.17, 0.16], [0.2, 0.16, 0.12], [0.22, 0.14, 0.08], [0.25, 0.12, 0.05], [0.3, 0.1, 0.03]];
        let enc = |lin: f32| {
            let v = lin.clamp(0.0, 1.0);
            if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
        };
        let hsv = |p: &[f32; 3]| -> (f32, f32) {
            let e = [enc(p[0]), enc(p[1]), enc(p[2])];
            let (mx, mn) = (e[0].max(e[1]).max(e[2]), e[0].min(e[1]).min(e[2]));
            ((mx - mn) / mx.max(1e-6), mx)
        };
        let shown = |over: &[(usize, f32)]| render_rgb_with(&device, &queue, &rgb, rgb.len() as u32, 1, [0.0; 4], 32, over);
        let base = shown(&[]);
        let mut wrong = Vec::new();
        for (name, index, table) in [("Vibrance", P_VIBRANCE, &crate::lr_tone::VIBRANCE), ("Saturation", P_SATURATION, &crate::lr_tone::SATURATION)] {
            for v in [-0.6f32, -0.2, 0.4, 0.8] {
                let got = shown(&[(index, v)]);
                for i in 0..rgb.len() {
                    let (s0, m0) = hsv(&base[i]);
                    let (s1, m1) = hsv(&got[i]);
                    let want = table.at_on(&crate::lr_tone::SAT_KNOTS, v, s0).max(-s0).min(1.0 - s0);
                    if ((s1 - s0) - want).abs() > 0.03 {
                        wrong.push(format!("{name} {v:+} on pixel {i} (saturation {s0:.2}): {:+.3}, the table says {want:+.3}", s1 - s0));
                    }
                    if (m1 - m0).abs() > 0.01 {
                        wrong.push(format!("{name} {v:+} on pixel {i}: brightest channel moved {m0:.3} to {m1:.3}"));
                    }
                }
            }
        }
        assert!(wrong.is_empty(), "the colour sliders:\n{}", wrong.join("\n"));
    }

    /// Contrast bends tones about middle grey (scene 0.18). Every step of the
    /// slider must leave a picture, the bottom of it included (-100 must not
    /// send every pixel to that grey), the pivot must stay put, and the
    /// positive side must be the plain power curve pow(c / 0.18, 1 + contrast),
    /// so edits with Contrast of 0 or more render the same (#366).
    #[test]
    fn contrast_keeps_a_picture_at_minus_100_and_pivots_on_middle_grey() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        // 64 greys log-spaced from 0.01 to 1.0 (6.6 stops), then middle grey.
        let ramp: Vec<f32> = (0..64).map(|i| 0.01 * 100f32.powf(i as f32 / 63.0)).collect();
        let rgb: Vec<[f32; 3]> = ramp.iter().chain([&0.18]).map(|&g| [g; 3]).collect();
        let render = |contrast: f32| -> Vec<f32> {
            render_rgb_with(&device, &queue, &rgb, 65, 1, [0.0; 4], 0, &[(P_CONTRAST, contrast)])
                .iter()
                .map(|p| p[1])
                .collect()
        };
        let mut wrong = Vec::new();
        let mut ranges = Vec::new();
        for contrast in [-1.0f32, -0.5, 0.0, 0.5] {
            let out = render(contrast);
            let range = out[63] / out[0];
            ranges.push(range);
            if (out[64] - 0.18).abs() > 0.002 {
                wrong.push(format!("contrast {contrast}: middle grey 0.18 came out {}", out[64]));
            }
            if contrast == -1.0 {
                if !out[..64].windows(2).all(|w| w[1] > w[0]) {
                    wrong.push(format!("contrast -1: the ramp is not increasing (first {}, last {})", out[0], out[63]));
                }
                if range < 2.0 {
                    wrong.push(format!("contrast -1: the ramp spans only x{range} (first {}, last {})", out[0], out[63]));
                }
            }
            if contrast >= 0.0 {
                let bad = ramp.iter().zip(&out).find(|&(&c, &got)| {
                    let want = (0.18 * (c / 0.18).powf(1.0 + contrast)).min(1.0);
                    (got - want).abs() > 1e-4 + 0.005 * want
                });
                if let Some((c, got)) = bad {
                    wrong.push(format!("contrast {contrast}: {c} should follow the power curve, came out {got}"));
                }
            }
        }
        if !ranges.windows(2).all(|w| w[1] > w[0]) {
            wrong.push(format!("the ramp should span more at each step from -100 to +50: {ranges:?}"));
        }
        assert!(wrong.is_empty(), "contrast:\n{}", wrong.join("\n"));
    }

    /// Positive Dehaze must clear haze without crushing the picture (#364): it
    /// used to subtract a fixed veil, so at +50 every tone at or below middle
    /// grey (linear 0.18) went to black. Over a grey ramp: 0 changes nothing,
    /// middle grey stays visible at +50 and +100, the ramp stays strictly
    /// increasing (no tone is merged into black), a plain picture's white stays
    /// white, and a raw (default look on) does not go black either. Negative
    /// Dehaze is the blend toward the veil colour, exactly as before.
    #[test]
    fn dehaze_clears_haze_without_crushing_the_picture() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        // 64 greys log-spaced from 0.01 to 1.0, then middle grey.
        let ramp: Vec<f32> = (0..64).map(|i| 0.01 * 100f32.powf(i as f32 / 63.0)).collect();
        let rgb: Vec<[f32; 3]> = ramp.iter().chain([&0.18]).map(|&g| [g; 3]).collect();
        let render = |dehaze: f32, flags: i32| -> Vec<f32> {
            render_rgb_with(&device, &queue, &rgb, 65, 1, [0.0; 4], flags, &[(P_DEHAZE, dehaze)])
                .iter()
                .map(|p| p[1])
                .collect()
        };
        let mut wrong = Vec::new();
        for (amount, grey_floor) in [(0.5f32, 0.08f32), (1.0, 0.04)] {
            for flags in [0, 32] {
                let out = render(amount, flags);
                let raw = flags != 0;
                // Middle grey: a plain picture keeps at least `grey_floor` of it; a raw
                // goes through the default look, which only lifts it.
                if out[64] < grey_floor {
                    wrong.push(format!("dehaze {amount} flags {flags}: middle grey 0.18 came out {}", out[64]));
                }
                if !out[..64].windows(2).all(|w| w[1] > w[0]) {
                    let at = out[..64].windows(2).position(|w| w[1] <= w[0]).unwrap_or(0);
                    wrong.push(format!(
                        "dehaze {amount} flags {flags}: the ramp stops rising at input {} (out {} then {})",
                        ramp[at], out[at], out[at + 1]
                    ));
                }
                if !raw && out[63] < 0.97 {
                    wrong.push(format!("dehaze {amount}: a plain picture's white 1.0 came out {}", out[63]));
                }
            }
        }
        // 0 changes nothing, on a plain picture.
        let flat = render(0.0, 0);
        if let Some((c, got)) = ramp.iter().zip(&flat).find(|&(&c, &got)| (got - c).abs() > 1e-4 + 0.005 * c) {
            wrong.push(format!("dehaze 0: {c} came out {got}"));
        }
        // Negative: mix(c, veil colour, 0.35 * 0.22 * -amount), G channel (0.92): a fifth of what it was, to match
        // Lightroom's (#543).
        for amount in [-0.5f32, -1.0] {
            let out = render(amount, 0);
            let h = 0.35 * 0.22 * -amount;
            let bad = ramp.iter().zip(&out).find(|&(&c, &got)| {
                let want = c * (1.0 - h) + 0.92 * h;
                (got - want).abs() > 1e-4 + 0.005 * want
            });
            if let Some((c, got)) = bad {
                wrong.push(format!("dehaze {amount}: {c} should blend toward the veil, came out {got}"));
            }
        }
        assert!(wrong.is_empty(), "dehaze:\n{}", wrong.join("\n"));
    }

    /// Texture's top is strong at fit view and never cuts an edge to black (JW,
    /// 2026-08-30: Texture should be "much stronger"; since #823 that strength is the slider's top, +500, and +100 is Lightroom's). A picture of
    /// fine detail (thin dark lines on grey, a 2 px fine texture) is drawn 1:1 with its whole
    /// mip chain, Texture at 0 and at its top: the top must change the picture by clearly
    /// more than the old strength did, thin dark lines must come out darker but
    /// never black (a linear mix with a large gain goes negative at a thin dark
    /// edge and the clamp makes it pure black), and no pixel may be NaN.
    #[test]
    fn texture_is_strong_and_never_cuts_an_edge_to_black() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (w, h) = (128u32, 128u32);
        let wave = |period: f32, at: f32| (std::f32::consts::TAU * at / period).sin();
        let pic: Vec<f32> = (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                // Grey with fine texture, and a thin dark line (3 px) every 32 px.
                let line = if (i % w) % 32 < 3 { -0.25 } else { 0.0 };
                0.35 + 0.01 * (wave(10.0, x) + wave(13.0, y) + wave(5.0, x + y)) + line
            })
            .collect();
        let rgb: Vec<[f32; 3]> = pic.iter().map(|&g| [g; 3]).collect();
        let render = |v: f32| -> Vec<f32> {
            render_rgb_shown(&device, &queue, &rgb, w, h, (w, h), mip_count_for(w, h), [0.0; 4], 0, &[(P_TEXTURE, v)])
                .iter()
                .map(|p| p[1])
                .collect()
        };
        let (off, on, lr) = (render(0.0), render(TEXTURE_MAX), render(1.0));
        assert!(on.iter().all(|v| v.is_finite()), "Texture at its top produced a NaN");
        let inner = |i: usize| (i as u32 % w) >= 8 && (i as u32 % w) < w - 8 && (i as u32 / w) >= 8 && (i as u32 / w) < h - 8;
        let idx: Vec<usize> = (0..pic.len()).filter(|&i| inner(i)).collect();
        let mean_change = idx.iter().map(|&i| (on[i] - off[i]).abs()).sum::<f32>() / idx.len() as f32;
        // The linear mix at gain 0.6, the strength before this was made stronger,
        // changes this picture by about 0.0120 on average.
        assert!(mean_change > 0.0170, "Texture at its top changes the picture by {mean_change} on average; it must be clearly stronger than 0.0120");
        // +100 is Lightroom's strength: it does something, and well under the top.
        let lr_change = idx.iter().map(|&i| (lr[i] - off[i]).abs()).sum::<f32>() / idx.len() as f32;
        assert!(lr_change > 0.002 && lr_change < 0.6 * mean_change, "Texture +100 changes the picture by {lr_change}, the top by {mean_change}");
        // The thin dark lines (their middle column) come out darker, and not black.
        let line_px: Vec<usize> = idx.iter().copied().filter(|&i| (i as u32 % w) % 32 == 1).collect();
        let darker = line_px.iter().filter(|&&i| on[i] < off[i] * 0.85).count();
        assert!(darker * 10 >= line_px.len() * 9, "Texture at its top should darken a thin dark line: {darker} of {} did", line_px.len());
        let floor = line_px.iter().map(|&i| on[i]).fold(f32::MAX, f32::min);
        assert!(floor > 0.003, "a thin dark edge went to {floor}: Texture must not cut an edge to black");
    }

    /// Texture and Clarity must do the same at every zoom (#351). They compare
    /// each pixel with a blur from the mip chain, and the screen draws the pixel
    /// itself from the mip level its minification picks, so a blur at a fixed
    /// level would be the pixel itself in a picture shown four times smaller and
    /// Texture would do nothing there. Q is a 64×64 grey pattern and P is Q
    /// enlarged four times by repeating pixels, so P's mip 2 is Q. Both are
    /// drawn into 64×64 (Q at 1:1, P four times smaller) and Texture must change
    /// them alike, in both directions, and so must Clarity (which reads five
    /// levels up, so only a deep enough chain lets it follow). Q drawn into
    /// 256×256 (four times larger) must still be changed: the screen's mip level
    /// does not go below 0. A 64×32 Q and its 256×128 P, turned by EXIF
    /// orientation 6 into 32×64, must change alike too: the minification is
    /// measured along the texture's own axes, after the turn.
    #[test]
    fn texture_and_clarity_act_the_same_at_every_zoom() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let wave = |period: f32, at: f32| (std::f32::consts::TAU * at / period).sin();
        // A grey pattern `w`×`h`, and the same enlarged four times by repeating pixels.
        let pattern = |w: u32, h: u32| -> Vec<f32> {
            (0..w * h)
                .map(|i| {
                    let (x, y) = ((i % w) as f32, (i / w) as f32);
                    // Fine detail for Texture, and two waves of 32 px (a whole period is what
                    // a 32 px block averages away, half a period is what a 16 px block
                    // keeps) so that Clarity's blur widths, a level apart, give different
                    // answers when the chain is too shallow to follow the screen.
                    0.30 + 0.04 * (wave(10.0, x) + wave(13.0, y) + wave(5.0, x + y)) + 0.07 * (wave(32.0, x) + wave(32.0, y))
                })
                .collect()
        };
        let enlarged = |pic: &[f32], w: u32| -> Vec<f32> {
            let (big, h) = (4 * w, pic.len() as u32 / w);
            (0..big * 4 * h).map(|i| pic[((i / big / 4) * w + i % big / 4) as usize]).collect()
        };
        // How much the slider `param` at `amount` changes each pixel of `pic` (`w`×`h`,
        // EXIF orientation `turn`) drawn into `out`, leaving out `edge` px at every edge.
        let change = |param: usize, pic: &[f32], (w, h): (u32, u32), turn: f32, out: (u32, u32), edge: u32, amount: f32| -> Vec<f32> {
            let render = |value: f32| -> Vec<f32> {
                let rgb: Vec<[f32; 3]> = pic.iter().map(|&g| [g; 3]).collect();
                let overrides = [(param, value), (P_ORIENTATION, turn)];
                render_rgb_shown(&device, &queue, &rgb, w, h, out, mip_count_for(w, h), [0.0; 4], 0, &overrides)
                    .iter()
                    .map(|px| px[1])
                    .collect()
            };
            let (off, on) = (render(0.0), render(amount));
            (edge..out.1 - edge)
                .flat_map(|y| (edge..out.0 - edge).map(move |x| (y * out.0 + x) as usize))
                .map(|i| on[i] - off[i])
                .collect()
        };
        let mean = |v: &[f32]| v.iter().map(|d| d.abs()).sum::<f32>() / v.len() as f32;
        // A mean change of a slider at +1 (`got`) must be the 1:1 picture's (`expected`).
        let assert_alike = |slider: &str, what: &str, expected: f32, got: f32| {
            assert!(expected > 0.004, "{slider} +1 barely changes the 1:1 picture ({expected}), so this test shows nothing");
            assert!(
                (0.8 * expected..=1.25 * expected).contains(&got),
                "{slider} +1 changes the {what} picture by {got} on average, but the 1:1 picture by {expected}"
            );
        };

        let q = pattern(64, 64);
        let p = enlarged(&q, 64);
        let square = |param: usize, pic: &[f32], side: u32, amount: f32| change(param, pic, (side, side), 1.0, (64, 64), 8, amount);
        let (q_up, q_down) = (square(P_TEXTURE, &q, 64, 1.0), square(P_TEXTURE, &q, 64, -1.0));
        let (p_up, p_down) = (square(P_TEXTURE, &p, 256, 1.0), square(P_TEXTURE, &p, 256, -1.0));
        let q_mean = mean(&q_up);
        assert_alike("Texture", "four times smaller", q_mean, mean(&p_up));

        let magnified = mean(&change(P_TEXTURE, &q, (64, 64), 1.0, (256, 256), 32, 1.0));
        assert!(
            magnified > 0.5 * q_mean,
            "Texture +1 changes the picture shown four times larger by {magnified} on average, but at 1:1 by {q_mean}"
        );

        // Clarity reads its blur five levels up, so a shrink of four (two more
        // levels) needs a chain of at least eight levels to follow the screen.
        assert_alike(
            "Clarity",
            "four times smaller",
            mean(&square(P_CLARITY, &q, 64, 1.0)),
            mean(&square(P_CLARITY, &p, 256, 1.0)),
        );

        // The 64×32 pair, turned: what orientation 6 shows of Q is Q turned a
        // quarter, drawn upright into 32×64, which is the 1:1 picture to match.
        let qr = pattern(64, 32);
        let pr = enlarged(&qr, 64);
        let upright: Vec<f32> = (0..32 * 64).map(|i| qr[((31 - i % 32) * 64 + i / 32) as usize]).collect();
        let reference = mean(&change(P_TEXTURE, &upright, (32, 64), 1.0, (32, 64), 8, 1.0));
        let turned_q = mean(&change(P_TEXTURE, &qr, (64, 32), 6.0, (32, 64), 8, 1.0));
        let turned_p = mean(&change(P_TEXTURE, &pr, (256, 128), 6.0, (32, 64), 8, 1.0));
        assert_alike("Texture", "turned at 1:1", reference, turned_q);
        assert_alike("Texture", "turned, four times smaller", reference, turned_p);

        // Texture -1 does the opposite of +1, in each picture and the same way in both,
        // on the pixels where Texture does something at 1:1.
        let busy: Vec<usize> = (0..q_up.len()).filter(|&i| q_up[i].abs() > 0.002).collect();
        let count = |f: &dyn Fn(usize) -> bool| busy.iter().filter(|&&i| f(i)).count();
        let flipped_q = count(&|i| q_up[i] * q_down[i] < 0.0);
        let flipped_p = count(&|i| p_up[i] * p_down[i] < 0.0);
        let alike = count(&|i| p_up[i] * q_up[i] > 0.0);
        let enough = busy.len() * 9 / 10;
        // The negative side reads a coarser blur at a small gain (#799), so on a pixel near the edge of a feature the two sides can disagree about
        // which side of its blur it is on: -1 reverses +1 on the great majority, not nearly all.
        let enough_flipped = busy.len() * 4 / 5;
        assert!(
            flipped_q >= enough_flipped && flipped_p >= enough_flipped && alike >= enough,
            "of the {} pixels Texture moves at 1:1, -1 reverses +1 on {flipped_q} at 1:1 and {flipped_p} shown four \
             times smaller, and +1 moves the small picture the way it moves 1:1 on {alike}",
            busy.len()
        );
    }

    /// Clarity's weight is a triangle on the square root of the luma (#519), so
    /// shadows and ordinary mid-tones get a real share of it and light tones get
    /// less. One 64×64 pattern with the same relative detail at every level
    /// (fine waves and two waves of 32 px, as in the zoom test above) is drawn
    /// without a default look, with its whole mip chain, around linear 0.5,
    /// 0.18 and 0.02, Clarity at 0 and +1. Relative to its own level, the
    /// pattern around 0.5 changes at most 0.9 times what the one around 0.18
    /// does, and the one around 0.02 at least 0.15 times what the 0.18 one
    /// does.
    #[test]
    fn clarity_weights_shadows_and_midtones_not_only_light_tones() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let wave = |period: f32, at: f32| (std::f32::consts::TAU * at / period).sin();
        let side = 64u32;
        // How much each pixel of the pattern around linear `level` changes, as a
        // share of its own value, at Clarity +1 (edges left out).
        let change = |level: f32| -> Vec<f32> {
            let rgb: Vec<[f32; 3]> = (0..side * side)
                .map(|i| {
                    let (x, y) = ((i % side) as f32, (i / side) as f32);
                    let waves = wave(10.0, x) + wave(13.0, y) + wave(5.0, x + y) + wave(32.0, x) + wave(32.0, y);
                    [level * (1.0 + 0.15 * waves); 3]
                })
                .collect();
            let render = |value: f32| -> Vec<f32> {
                let overrides = [(P_CLARITY, value)];
                render_rgb_shown(&device, &queue, &rgb, side, side, (side, side), mip_count_for(side, side), [0.0; 4], 0, &overrides)
                    .iter()
                    .map(|px| px[1])
                    .collect()
            };
            let (off, on) = (render(0.0), render(1.0));
            (8..side - 8)
                .flat_map(|y| (8..side - 8).map(move |x| (y * side + x) as usize))
                .map(|i| (on[i] - off[i]) / off[i])
                .collect()
        };
        let mean = |v: &[f32]| v.iter().map(|d| d.abs()).sum::<f32>() / v.len() as f32;

        let (half_mean, grey_mean, shadow_mean) = (mean(&change(0.5)), mean(&change(0.18)), mean(&change(0.02)));
        assert!(half_mean > 0.01, "Clarity +1 barely changes the pattern around 0.5 ({half_mean}), so this test shows nothing");
        assert!(
            half_mean <= 0.9 * grey_mean,
            "Clarity +1 changes the pattern around linear 0.5 by {half_mean} of its value on average, but the one around 0.18 by {grey_mean}"
        );
        assert!(
            shadow_mean >= 0.15 * grey_mean,
            "Clarity +1 changes the pattern around linear 0.02 by {shadow_mean} of its value on average, but the one around 0.18 by {grey_mean}"
        );
    }

    /// Negative Clarity must soften a bright spot, not blacken it (#519). The
    /// ratio of a bright pixel to its wide blur reaches 5, and a linear mix
    /// toward that ratio at a negative amount goes below zero there, so the
    /// pixel was cut to black. A 64×64 picture at linear 0.04 with 4×4 spots of
    /// 0.3 every 16 px (a mid-tone spot on a dark ground, where the midtone
    /// weight is high) is drawn with Clarity at -1: each spot's centre is
    /// softened (below its Clarity-0 value) but keeps at least a tenth of it
    /// instead of being cut to 0. At +1 it brightens.
    #[test]
    fn negative_clarity_softens_a_bright_spot_instead_of_blackening_it() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let side = 64u32;
        let spot = |x: u32, y: u32| (6..10).contains(&(x % 16)) && (6..10).contains(&(y % 16));
        let rgb: Vec<[f32; 3]> = (0..side * side).map(|i| [if spot(i % side, i / side) { 0.3 } else { 0.04 }; 3]).collect();
        let render = |value: f32| -> Vec<f32> {
            let overrides = [(P_CLARITY, value)];
            render_rgb_shown(&device, &queue, &rgb, side, side, (side, side), mip_count_for(side, side), [0.0; 4], 0, &overrides)
                .iter()
                .map(|px| px[1])
                .collect()
        };
        let (off, soft, hard) = (render(0.0), render(-1.0), render(1.0));
        // The centres of the spots away from the edge of the picture.
        let centres: Vec<usize> = (16..side - 16)
            .flat_map(|y| (16..side - 16).map(move |x| (y, x)))
            .filter(|&(y, x)| (7..=8).contains(&(x % 16)) && (7..=8).contains(&(y % 16)))
            .map(|(y, x)| (y * side + x) as usize)
            .collect();
        assert!(!centres.is_empty());
        let mut wrong = Vec::new();
        for &i in &centres {
            if soft[i] < off[i] / 10.0 || soft[i] >= off[i] {
                wrong.push(format!("pixel {i}: Clarity -1 gives {} against {} at 0", soft[i], off[i]));
            }
            if hard[i] <= off[i] {
                wrong.push(format!("pixel {i}: Clarity +1 gives {} against {} at 0", hard[i], off[i]));
            }
        }
        assert!(wrong.is_empty(), "negative Clarity:\n{}", wrong.join("\n"));
    }

    /// A profile with its own tone curve (Camera Standard and the other
    /// camera-matching DCPs) must not get the default look on top: two
    /// S-curves (review of 0d74819 #1).
    #[test]
    fn only_profiles_without_their_own_curve_get_the_default_look() {
        let neutral = color::ColorProfile::passthrough();
        assert!(gets_base_look(&neutral), "the camera's matrix has no curve");
        let mut with_curve = dcp::Dcp {
            illuminant: [Some(21), None],
            forward_matrix: [Some([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]), None],
            ..Default::default()
        };
        let plain = color::ColorProfile::from_dcp(&with_curve, 0).expect("profile");
        assert!(gets_base_look(&plain), "a DCP without a curve, like Adobe Standard");
        with_curve.tone_curve = Some(vec![[0.0, 0.0], [0.5, 0.6], [1.0, 1.0]]);
        let curved = color::ColorProfile::from_dcp(&with_curve, 0).expect("profile");
        assert!(!gets_base_look(&curved), "a DCP with its own curve");
    }

    /// The shader's default look for a raw (geom.w bit 5) is the CPU's
    /// `base_tone::apply`, and without the bit a value round-trips (a JPEG).
    #[test]
    fn the_default_look_on_the_gpu_matches_the_cpu() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let values = [0.0, 0.002, 0.01, 0.03, 0.0625, 0.12, 0.25, 0.5, 0.8, 1.0, 1.5, 2.5];
        let (w, h) = (values.len() as u32, 1u32);
        let toned = render_grey_flags(&device, &queue, &values, w, h, [0.0; 4], 1 << 5);
        let plain = render_grey_flags(&device, &queue, &values, w, h, [0.0; 4], 0);
        for (i, x) in values.iter().enumerate() {
            let want = base_tone::apply([*x; 3])[0];
            // f16 target, so compare in encoded steps: within one 8-bit level.
            let (g, c) = (base_tone::srgb_encode(toned[i]), base_tone::srgb_encode(want));
            assert!((g - c).abs() < 1.0 / 255.0, "x={x}: gpu {g} cpu {c}");
            assert!((plain[i] - x.min(1.0)).abs() < 0.002, "x={x}: no look, round trip {}", plain[i]);
        }
        // The point of it: above white (1.5 is about 0.6 stop over, 2.5 about 1.3) there is still room: below 1.0 and rising.
        assert!(toned[values.len() - 2] < 1.0 && toned[values.len() - 3] < toned[values.len() - 2]);

        // Colour too: the hue-keeping middle channel and the ProPhoto round
        // trip, which a grey never exercises.
        let colours = [[0.30, 0.12, 0.05], [0.05, 0.20, 0.08], [0.6, 0.9, 1.6], [0.02, 0.03, 0.12]];
        let got = render_rgb_flags(&device, &queue, &colours, colours.len() as u32, 1, [0.0; 4], 1 << 5);
        for (c, g) in colours.iter().zip(&got) {
            let want = base_tone::apply(*c);
            for k in 0..3 {
                let (a, b) = (base_tone::srgb_encode(g[k]), base_tone::srgb_encode(want[k]));
                assert!((a - b).abs() < 1.5 / 255.0, "{c:?} channel {k}: gpu {a} cpu {b}");
            }
        }
    }

    /// Sharpening puts a dark and a light band either side of an edge, leaves
    /// flat areas alone, and with Masking spares a faint step (texture, noise)
    /// while still sharpening a strong one.
    /// A fixed pseudo-random value in -0.5..0.5 for pixel `i` and channel `c`.
    fn speckle(i: u32, c: u32) -> f32 {
        ((i * 7919 + c * 104_729) % 97) as f32 / 96.0 - 0.5
    }

    fn spread(values: &[f32]) -> f32 {
        let mean = values.iter().sum::<f32>() / values.len() as f32;
        (values.iter().map(|v| (v - mean).powi(2)).sum::<f32>() / values.len() as f32).sqrt()
    }

    /// Luminance noise reduction smooths grain in flat areas and leaves a real
    /// edge sharp.
    /// #78: a frame whose shadows carry several times an ordinary frame's noise (JW's _T1A7296, ISO 10000). The old fixed
    /// tolerance read that noise as edges and left almost all of it; the tolerance from the photo's own measured noise removes it
    /// and still keeps a hard edge. (The default table stands for the old fixed tolerance.)
    #[test]
    fn noisy_shadows_are_smoothed_by_the_tolerance_the_photo_measures() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let mut state = 0x9E3779B97F4A7C15u64;
        let mut uniform = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 40) as f32 / (1u64 << 24) as f32
        };
        let n = 128usize;
        // Dark left half (sqrt-brightness 0.12, noise 0.05: four times an ordinary frame's), light right half (0.6, noise 0.01).
        let luma: Vec<f32> = (0..n * n)
            .map(|k| {
                let (level, sigma) = if k % n < n / 2 { (0.12f32, 0.05f32) } else { (0.6, 0.01) };
                let s = (level + sigma * ((0..12).map(|_| uniform()).sum::<f32>() - 6.0)).max(0.0);
                s * s - noise::FLOOR
            })
            .collect();
        let rgb: Vec<[f32; 3]> = luma.iter().map(|&l| [l; 3]).collect();
        let table = noise::measure(&luma, n, n, 1.0);
        assert!(table.spread[1] > 0.04, "the shadows read as noisy: {:?}", table.spread);
        let shaped = DenoisePass::shape([0.6, 0.0]);
        let measured = run_denoise_shaped(&device, &queue, &rgb, n as u32, n as u32, shaped, &table, 1.0);
        let fixed = run_denoise_shaped(&device, &queue, &rgb, n as u32, n as u32, shaped, &noise::NoiseTable::default(), 1.0);
        // Grain left in the dark half, away from the edge and the border.
        let grain = |img: &[[f32; 3]]| -> f32 {
            let vals: Vec<f32> = (4..n - 4).flat_map(|y| (4..n / 2 - 6).map(move |x| (x, y))).map(|(x, y)| (img[y * n + x][1].max(0.0) + noise::FLOOR).sqrt()).collect();
            spread(&vals)
        };
        let before = grain(&rgb);
        let (kept_fixed, kept_measured) = (grain(&fixed) / before, grain(&measured) / before);
        assert!(kept_fixed > 0.8, "the old fixed tolerance leaves nearly all of it: {kept_fixed:.3}");
        assert!(kept_measured < 0.5, "the measured tolerance removes at least half: {kept_measured:.3}");
        // The edge between the halves still holds: the columns either side keep their side's level.
        let column = |img: &[[f32; 3]], x: usize| (4..n - 4).map(|y| (img[y * n + x][1].max(0.0) + noise::FLOOR).sqrt()).sum::<f32>() / (n - 8) as f32;
        assert!(column(&measured, n / 2 - 1) < 0.2 && column(&measured, n / 2) > 0.5, "{} {}", column(&measured, n / 2 - 1), column(&measured, n / 2));
    }

    /// #78 (the Tech Lead's condition 1): ONE noise table per photo, the same for every view. A raw's fit view is a half-size
    /// image whose texels each average a 2 x 2 quad of photosites; the 100 % window is the photosites themselves. Measured from
    /// either, the table is the same per photosite, and noise reduction at the same slider leaves the same share of the grain
    /// in both (within 10 %).
    #[test]
    fn fit_view_and_the_window_leave_the_same_share_of_grain() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        // Gaussian noise in sqrt-brightness, 0.03 per photosite, around 0.5 (band 5 of the table).
        let mut state = 0x2545F4914F6CDD1Du64;
        let mut uniform = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 40) as f32 / (1u64 << 24) as f32
        };
        let (wn, fnn) = (512usize, 256usize);
        let window: Vec<f32> = (0..wn * wn)
            .map(|_| {
                let s = 0.5 + 0.03 * ((0..12).map(|_| uniform()).sum::<f32>() - 6.0);
                s * s - noise::FLOOR
            })
            .collect();
        let fit: Vec<f32> = (0..fnn * fnn)
            .map(|k| {
                let (x, y) = (k % fnn * 2, k / fnn * 2);
                (window[y * wn + x] + window[y * wn + x + 1] + window[(y + 1) * wn + x] + window[(y + 1) * wn + x + 1]) / 4.0
            })
            .collect();
        let (table_w, table_f) = (noise::measure(&window, wn, wn, 1.0), noise::measure(&fit, fnn, fnn, 2.0));
        let (tw, tf) = (table_w.spread[5], table_f.spread[5]);
        assert!((tw - tf).abs() <= 0.10 * tw.max(tf), "the table per photosite is the same from either view: {tw} vs {tf}");
        let grey = |v: &[f32]| -> Vec<[f32; 3]> { v.iter().map(|&l| [l; 3]).collect() };
        // Grain left: the spread of sqrt-brightness over the interior, before and after.
        let grain = |img: &[[f32; 3]], n: usize| -> f32 {
            let vals: Vec<f32> = (4..n - 4).flat_map(|y| (4..n - 4).map(move |x| (x, y))).map(|(x, y)| (img[y * n + x][1].max(0.0) + noise::FLOOR).sqrt()).collect();
            spread(&vals)
        };
        let shaped = DenoisePass::shape([0.5, 0.0]);
        let out_w = run_denoise_shaped(&device, &queue, &grey(&window), wn as u32, wn as u32, shaped, &table_w, 1.0);
        let out_f = run_denoise_shaped(&device, &queue, &grey(&fit), fnn as u32, fnn as u32, shaped, &table_f, 2.0);
        let share_w = grain(&out_w, wn) / grain(&grey(&window), wn);
        let share_f = grain(&out_f, fnn) / grain(&grey(&fit), fnn);
        eprintln!("grain left at Luminance 50: window {share_w:.3}, fit view {share_f:.3}");
        assert!(
            (share_w - share_f).abs() <= 0.10 * share_w.max(share_f),
            "the same share of the grain is left in the window ({share_w:.3}) and in fit view ({share_f:.3})"
        );
    }

    #[test]
    fn luminance_noise_reduction_smooths_grain_but_keeps_edges() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (w, h) = (32u32, 16u32);
        // 0.1 on the left, 0.4 on the right (two stops apart), each with ±8% grain.
        let rgb: Vec<[f32; 3]> = (0..w * h)
            .map(|i| {
                let base = if i % w < 16 { 0.1 } else { 0.4 };
                [base * (1.0 + 0.16 * speckle(i, 0)); 3]
            })
            .collect();
        let plain = rgb.clone();
        let smooth = run_denoise(&device, &queue, &rgb, w, h, [1.0, 0.0]);
        // Flat areas, three or more pixels from the edge and the border.
        let flat = |img: &[[f32; 3]]| -> Vec<f32> {
            (3..h - 3)
                .flat_map(|y| (3..12).chain(20..29).map(move |x| (x, y)))
                .map(|(x, y)| img[(y * w + x) as usize][1] / if x < 16 { 0.1 } else { 0.4 })
                .collect()
        };
        let (before, after) = (spread(&flat(&plain)), spread(&flat(&smooth)));
        assert!(after < before * 0.5, "grain halved or better: {before} -> {after}");
        // The edge: the columns either side still hold their own level.
        let column = |img: &[[f32; 3]], x: u32| (3..h - 3).map(|y| img[(y * w + x) as usize][1]).sum::<f32>() / (h - 6) as f32;
        assert!(column(&smooth, 15) < 0.12, "dark side stays dark: {}", column(&smooth, 15));
        assert!(column(&smooth, 16) > 0.36, "light side stays light: {}", column(&smooth, 16));
    }

    /// Colour noise reduction evens out colour speckle without touching
    /// brightness, and doesn't bleed one colour across an edge into another.
    #[test]
    fn color_noise_reduction_evens_colour_without_bleeding() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (w, h) = (32u32, 16u32);
        // Grey 0.3 with ±15% independent speckle on each channel.
        let speckled: Vec<[f32; 3]> =
            (0..w * h).map(|i| [0, 1, 2].map(|c| 0.3 * (1.0 + 0.3 * speckle(i, c)))).collect();
        let plain = speckled.clone();
        let even = run_denoise(&device, &queue, &speckled, w, h, [0.0, 1.0]);
        let inner = |img: &[[f32; 3]], f: &dyn Fn([f32; 3]) -> f32| -> Vec<f32> {
            (6..h - 6).flat_map(|y| (6..w - 6).map(move |x| (x, y))).map(|(x, y)| f(img[(y * w + x) as usize])).collect()
        };
        let red_green = |p: [f32; 3]| p[0] / p[1];
        let (before, after) = (spread(&inner(&plain, &red_green)), spread(&inner(&even, &red_green)));
        assert!(after < before * 0.5, "colour speckle halved or better: {before} -> {after}");
        let luma = |p: [f32; 3]| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2];
        let mean = |v: Vec<f32>| v.iter().sum::<f32>() / v.len() as f32;
        let (l0, l1) = (mean(inner(&plain, &luma)), mean(inner(&even, &luma)));
        assert!((l1 - l0).abs() < 0.02 * l0, "brightness kept: {l0} -> {l1}");

        // Red on the left, green on the right: the red side stays red.
        let halves: Vec<[f32; 3]> =
            (0..w * h).map(|i| if i % w < 16 { [0.4, 0.1, 0.1] } else { [0.1, 0.4, 0.1] }).collect();
        let out = run_denoise(&device, &queue, &halves, w, h, [0.0, 1.0]);
        let edge = out[(8 * w + 15) as usize];
        assert!(edge[0] / edge[1] > 2.5, "no green bleeding into the red: {edge:?}");

        // The same with the two sides equally bright, so only colour tells them
        // apart (review of b9ad280 #6).
        let g = (0.165 - 0.2126 * 0.1 - 0.0722 * 0.1) / 0.7152; // green with red's brightness
        let even_halves: Vec<[f32; 3]> =
            (0..w * h).map(|i| if i % w < 16 { [0.4, 0.1, 0.1] } else { [0.1, g, 0.1] }).collect();
        let out = run_denoise(&device, &queue, &even_halves, w, h, [0.0, 1.0]);
        let edge = out[(8 * w + 15) as usize];
        assert!(edge[0] / edge[1] > 2.5, "no bleeding between equally bright colours: {edge:?}");
    }

    /// Specks at or below black, in the deep shadows, are smoothed like any
    /// other grain rather than read as infinitely far from their surroundings
    /// (review of b9ad280 #2).
    #[test]
    fn luminance_noise_reduction_smooths_specks_at_black() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (w, h) = (16u32, 16u32);
        // 0.003 with every seventh photosite a speck at zero or just below.
        let shadow: Vec<[f32; 3]> =
            (0..w * h).map(|i| if i % 7 == 0 { [-0.001 * (i % 2) as f32; 3] } else { [0.003; 3] }).collect();
        let out = run_denoise(&device, &queue, &shadow, w, h, [1.0, 0.0]);
        let inner = |img: &[[f32; 3]]| -> Vec<f32> {
            (3..h - 3).flat_map(|y| (3..w - 3).map(move |x| (x, y))).map(|(x, y)| img[(y * w + x) as usize][1]).collect()
        };
        let (before, after) = (spread(&inner(&shadow)), spread(&inner(&out)));
        assert!(after < before * 0.5, "shadow specks smoothed: {before} -> {after}");
    }

    /// Noise reduction then sharpening, as the display does it zoomed in:
    /// sharpening reads the denoised pixels for the centre and for its
    /// neighbours, so it ends with less grain than it started with, not grain
    /// put back inverted (review of b9ad280 #1).
    #[test]
    fn sharpening_a_denoised_window_does_not_bring_the_grain_back() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (w, h) = (32u32, 16u32);
        // ±6% grain at 0.2: about an R5 at ISO 800 in the mid-shadows.
        let grain: Vec<[f32; 3]> = (0..w * h).map(|i| [0.2 * (1.0 + 0.12 * speckle(i, 0)); 3]).collect();
        let px = [1.0 / w as f32, 1.0 / h as f32];
        let inner = |img: &[[f32; 3]]| -> Vec<f32> {
            (3..h - 3).flat_map(|y| (3..w - 3).map(move |x| (x, y))).map(|(x, y)| img[(y * w + x) as usize][1]).collect()
        };
        let plain = spread(&inner(&render_rgb_flags(&device, &queue, &grain, w, h, [0.0; 4], 0)));
        let denoised = run_denoise(&device, &queue, &grain, w, h, [1.0, 0.25]);
        // Lightroom's default 40, as write_params sends it.
        let amount = 0.4 * SHARPEN_GAIN;
        let both = spread(&inner(&render_rgb_flags(&device, &queue, &denoised, w, h, [amount, px[0], px[1], 0.0], 0)));
        assert!(both < plain * 0.8, "denoised then sharpened has less grain than the original: {plain} -> {both}");
    }

    /// Side by side with Lightroom: the same 2400×2400 photosites of a raw,
    /// through our full-resolution window, noise reduction and display shader
    /// (default look on), against a full-size Lightroom export of that raw
    /// made with Lightroom's raw defaults (Sharpening 40, Radius 1, Detail 25,
    /// Masking 0; Luminance 0, Color 25). Prints, for both, the edge
    /// crispness in textured areas and the grain and colour speckle in flat
    /// ones, for a sweep of our settings, so ours can be matched to theirs.
    ///
    /// STORYLIGHT_TEST_RAW=<raw> STORYLIGHT_LR_EXPORT=<jpg> cargo test -p
    /// storylight-pipeline --lib lightroom_detail_comparison -- --ignored --nocapture
    #[test]
    #[ignore]
    fn lightroom_detail_comparison() {
        let (Ok(raw_path), Ok(lr_path)) = (std::env::var("STORYLIGHT_TEST_RAW"), std::env::var("STORYLIGHT_LR_EXPORT"))
        else {
            eprintln!("skipping: set STORYLIGHT_TEST_RAW and STORYLIGHT_LR_EXPORT");
            return;
        };
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let d = Viewport::decode_raw(Path::new(&raw_path), None, &CancelFlag::default(), true).expect("decode the raw");
        let lr = image::open(&lr_path).expect("open the export").into_rgb8();
        let (lw, lh) = (lr.width() as usize, lr.height() as usize);
        let lr: Vec<[f32; 3]> = lr.pixels().map(|p| p.0.map(|v| v as f32 / 255.0)).collect();

        // The middle 2400×2400 photosites of the sensor (STORYLIGHT_WINDOW=<n> for a smaller square: an export with
        // lens correction on is scaled a little, and a smaller window sits closer to the centre where it matters least).
        let size = std::env::var("STORYLIGHT_WINDOW").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(2400);
        let (ew, eh) = (d.w * 2, d.h * 2);
        let rect = [(ew - size) / 2, (eh - size) / 2, size, size];
        let window = run_gpu_pass(
            &device,
            &queue,
            &d.bayer,
            d.full_w,
            d.full_h,
            DemosaicUniform { window: rect, ..d.uniform },
            &d.look_data,
            true,
        );
        let window: Vec<[f32; 3]> = window.chunks_exact(4).map(|p| [p[0], p[1], p[2]]).collect();
        let flags = if d.base_look { 1 << 5 } else { 0 };
        let site = [1.0 / size as f32, 1.0 / size as f32];
        // The photo's noise, measured as the app does (noise.rs), here from the full-resolution window.
        let table = noise::measure(&window.iter().map(|p| luma_of(*p)).collect::<Vec<_>>(), size as usize, size as usize, 1.0);
        eprintln!("noise table (sqrt-brightness spread per band, per photosite): {:?}", table.spread.map(|v| (v * 10000.0).round() / 10000.0));
        let ours = |sharpen: f32, lum: f32, color: f32| -> Vec<[f32; 3]> {
            let src = if lum > 0.0 || color > 0.0 {
                run_denoise_shaped(&device, &queue, &window, size, size, DenoisePass::shape([lum, color]), &table, 1.0)
            } else {
                window.clone()
            };
            // As write_params sends it: the slider's amount times the gain.
            let out = render_rgb_flags(&device, &queue, &src, size, size, [sharpen * SHARPEN_GAIN, site[0], site[1], 0.0], flags);
            let enc = |v: f32| {
                let v = v.clamp(0.0, 1.0);
                if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 }
            };
            orient(&out.into_iter().map(|p| p.map(enc)).collect::<Vec<_>>(), size as usize, d.orientation)
        };

        // Where the window sits in the export: coarse to fine, on luma with
        // each patch's mean removed (the two tones differ a little).
        let base = ours(0.4, 0.0, 0.25);
        let s = size as usize;
        let (x, y) = locate(&base, s, &lr, lw, lh);
        eprintln!("window found in the export at ({x}, {y}) of {lw}x{lh}");
        let lr_crop: Vec<[f32; 3]> = (0..s).flat_map(|j| (0..s).map(move |i| (i, j))).map(|(i, j)| lr[(y + j) * lw + x + i]).collect();

        // STORYLIGHT_LR_MASK=<export>: the flat and textured areas come from this export (a scene's Lum 0 one) instead of the
        // compared one, so every export of a scene is measured on the same pixels (#78). Its window is found the same way, and
        // both positions are printed: they should be the same.
        let mask_crop = match std::env::var("STORYLIGHT_LR_MASK") {
            Ok(path) => {
                let m = image::open(&path).expect("open the mask export").into_rgb8();
                let (mw, mh) = (m.width() as usize, m.height() as usize);
                let m: Vec<[f32; 3]> = m.pixels().map(|p| p.0.map(|v| v as f32 / 255.0)).collect();
                let (mx, my) = locate(&base, s, &m, mw, mh);
                eprintln!("window found in the mask export at ({mx}, {my}); {}", if (mx, my) == (x, y) { "the same place" } else { "NOT the same place: do not trust this run" });
                (0..s).flat_map(|j| (0..s).map(move |i| (i, j))).map(|(i, j)| m[(my + j) * mw + mx + i]).collect()
            }
            Err(_) => lr_crop.clone(),
        };
        let (flat, textured) = masks(&mask_crop, s);
        let report = |name: &str, img: &[[f32; 3]]| {
            let m = measure(img, s, &flat, &textured);
            eprintln!("{name:<32} crispness {:.4}   grain {:.4}   colour speckle {:.4}", m[0], m[1], m[2]);
        };
        report("Lightroom (the export)", &lr_crop);
        // STORYLIGHT_DUMP_DIR=<dir> STORYLIGHT_DUMP_LABEL=<name>: write the middle 800 x 800 of the window as PNGs, Lightroom's
        // export (`<name>-lightroom.png`) and ours at Luminance 0, 30, 60 and 90 (`<name>-ours-<n>.png`), for the side-by-side
        // page JW looks at (#78). Pictures stay out of git: the folder is outside the repository.
        if let (Ok(dir), Ok(label)) = (std::env::var("STORYLIGHT_DUMP_DIR"), std::env::var("STORYLIGHT_DUMP_LABEL")) {
            let crop = |img: &[[f32; 3]]| -> image::RgbImage {
                let side = 800usize.min(s);
                let (x0, y0) = ((s - side) / 2, (s - side) / 2);
                image::RgbImage::from_fn(side as u32, side as u32, |x, y| {
                    let p = img[(y0 + y as usize) * s + x0 + x as usize];
                    image::Rgb(p.map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8))
                })
            };
            std::fs::create_dir_all(&dir).expect("make the dump folder");
            crop(&lr_crop).save(Path::new(&dir).join(format!("{label}-lightroom.png"))).expect("save");
            for lum in [0.0, 0.3, 0.6, 0.9] {
                crop(&ours(0.4, lum, 0.25)).save(Path::new(&dir).join(format!("{label}-ours-{:.0}.png", lum * 100.0))).expect("save");
            }
        }
        // STORYLIGHT_SWEEP_LUM=1: our Luminance from 0 to 100 at Lightroom's other defaults, to read off which of ours
        // matches the export's grain and speckle (#78).
        if std::env::var("STORYLIGHT_SWEEP_LUM").is_ok() {
            for lum in [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0] {
                report(&format!("ours (40 / {:.0} / 25)", lum * 100.0), &ours(0.4, lum, 0.25));
            }
            // STORYLIGHT_SWEEP_COLOR=1 adds our Color from 0 to 100 (Luminance 0).
            if std::env::var("STORYLIGHT_SWEEP_COLOR").is_ok() {
                for color in [0.0, 0.25, 0.5, 0.75, 1.0] {
                    report(&format!("ours (40 / 0 / {:.0}) colour", color * 100.0), &ours(0.4, 0.0, color));
                }
            }
            return;
        }
        // In Lightroom's units: the row to compare is 40 / 0 / 25.
        for (sharpen, color) in [
            (0.4, 0.25),
            (0.0, 0.25),
            (0.25, 0.25),
            (0.6, 0.25),
            (1.0, 0.25),
            (1.5, 0.25),
            (0.4, 0.0),
            (0.4, 0.35),
            (0.4, 0.5),
            (0.4, 0.7),
            (0.4, 1.0),
        ] {
            report(
                &format!("ours ({:.0} / 0 / {:.0})", sharpen * 100.0, color * 100.0),
                &ours(sharpen, 0.0, color),
            );
        }
    }

    /// Turn a square `s`×`s` image from stored to display orientation (EXIF
    /// 1, 3, 6 or 8).
    fn orient(img: &[[f32; 3]], s: usize, orientation: u32) -> Vec<[f32; 3]> {
        (0..s * s)
            .map(|k| {
                let (x, y) = (k % s, k / s);
                let (sx, sy) = match orientation {
                    3 => (s - 1 - x, s - 1 - y),
                    6 => (y, s - 1 - x),
                    8 => (s - 1 - y, x),
                    _ => (x, y),
                };
                img[sy * s + sx]
            })
            .collect()
    }

    fn luma_of(p: [f32; 3]) -> f32 {
        0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
    }

    /// Top-left of the `s`×`s` patch of `big` (`bw`×`bh`) that best matches
    /// `small`: a search at 1/16 scale over the whole export, then refined at
    /// 1/4 and at full scale.
    fn locate(small: &[[f32; 3]], s: usize, big: &[[f32; 3]], bw: usize, bh: usize) -> (usize, usize) {
        let shrink = |img: &[[f32; 3]], w: usize, h: usize, f: usize| -> (Vec<f32>, usize, usize) {
            let (ow, oh) = (w / f, h / f);
            let v = (0..ow * oh)
                .map(|k| {
                    let (x, y) = (k % ow * f, k / ow * f);
                    (0..f).flat_map(|j| (0..f).map(move |i| (i, j))).map(|(i, j)| luma_of(img[(y + j) * w + x + i])).sum::<f32>() / (f * f) as f32
                })
                .collect();
            (v, ow, oh)
        };
        let cost = |a: &[f32], aw: usize, b: &[f32], bw: usize, ox: usize, oy: usize| -> f32 {
            let n = a.len() as f32;
            let am = a.iter().sum::<f32>() / n;
            let ah = a.len() / aw;
            let bm = (0..ah).flat_map(|j| (0..aw).map(move |i| (i, j))).map(|(i, j)| b[(oy + j) * bw + ox + i]).sum::<f32>() / n;
            (0..ah)
                .flat_map(|j| (0..aw).map(move |i| (i, j)))
                .map(|(i, j)| ((a[j * aw + i] - am) - (b[(oy + j) * bw + ox + i] - bm)).abs())
                .sum()
        };
        let mut best = (0usize, 0usize);
        let mut range: Option<(usize, usize, usize)> = None; // centre x, y and radius, in the next level's pixels
        for f in [16usize, 4, 1] {
            let (a, aw, _) = shrink(small, s, s, f);
            let (b, bw2, bh2) = shrink(big, bw, bh, f);
            let (xs, ys) = match range {
                None => (0..=bw2 - aw, 0..=bh2 - aw),
                Some((cx, cy, r)) => (cx.saturating_sub(r)..=(cx + r).min(bw2 - aw), cy.saturating_sub(r)..=(cy + r).min(bh2 - aw)),
            };
            let mut lowest = f32::INFINITY;
            for oy in ys.clone() {
                for ox in xs.clone() {
                    let c = cost(&a, aw, &b, bw2, ox, oy);
                    if c < lowest {
                        lowest = c;
                        best = (ox * f, oy * f);
                    }
                }
            }
            let next = if f == 16 { 4 } else { 1 };
            range = Some((best.0 / next, best.1 / next, 2 * f / next));
        }
        best
    }

    /// Flat and textured areas of an `s`×`s` image, from the local gradient
    /// of a lightly blurred luma: the quietest fifth and the busiest fifth.
    fn masks(img: &[[f32; 3]], s: usize) -> (Vec<bool>, Vec<bool>) {
        let l: Vec<f32> = img.iter().map(|&p| luma_of(p)).collect();
        let blur = box_blur(&l, s, 3);
        let mut grad = vec![0.0f32; s * s];
        for y in 4..s - 4 {
            for x in 4..s - 4 {
                grad[y * s + x] = (blur[y * s + x + 2] - blur[y * s + x - 2]).abs() + (blur[(y + 2) * s + x] - blur[(y - 2) * s + x]).abs();
            }
        }
        let mut sorted: Vec<f32> = (4..s - 4).flat_map(|y| (4..s - 4).map(move |x| (x, y))).map(|(x, y)| grad[y * s + x]).collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let (lo, hi) = (sorted[sorted.len() / 5], sorted[sorted.len() * 4 / 5]);
        let inside = |k: usize| (4..s - 4).contains(&(k % s)) && (4..s - 4).contains(&(k / s));
        let flat = (0..s * s).map(|k| inside(k) && grad[k] <= lo && (0.15..0.85).contains(&blur[k])).collect();
        let textured = (0..s * s).map(|k| inside(k) && grad[k] >= hi).collect();
        (flat, textured)
    }

    fn box_blur(v: &[f32], s: usize, r: usize) -> Vec<f32> {
        let mut out = vec![0.0; s * s];
        for y in r..s - r {
            for x in r..s - r {
                let mut sum = 0.0;
                for j in y - r..=y + r {
                    for i in x - r..=x + r {
                        sum += v[j * s + i];
                    }
                }
                out[y * s + x] = sum / ((2 * r + 1) * (2 * r + 1)) as f32;
            }
        }
        out
    }

    /// [crispness, grain, colour speckle] of an `s`×`s` sRGB image: mean
    /// |Laplacian| of luma in the textured mask; the spread of luma, and of
    /// (r-g, b-g), around their 3×3 average in the flat mask.
    fn measure(img: &[[f32; 3]], s: usize, flat: &[bool], textured: &[bool]) -> [f32; 3] {
        let l: Vec<f32> = img.iter().map(|&p| luma_of(p)).collect();
        let rg: Vec<f32> = img.iter().map(|p| p[0] - p[1]).collect();
        let bg: Vec<f32> = img.iter().map(|p| p[2] - p[1]).collect();
        let (lb, rgb_, bgb) = (box_blur(&l, s, 1), box_blur(&rg, s, 1), box_blur(&bg, s, 1));
        let mut crisp = (0.0f64, 0usize);
        let mut grain = (0.0f64, 0usize);
        let mut speck = (0.0f64, 0usize);
        for k in 0..s * s {
            if textured[k] {
                let lap = 4.0 * l[k] - l[k - 1] - l[k + 1] - l[k - s] - l[k + s];
                crisp = (crisp.0 + lap.abs() as f64, crisp.1 + 1);
            }
            if flat[k] {
                grain = (grain.0 + ((l[k] - lb[k]) as f64).powi(2), grain.1 + 1);
                speck = (speck.0 + ((rg[k] - rgb_[k]) as f64).powi(2) + ((bg[k] - bgb[k]) as f64).powi(2), speck.1 + 2);
            }
        }
        [
            (crisp.0 / crisp.1.max(1) as f64) as f32,
            (grain.0 / grain.1.max(1) as f64).sqrt() as f32,
            (speck.0 / speck.1.max(1) as f64).sqrt() as f32,
        ]
    }

    /// The Color slider does something at every step: the mix and the wider
    /// rings never fall as it rises, and none of them jumps (review of
    /// 0fbd733 #2: dead from 26 to 43, then jumping at 44 and 82).
    #[test]
    fn the_color_slider_is_continuous() {
        let mut last = DenoisePass::shape([0.0, 0.0]);
        for step in 1..=100 {
            let s = DenoisePass::shape([0.0, step as f32 / 100.0]);
            for k in 1..4 {
                assert!(s[k] >= last[k], "{k} fell at {step}: {last:?} -> {s:?}");
                assert!(s[k] - last[k] <= 0.05, "{k} jumped at {step}: {last:?} -> {s:?}");
            }
            assert!(s[1..4] != last[1..4], "nothing changed at {step}");
            last = s;
        }
    }

    /// A higher Amount still sharpens more, rather than pinning at a clamp
    /// into a hard halo (review of 0fbd733 #4).
    #[test]
    fn a_high_amount_keeps_getting_stronger() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (w, h) = (32u32, 4u32);
        // A strong edge into the midtones: the light side has room to get
        // lighter on screen, and from Amount 100 the ratio passes ×2.
        let step: Vec<f32> = (0..w * h).map(|i| if i % w < 16 { 0.02 } else { 0.12 }).collect();
        let px = [1.0 / w as f32, 1.0 / h as f32];
        let light = |lr: f32| render_grey(&device, &queue, &step, w, h, [lr * SHARPEN_GAIN, px[0], px[1], 0.0])[(w + 16) as usize];
        let (a, b, c) = (light(0.7), light(1.0), light(1.5));
        assert!(a < b && b < c, "Amount 70 < 100 < 150 on the light side of an edge: {a} {b} {c}");
    }

    /// A saturated colour is sharpened both ways: the dark side of a red edge
    /// darkens even though its green and blue are already near 0, and its hue
    /// holds (review of 2f897aa #2).
    #[test]
    fn a_saturated_edge_is_sharpened_both_ways() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (w, h) = (32u32, 4u32);
        let reds: Vec<[f32; 3]> =
            (0..w * h).map(|i| if i % w < 16 { [0.06, 0.002, 0.002] } else { [0.3, 0.01, 0.01] }).collect();
        let px = [1.0 / w as f32, 1.0 / h as f32];
        let plain = render_rgb_flags(&device, &queue, &reds, w, h, [0.0; 4], 0);
        let sharp = render_rgb_flags(&device, &queue, &reds, w, h, [0.4 * SHARPEN_GAIN, px[0], px[1], 0.0], 0);
        let (p, s) = (plain[(w + 15) as usize], sharp[(w + 15) as usize]);
        assert!(s[0] < p[0] * 0.95, "the dark red side darkens: {p:?} -> {s:?}");
        // Hue as the encoded values on screen, which is where sharpening
        // scales the colour (decoding to linear bends ratios near black).
        let enc = |v: f32| if v <= 0.003_130_8 { 12.92 * v } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
        let hue = |c: [f32; 3]| enc(c[1]) / enc(c[0]).max(1e-6);
        assert!((hue(s) - hue(p)).abs() < 0.01, "and stays the same red: {p:?} -> {s:?}");
    }

    /// The window a test viewport draws to: destroyed when the test ends (the viewport, declared before it, goes first).
    struct WindowGuard(windows::Win32::Foundation::HWND);

    impl Drop for WindowGuard {
        fn drop(&mut self) {
            let _ = unsafe { windows::Win32::UI::WindowsAndMessaging::DestroyWindow(self.0) };
        }
    }

    /// A real `Viewport` and the hidden window it draws to.
    struct TestViewport {
        vp: Viewport,
        _window: WindowGuard,
    }

    impl std::ops::Deref for TestViewport {
        type Target = Viewport;
        fn deref(&self) -> &Viewport {
            &self.vp
        }
    }

    impl std::ops::DerefMut for TestViewport {
        fn deref_mut(&mut self) -> &mut Viewport {
            &mut self.vp
        }
    }

    /// Draw once; what went wrong, if the draw failed or the GPU reported an error while it ran. `render` returns Ok after an
    /// uncaptured wgpu error (a validation failure in a pass the test is about), which only `lost` notes (#348).
    fn draw_error(vp: &mut Viewport) -> Result<(), String> {
        vp.render().map_err(|e| e.to_string())?;
        match vp.lost() {
            Some(why) => Err(why),
            None => Ok(()),
        }
    }

    /// [`draw_error`] as a test step: a GPU error fails the test.
    fn drawn(vp: &mut Viewport) {
        if let Err(why) = draw_error(vp) {
            panic!("the GPU reported an error while drawing: {why}");
        }
    }

    /// A hidden window and a real `Viewport` on it, as the app makes them (render_smoke does the same). None only when the
    /// machine has no GPU adapter; any other failure (the window, the constructor) fails the test instead of passing as a skip
    /// (#348).
    fn test_viewport(w: u32, h: u32) -> Option<TestViewport> {
        use windows::core::w;
        use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
        use windows::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DefWindowProcW, RegisterClassW, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
        };
        extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
            unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
        }
        if gpu_device().is_none() {
            no_gpu("GPU adapter"); // the one reason to skip (a failure when the GPU is required)
            return None;
        }
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).expect("the module handle for the test window");
            let class = WNDCLASSW {
                lpfnWndProc: Some(wndproc),
                hInstance: hinstance.into(),
                lpszClassName: w!("StorylightPipelineTest"),
                ..Default::default()
            };
            // Registering twice (tests run in parallel) fails harmlessly.
            RegisterClassW(&class);
            CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("StorylightPipelineTest"),
                w!("pipeline test"),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                w as i32,
                h as i32,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .expect("create the test window")
        };
        let window = WindowGuard(hwnd);
        let vp = Viewport::new(hwnd.0 as isize, w, h).expect("Viewport::new failed on a machine that has a GPU adapter");
        Some(TestViewport { vp, _window: window })
    }

    /// #348: the draw step of a test sees a GPU error that `render` itself does not return. A validation error is made on the
    /// viewport's device; the draw still says Ok (what let a broken noise-reduction bind group pass), the test step does not.
    #[test]
    fn a_gpu_error_during_a_draw_is_seen_by_the_test_step() {
        let Some(mut vp) = test_viewport(64, 64) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert!(draw_error(&mut vp).is_ok(), "a clean draw is clean");
        // a buffer far past the device's limits: a validation error reported, not returned
        let _ = vp.device.create_buffer(&wgpu::BufferDescriptor { label: Some("too big"), size: u64::MAX / 4, usage: wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        let _ = vp.device.poll(wgpu::PollType::Wait);
        assert!(vp.render().is_ok(), "render itself returns Ok even then");
        let why = draw_error(&mut vp).expect_err("the test step sees the error");
        assert!(why.contains("GPU error"), "{why}");
    }

    /// Develop's edits as a test sets them: every kind of stage that reads a neighbourhood
    /// or a position (sharpening, vignette, clarity, dehaze, texture, noise reduction), a
    /// crop and a straighten.
    fn busy_params(vp: &mut Viewport) {
        let p = &mut vp.params;
        p.exposure_ev = 0.4;
        p.contrast = 12.0;
        p.sharpen_amount = 60.0;
        p.sharpen_radius = 1.5;
        p.vignette_amount = -35.0;
        p.clarity = 25.0;
        p.dehaze = 15.0;
        p.texture = 20.0;
        p.noise_color = 0.3;
        // Highlights and Shadows read the edge-aware base plane (#650): the tilings must agree on it too.
        p.highlights = -0.6;
        p.shadows = 0.4;
        // A luminance mask (#147): the tilings must agree on it too.
        vp.masks = vec![masks::Mask {
            invert: false,
            amount: 0.8,
            components: vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Luminance { lo: 0.3, lo_feather: 0.1, hi: 0.9, hi_feather: 0.1 } }],
            points: Vec::new(),
            local: masks::Local { exposure: 0.4, highlights: -0.3, saturation: 0.2, ..Default::default() },
        }, masks::Mask {
            invert: false,
            amount: 0.7,
            components: vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Radial { cx: 0.4, cy: 0.5, rx: 0.35, ry: 0.3, feather: 0.5, angle: 0.0 } }],
            points: Vec::new(),
            local: masks::Local { exposure: -0.3, contrast: 0.2, ..Default::default() },
        }];
        // A crop on whole photosites (256 and 128 of 2048), so a pixel of the frame is a
        // photosite: the 1:1 view is exact there.
        (p.crop_x, p.crop_y, p.crop_w, p.crop_h) = (0.125, 0.0625, 0.75, 0.875);
    }

    /// #84: an export is Develop at 100%, a tile at a time. Cut in different tile sizes (one
    /// that does not divide the frame, too), the same edit must come out the same to one 8-bit
    /// level per channel: a seam at a tile edge, a wrong margin or a clamped tap, would differ.
    #[test]
    fn an_export_comes_out_the_same_whatever_the_tile_size() {
        let Ok(mut vp) = Viewport::new_offscreen(1024, 1024, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw(2048)).expect("load");
        busy_params(&mut vp);
        let (fw, fh) = vp.export_frame_size().expect("an image is loaded");
        assert_eq!((fw, fh), (1536, 1792), "the crop is {fw}x{fh}");
        let reference = vp.export_rgb8(512, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("tiles");
        assert_eq!((reference.w, reference.h), (fw, fh));
        for tile in [256, 300, 1024] {
            let other = vp.export_rgb8(tile, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("tiles");
            let worst = reference.rgb.iter().zip(&other.rgb).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            assert!(worst <= 1, "tiles of {tile} differ from tiles of 512 by {worst} levels");
        }
    }

    /// #636: a window of the frame at 1:1 is the same pixels as that part of the full export.
    #[test]
    fn a_window_is_the_same_pixels_as_that_part_of_the_full_export() {
        let Ok(mut vp) = Viewport::new_offscreen(1024, 1024, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw(2048)).expect("load");
        busy_params(&mut vp);
        let (fw, fh) = vp.export_frame_size().unwrap();
        let full = vp.export_rgb8(512, EXPORT_TILE_MARGIN, &mut |_, _| true).unwrap();
        // 25%..75% across, 10%..50% down: on whole pixels of the 1536x1792 frame.
        let win = vp.export_window_rgb8([0.25, 0.125, 0.5, 0.375]).expect("window");
        let (x0, y0) = (fw / 4, fh / 8);
        assert_eq!((win.w, win.h), (fw / 2, fh * 3 / 8), "the window's own pixels, one photosite each");
        let mut off = 0usize;
        for row in 0..win.h as usize {
            for col in 0..win.w as usize {
                let a = ((row * win.w as usize) + col) * 3;
                let b = (((y0 as usize + row) * fw as usize) + x0 as usize + col) * 3;
                if (0..3).any(|c| win.rgb[a + c].abs_diff(full.rgb[b + c]) > 1) {
                    off += 1;
                }
            }
        }
        assert!(off <= 8, "{off} of {} pixels differ by more than a level", win.w * win.h);
        assert!(vp.export_window_rgb8([0.5, 0.5, 0.0, 0.2]).is_err(), "an empty window is refused");
        let edge = vp.export_window_rgb8([0.9, 0.9, 0.5, 0.5]).expect("a window off the edge is cut at the edge");
        assert_eq!((edge.w, edge.h), (fw - (0.9 * fw as f32).floor() as u32, fh - (0.9 * fh as f32).floor() as u32));
    }

    /// A deep source that hands any window, and the working image of `w` x `h`, a flat red (camera RGB 1, 0, 0).
    struct RedAnywhere(u32, u32);
    impl crate::deep::DeepSource for RedAnywhere {
        fn window(&self, rect: [u32; 4]) -> Option<std::sync::Arc<Vec<u16>>> {
            let n = rect[2] as usize * rect[3] as usize;
            Some(std::sync::Arc::new((0..n).flat_map(|_| [0x3c00u16, 0, 0, 0x3c00]).collect()))
        }
        fn base(&self) -> Option<(u32, u32, std::sync::Arc<Vec<u16>>)> {
            let n = self.0 as usize * self.1 as usize;
            Some((self.0, self.1, std::sync::Arc::new((0..n).flat_map(|_| [0x3c00u16, 0, 0, 0x3c00]).collect())))
        }
    }

    /// #1039: the 100% window of a photo with a deep-denoised frame shows the frame's texels, not the demosaic: the draw that builds the window
    /// waits for the texels, so the window settles them and draws again (as the tiles of a full export do). Without a source the same window
    /// is the demosaic, so the red is the source's.
    #[test]
    fn the_export_window_shows_the_deep_texels() {
        let Ok(mut vp) = Viewport::new_offscreen(1024, 1024, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw(2048)).expect("load");
        let mean = |img: &ExportImage| -> [f64; 3] {
            let n = (img.w * img.h) as f64;
            let mut m = [0.0f64; 3];
            for p in img.rgb.chunks_exact(3) {
                for c in 0..3 {
                    m[c] += p[c] as f64 / n;
                }
            }
            m
        };
        let plain = mean(&vp.export_window_rgb8([0.25, 0.25, 0.25, 0.25]).expect("window"));
        assert!(!(plain[0] > 200.0 && plain[1] < 40.0 && plain[2] < 40.0), "the control is not red: {plain:?}");
        let (bw, bh) = vp.export_frame_size().map(|(w, h)| (w / 2, h / 2)).expect("a frame"); // the working image is the 2 x 2 mean of the frame
        vp.set_deep_source(Some(std::sync::Arc::new(RedAnywhere(bw, bh))));
        vp.settle_deep().expect("the working image takes the source's base");
        let deep = mean(&vp.export_window_rgb8([0.25, 0.25, 0.25, 0.25]).expect("window with the source"));
        assert!(deep[0] > 200.0 && deep[1] < 40.0 && deep[2] < 40.0, "the window shows the source's red, not the demosaic: {deep:?}");
        // a second window, elsewhere: the same
        let again = mean(&vp.export_window_rgb8([0.5, 0.5, 0.25, 0.25]).expect("another window"));
        assert!(again[0] > 200.0 && again[1] < 40.0 && again[2] < 40.0, "{again:?}");
    }

    /// #650: an 8-bit grey picture `w` x `h` (`grey(x, y)` a byte) developed with these Highlights
    /// and Shadows, exported whole; None with no GPU adapter. `edge_aware` false weighs each pixel
    /// by itself (the plane is not made), as before the plane existed.
    fn develop_grey(edge_aware: bool, w: u32, h: u32, grey: impl Fn(u32, u32) -> u8, highlights: f32, shadows: f32) -> Option<ExportImage> {
        let mut vp = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        vp.edge_aware = edge_aware;
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let g = grey(x, y);
                px.extend_from_slice(&[g, g, g, 255]);
            }
        }
        let d = DecodedImage { samples: Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 };
        vp.load_decoded_image(&d).expect("load");
        vp.params.highlights = highlights;
        vp.params.shadows = shadows;
        Some(vp.export_rgb8(w.max(h), EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export"))
    }

    /// The linear value of an 8-bit sRGB byte, for ratios.
    fn lin(v: u8) -> f64 {
        (v as f64 / 255.0).powf(2.2)
    }

    /// #650: Highlights act on the surroundings, so the texture inside a bright region keeps its
    /// contrast: all of it gets the same gain. Weighed by each pixel on its own, the brighter cells
    /// of a checker are pulled down more than the darker ones and the texture flattens (here it
    /// even inverts).
    #[test]
    fn highlights_keep_the_texture_inside_a_bright_region() {
        let checker = |x: u32, y: u32| if (x / 4 + y / 4) % 2 == 0 { 240u8 } else { 220u8 };
        let (Some(new), Some(old)) = (
            develop_grey(true, 128, 128, checker, -1.0, 0.0),
            develop_grey(false, 128, 128, checker, -1.0, 0.0),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let contrast = |img: &ExportImage| {
            let (mut bright, mut dark, mut nb, mut nd) = (0.0, 0.0, 0, 0);
            for y in 24..104u32 {
                for x in 24..104u32 {
                    let v = lin(img.rgb[((y * img.w + x) * 3) as usize]);
                    if (x / 4 + y / 4) % 2 == 0 {
                        bright += v;
                        nb += 1;
                    } else {
                        dark += v;
                        nd += 1;
                    }
                }
            }
            (bright / nb as f64) / (dark / nd as f64)
        };
        let input = lin(240) / lin(220);
        let (c_new, c_old) = (contrast(&new), contrast(&old));
        eprintln!("checker contrast: input {input:.3}, per-pixel weights {c_old:.3}, edge-aware {c_new:.3}");
        assert!(c_new >= input * 0.97, "the texture kept its contrast: {c_new:.3} of {input:.3}");
        assert!(c_new > c_old + 0.1, "...where weighing each pixel by itself flattened it ({c_old:.3})");
    }

    /// #650 / S2: no halo at a hard edge at -100 Highlights or +100 Shadows. A bright (or dark) region
    /// beside a hard edge comes out the same level up to the edge as far from it, from 3 px.
    #[test]
    fn a_hard_edge_has_no_halo_at_plus_and_minus_100() {
        let step = |x: u32, _y: u32| if x < 64 { 240u8 } else { 30u8 };
        for (what, highlights, shadows) in [("Highlights -100", -1.0, 0.0), ("Shadows +100", 0.0, 1.0)] {
            let Some(img) = develop_grey(true, 128, 64, step, highlights, shadows) else {
                crate::tests::no_gpu("GPU adapter");
                return;
            };
            let at = |x: u32| img.rgb[((32 * img.w + x) * 3) as usize] as i32;
            let (far_bright, far_dark) = (at(16), at(112));
            let worst_bright = (16..61).map(|x| (at(x) - far_bright).abs()).max().unwrap();
            let worst_dark = (67..112).map(|x| (at(x) - far_dark).abs()).max().unwrap();
            eprintln!("{what}: bright side worst {worst_bright} levels from 3 px off the edge, dark side {worst_dark}");
            assert!(worst_bright <= 6 && worst_dark <= 6, "{what}: a halo at the edge: bright {worst_bright}, dark {worst_dark} levels");
        }
    }

    /// #650: with Highlights and Shadows at 0 the plane changes nothing.
    #[test]
    fn the_base_plane_changes_nothing_with_highlights_and_shadows_at_zero() {
        let ramp = |x: u32, y: u32| ((x * 2 + y) % 256) as u8;
        let (Some(a), Some(b)) = (develop_grey(true, 128, 64, ramp, 0.0, 0.0), develop_grey(false, 128, 64, ramp, 0.0, 0.0)) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert_eq!(a.rgb, b.rgb, "identical with the sliders at 0");
    }

    /// #650: the plane builds on a 45 MP raw's 4096 x 2731 working image, and what that costs is printed (63 ms
    /// on JW's GPU alone; 100 ms or more with another build sharing the machine, which is why this asserts
    /// nothing about the time: a wall-clock limit failed whenever another lease ran). Read it with
    /// `cargo test -p storylight-pipeline --lib the_base_plane -- --nocapture` on a quiet machine.
    #[test]
    fn the_base_plane_is_cheap_on_a_big_working_image() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let (w, h) = (4096u32, 2731u32);
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i % 241) as u8, 90, 255]).collect();
        vp.load_decoded_image(&DecodedImage { samples: Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 }).expect("load");
        let img = vp.image.as_ref().expect("loaded");
        assert!(img.base.is_some(), "a plane was made");
        let t = Instant::now();
        let _again = build_base(&vp.device, &vp.queue, &vp.base_pass, &img.texture, img.width, img.height).expect("a plane");
        vp.device.poll(wgpu::PollType::Wait).expect("poll");
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        eprintln!("base plane of {w}x{h}: {ms:.1} ms ({} adapter)", if vp.is_software { "software" } else { "hardware" });
        assert!(ms.is_finite() && ms >= 0.0);
    }

    /// #1129: every row and column of a picture of a scan's size comes out of the full-size draw, the last ones included. Seen on
    /// the software adapter (`STORYLIGHT_GPU=warp`), where the last row of a 994x1051 picture was drawn wrong.
    #[test]
    fn the_full_size_draw_keeps_the_last_row_and_column() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        for (w, h) in [(994u32, 1051u32), (1001, 1054), (1051, 994), (333, 1999)] {
            // smooth, so a row drawn from the right place is within a few levels of what went in
            let at = |x: u32, y: u32| [(40 + x * 150 / w) as u8, (40 + y * 150 / h) as u8, 90];
            let px: Vec<u8> = (0..h).flat_map(|y| (0..w).flat_map(move |x| { let c = at(x, y); [c[0], c[1], c[2], 255] })).collect();
            vp.load_decoded_image(&DecodedImage { samples: Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 }).expect("load");
            let out = vp.export_rgb8(2048, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export");
            assert_eq!((out.w, out.h), (w, h));
            let wrong: Vec<(u32, u32, [u8; 3], [u8; 3])> = (0..h)
                .flat_map(|y| (0..w).map(move |x| (x, y)))
                .filter_map(|(x, y)| {
                    let i = (y as usize * w as usize + x as usize) * 3;
                    let got = [out.rgb[i], out.rgb[i + 1], out.rgb[i + 2]];
                    let want = at(x, y);
                    got.iter().zip(want).any(|(g, t)| g.abs_diff(t) > 6).then_some((x, y, want, got))
                })
                .collect();
            assert!(wrong.is_empty(), "{w}x{h}: {} wrong pixels, the first (x, y, want, got) {:?}, the last {:?}", wrong.len(), wrong.first(), wrong.last());
        }
    }

    /// #147: a grey picture developed after `setup` has changed the viewport (masks, sliders).
    fn develop_with(w: u32, h: u32, grey: impl Fn(u32, u32) -> u8, setup: impl FnOnce(&mut Viewport)) -> Option<ExportImage> {
        let mut vp = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let g = grey(x, y);
                px.extend_from_slice(&[g, g, g, 255]);
            }
        }
        let d = DecodedImage { samples: Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 };
        vp.load_decoded_image(&d).expect("load");
        setup(&mut vp);
        Some(vp.export_rgb8(w.max(h), EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export"))
    }

    /// #938: a flat colour picture developed after `setup`.
    fn develop_flat(w: u32, h: u32, rgb: [u8; 3], setup: impl FnOnce(&mut Viewport)) -> Option<ExportImage> {
        let mut vp = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        let px: Vec<u8> = (0..w * h).flat_map(|_| [rgb[0], rgb[1], rgb[2], 255]).collect();
        let d = DecodedImage { samples: Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 };
        vp.load_decoded_image(&d).expect("load");
        setup(&mut vp);
        Some(vp.export_rgb8(w.max(h), EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export"))
    }

    fn turn_mask(amount: f32, hue: f32) -> masks::Mask {
        masks::Mask {
            invert: false,
            amount,
            components: vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Luminance { lo: 0.0, lo_feather: 0.0, hi: 1.0, hi_feather: 0.0 } }],
            points: Vec::new(),
            local: masks::Local { hue, ..Default::default() },
        }
    }

    fn srgb_to_lin(b: u8) -> f32 {
        let v = b as f32 / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    }

    /// OKLCH of a linear colour: (L, chroma, hue degrees).
    fn lch(c: [f32; 3]) -> (f32, f32, f32) {
        let l = masks::oklab_from_linear(c);
        (l[0], (l[1] * l[1] + l[2] * l[2]).sqrt(), l[2].atan2(l[1]).to_degrees().rem_euclid(360.0))
    }

    /// #938: +180 on a red patch is the complement at the same OKLCH lightness and chroma; 0 is no rotation; the angle adds.
    #[test]
    fn rotating_the_hue_in_oklch_keeps_lightness_and_chroma() {
        let red = [1.0f32, 0.0, 0.0];
        let (l0, c0, h0) = lch(red);
        let (l1, c1, h1) = lch(masks::rotate_hue(red, 180.0));
        assert!((l1 - l0).abs() < 1e-3 && (c1 - c0).abs() < 1e-3, "lightness {l0} -> {l1}, chroma {c0} -> {c1}");
        assert!(((h1 - h0).rem_euclid(360.0) - 180.0).abs() < 0.05, "hue {h0} -> {h1}: the complement");
        assert_eq!(masks::rotate_hue([0.3, 0.5, 0.2], 0.0), [0.3, 0.5, 0.2], "0 degrees is exactly no change");
        let c = [0.4f32, 0.2, 0.1];
        let twice = masks::rotate_hue(masks::rotate_hue(c, 40.0), 50.0);
        let once = masks::rotate_hue(c, 90.0);
        assert!((0..3).all(|i| (twice[i] - once[i]).abs() < 1e-4), "{twice:?} vs {once:?}");
        let grey = masks::rotate_hue([0.2, 0.2, 0.2], 120.0);
        assert!((0..3).all(|i| (grey[i] - 0.2).abs() < 1e-4), "a grey has no hue to turn: {grey:?}");
    }

    /// #938: the hue goes in the tail vec4 of its mask's block, second slot, and nothing else moves.
    #[test]
    fn a_masks_hue_packs_into_the_tail_vec4_and_moves_nothing_else() {
        let a = masks::pack(&[turn_mask(1.0, 0.0)]);
        let b = masks::pack(&[turn_mask(1.0, 120.0)]);
        let diff: Vec<usize> = (0..a.len()).filter(|&i| a[i] != b[i]).collect();
        assert_eq!(diff, vec![masks::BLOCK_TAIL + 1], "only the tail's second float changes");
        assert_eq!(b[masks::BLOCK_TAIL + 1], 120.0);
        assert_eq!(a.len(), b.len(), "the buffer does not grow");
    }

    /// #938: through the real shader a mask's Hue turns the colour like the CPU rotation, half the angle at half strength, and 0 changes nothing.
    #[test]
    fn a_masks_hue_turns_the_picture_like_the_cpu_rotation_at_every_alpha() {
        let rgb = [180u8, 90, 90];
        let Some(base) = develop_flat(32, 32, rgb, |_| {}) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let at = |img: &ExportImage| [img.rgb[0], img.rgb[1], img.rgb[2]];
        let lin = |p: [u8; 3]| [srgb_to_lin(p[0]), srgb_to_lin(p[1]), srgb_to_lin(p[2])];
        let enc = |c: [f32; 3]| c.map(|v| (base_tone::srgb_encode(v.max(0.0).min(1.0)) * 255.0).round() as i32);
        let none = develop_flat(32, 32, rgb, |vp| vp.masks = vec![turn_mask(1.0, 0.0)]).unwrap();
        assert_eq!(none.rgb, base.rgb, "a mask with hue 0 changes nothing");
        for (amount, hue, turned) in [(1.0f32, 180.0f32, 180.0f32), (0.5, 180.0, 90.0), (1.0, -60.0, -60.0)] {
            let got = develop_flat(32, 32, rgb, |vp| vp.masks = vec![turn_mask(amount, hue)]).unwrap();
            let want = enc(masks::rotate_hue(lin(at(&base)), turned));
            let g = at(&got);
            assert!((0..3).any(|i| (g[i] as i32 - at(&base)[i] as i32).abs() > 10), "the hue turn must change the picture: {g:?} vs {:?}", at(&base));
            assert!((0..3).all(|i| (g[i] as i32 - want[i]).abs() <= 2), "amount {amount} hue {hue}: got {g:?}, want {want:?} (a {turned} degree turn)");
        }
    }

    /// #938, measure only (env STORYLIGHT_HUE_COST = a file to write the numbers to): the GPU's wall per frame of a 1920x1080 view of a 4096x2731 picture with one full mask, Hue 45 against 0
    /// (the other sliders as they are), 20 frames each, p50 and p95. A no-op without the variable.
    #[test]
    fn what_a_masks_hue_costs_a_frame() {
        let Some(out) = std::env::var_os("STORYLIGHT_HUE_COST") else { return };
        let Ok(mut vp) = Viewport::new_offscreen(1920, 1080, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let (w, h) = (4096u32, 2731u32);
        let px: Vec<u8> = (0..w * h).flat_map(|i| [(i % 251) as u8, (i % 241) as u8, 90, 255]).collect();
        vp.load_decoded_image(&DecodedImage { samples: Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 }).expect("load");
        let mut rows = Vec::new();
        for round in 0..2 {
            for hue in [0.0f32, 45.0] {
                let mut m = turn_mask(1.0, hue);
                m.local.exposure = 0.05; // the mask is live either way
                vp.masks = vec![m];
                let mut ms = Vec::new();
                for i in 0..(8 + 20) {
                    vp.params.exposure_ev = (i % 5) as f32 * 0.01; // a different frame each time
                    let t = Instant::now();
                    vp.render().expect("render");
                    vp.device.poll(wgpu::PollType::Wait).expect("poll");
                    if i >= 8 {
                        ms.push(t.elapsed().as_secs_f64() * 1000.0);
                    }
                }
                ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
                rows.push(format!("round {round} hue {hue:>4}: p50 {:.2} ms  p95 {:.2} ms", ms[ms.len() / 2], ms[(ms.len() as f64 * 0.95) as usize - 1]));
            }
        }
        std::fs::write(out, format!("{} adapter\n{}\n", if vp.is_software { "software" } else { "hardware" }, rows.join("\n"))).unwrap();
    }

    /// #938: the pin. These renders (colours, a mask with sliders but no Hue) were taken BEFORE the shader learned to turn hue, and a mask whose hue is 0
    /// must keep drawing exactly these bytes, so every existing edit is byte-identical.
    #[test]
    fn a_mask_with_hue_zero_draws_the_same_bytes_as_before_hue_existed() {
        let mut hash = 0xcbf29ce484222325u64;
        for rgb in [[180u8, 90, 90], [40, 160, 220], [250, 240, 60], [20, 20, 25]] {
            let Some(img) = develop_flat(32, 32, rgb, |vp| {
                let mut m = turn_mask(0.8, 0.0);
                m.local.saturation = 0.3;
                m.local.exposure = 0.2;
                m.local.temp = 0.1;
                vp.masks = vec![m];
            }) else {
                crate::tests::no_gpu("GPU adapter");
                return;
            };
            for b in img.rgb {
                hash = (hash ^ b as u64).wrapping_mul(0x100000001b3);
            }
        }
        eprintln!("HUE0 PIN {hash:#x}");
        // the pin was printed by the code as it was before the shader learned to turn hue
        assert_eq!(hash, 0x785df0419c3c5b25, "a hue-0 mask no longer draws the bytes it drew before Hue existed");
    }

    fn lum_mask(lo: f32, lof: f32, hi: f32, hif: f32, exposure: f32) -> masks::Mask {
        masks::Mask {
            invert: false,
            amount: 1.0,
            components: vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Luminance { lo, lo_feather: lof, hi, hi_feather: hif } }],
            points: Vec::new(),
            local: masks::Local { exposure, ..Default::default() },
        }
    }

    /// The first red-channel byte of column `x` in row 0.
    fn at(img: &ExportImage, x: u32) -> i32 {
        img.rgb[(x * 3) as usize] as i32
    }

    /// Four bands of grey bytes: 40, 100, 160, 220 (each 32 px wide).
    fn bands(x: u32, _y: u32) -> u8 {
        [40u8, 100, 160, 220][(x / 32) as usize]
    }

    /// #147: a mask with no local sliders changes nothing, and with no masks the picture is as it was.
    #[test]
    fn a_mask_with_no_local_sliders_changes_nothing() {
        let (Some(none), Some(empty)) = (
            develop_with(128, 16, bands, |_| {}),
            develop_with(128, 16, bands, |vp| vp.masks = vec![lum_mask(0.0, 0.0, 1.0, 0.0, 0.0)]),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert_eq!(none.rgb, empty.rgb, "a mask that selects everything and adds nothing");
    }

    /// #147 / #149: a luminance range mask lights only its band; invert lights the rest.
    #[test]
    fn a_luminance_range_mask_changes_only_its_band_and_invert_changes_the_rest() {
        let (Some(base), Some(masked), Some(inverted)) = (
            develop_with(128, 16, bands, |_| {}),
            develop_with(128, 16, bands, |vp| vp.masks = vec![lum_mask(0.5, 0.0, 1.0, 0.0, 1.0)]),
            develop_with(128, 16, bands, |vp| {
                let mut m = lum_mask(0.5, 0.0, 1.0, 0.0, 1.0);
                m.invert = true;
                vp.masks = vec![m];
            }),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let cols = [16u32, 48, 80, 112]; // the middle of each band
        // bands 40 and 100 are below 0.5 (127.5): outside; 160 and 220 are inside
        assert_eq!((at(&masked, 16), at(&masked, 48)), (at(&base, 16), at(&base, 48)), "the dark bands are untouched");
        assert!(at(&masked, 80) > at(&base, 80) + 20, "the 160 band is brighter by about a stop: {} vs {}", at(&masked, 80), at(&base, 80));
        assert!(at(&masked, 112) > at(&base, 112), "so is the 220 band (until it clips): {} vs {}", at(&masked, 112), at(&base, 112));
        assert!(at(&inverted, 16) > at(&base, 16) && at(&inverted, 48) > at(&base, 48), "inverted, the dark bands are the ones lit");
        assert_eq!((at(&inverted, 80), at(&inverted, 112)), (at(&base, 80), at(&base, 112)), "and the bright ones are untouched");
        let _ = cols;
    }

    /// #147: a mask's local sliders ADD to the global ones, weighted by its alpha: a full-range mask
    /// of 1 EV at Amount 0.5 is the same as half a stop of global Exposure.
    #[test]
    fn local_sliders_add_to_the_global_ones_weighted_by_amount() {
        let ramp = |x: u32, _y: u32| (40 + x / 2) as u8;
        let (Some(global), Some(local)) = (
            develop_with(256, 8, ramp, |vp| vp.params.exposure_ev = 0.5),
            develop_with(256, 8, ramp, |vp| {
                let mut m = lum_mask(0.0, 0.0, 1.0, 0.0, 1.0);
                m.amount = 0.5;
                vp.masks = vec![m];
            }),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let worst = (0..256).map(|x| (at(&global, x) - at(&local, x)).abs()).max().unwrap();
        assert!(worst <= 1, "half of 1 EV in a mask is half a stop globally: off by {worst} levels");
    }

    /// #147: the GPU's alpha is the CPU mirror's: a feathered band on a ramp lights each pixel by
    /// `2^alpha` stops, with `Mask::alpha` the arithmetic.
    #[test]
    fn the_gpu_mask_alpha_matches_the_cpu_mirror() {
        let ramp = |x: u32, _y: u32| (60 + x / 2) as u8; // 60..187
        let m = lum_mask(0.45, 0.12, 0.65, 0.1, 0.8);
        let m2 = m.clone();
        let (Some(base), Some(lit)) = (develop_with(256, 8, ramp, |_| {}), develop_with(256, 8, ramp, move |vp| vp.masks = vec![m2])) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let to_lin = |g: f64| if g <= 0.04045 { g / 12.92 } else { ((g + 0.055) / 1.055).powf(2.4) };
        let to_srgb = |l: f64| if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
        let mut worst = 0;
        for x in (0..256u32).step_by(4) {
            let g = (60 + x / 2) as f64 / 255.0;
            let lin = to_lin(g);
            let a = m.alpha(masks::pixel_of([lin as f32; 3], 0.0)) as f64;
            let want = (to_srgb((lin * 2f64.powf(a * 0.8)).min(1.0)) * 255.0).round() as i32;
            worst = worst.max((at(&lit, x) - want).abs());
        }
        let _ = base;
        eprintln!("GPU against the CPU mirror, worst {worst} levels");
        assert!(worst <= 4, "the GPU's mask differs from the CPU mirror by {worst} levels");
    }

    /// #147: the overlay draws the chosen mask red where it selects, and only there.
    #[test]
    fn the_overlay_draws_the_mask_red_where_it_selects() {
        let (Some(base), Some(over)) = (
            develop_with(128, 16, bands, |_| {}),
            develop_with(128, 16, bands, |vp| {
                vp.masks = vec![lum_mask(0.5, 0.0, 1.0, 0.0, 0.0)];
                vp.mask_overlay = 1;
            }),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let green = |img: &ExportImage, x: u32| img.rgb[(x * 3 + 1) as usize] as i32;
        assert_eq!((at(&over, 16), green(&over, 16)), (at(&base, 16), green(&base, 16)), "outside the mask the picture is as it was");
        assert!(at(&over, 112) > at(&base, 112) - 1 && green(&over, 112) < green(&base, 112) - 40, "inside it is tinted red: green {} vs {}", green(&over, 112), green(&base, 112));
    }

    /// An offscreen viewport showing an 8-bit picture of `w` x `h` made by `px`.
    fn rgb_viewport(w: u32, h: u32, px: impl Fn(u32, u32) -> [u8; 3]) -> Option<Viewport> {
        let mut vp = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        let mut data = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = px(x, y);
                data.extend_from_slice(&[r, g, b, 255]);
            }
        }
        let d = DecodedImage { samples: Samples::Rgba8(data), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 };
        vp.load_decoded_image(&d).expect("load");
        Some(vp)
    }

    /// An export, failing when the GPU reported an error meanwhile (a shader that does not validate renders black and `export_rgb8`
    /// still says Ok: #348).
    fn export_of(vp: &mut Viewport, w: u32, h: u32) -> ExportImage {
        let img = vp.export_rgb8(w.max(h), EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export");
        if let Some(why) = vp.lost() {
            panic!("the GPU reported an error while exporting: {why}");
        }
        img
    }

    /// #855: the heat map draws the mask's strength as the inferno colour of its alpha, 45 % over the photo, nothing where the alpha is
    /// 0; with the plain style the overlay is still the red it was.
    #[test]
    fn the_heat_map_draws_the_masks_strength_in_inferno_colours() {
        let on = |amount: f32, style: u32| {
            rgb_viewport(128, 16, |x, _| [[40u8, 100, 160, 220][(x / 32) as usize]; 3]).map(|mut vp| {
                let mut m = lum_mask(0.5, 0.0, 1.0, 0.0, 0.0);
                m.amount = amount;
                vp.masks = vec![m];
                vp.mask_overlay = 1;
                vp.mask_overlay_style = style;
                export_of(&mut vp, 128, 16)
            })
        };
        let (Some(base), Some(full), Some(half), Some(red)) = (
            rgb_viewport(128, 16, |x, _| [[40u8, 100, 160, 220][(x / 32) as usize]; 3]).map(|mut vp| export_of(&mut vp, 128, 16)),
            on(1.0, masks::OVERLAY_HEAT),
            on(0.5, masks::OVERLAY_HEAT),
            on(1.0, 0),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let px = |img: &ExportImage, x: u32| -> [f32; 3] { let i = (x * 3) as usize; [img.rgb[i] as f32, img.rgb[i + 1] as f32, img.rgb[i + 2] as f32] };
        let want = |photo: [f32; 3], t: f32, w: f32| -> [f32; 3] { let m = masks::inferno_at(t); [0, 1, 2].map(|c| photo[c] + (m[c] - photo[c]) * w) };
        for (x, label) in [(112u32, "the bright band"), (80, "a band the mask selects")] {
            let (got, w) = (px(&full, x), want(px(&base, x), 1.0, 0.45));
            for c in 0..3 {
                assert!((got[c] - w[c]).abs() <= 2.5, "100 % over {label}: channel {c} is {} want {}", got[c], w[c]);
            }
        }
        let (got, w) = (px(&half, 112), want(px(&base, 112), 0.5, 0.45));
        for c in 0..3 {
            assert!((got[c] - w[c]).abs() <= 2.5, "50 %: channel {c} is {} want {}", got[c], w[c]);
        }
        assert_eq!(px(&full, 16), px(&base, 16), "0 %: the photo is as it was, nothing drawn");
        assert!(px(&red, 112)[1] < px(&base, 112)[1] - 40.0, "the plain style is the red overlay it always was");
    }

    /// #855: with the heat map on, the photo under it can go greyer and darker so its colours do not compete with the map's.
    #[test]
    fn the_heat_map_can_grey_the_photo_under_it() {
        let coloured = |x: u32, _| if x < 64 { [200u8, 60, 60] } else { [60u8, 60, 200] };
        let on = |style: u32| {
            rgb_viewport(128, 16, coloured).map(|mut vp| {
                vp.masks = vec![lum_mask(0.98, 0.0, 1.0, 0.0, 0.0)]; // selects nothing here: only the photo's own colours are compared
                vp.mask_overlay = 1;
                vp.mask_overlay_style = style;
                export_of(&mut vp, 128, 16)
            })
        };
        let (Some(plain), Some(grey)) = (on(masks::OVERLAY_HEAT), on(masks::OVERLAY_HEAT | masks::OVERLAY_DESATURATE)) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let spread = |img: &ExportImage| { let p = &img.rgb[(8 * 3) as usize..(8 * 3 + 3) as usize]; (p.iter().max().unwrap() - p.iter().min().unwrap()) as f32 };
        let level = |img: &ExportImage| img.rgb[(8 * 3) as usize..(8 * 3 + 3) as usize].iter().map(|&v| v as f32).sum::<f32>();
        assert!(spread(&grey) < spread(&plain) * 0.4, "greyer: {} vs {}", spread(&grey), spread(&plain));
        assert!(level(&grey) < level(&plain), "and darker: {} vs {}", level(&grey), level(&plain));
    }

    /// #858 (CPU): an entirely black picture is refused, a picture with any light in it, and a tiny one, are not.
    #[test]
    fn an_entirely_black_export_is_refused() {
        let img = |w: u32, h: u32, rgb: Vec<u8>| ExportImage { w, h, rgb, times: ExportTimes::default() };
        assert!(img(32, 32, vec![0; 32 * 32 * 3]).ensure_drawn().is_err(), "a black frame");
        let mut lit = vec![0u8; 32 * 32 * 3];
        lit[1000] = 1;
        assert!(img(32, 32, lit).ensure_drawn().is_ok(), "one lit byte is a picture");
        assert!(img(4, 4, vec![0; 4 * 4 * 3]).ensure_drawn().is_ok(), "a thumbnail-sized black is left to the caller");
    }

    /// #858 (GPU): a viewport whose GPU reported an error refuses to export and to draw a fit picture, instead of returning black as
    /// success; one that is fine still exports.
    #[test]
    fn a_viewport_that_lost_its_gpu_refuses_to_export() {
        let Some(mut vp) = rgb_viewport(128, 16, |x, _| [[40u8, 100, 160, 220][(x / 32) as usize]; 3]) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert!(vp.export_rgb8(128, EXPORT_TILE_MARGIN, &mut |_, _| true).is_ok(), "a working viewport exports");
        assert!(vp.export_fit_rgb8(64).is_ok(), "and draws a fit picture");
        assert!(vp.export_rgb8(128, EXPORT_TILE_MARGIN, &mut |_, _| true).unwrap().ensure_drawn().is_ok(), "a drawn picture passes the black check");
        *vp.lost.lock().unwrap() = Some("test: the device was reset".to_string());
        let full = vp.export_rgb8(128, EXPORT_TILE_MARGIN, &mut |_, _| true);
        assert!(full.is_err() && full.err().unwrap().to_string().contains("device was reset"), "a lost GPU: no full export");
        let fit = vp.export_fit_rgb8(64);
        assert!(fit.is_err() && fit.err().unwrap().to_string().contains("device was reset"), "a lost GPU: no fit picture");
    }

    /// #858 (GPU): a GPU validation error raised DURING an export is caught by the export's own error scope and returned: the export
    /// fails and the viewport is not marked lost by it.
    #[test]
    fn a_gpu_error_during_an_export_is_an_error_not_a_black_picture() {
        let Some(mut vp) = rgb_viewport(128, 16, |x, _| [[40u8, 100, 160, 220][(x / 32) as usize]; 3]) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let device = vp.device.clone();
        let r = guarded(&device, || {
            let _ = device.create_buffer(&wgpu::BufferDescriptor { label: Some("too big"), size: u64::MAX / 4, usage: wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
        });
        assert!(r.is_err(), "the scope sees a validation error made inside it");
        assert!(vp.lost().is_none(), "and it is not an uncaptured error that marks the viewport lost");
        assert!(vp.export_rgb8(128, EXPORT_TILE_MARGIN, &mut |_, _| true).is_ok(), "the viewport still exports afterwards");
    }

    /// #855 slice 2: a small selection fades the rest of the photo toward black by the distance from it (clear at the match, 80 % dark
    /// far away); a big one fades nothing; a different mask starts clear until its own coverage is measured.
    #[test]
    fn a_small_selection_fades_the_rest_of_the_photo_and_a_big_one_does_not() {
        // the four bands (40, 100, 160, 220) with a 4-wide patch of 130 at x 50..54 inside the second: about 3 % of the frame, and the
        // only place a range around 130 selects
        let pic = |x: u32, _| if (50..54).contains(&x) { [130u8; 3] } else { [[40u8, 100, 160, 220][(x / 32) as usize]; 3] };
        let mk = |range: (f32, f32)| {
            rgb_viewport(128, 16, pic).map(|mut vp| {
                vp.masks = vec![lum_mask(range.0, 0.0, range.1, 0.0, 0.0)];
                vp.mask_overlay = 1;
                vp.mask_overlay_style = masks::OVERLAY_HEAT;
                vp
            })
        };
        let (Some(mut small), Some(mut small_unmeasured), Some(mut big), Some(plain)) = (mk((0.45, 0.55)), mk((0.45, 0.55)), mk((0.1, 1.0)), rgb_viewport(128, 16, pic).map(|mut vp| export_of(&mut vp, 128, 16))) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let before = export_of(&mut small_unmeasured, 128, 16);
        let cov = small.mask_coverage().expect("coverage");
        assert!(cov.max > 0.9 && cov.share_over_half < masks::SMALL_SELECTION, "the patch is a small selection: {cov:?}");
        let after = export_of(&mut small, 128, 16);
        let px = |img: &ExportImage, x: u32| img.rgb[(x * 3) as usize] as f32;
        assert!((px(&before, 120) - px(&plain, 120)).abs() <= 1.0, "no fade before the coverage is measured");
        assert!(px(&after, 120) < px(&plain, 120) * 0.3, "far from the match it is about 80 % darker: {} of {}", px(&after, 120), px(&plain, 120));
        assert!(px(&after, 46) > px(&plain, 46) * 0.8, "right beside the match it is clear: {} of {}", px(&after, 46), px(&plain, 46));
        assert!(px(&after, 34) < px(&after, 46) && px(&after, 34) > px(&plain, 34) * 0.05, "a gradient, darker with distance: {} then {}", px(&after, 46), px(&after, 34));
        small.show_mask(0);
        small.show_mask(1);
        let again = export_of(&mut small, 128, 16);
        assert!((px(&again, 120) - px(&plain, 120)).abs() <= 1.0, "showing a mask again starts clear until it is measured");
        let big_before = export_of(&mut big, 128, 16);
        let c = big.mask_coverage().expect("coverage");
        assert!(c.share_over_half >= masks::SMALL_SELECTION, "a big selection: {c:?}");
        assert!(export_of(&mut big, 128, 16).rgb == big_before.rgb, "a big selection fades nothing");
    }

    /// #855: the coverage of a shown mask, measured on a small render of its alpha: the strongest alpha and the share over half.
    #[test]
    fn a_shown_mask_says_how_much_of_the_photo_it_selects() {
        let bands = |x: u32, _| [[40u8, 100, 160, 220][(x / 32) as usize]; 3];
        let (Some(mut half), Some(mut none), Some(mut hidden)) = (rgb_viewport(128, 16, bands), rgb_viewport(128, 16, bands), rgb_viewport(128, 16, bands)) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        half.masks = vec![lum_mask(0.5, 0.0, 1.0, 0.0, 0.0)];
        half.mask_overlay = 1;
        let c = half.mask_coverage().expect("coverage");
        assert!(c.max > 0.95 && (c.share_over_half - 0.5).abs() < 0.06, "the right half: {c:?}");
        assert_eq!(half.mask_overlay_style, 0, "the style it asked is put back");
        none.masks = vec![lum_mask(0.99, 0.0, 1.0, 0.0, 0.0)];
        none.mask_overlay = 1;
        assert_eq!(none.mask_coverage().expect("coverage"), MaskCoverage::default(), "a mask that selects nothing says 0");
        hidden.masks = vec![lum_mask(0.5, 0.0, 1.0, 0.0, 0.0)];
        assert_eq!(hidden.mask_coverage().expect("coverage"), MaskCoverage::default(), "no shown mask: 0");
    }

    /// #865: the thumbnails of rule masks, drawn from the photo's own pixels at 96 px: white where the rule selects, black elsewhere; the
    /// shown mask and its style stay as they were; an index that is no mask is left out.
    #[test]
    fn rule_masks_are_drawn_small_for_their_thumbnails() {
        let bands = |x: u32, _| [[40u8, 100, 160, 220][(x / 32) as usize]; 3];
        let Some(mut vp) = rgb_viewport(128, 16, bands) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.masks = vec![lum_mask(0.5, 0.0, 1.0, 0.0, 0.0), lum_mask(0.0, 0.0, 0.3, 0.0, 0.0)];
        vp.mask_overlay = 2;
        vp.mask_overlay_style = masks::OVERLAY_HEAT;
        let t = vp.mask_thumbs(&[1, 2, 3, 0]).expect("thumbnails");
        assert_eq!(t.iter().map(|x| x.0).collect::<Vec<_>>(), vec![1, 2], "the two masks, not the indexes that are none");
        let (_, w, h, a) = &t[0];
        assert_eq!(a.len(), (*w * *h) as usize);
        let at = |x: f32| a[((h / 2) * w + (x * *w as f32) as u32) as usize];
        assert!(at(0.75) > 240 && at(0.25) < 15, "the right half is selected: {} and {}", at(0.75), at(0.25));
        let (_, w2, h2, b) = &t[1];
        let at2 = |x: f32| b[((h2 / 2) * w2 + (x * *w2 as f32) as u32) as usize];
        assert!(at2(0.1) > 240 && at2(0.75) < 15, "the darkest band is selected by the other: {} and {}", at2(0.1), at2(0.75));
        assert_eq!((vp.mask_overlay, vp.mask_overlay_style), (2, masks::OVERLAY_HEAT), "the shown mask and its style are put back");
        let mut none = rgb_viewport(128, 16, bands).expect("viewport");
        none.masks = vec![lum_mask(0.5, 0.0, 1.0, 0.0, 0.0)];
        assert_eq!(none.mask_thumbs(&[1]).expect("thumbnails").len(), 1, "a mask can be drawn with none shown");
    }

    fn mask_ref(target: u32, invert: bool, exposure: f32) -> masks::Mask {
        masks::Mask {
            invert: false,
            amount: 1.0,
            components: vec![masks::Component { op: masks::Op::Add, invert, kind: masks::Kind::Mask { target } }],
            points: Vec::new(),
            local: masks::Local { exposure, ..Default::default() },
        }
    }

    /// #150: a mask that reads another renders pixel for pixel what that mask does directly, whichever of the two is listed first, and
    /// inverted it renders the rest.
    #[test]
    fn a_mask_that_reads_another_renders_as_that_mask_does_directly() {
        // the block: a range with NO sliders (it changes nothing itself) and a mask that reads it and adds 1 EV
        let direct = |inv: bool| {
            let mut m = lum_mask(0.5, 0.0, 1.0, 0.0, 1.0);
            m.invert = inv;
            vec![m]
        };
        let (Some(want), Some(want_inv), Some(after), Some(before), Some(inverted), Some(base)) = (
            develop_with(128, 16, bands, |vp| vp.masks = direct(false)),
            develop_with(128, 16, bands, |vp| vp.masks = direct(true)),
            develop_with(128, 16, bands, |vp| vp.masks = vec![lum_mask(0.5, 0.0, 1.0, 0.0, 0.0), mask_ref(0, false, 1.0)]),
            develop_with(128, 16, bands, |vp| vp.masks = vec![mask_ref(1, false, 1.0), lum_mask(0.5, 0.0, 1.0, 0.0, 0.0)]),
            develop_with(128, 16, bands, |vp| vp.masks = vec![lum_mask(0.5, 0.0, 1.0, 0.0, 0.0), mask_ref(0, true, 1.0)]),
            develop_with(128, 16, bands, |_| {}),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert_ne!(want.rgb, base.rgb, "the direct mask does something");
        assert_eq!(after.rgb, want.rgb, "the reader listed after the range it reads");
        assert_eq!(before.rgb, want.rgb, "and listed before it: the host orders the blocks");
        assert_eq!(inverted.rgb, want_inv.rgb, "inverted at the point of use is the range's inverse");
    }

    /// #150 (a), on the GPU: a target at Amount 50 % with invert on, with no sliders of its own, read through a reference that adds 1 EV,
    /// renders what one mask with that Amount, invert and 1 EV renders: the reference brings the shape as the overlay shows it.
    #[test]
    fn a_reference_brings_the_target_after_its_amount_and_invert() {
        let direct = {
            let mut m = lum_mask(0.5, 0.0, 1.0, 0.0, 1.0);
            m.invert = true;
            m.amount = 0.5;
            m
        };
        let target = {
            let mut m = lum_mask(0.5, 0.0, 1.0, 0.0, 0.0);
            m.invert = true;
            m.amount = 0.5;
            m
        };
        let (Some(want), Some(got), Some(base)) = (
            develop_with(128, 16, bands, move |vp| vp.masks = vec![direct]),
            develop_with(128, 16, bands, move |vp| vp.masks = vec![target, mask_ref(0, false, 1.0)]),
            develop_with(128, 16, bands, |_| {}),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert_ne!(want.rgb, base.rgb, "the direct mask does something");
        assert_eq!(got.rgb, want.rgb, "through the reference it is the same picture, pixel for pixel");
    }

    /// #150: the overlay shows the mask the user chose when the host has put the blocks in another order, and a cycle ends.
    #[test]
    fn the_overlay_follows_the_mask_through_the_evaluation_order_and_a_cycle_ends() {
        let green = |img: &ExportImage, x: u32| img.rgb[(x * 3 + 1) as usize] as i32;
        // list: [the reader (everything the range is NOT), the range]. Overlay 1 is the reader (red on the dark bands), 2 the range (the bright ones).
        let (Some(base), Some(reader), Some(range)) = (
            develop_with(128, 16, bands, |_| {}),
            develop_with(128, 16, bands, |vp| {
                vp.masks = vec![mask_ref(1, true, 0.0), lum_mask(0.5, 0.0, 1.0, 0.0, 0.0)];
                vp.mask_overlay = 1;
            }),
            develop_with(128, 16, bands, |vp| {
                vp.masks = vec![mask_ref(1, true, 0.0), lum_mask(0.5, 0.0, 1.0, 0.0, 0.0)];
                vp.mask_overlay = 2;
            }),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        // (band 100 is the one that shows red on the dark side: the 40 band has little green to lose)
        assert!(green(&reader, 48) < green(&base, 48) - 25 && green(&reader, 112) >= green(&base, 112) - 1, "overlay 1: the reader, the dark side");
        assert!(green(&range, 112) < green(&base, 112) - 40 && green(&range, 48) >= green(&base, 48) - 1, "overlay 2: the range, the bright side");
        // two masks that read each other: the render ends and, each selecting nothing of its own, changes nothing
        let Some(ring) = develop_with(128, 16, bands, |vp| vp.masks = vec![mask_ref(1, false, 1.0), mask_ref(0, false, 1.0)]) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert_eq!(ring.rgb, base.rgb, "a cycle reads as empty, not as a hang or a leak");
    }

    /// #150: what a reference costs (ruling 4: measure, do not assume). The same picture with 8 masks that each read nothing and
    /// with 8 masks of which 4 read another, exported 7 times each; the medians are printed
    /// (`cargo test -p storylight-pipeline --lib references_cost -- --nocapture`, through build.ps1) and the references are asserted
    /// to cost under half as much again, a bound that only a per-pixel evaluation of the target (the thing the design avoids) would break.
    #[test]
    fn references_cost_a_read_not_an_evaluation() {
        let (w, h) = (2048u32, 1366u32);
        let grad = |x: u32, y: u32| (30 + (x * 190 / w) + (y % 7)) as u8;
        let plain: Vec<masks::Mask> = (0..8).map(|i| lum_mask(0.1 + 0.05 * i as f32, 0.05, 0.9, 0.05, 0.1)).collect();
        let mut refs = plain.clone();
        for i in 4..8 {
            refs[i] = mask_ref((i - 4) as u32, i % 2 == 0, 0.1);
        }
        let time = |ms: Vec<masks::Mask>| -> Option<f64> {
            let mut v = Vec::new();
            for _ in 0..7 {
                let t = Instant::now();
                develop_with(w, h, grad, |vp| vp.masks = ms.clone())?;
                v.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            Some(v[3])
        };
        let (Some(a), Some(b)) = (time(plain), time(refs)) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        eprintln!("8 masks, {w}x{h}, median of 7 (includes the upload and the export): no references {a:.0} ms, 4 reading another {b:.0} ms ({:+.1} %)", (b / a - 1.0) * 100.0);
        assert!(b < a * 1.5, "references cost {b:.0} ms against {a:.0} ms");
    }

    /// #149: a coloured picture developed after `setup` has changed the viewport.
    fn develop_rgb(w: u32, h: u32, pix: impl Fn(u32, u32) -> [u8; 3], setup: impl FnOnce(&mut Viewport)) -> Option<ExportImage> {
        let mut vp = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let [r, g, b] = pix(x, y);
                px.extend_from_slice(&[r, g, b, 255]);
            }
        }
        let d = DecodedImage { samples: Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 };
        vp.load_decoded_image(&d).expect("load");
        setup(&mut vp);
        Some(vp.export_rgb8(w.max(h), EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export"))
    }

    fn hue_mask(center: f32, width: f32, feather: f32, min_sat: f32, exposure: f32) -> masks::Mask {
        masks::Mask {
            invert: false,
            amount: 1.0,
            components: vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Hue { center, width, feather, min_sat } }],
            points: Vec::new(),
            local: masks::Local { exposure, ..Default::default() },
        }
    }

    /// #149: a hue range lights the sky and leaves orange and grey alone.
    #[test]
    fn a_hue_range_mask_changes_only_its_colours() {
        let bands = |x: u32, _y: u32| match x / 32 {
            0 => [40u8, 90, 200],   // sky blue, about 220 degrees
            1 => [200u8, 110, 40],  // orange
            _ => [120u8, 120, 120], // grey
        };
        let (Some(base), Some(lit)) = (
            develop_rgb(96, 8, bands, |_| {}),
            develop_rgb(96, 8, bands, |vp| vp.masks = vec![hue_mask(215.0, 40.0, 20.0, 0.2, 1.0)]),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let blue = |img: &ExportImage, x: u32| img.rgb[(x * 3 + 2) as usize] as i32;
        assert!(blue(&lit, 16) > blue(&base, 16) + 10, "the blue is lit: {} vs {}", blue(&lit, 16), blue(&base, 16));
        assert_eq!(&lit.rgb[(48 * 3) as usize..(48 * 3 + 3) as usize], &base.rgb[(48 * 3) as usize..(48 * 3 + 3) as usize], "orange untouched");
        assert_eq!(&lit.rgb[(80 * 3) as usize..(80 * 3 + 3) as usize], &base.rgb[(80 * 3) as usize..(80 * 3 + 3) as usize], "grey untouched");
    }

    /// #149: the GPU's hue alpha is the CPU mirror's, around the whole hue circle.
    #[test]
    fn the_gpu_hue_alpha_matches_the_cpu_mirror() {
        // a hue sweep at saturation 0.7, value 0.6
        let sweep = |x: u32, _y: u32| {
            let h = x as f32 * 360.0 / 256.0;
            let (s, v) = (0.7f32, 0.6f32);
            let c = v * s;
            let hp = h / 60.0;
            let xx = c * (1.0 - (hp % 2.0 - 1.0).abs());
            let (r, g, b) = match hp as u32 { 0 => (c, xx, 0.0), 1 => (xx, c, 0.0), 2 => (0.0, c, xx), 3 => (0.0, xx, c), 4 => (xx, 0.0, c), _ => (c, 0.0, xx) };
            let m = v - c;
            [((r + m) * 255.0).round() as u8, ((g + m) * 255.0).round() as u8, ((b + m) * 255.0).round() as u8]
        };
        let m = hue_mask(350.0, 30.0, 25.0, 0.3, 0.8); // red, across the 0/360 seam
        let m2 = m.clone();
        let Some(lit) = develop_rgb(256, 4, sweep, move |vp| vp.masks = vec![m2]) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let to_lin = |g: f64| if g <= 0.04045 { g / 12.92 } else { ((g + 0.055) / 1.055).powf(2.4) };
        let to_srgb = |l: f64| if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
        let mut worst = 0;
        let mut selected = 0;
        for x in (0..256u32).step_by(3) {
            let rgb = sweep(x, 0);
            let lin = [to_lin(rgb[0] as f64 / 255.0), to_lin(rgb[1] as f64 / 255.0), to_lin(rgb[2] as f64 / 255.0)];
            let a = m.alpha(masks::pixel_of([lin[0] as f32, lin[1] as f32, lin[2] as f32], 0.0)) as f64;
            if a > 0.0 {
                selected += 1;
            }
            for c in 0..3 {
                let want = (to_srgb((lin[c] * 2f64.powf(a * 0.8)).min(1.0)) * 255.0).round() as i32;
                worst = worst.max((lit.rgb[(x * 3) as usize + c] as i32 - want).abs());
            }
        }
        eprintln!("GPU hue alpha against the CPU mirror, worst {worst} levels over {selected} selected samples");
        assert!(selected > 10, "the sweep has reds in it");
        assert!(worst <= 4, "the GPU's hue mask differs from the CPU mirror by {worst} levels");
    }

    /// #149: a hue range reads the picture after the GLOBAL white balance, as the screen shows it: a neutral
    /// grey the range does not select is selected once the global Temp cools it to blue, and a mask's
    /// own Temp does not move what it selects.
    #[test]
    fn a_hue_range_follows_the_global_white_balance_and_not_its_own() {
        let neutral = |_x: u32, _y: u32| [120u8, 120, 120];
        let blue_mask = |local_temp: f32| {
            let mut m = hue_mask(215.0, 40.0, 20.0, 0.1, 1.0);
            m.local.temp = local_temp;
            m
        };
        let (Some(plain), Some(masked), Some(cooled), Some(cooled_masked), Some(own_temp)) = (
            develop_rgb(8, 4, neutral, |_| {}),
            develop_rgb(8, 4, neutral, |vp| vp.masks = vec![blue_mask(0.0)]),
            develop_rgb(8, 4, neutral, |vp| vp.params.temp = -1.0),
            develop_rgb(8, 4, neutral, |vp| {
                vp.params.temp = -1.0;
                vp.masks = vec![blue_mask(0.0)];
            }),
            develop_rgb(8, 4, neutral, |vp| vp.masks = vec![blue_mask(-1.0)]),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert_eq!(plain.rgb, masked.rgb, "a neutral grey is not sky blue: the mask selects nothing");
        assert_ne!(cooled.rgb, cooled_masked.rgb, "cooled by the global Temp it is blue, and the mask lights it");
        // The mask's own Temp cools what it selects, but it selected nothing, so nothing changed.
        assert_eq!(own_temp.rgb, plain.rgb, "a mask's own Temp does not move what it selects");
    }

    /// #148: a grey picture of `orientation` (EXIF, 1..8) developed after `setup`.
    fn develop_oriented(w: u32, h: u32, orientation: u32, grey: u8, setup: impl FnOnce(&mut Viewport)) -> Option<ExportImage> {
        let mut vp = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        let px: Vec<u8> = (0..w * h).flat_map(|_| [grey, grey, grey, 255]).collect();
        let d = DecodedImage { samples: Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation, decode_ms: 0.0 };
        vp.load_decoded_image(&d).expect("load");
        setup(&mut vp);
        Some(vp.export_rgb8(w.max(h), EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export"))
    }

    fn gradient_mask(kind: masks::Kind, exposure: f32) -> masks::Mask {
        masks::Mask {
            invert: false,
            amount: 1.0,
            components: vec![masks::Component { op: masks::Op::Add, invert: false, kind }],
            points: Vec::new(),
            local: masks::Local { exposure, ..Default::default() },
        }
    }

    /// What a grey byte becomes with `ev` stops added where the mask has alpha `a`.
    fn lit_byte(grey: u8, a: f32, ev: f32) -> i32 {
        let to_lin = |g: f64| if g <= 0.04045 { g / 12.92 } else { ((g + 0.055) / 1.055).powf(2.4) };
        let to_srgb = |l: f64| if l <= 0.0031308 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
        (to_srgb((to_lin(grey as f64 / 255.0) * 2f64.powf((a * ev) as f64)).min(1.0)) * 255.0).round() as i32
    }

    /// #148: the GPU's linear and radial gradients are the CPU mirror's, pixel for pixel, on a picture
    /// that is not square (so the square-space maths is tested).
    #[test]
    fn the_gpu_gradients_match_the_cpu_mirror() {
        let (w, h) = (128u32, 64u32);
        let aspect = w as f32 / h as f32;
        for (what, kind) in [
            ("linear", masks::Kind::Linear { x0: 0.2, y0: 0.1, x1: 0.8, y1: 0.7 }),
            ("radial", masks::Kind::Radial { cx: 0.45, cy: 0.5, rx: 0.4, ry: 0.25, feather: 0.6, angle: 0.0 }),
        ] {
            let m = gradient_mask(kind, 1.0);
            let m2 = m.clone();
            let Some(img) = develop_with(w, h, |_, _| 100, move |vp| vp.masks = vec![m2]) else {
                crate::tests::no_gpu("GPU adapter");
                return;
            };
            let mut worst = 0;
            let mut partial = 0;
            for y in (0..h).step_by(3) {
                for x in (0..w).step_by(3) {
                    let a = m.alpha(masks::Pixel::default().at([(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32], aspect));
                    if a > 0.05 && a < 0.95 {
                        partial += 1;
                    }
                    let got = img.rgb[((y * w + x) * 3) as usize] as i32;
                    worst = worst.max((got - lit_byte(100, a, 1.0)).abs());
                }
            }
            eprintln!("{what} gradient, GPU against the CPU mirror: worst {worst} levels over {partial} eased samples");
            assert!(partial > 20, "{what}: the picture has an eased part");
            assert!(worst <= 2, "{what} gradient differs from the CPU mirror by {worst} levels");
        }
    }

    /// #936: a turned radial and a polygon (a 100-point one among them) on the GPU are the CPU mirror's, pixel for pixel, on a picture
    /// that is not square. Needs a graphics device; the render cost is measured at closure.
    #[test]
    fn the_gpu_turned_radial_and_polygon_match_the_cpu_mirror() {
        let (w, h) = (128u32, 64u32);
        let aspect = w as f32 / h as f32;
        let star: Vec<[f32; 2]> = (0..100).map(|i| {
            let t = i as f32 / 100.0 * std::f32::consts::TAU;
            let r = if i % 2 == 0 { 0.4 } else { 0.22 };
            [0.5 + r * t.cos() / aspect, 0.5 + r * t.sin()]
        }).collect();
        let cases: Vec<(&str, Vec<masks::Component>, Vec<[f32; 2]>)> = vec![
            ("turned radial", vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Radial { cx: 0.45, cy: 0.5, rx: 0.4, ry: 0.15, feather: 0.6, angle: 33.0 } }], vec![]),
            ("triangle", vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Polygon { start: 0, count: 3, feather: 0.2 } }], vec![[0.1, 0.9], [0.5, 0.1], [0.9, 0.8]]),
            ("100-point star", vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Polygon { start: 0, count: 100, feather: 0.1 } }], star),
        ];
        for (what, components, points) in cases {
            let m = masks::Mask { invert: false, amount: 1.0, components, points, local: masks::Local { exposure: 1.0, ..Default::default() } };
            let m2 = m.clone();
            let Some(img) = develop_with(w, h, |_, _| 100, move |vp| vp.masks = vec![m2]) else {
                crate::tests::no_gpu("GPU adapter");
                return;
            };
            let (mut worst, mut partial) = (0, 0);
            for y in (0..h).step_by(2) {
                for x in (0..w).step_by(2) {
                    let a = m.alpha(masks::Pixel::default().at([(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32], aspect));
                    if a > 0.05 && a < 0.95 {
                        partial += 1;
                    }
                    let got = img.rgb[((y * w + x) * 3) as usize] as i32;
                    worst = worst.max((got - lit_byte(100, a, 1.0)).abs());
                }
            }
            eprintln!("{what}, GPU against the CPU mirror: worst {worst} levels over {partial} eased samples");
            assert!(worst <= 2, "{what} differs from the CPU mirror by {worst} levels");
        }
    }

    /// #151: a stored raster is a mask: the GPU's bilinear read of a layer is the CPU mirror's, and a
    /// mask built on it lights the picture where the raster says.
    #[test]
    fn a_stored_raster_is_a_mask_and_the_gpu_matches_the_cpu_mirror() {
        let (w, h) = (128u32, 64u32);
        // a raster that is not the picture's size or shape: 40 x 20, a ramp left to right with a hole
        let (rw, rh) = (40u32, 20u32);
        let alpha: Vec<u8> = (0..rh)
            .flat_map(|y| (0..rw).map(move |x| if (10..16).contains(&x) && (5..12).contains(&y) { 0 } else { (x * 255 / (rw - 1)) as u8 }))
            .collect();
        let m = masks::Mask {
            invert: false,
            amount: 1.0,
            components: vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Raster { layer: 2 } }],
            points: Vec::new(),
            local: masks::Local { exposure: 1.0, ..Default::default() },
        };
        let (m2, a2) = (m.clone(), alpha.clone());
        let Some(img) = develop_with(w, h, |_, _| 100, move |vp| {
            vp.set_mask_raster(2, "ramp", rw, rh, &a2);
            assert_eq!(vp.mask_raster_tag(2), "ramp");
            vp.masks = vec![m2];
        }) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let mut worst = 0;
        let mut partial = 0;
        for y in (0..h).step_by(3) {
            for x in (0..w).step_by(3) {
                let pos = [(x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32];
                let mut px = masks::Pixel::default().at(pos, w as f32 / h as f32);
                px.raster[2] = masks::sample_raster(rw, rh, &alpha, pos);
                let a = m.alpha(px);
                if a > 0.05 && a < 0.95 {
                    partial += 1;
                }
                let got = img.rgb[((y * w + x) * 3) as usize] as i32;
                worst = worst.max((got - lit_byte(100, a, 1.0)).abs());
            }
        }
        eprintln!("raster mask, GPU against the CPU mirror: worst {worst} levels over {partial} eased samples");
        assert!(partial > 100, "the raster has a ramp");
        assert!(worst <= 3, "raster mask differs from the CPU mirror by {worst} levels");
    }

    /// A mask lighting its raster's layer `layer` by one stop (so the picture shows the raster).
    fn light_by_raster(layer: u32) -> masks::Mask {
        masks::Mask {
            invert: false,
            amount: 1.0,
            components: vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Raster { layer } }],
            points: Vec::new(),
            local: masks::Local { exposure: 1.0, ..Default::default() },
        }
    }

    /// #861: a sky raster 2048 wide whose twig is two texels wide (a dark line in the sky, columns 1023 and 1024), shown at the picture's own
    /// 2048 px: how much of the lit sky's brightness the twig keeps out (1 = the twig stays as dark as the picture with no mask).
    fn twig_contrast(vp_setup: impl FnOnce(&mut Viewport)) -> Option<f64> {
        let (w, h) = (2048u32, 1024u32);
        let plain = develop_with(w, h, |_, _| 100, |_| {})?;
        let lit = develop_with(w, h, |_, _| 100, vp_setup)?;
        let at = |img: &ExportImage, x: u32| -> f64 { (200..800).map(|y| img.rgb[((y * w + x) * 3) as usize] as f64).sum::<f64>() / 600.0 };
        let (base, sky) = (at(&plain, 100), at(&lit, 300));
        let twig = (at(&lit, 1023) + at(&lit, 1024)) / 2.0;
        assert!(sky - base > 20.0, "the sky is lit: {sky} against {base}");
        Some((sky - twig) / (sky - base))
    }

    /// #861 (Tech Lead 3949: 2048 for precise edges): a raster with a two-texel twig keeps it (>= 80% of the contrast) when it is stored 2048
    /// wide, where the same twig stored at 1024 (the app's bilinear cut of it) is half lost.
    #[test]
    fn a_two_texel_twig_in_a_2048_raster_keeps_its_contrast_and_at_1024_it_does_not() {
        let twig2048: Vec<u8> = (0..1024u32).flat_map(|_| (0..2048u32).map(|x| if x == 1023 || x == 1024 { 0 } else { 255 })).collect();
        // the app's cut to a long side of 1024: a 2 x 2 average (the bilinear cut of an exact halving)
        let twig1024: Vec<u8> = (0..512u32)
            .flat_map(|_| {
                let row = &twig2048;
                (0..1024usize).map(move |x| ((row[2 * x] as u32 + row[2 * x + 1] as u32 + 1) / 2) as u8)
            })
            .collect();
        let hi = twig_contrast(|vp| {
            vp.set_mask_raster(0, "twig", 2048, 1024, &twig2048);
            vp.masks = vec![light_by_raster(0)];
        });
        let Some(hi) = hi else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let lo = twig_contrast(|vp| {
            vp.set_mask_raster(0, "twig", 1024, 512, &twig1024);
            vp.masks = vec![light_by_raster(0)];
        })
        .expect("render");
        eprintln!("twig contrast: stored 2048 {hi:.3}, stored 1024 {lo:.3}");
        assert!(lo < 0.6, "the 1024 raster loses the twig: {lo}");
        assert!(hi >= 0.8, "the 2048 raster keeps the twig: {hi}");
    }

    /// #861: a raster over 1024 takes the lowest free hi slot; a third finds none and stays in the 1024 array; a layer given a small raster
    /// again gives its slot back, and the next big one takes it.
    #[test]
    fn hi_slots_are_taken_in_order_given_back_and_a_third_hi_raster_has_none() {
        let Ok(mut vp) = Viewport::new_offscreen(64, 64, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let big = vec![255u8; 2048 * 1366];
        let small = vec![255u8; 1024 * 683];
        vp.set_mask_raster(0, "p0", 2048, 1366, &big);
        vp.set_mask_raster(1, "p1", 2048, 1366, &big);
        vp.set_mask_raster(2, "p2", 2048, 1366, &big);
        vp.set_mask_raster(3, "old", 1024, 683, &small);
        assert_eq!([0, 1, 2, 3].map(|l| vp.mask_raster_slot(l)), [Some(0), Some(1), None, None], "two hi slots, then the 1024 array");
        vp.set_mask_raster(0, "p0-small", 1024, 683, &small);
        assert_eq!(vp.mask_raster_slot(0), None, "a small raster on the layer gives its slot back");
        vp.set_mask_raster(2, "p2", 2048, 1366, &big);
        assert_eq!(vp.mask_raster_slot(2), Some(0), "and the next big one takes it");
        vp.set_mask_raster(1, "p1-again", 2048, 1366, &big);
        assert_eq!(vp.mask_raster_slot(1), Some(1), "a layer set again keeps its own slot");
        assert_eq!(vp.mask_raster_tag(2), "p2");
    }

    /// #861 (measure, ignored): what `set_mask_raster` costs the calling thread (the render thread, from `sync_mask_rasters`): a 2048 raster
    /// in the hi tier (a copy at its own size) against a 1024 raster in the 1024 tier (the CPU resample to the square, as it always was).
    #[test]
    #[ignore]
    fn set_mask_raster_cost_hi_against_low() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let med = |v: &mut Vec<f64>| {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[v.len() / 2]
        };
        for (w, h, what) in [(1024u32, 683u32, "low 1024 x 683 (today)"), (2048, 1366, "hi 2048 x 1366"), (2048, 2048, "hi 2048 x 2048")] {
            let alpha: Vec<u8> = (0..w * h).map(|i| (i * 7 % 251) as u8).collect();
            let mut ms = Vec::new();
            for k in 0..15 {
                let t = std::time::Instant::now();
                vp.set_mask_raster(k % 2, &format!("t{k}"), w, h, &alpha);
                ms.push(t.elapsed().as_secs_f64() * 1000.0);
            }
            let max = ms.iter().cloned().fold(0.0, f64::max);
            eprintln!("set_mask_raster {what}: median {:.2} ms, max {max:.2} ms", med(&mut ms));
        }
    }

    /// #861: a raster 2048 on its long side goes to the hi tier; two of them hold two different rasters at once (A lights the left half, B the
    /// right half), a third beyond the tier's layers (C, the top half) is still drawn (resampled to a 1024 layer, as every raster was before),
    /// and a 1024 raster beside them (D, nothing lit) is not disturbed.
    #[test]
    fn two_hi_rasters_a_third_hi_that_falls_back_and_a_low_one_are_each_drawn_by_their_own_alpha() {
        let half = |left: bool, rw: u32, rh: u32| -> Vec<u8> { (0..rh).flat_map(|_| (0..rw).map(move |x| if (x < rw / 2) == left { 255 } else { 0 })).collect() };
        let top = |rw: u32, rh: u32| -> Vec<u8> { (0..rh).flat_map(|y| (0..rw).map(move |_| if y < rh / 2 { 255 } else { 0 })).collect() };
        let (w, h) = (64u32, 32u32);
        let Some(img) = develop_with(w, h, |_, _| 100, |vp| {
            vp.set_mask_raster(0, "A", 2048, 1024, &half(true, 2048, 1024));
            vp.set_mask_raster(1, "B", 2048, 1024, &half(false, 2048, 1024));
            vp.set_mask_raster(2, "C", 2048, 1024, &top(2048, 1024)); // the third hi: no slot, drawn from a 1024 layer
            vp.set_mask_raster(3, "D", 1024, 512, &vec![0u8; 1024 * 512]);
            vp.masks = (0..4).map(light_by_raster).collect();
        }) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let at = |x: u32, y: u32| img.rgb[((y * w + x) * 3) as usize] as i32;
        // (x, y): left/right quarter points, upper/lower: A or B lights one stop everywhere in its half, C adds one stop in the top half
        let (lt, lb, rt, rb) = (at(16, 6), at(16, 26), at(48, 6), at(48, 26));
        eprintln!("left top {lt}, left bottom {lb}, right top {rt}, right bottom {rb}");
        assert!((lt - rt).abs() <= 2 && (lb - rb).abs() <= 2, "A and B light their halves alike: {lt} {rt} / {lb} {rb}");
        assert_eq!(lb, lit_byte(100, 1.0, 1.0), "one stop where only A or B says so");
        assert_eq!(lt, lit_byte(100, 1.0, 2.0), "two stops where C says so as well");
    }

    /// #749 slice 3: Auto Texture is a raster mask carrying a Texture local of the slider's top (+500), the raster being amount / 500. That is only the
    /// amount the plan says if a mask of alpha `a` with a local Texture of +500 renders the same as the global slider at 500 `a`, so the picture is textured
    /// (a flat one would pass for nothing) and the two are compared pixel by pixel. If this ever fails, fix the raster's mapping, not the shader.
    #[test]
    fn a_texture_mask_of_alpha_a_renders_as_the_global_slider_at_200_a() {
        let (w, h) = (96u32, 64u32);
        // a textured grey picture: a fixed hash of the pixel, 90..170, with a soft ramp under it so there are edges at several scales
        let grey = |x: u32, y: u32| -> u8 {
            let n = (x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663)).wrapping_mul(2654435761) >> 24;
            (100.0 + 0.2 * x as f32 + (n as f32 / 255.0 - 0.5) * 70.0) as u8
        };
        for byte in [64u8, 128, 200] {
            let a = byte as f32 / 255.0;
            let want = develop_with(w, h, grey, move |vp| vp.params.texture = crate::TEXTURE_MAX * a);
            let m = masks::Mask {
                invert: false,
                amount: 1.0,
                components: vec![masks::Component { op: masks::Op::Add, invert: false, kind: masks::Kind::Raster { layer: 0 } }],
                points: Vec::new(),
                local: masks::Local { texture: crate::TEXTURE_MAX, ..Default::default() },
            };
            let got = develop_with(w, h, grey, move |vp| {
                vp.set_mask_raster(0, "flat", 2, 2, &[byte; 4]);
                vp.masks = vec![m];
            });
            let (Some(want), Some(got)) = (want, got) else {
                crate::tests::no_gpu("GPU adapter");
                return;
            };
            let worst = want.rgb.iter().zip(&got.rgb).map(|(a, b)| (*a as i32 - *b as i32).abs()).max().unwrap_or(0);
            let off = want.rgb.iter().zip(&got.rgb).filter(|(a, b)| a != b).count();
            // the picture is textured: the slider changes it
            let plain = develop_with(w, h, grey, |_| {}).expect("render");
            let moved = plain.rgb.iter().zip(&want.rgb).filter(|(a, b)| (**a as i32 - **b as i32).abs() > 2).count();
            eprintln!("alpha {byte}/255: mask against the slider at {:.3}: worst {worst} levels, {off} bytes differ, the slider moved {moved} bytes", crate::TEXTURE_MAX * a);
            assert!(moved > 100, "the picture must be textured enough for Texture to show: {moved} bytes moved");
            assert!(worst <= 2, "alpha {byte}: a mask of alpha a with Texture +500 must render as the slider at 500 a (worst {worst} levels)");
        }
    }

    /// #148: a gradient is on the picture's own content: turning the picture (EXIF orientation 6) keeps a
    /// top-to-bottom gradient at the top of what is shown (EXIF 3, 6, 8 included), and a crop does not move it.
    #[test]
    fn a_gradient_stays_in_the_pictures_own_space_through_orientation_and_crop() {
        let top_to_bottom = || gradient_mask(masks::Kind::Linear { x0: 0.5, y0: 0.1, x1: 0.5, y1: 0.9 }, 1.0);
        let mean_rows = |img: &ExportImage, rows: std::ops::Range<u32>| -> f64 {
            let mut sum = 0u64;
            for y in rows.clone() {
                for x in 0..img.w {
                    sum += img.rgb[((y * img.w + x) * 3) as usize] as u64;
                }
            }
            sum as f64 / (rows.len() as u64 * img.w as u64) as f64
        };
        for orientation in [1u32, 6, 8, 3] {
            let Some(img) = develop_oriented(128, 64, orientation, 100, |vp| vp.masks = vec![top_to_bottom()]) else {
                crate::tests::no_gpu("GPU adapter");
                return;
            };
            let h = img.h;
            let (top, bottom) = (mean_rows(&img, 0..h / 8), mean_rows(&img, h - h / 8..h));
            // the gradient is in the ORIENTED picture (what is shown), so its top is the top whatever the file stores
            assert!(top > bottom + 20.0, "orientation {orientation}: the top should be lit (top {top:.0}, bottom {bottom:.0})");
        }
        // a crop to the bottom half: the gradient (0.2 -> 0.8 down the picture) is where the picture's
        // content puts it, so the cropped frame starts at the picture's 0.5, not at 0
        let m = gradient_mask(masks::Kind::Linear { x0: 0.5, y0: 0.2, x1: 0.5, y1: 0.8 }, 1.0);
        let m2 = m.clone();
        let Some(img) = develop_oriented(128, 128, 1, 100, move |vp| {
            vp.masks = vec![m2];
            vp.params.crop_y = 0.5;
            vp.params.crop_h = 0.5;
        }) else {
            return;
        };
        assert_eq!((img.w, img.h), (128, 64));
        let mut worst = 0;
        for r in (0..img.h).step_by(4) {
            let y = 0.5 + 0.5 * (r as f32 + 0.5) / img.h as f32;
            let a = m.alpha(masks::Pixel::default().at([0.5, y], 1.0));
            worst = worst.max((img.rgb[(r * img.w * 3) as usize] as i32 - lit_byte(100, a, 1.0)).abs());
        }
        assert!(worst <= 2, "a crop moved the gradient: off by {worst} levels");
    }

    /// #148: the user's quarter-turns carry a gradient with its content: a left-to-right gradient, with the
    /// picture turned a quarter clockwise, is a top-to-bottom one on screen (the left edge is now the top).
    #[test]
    fn a_gradient_turns_with_the_picture_when_the_user_rotates_it() {
        let left_to_right = || gradient_mask(masks::Kind::Linear { x0: 0.1, y0: 0.5, x1: 0.9, y1: 0.5 }, 1.0);
        let Some(img) = develop_oriented(128, 64, 1, 100, |vp| {
            vp.masks = vec![left_to_right()];
            vp.params.rotate_quarters = 1;
        }) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert_eq!((img.w, img.h), (64, 128), "a quarter turn swaps the sides");
        let rows = |r: std::ops::Range<u32>| -> f64 {
            let mut sum = 0u64;
            for y in r.clone() {
                for x in 0..img.w {
                    sum += img.rgb[((y * img.w + x) * 3) as usize] as u64;
                }
            }
            sum as f64 / (r.len() as u64 * img.w as u64) as f64
        };
        let (top, bottom) = (rows(0..16), rows(112..128));
        assert!(top > bottom + 20.0, "the picture's left is now the top (top {top:.0}, bottom {bottom:.0})");
        // and it matches the CPU mirror in the picture's own space (the row is the picture's x)
        let mut worst = 0;
        for r in (0..img.h).step_by(8) {
            let a = left_to_right().alpha(masks::Pixel::default().at([(r as f32 + 0.5) / img.h as f32, 0.5], 2.0));
            worst = worst.max((img.rgb[(r * img.w * 3) as usize] as i32 - lit_byte(100, a, 1.0)).abs());
        }
        assert!(worst <= 2, "off the mirror by {worst} levels");
    }

    /// #148: the shown mask's gradient has its handles drawn over the photo: yellow dots at a linear
    /// gradient's two ends, and none when no mask is shown.
    #[test]
    fn the_shown_gradient_has_its_handles_drawn_on_the_photo() {
        let (w, h) = (160u32, 80u32);
        let mask = || gradient_mask(masks::Kind::Linear { x0: 0.25, y0: 0.5, x1: 0.75, y1: 0.5 }, 0.0);
        let (Some(plain), Some(shown)) = (
            develop_with(w, h, |_, _| 90, |vp| vp.masks = vec![mask()]),
            develop_with(w, h, |_, _| 90, |vp| {
                vp.masks = vec![mask()];
                vp.mask_overlay = 1;
            }),
        ) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let yellow = |img: &ExportImage, x: u32, y: u32| {
            let i = ((y * img.w + x) * 3) as usize;
            img.rgb[i] > 240 && img.rgb[i + 1] > 190 && img.rgb[i + 2] < 110
        };
        assert!(!(0..w).any(|x| (0..h).any(|y| yellow(&plain, x, y))), "no handles while no mask is shown");
        // the start is at 25% across, 50% down; the end at 75%
        let near = |img: &ExportImage, cx: u32, cy: u32| (cx - 3..=cx + 3).any(|x| (cy - 3..=cy + 3).any(|y| yellow(img, x, y)));
        assert!(near(&shown, 40, 40), "a handle at the start");
        assert!(near(&shown, 120, 40), "and one at the end");
        assert!(!near(&shown, 80, 10), "and none where nothing is");
    }

    /// One tile for the whole frame, the same render in one piece. Four pixels of 2.75 M differ
    /// by more than a level (a window the size of the frame is not a window the size of a tile:
    /// measured, all of the other tilings agree with each other exactly), so a handful is the
    /// allowance; a seam would be thousands.
    #[test]
    fn an_export_in_tiles_matches_the_same_render_in_one_piece() {
        let Ok(mut vp) = Viewport::new_offscreen(2048, 2048, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw(2048)).expect("load");
        busy_params(&mut vp);
        let (fw, fh) = vp.export_frame_size().unwrap();
        let whole = vp.export_rgb8(fw.max(fh), 0, &mut |_, _| true).unwrap();
        let tiled = vp.export_rgb8(512, EXPORT_TILE_MARGIN, &mut |_, _| true).unwrap();
        let off = (0..(fw * fh) as usize).filter(|i| (0..3).any(|c| whole.rgb[i * 3 + c].abs_diff(tiled.rgb[i * 3 + c]) > 1)).count();
        assert!(off <= 8, "{off} of {} pixels differ by more than a level", fw * fh);
    }

    /// The fit render (an album's picture: the whole developed frame at a small size, from the
    /// working image, no tiles) is the same picture as the full-size export shrunk: the same
    /// frame, the same colours. It never enlarges: a frame smaller than the long edge keeps its size.
    #[test]
    fn a_fit_render_is_the_export_shrunk_and_never_enlarged() {
        let Ok(mut vp) = Viewport::new_offscreen(512, 512, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw_wh(2048, 1024)).expect("load");
        busy_params(&mut vp);
        let full = vp.export_rgb8(512, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("full size");
        let fit = vp.export_fit_rgb8(256).expect("fit");
        // 1536x896 (the crop of 2048x1024) at long edge 256: 256x149.
        assert_eq!((fit.w, fit.h), (256, ((256.0 * full.h as f64 / full.w as f64).round()) as u32));
        let mean = |img: &ExportImage| -> [f64; 3] {
            let mut m = [0f64; 3];
            for px in img.rgb.chunks_exact(3) {
                for c in 0..3 {
                    m[c] += px[c] as f64;
                }
            }
            m.map(|s| s / (img.rgb.len() / 3) as f64)
        };
        let (a, b) = (mean(&full), mean(&fit));
        for c in 0..3 {
            assert!((a[c] - b[c]).abs() < 3.0, "channel {c}: full {:.1} fit {:.1}", a[c], b[c]);
        }
        let big = vp.export_fit_rgb8(20_000).expect("a long edge past the frame");
        assert_eq!((big.w, big.h), (full.w, full.h), "never enlarged: the frame's own size");
    }

    /// #852: Develop's viewport has a window, not an offscreen target. Its fit render draws into a temporary target and gives
    /// the same pixels as an offscreen viewport's (here: byte for byte), and afterwards the window still draws at its own size
    /// with its own panes.
    #[test]
    fn a_fit_render_from_a_windowed_viewport_equals_an_offscreen_one_and_leaves_the_window_working() {
        let Some(mut win) = test_viewport(320, 200) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        let Ok(mut off) = Viewport::new_offscreen(512, 512, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        for vp in [&mut *win, &mut off] {
            vp.load_decoded(&synthetic_raw_wh(2048, 1024)).expect("load");
            busy_params(vp);
        }
        let pane = Pane { rect: [0.0, 0.0, 1.0, 1.0], window: [0.375, 0.375, 0.25, 0.25], outline: None, label: None, label_px: 0.0, badge: None, badge_px: 0.0 };
        win.panes = vec![pane];
        drawn(&mut win);
        let (cw, ch) = (win.config.width, win.config.height);
        let from_window = win.export_fit_rgb8(256).expect("a fit render from the window's viewport");
        let from_offscreen = off.export_fit_rgb8(256).expect("a fit render from an offscreen viewport");
        assert_eq!((from_window.w, from_window.h), (from_offscreen.w, from_offscreen.h));
        let off_px = (0..from_window.rgb.len()).filter(|&i| from_window.rgb[i] != from_offscreen.rgb[i]).count();
        assert_eq!(off_px, 0, "{off_px} of {} values differ from the offscreen export", from_window.rgb.len());
        // the window is as it was: its size, its panes, its surface, and it still draws
        assert_eq!((win.config.width, win.config.height), (cw, ch), "the window's size is back");
        assert_eq!(win.panes.len(), 1, "the window's panes are back");
        assert!(win.surface.is_some() && win.offscreen.is_none(), "the surface is back and no temporary target is kept");
        drawn(&mut win);
        // and a second fit render from it gives the same picture
        let again = win.export_fit_rgb8(256).expect("a second fit render");
        assert!(again.rgb == from_window.rgb, "a second fit render from the window differs from the first");
        drawn(&mut win);
    }

    /// A straightened photo, or a crop between photosites, samples between texels, so a
    /// tile's window and the whole frame's differ in the last bits of every coordinate, and sharpening on a noise raw (every
    /// photosite unlike its neighbours) turns that into the odd pixel far off. That is not a
    /// seam: a few in ten thousand, anywhere. A seam would sit on a tile's edge, so none may.
    #[test]
    fn a_straightened_export_has_no_seam_at_the_tile_edges() {
        let Ok(mut vp) = Viewport::new_offscreen(1024, 1024, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw(2048)).expect("load");
        busy_params(&mut vp);
        (vp.params.crop_x, vp.params.crop_y, vp.params.crop_w, vp.params.crop_h) = (0.1, 0.05, 0.8, 0.85);
        vp.params.straighten = 3.0;
        let (fw, fh) = vp.export_frame_size().unwrap();
        let whole = vp.export_rgb8(fw.max(fh), 0, &mut |_, _| true).unwrap();
        let tiled = vp.export_rgb8(512, EXPORT_TILE_MARGIN, &mut |_, _| true).unwrap();
        let (mut off, mut on_an_edge) = (0usize, 0usize);
        for i in 0..(fw * fh) as usize {
            if (0..3).any(|c| whole.rgb[i * 3 + c].abs_diff(tiled.rgb[i * 3 + c]) > 1) {
                off += 1;
                let (x, y) = (i as u32 % fw, i as u32 / fw);
                if [x % 512, y % 512].iter().any(|m| *m <= 2 || *m >= 509) {
                    on_an_edge += 1;
                }
            }
        }
        // the stray pixels are rarer on the reference GPU (1 in 2000) than on the software adapter (about 1 in 700, #1087); the seam check below is the same on both
        let stray = if crate::tests::on_software_adapter() { 200 } else { 2_000 };
        assert!(off * stray <= (fw * fh) as usize, "{off} of {} pixels differ", fw * fh);
        assert!(on_an_edge * 100 <= off.max(1) * 5 + 1, "{on_an_edge} of the {off} differing pixels sit on a tile edge");
    }

    /// The frame an export covers is the cropped, straightened, rotated one, at full
    /// resolution: a quarter turn swaps its sides, and a crop shrinks it.
    #[test]
    fn the_export_frame_follows_the_crop_and_the_rotation() {
        let Ok(mut vp) = Viewport::new_offscreen(512, 512, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert_eq!(vp.export_frame_size(), None, "no image yet");
        vp.load_decoded(&synthetic_raw_wh(2048, 1024)).expect("load");
        assert_eq!(vp.export_frame_size(), Some((2048, 1024)), "full size: the sensor's own photosites");
        (vp.params.crop_x, vp.params.crop_y, vp.params.crop_w, vp.params.crop_h) = (0.0, 0.0, 0.5, 0.25);
        assert_eq!(vp.export_frame_size(), Some((1024, 256)), "the crop is a fraction of what Develop shows");
        vp.params.rotate_quarters = 1;
        assert_eq!(vp.export_frame_size(), Some((512, 512)), "a quarter turn swaps the sides it is a fraction of");
    }

    /// Cancelling between tiles ends the export with the typed error and no image.
    #[test]
    fn an_export_can_be_cancelled_between_tiles() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw(1024)).expect("load");
        let mut seen = Vec::new();
        let r = vp.export_rgb8(256, 0, &mut |done, total| {
            seen.push((done, total));
            done < 2
        });
        let e = r.err().expect("cancelled");
        assert!(e.downcast_ref::<Cancelled>().is_some(), "{e:#}");
        assert_eq!(seen, [(0, 16), (1, 16), (2, 16)], "asked before every tile, stopped when it said no");
    }

    /// A grainy 2×2-Bayer raw, `full`×`full` photosites, as decode_raw would
    /// hand it over.
    fn synthetic_raw(full: u32) -> DecodedRaw {
        synthetic_raw_wh(full, full)
    }

    /// A raw whose value rises evenly from left (dark) to right (`peak`, of 4000): a bright-sky frame when `peak` is 1800 (scene-linear 0.45, which the
    /// default look puts near 0.81 display-linear).
    fn gradient_raw(full: u32, peak: u16) -> DecodedRaw {
        let mut r = synthetic_raw_wh(full, full);
        r.base_look = true; // a camera-matrix raw: it gets the default look (`gets_base_look`)
        r.bayer = (0..full * full).map(|i| (100.0 + (peak as f32 - 100.0) * ((i % full) as f32 / full as f32)) as u16).collect();
        r
    }

    /// #1146: Saturation -100 is grey on a raw, its darkest pixels too (they were left their colour below about 24/255), whatever Vibrance adds.
    #[test]
    fn saturation_minus_100_leaves_no_colour_in_a_raw_even_in_the_shadows() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let mut raw = gradient_raw(256, 1800);
        raw.uniform.wb = [2.1, 1.0, 1.4, 1.0]; // a coloured cast, dark on the left
        vp.load_decoded(&raw).expect("load");
        let colour = |vp: &mut Viewport| {
            let img = vp.export_rgb8(512, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export");
            img.rgb.chunks(3).map(|p| p.iter().max().unwrap() - p.iter().min().unwrap()).max().unwrap()
        };
        assert!(colour(&mut vp) > 20, "the raw has colour to lose");
        vp.params.saturation = -1.0;
        vp.params.vibrance = 1.0;
        let left = colour(&mut vp);
        assert!(left <= 1, "Saturation -100 left {left} levels of colour");
        // eased in from -90, so the end of the slider has no jump in the dark: each step keeps less than the one before
        vp.params.vibrance = 0.0;
        vp.params.exposure_ev = -3.0; // the ramp's colour down where the raw's path leaves it alone
        // only the pixels under the level where a raw's colour is left alone (their brightest channel below 22/255)
        let mut at = |s: f32| {
            vp.params.saturation = s;
            let img = vp.export_rgb8(512, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export");
            img.rgb.chunks(3).filter(|p| *p.iter().max().unwrap() < 22).map(|p| p.iter().max().unwrap() - p.iter().min().unwrap()).max().unwrap_or(0)
        };
        let (at90, at95, at99, at100) = (at(-0.9), at(-0.95), at(-0.99), at(-1.0));
        assert!(at90 >= 4 && at95 < at90 && at99 < at95 && at99 - at100 <= at90 / 4 + 1, "-90 {at90}, -95 {at95}, -99 {at99}, -100 {at100}");
    }

    /// A raw that is a dark field with one small bright disc (a lamp) in the middle, its edge soft over about 1.5 photosites as a lens makes it,
    /// every photosite of the disc at the sensor's white. The white balance multipliers are a daylight camera's, so the disc clips in all three
    /// channels and the rim is where the three colours' photosites are sampled at different places.
    fn lamp_raw(side: u32, radius: f32) -> DecodedRaw {
        let mut r = synthetic_raw_wh(side, side);
        r.uniform.wb = [2.1, 1.0, 1.4, 1.0];
        let c = side as f32 / 2.0 - 0.5;
        r.bayer = (0..side * side)
            .map(|i| {
                let (x, y) = ((i % side) as f32, (i / side) as f32);
                let d = ((x - c).powi(2) + (y - c).powi(2)).sqrt();
                (200.0 + 3800.0 * ((radius - d) / 1.5 + 0.5).clamp(0.0, 1.0)) as u16
            })
            .collect();
        r
    }

    /// The share of the pixels in the ring around the lamp's edge (`radius - 3` to `radius + 4`) that are green or cyan: green over red by 20 levels
    /// or more, the colour MHC leaves round a small bright light (#1001). The lamp is white and the field grey, so no pixel there should be.
    fn green_cyan_rim_share(img: &ExportImage, radius: f32) -> f32 {
        let c = img.w as f32 / 2.0 - 0.5;
        let (mut ring, mut bad) = (0usize, 0usize);
        for y in 0..img.h {
            for x in 0..img.w {
                let d = (((x as f32 - c).powi(2)) + ((y as f32 - c).powi(2))).sqrt();
                if d < radius - 3.0 || d > radius + 4.0 {
                    continue;
                }
                let i = ((y * img.w + x) * 3) as usize;
                ring += 1;
                if img.rgb[i + 1] as i32 - img.rgb[i] as i32 >= 20 {
                    bad += 1;
                }
            }
        }
        bad as f32 / ring.max(1) as f32
    }

    /// #1001: through the full-size draw a small white lamp has (almost) no green or cyan rim with RCD, and has more with Malvar-He-Cutler.
    /// This is what every full-size band gets once the middle band takes the RCD setting (the app's `full_draw_demosaic`), and what the
    /// flagged fit-size exports get from E (#1020).
    #[test]
    fn a_small_white_lamp_has_no_green_or_cyan_rim_through_the_full_size_draw_with_rcd() {
        let Ok(mut vp) = Viewport::new_offscreen(128, 128, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let radius = 9.0;
        vp.load_decoded(&lamp_raw(128, radius)).expect("load");
        let mut shares = Vec::new();
        for method in [DemosaicMethod::Mhc, DemosaicMethod::Rcd] {
            vp.params = PipelineParams::default();
            vp.demosaic_method = method;
            let img = vp.export_rgb8(64, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("full-size draw");
            shares.push(green_cyan_rim_share(&img, radius));
        }
        eprintln!("green/cyan rim share: MHC {:.4}, RCD {:.4}", shares[0], shares[1]);
        assert!(shares[1] < 0.01, "RCD leaves {:.2}% of the lamp's rim green or cyan", shares[1] * 100.0);
        assert!(shares[0] > shares[1], "and Malvar-He-Cutler leaves more ({:.2}%), so the test sees the rim at all", shares[0] * 100.0);
    }

    /// #1067 bench (ignored, GPU): what the trained-denoise working image costs on the GPU and what the display pass takes, on a 45 MP frame.
    /// Prints: the wgpu allocator's total allocated bytes after the photo is open, after the denoised picture is in (Amount as set), and after
    /// a 100 % window is made; and the fastest of 5 display passes in each state.
    struct BenchSource {
        base: (u32, u32),
    }
    impl BenchSource {
        fn texels(&self, w: u32, h: u32) -> std::sync::Arc<Vec<u16>> {
            let t = [f16b(0.2), f16b(0.1), f16b(0.05), 0x3c00];
            std::sync::Arc::new((0..w as usize * h as usize).flat_map(|_| t).collect())
        }
    }
    impl crate::deep::DeepSource for BenchSource {
        fn window(&self, rect: [u32; 4]) -> Option<std::sync::Arc<Vec<u16>>> {
            Some(self.texels(rect[2], rect[3]))
        }
        fn base(&self) -> Option<(u32, u32, std::sync::Arc<Vec<u16>>)> {
            Some((self.base.0, self.base.1, self.texels(self.base.0, self.base.1)))
        }
    }

    #[test]
    #[ignore]
    fn bench_1067_gpu_allocation_and_display_pass() {
        let Some(mut vp) = test_viewport(1600, 1000) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        let alloc = |vp: &Viewport| vp.device.generate_allocator_report().map_or((0, 0), |r| (r.total_allocated_bytes, r.total_reserved_bytes));
        let mb = |b: u64| b as f64 / 1048576.0;
        let fastest = |vp: &mut Viewport| (0..5).map(|_| { let t = Instant::now(); drawn(vp); t.elapsed() }).min().unwrap();
        vp.load_decoded(&synthetic_raw_wh(8192, 5464)).expect("load");
        vp.panes = vec![Pane { rect: [0.0, 0.0, 1.0, 1.0], window: [0.4, 0.4, 0.2, 0.18], outline: None, label: None, label_px: 0.0, badge: None, badge_px: 0.0 }];
        for _ in 0..3 {
            drawn(&mut vp);
        }
        let (w, h) = {
            let i = vp.image.as_ref().expect("loaded");
            (i.width, i.height)
        };
        let (a0, r0) = alloc(&vp);
        let t0 = fastest(&mut vp);
        eprintln!("BENCH open, no denoise:        allocated {:8.1} MB, reserved {:8.1} MB, display pass {:?} (working image {w}x{h})", mb(a0), mb(r0), t0);
        vp.set_deep_source(Some(std::sync::Arc::new(BenchSource { base: (w, h) })));
        let t = Instant::now();
        for _ in 0..4000 {
            drawn(&mut vp);
            if vp.deep_settled() {
                break;
            }
        }
        assert!(vp.deep_settled(), "the denoised picture did not finish");
        let settle = t.elapsed();
        for _ in 0..3 {
            drawn(&mut vp);
        }
        let (a1, r1) = alloc(&vp);
        let t1 = fastest(&mut vp);
        eprintln!("BENCH denoised, window made:   allocated {:8.1} MB, reserved {:8.1} MB, display pass {:?} (settled in {:?})", mb(a1), mb(r1), t1, settle);
        eprintln!("BENCH denoised minus open:     {:+8.1} MB allocated, {:+8.1} MB reserved", mb(a1) - mb(a0), mb(r1) - mb(r0));
        // Amount 50: the working image mixes again in place, and the window is made again from the sensor with the plain demosaic's camera RGB
        vp.params.deep_amount = 0.5;
        let t = Instant::now();
        for _ in 0..4000 {
            drawn(&mut vp);
            if vp.deep_settled() {
                break;
            }
        }
        assert!(vp.deep_settled(), "Amount 50 did not settle");
        let remix = t.elapsed();
        for _ in 0..3 {
            drawn(&mut vp);
        }
        let (a2, r2) = alloc(&vp);
        let t2 = fastest(&mut vp);
        eprintln!("BENCH Amount 50, window mixed: allocated {:8.1} MB, reserved {:8.1} MB, display pass {:?} (Amount 100 -> 50 settled in {:?})", mb(a2), mb(r2), t2, remix);
        eprintln!("BENCH Amount 50 minus open:    {:+8.1} MB allocated, {:+8.1} MB reserved", mb(a2) - mb(a0), mb(r2) - mb(r0));
    }

    /// #1066: a small export of the lamp, drawn the way an export now is (full-size tiles with RCD, then shrunk) has under 1 % green or cyan rim
    /// round the lamp; the one-pass fit draw from the half-size working image (what a small export took before) has more.
    #[test]
    fn a_small_export_of_the_lamp_has_under_one_percent_rim_drawn_at_full_size_and_more_from_the_fit_draw() {
        let Ok(mut vp) = Viewport::new_offscreen(128, 128, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let radius = 9.0;
        vp.load_decoded(&lamp_raw(128, radius)).expect("load");
        vp.params = PipelineParams::default();
        vp.demosaic_method = DemosaicMethod::Rcd;
        let fit = vp.export_fit_rgb8(64).expect("fit draw");
        let full = vp.export_rgb8(64, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("full-size draw");
        // the shrink to the size asked for: 2 x 2 means (the app uses Lanczos; the rim does not depend on which)
        let (w, h) = (full.w / 2, full.h / 2);
        let mut rgb = vec![0u8; (w * h * 3) as usize];
        for y in 0..h {
            for x in 0..w {
                for c in 0..3 {
                    let at = |dx: u32, dy: u32| full.rgb[(((2 * y + dy) * full.w + 2 * x + dx) * 3) as usize + c] as u32;
                    rgb[((y * w + x) * 3) as usize + c] = ((at(0, 0) + at(1, 0) + at(0, 1) + at(1, 1) + 2) / 4) as u8;
                }
            }
        }
        let shrunk = ExportImage { w, h, rgb, times: full.times };
        let (fit_share, full_share) = (green_cyan_rim_share(&fit, radius / 2.0), green_cyan_rim_share(&shrunk, radius / 2.0));
        eprintln!("rim share at {}x{}: fit draw {:.4}, full-size draw shrunk {:.4}", fit.w, fit.h, fit_share, full_share);
        assert_eq!((fit.w, fit.h), (shrunk.w, shrunk.h));
        assert!(full_share < 0.01, "drawn at full size and shrunk, {:.2}% of the rim is green or cyan", full_share * 100.0);
        assert!(fit_share > full_share, "and the fit draw has more ({:.2}%), so the test sees the rim at all", fit_share * 100.0);
    }

    /// The mean display luma (levels of 255) of the columns `from..to` (fractions of the width) of an export.
    fn band_level(img: &ExportImage, from: f32, to: f32) -> f32 {
        let (x0, x1) = ((from * img.w as f32) as u32, (to * img.w as f32) as u32);
        let mut sum = 0.0f32;
        let mut n = 0.0f32;
        for y in 0..img.h {
            for x in x0..x1 {
                let i = ((y * img.w + x) * 3) as usize;
                sum += 0.2126 * img.rgb[i] as f32 + 0.7152 * img.rgb[i + 1] as f32 + 0.0722 * img.rgb[i + 2] as f32;
                n += 1.0;
            }
        }
        sum / n
    }

    /// #489: Curve Highlights and Curve Lights did NOTHING on a raw (dE 0.00 on three real R5 frames, measured 2026-11-08): their bands were laid on
    /// scene-linear luma, where a raw's brightest sky is 0.3 to 0.5, so no pixel reached the highlights band (0.6 and up) and the lights band
    /// (0.35 to 0.9) sat on the sky. The default look then maps that range to 0.6 to 0.9. The curve now acts on what the default look made of the
    /// pixel, the same as for a JPEG, so the rows move the picture where the words say.
    #[test]
    fn the_curve_highlights_and_lights_rows_move_a_raw_after_its_default_look() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&gradient_raw(512, 1800)).expect("load");
        let render = |vp: &mut Viewport, hi: f32, lights: f32, darks: f32, shadows: f32| {
            vp.params = PipelineParams::default();
            vp.params.curve_highlights = hi;
            vp.params.curve_lights = lights;
            vp.params.curve_darks = darks;
            vp.params.curve_shadows = shadows;
            vp.export_fit_rgb8(256).expect("render")
        };
        let base = render(&mut vp, 0.0, 0.0, 0.0, 0.0);
        let (sky, mid, dark) = ((0.85, 1.0), (0.45, 0.65), (0.05, 0.25));
        assert!(band_level(&base, sky.0, sky.1) > 205.0, "the default look is on: the bright end is {}", band_level(&base, sky.0, sky.1));
        let hi_up = render(&mut vp, 1.0, 0.0, 0.0, 0.0);
        let hi_down = render(&mut vp, -1.0, 0.0, 0.0, 0.0);
        let d = |a: &ExportImage, b: &ExportImage, band: (f32, f32)| band_level(a, band.0, band.1) - band_level(b, band.0, band.1);
        assert!(d(&hi_up, &base, sky) >= 5.0, "Curve Highlights +100 lifts the bright end by {} levels", d(&hi_up, &base, sky));
        assert!(d(&base, &hi_down, sky) >= 5.0, "Curve Highlights -100 darkens the bright end by {} levels", d(&base, &hi_down, sky));
        assert!(d(&hi_up, &base, dark).abs() < 1.5, "and leaves the dark end alone ({} levels)", d(&hi_up, &base, dark));
        let li_up = render(&mut vp, 0.0, 1.0, 0.0, 0.0);
        let li_down = render(&mut vp, 0.0, -1.0, 0.0, 0.0);
        assert!(d(&li_up, &base, mid) >= 5.0, "Curve Lights +100 lifts the middle by {} levels", d(&li_up, &base, mid));
        assert!(d(&base, &li_down, mid) >= 5.0, "Curve Lights -100 darkens the middle by {} levels", d(&base, &li_down, mid));
        assert!(d(&li_up, &base, dark).abs() < 1.5, "and leaves the dark end alone ({} levels)", d(&li_up, &base, dark));
        // the two rows that already worked keep working
        let dk_up = render(&mut vp, 0.0, 0.0, 1.0, 0.0);
        let sh_up = render(&mut vp, 0.0, 0.0, 0.0, 1.0);
        let moved = |a: &ExportImage| (0..10).map(|k| (band_level(a, k as f32 / 10.0, (k + 1) as f32 / 10.0) - band_level(&base, k as f32 / 10.0, (k + 1) as f32 / 10.0)).abs()).fold(0.0f32, f32::max);
        assert!(moved(&dk_up) >= 5.0, "Curve Darks +100 still moves the picture ({} levels at most)", moved(&dk_up));
        assert!(moved(&sh_up) >= 5.0, "Curve Shadows +100 still moves the picture ({} levels at most)", moved(&sh_up));
    }

    /// [`synthetic_raw`] with sides of its own.
    fn synthetic_raw_wh(full_w: u32, full_h: u32) -> DecodedRaw {
        let (half_w, half_h) = (full_w / 2, full_h / 2);
        DecodedRaw {
            bayer: (0..full_w * full_h).map(|i| (1000 + (i.wrapping_mul(7919) % 97) * 10) as u16).collect(),
            full_w,
            full_h,
            w: half_w,
            h: half_h,
            uniform: passthrough_uniform("RGGB", 0.0, 4000.0, [1.0, 1.0, 1.0], (half_w, half_h)),
            bayer_2x2: true,
            look_data: Vec::new(),
            orientation: 1,
            profile_name: "test".into(),
            profiles_available: Vec::new(),
            profiles_pending: false,
            provisional: false,
            base_look: false,
            camera_model: String::new(),
            shot_k: 6504.0,
            wb_lights: None,
            decode_ms: 0.0,
            profile_ms: 0.0,
            white: [4000; 3],
            crop: [0, 0, full_w as usize, full_h as usize],
            pattern: Some([[0, 1], [1, 2]]),
        }
    }

    /// Read mip 0 of an Rgba16Float texture back as raw f16 bits, `w * h * 4` of them.
    fn read_rgba16(vp: &Viewport, texture: &wgpu::Texture) -> Vec<u16> {
        let (w, h) = (texture.width(), texture.height());
        let row = (w * 8).next_multiple_of(256);
        let buf = vp.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-deep-readback"),
            size: row as u64 * h as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = vp.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo { texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect: wgpu::TextureAspect::All },
            wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        vp.queue.submit([enc.finish()]);
        let slice = buf.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map readback"));
        vp.device.poll(wgpu::PollType::Wait).expect("poll");
        let data = slice.get_mapped_range();
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h as usize {
            let line = &data[y * row as usize..y * row as usize + w as usize * 8];
            out.extend(line.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])));
        }
        out
    }

    /// #933 S4a: a strip read back by `demosaic_strip` is what Develop's own window demosaic makes of the same photosites. The strip is demosaiced on its
    /// own (its edges clamp), the window is a bigger rect cropped; away from the strip's edges they must agree within 1 code (8-bit sRGB), here on the
    /// synthetic raw; STORYLIGHT_STRIP_RAW names a real raw on E: for the same check (ignored test below).
    fn strip_vs_window_max_code_diff(vp: &mut Viewport, strip: [u32; 4], window: [u32; 4], margin: u32) -> (f32, usize) {
        let cam = vp.demosaic_strip(strip).expect("strip");
        let s = vp.develop_strip(&cam, strip[2], strip[3]).expect("developed");
        let img = vp.image.as_ref().expect("loaded");
        let (bayer, uniform) = img.sensor.clone().expect("sensor");
        let tex = vp.demosaic_window(&bayer, uniform, window, vp.demosaic_method).expect("window");
        let w = read_rgba16(vp, &tex);
        let code = |v: f32| {
            let l = v.clamp(0.0, 1.0);
            255.0 * if l <= 0.003_130_8 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
        };
        let (mut worst, mut n) = (0.0f32, 0usize);
        for y in margin..strip[3] - margin {
            for x in margin..strip[2] - margin {
                let si = ((y * strip[2] + x) * 3) as usize;
                let (wx, wy) = (strip[0] + x - window[0], strip[1] + y - window[1]);
                let wi = ((wy * window[2] + wx) * 4) as usize;
                for c in 0..3 {
                    let d = (code(s[si + c]) - code(half::f16::from_bits(w[wi + c]).to_f32())).abs();
                    worst = worst.max(d);
                }
                n += 1;
            }
        }
        (worst, n)
    }

    /// #999: a dark flat frame (no light, sensor noise sd 66 around black 2048) must come out of the demosaic with its mean at zero, per colour, after
    /// white balance (1.31, 1.00, 2.73): the working image is signed. With each photosite floored at black (the old demosaic) the mean was a positive
    /// 0.4 x sd x gain (about 26, 26, 72 raw codes), blue most of all: the blue-purple cast of dark shadows (LightCraft #2598).
    #[test]
    fn a_dark_flat_frame_keeps_its_mean_at_zero_through_the_demosaic() {
        let Some(mut vp) = test_viewport(256, 256) else {
            crate::tests::no_gpu("GPU dark flat");
            return;
        };
        let (black, range, gains) = (2048.0f32, 14336.0f32, [1.31f32, 1.0, 2.73]);
        let mut raw = synthetic_raw(512);
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut uni = move || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 40) as f32 / (1u64 << 24) as f32
        };
        raw.bayer = (0..512 * 512)
            .map(|_| {
                let g: f32 = (0..12).map(|_| uni()).sum::<f32>() - 6.0;
                (black + 66.0 * g).round() as u16
            })
            .collect();
        raw.uniform = passthrough_uniform("RGGB", black, range, gains, (256, 256));
        vp.load_decoded(&raw).expect("load");
        let img = vp.image.as_ref().expect("loaded");
        let (bayer, uniform) = img.sensor.clone().expect("sensor");
        for method in [DemosaicMethod::Mhc, DemosaicMethod::Rcd] {
            let tex = vp.demosaic_window(&bayer, uniform, [16, 16, 480, 480], method).expect("window");
            let px = read_rgba16(&vp, &tex);
            let n = (px.len() / 4) as f32;
            for c in 0..3 {
                let mean = px.chunks_exact(4).map(|p| half::f16::from_bits(p[c]).to_f32()).sum::<f32>() / n;
                // raw codes at the sensor, before white balance
                let codes = mean * range / gains[c];
                assert!(codes.abs() < 3.0, "{method:?} colour {c}: mean {codes:.2} raw codes (a floored frame gives +26 or more)");
            }
        }
    }

    /// A raw frame of `full` x `full` photosites (RGGB, passthrough matrix, base look on like a camera raw) whose every photosite is `value(x, y, colour)` codes
    /// above black 2048 (range 14336), white balance 1.31, 1.00, 2.73.
    fn flat_raw_with(full: u32, mut value: impl FnMut(u32, u32, usize) -> f32) -> DecodedRaw {
        let mut raw = synthetic_raw(full);
        raw.base_look = true;
        raw.bayer = (0..full * full)
            .map(|i| {
                let (x, y) = (i % full, i / full);
                let c = match (x & 1, y & 1) {
                    (0, 0) => 0,
                    (1, 1) => 2,
                    _ => 1,
                };
                (2048.0 + value(x, y, c)).round().max(0.0) as u16
            })
            .collect();
        raw.uniform = passthrough_uniform("RGGB", 2048.0, 14336.0, [1.31, 1.0, 2.73], (full / 2, full / 2));
        raw
    }

    /// #999 sha 4: a dark flat frame (no light, noise sd 66 around black) is shown as black with neutral grain, not as red, green and blue confetti:
    /// where a pixel has a channel below black, its luminance is kept and its colour taken out. Clamping each channel on its own left every surviving
    /// excursion as one primary. Mean spread between the largest and the smallest channel of 8-bit codes at the raw defaults (Color 25), measured on
    /// this frame (release, GPU): 8.27 with each channel clamped alone, 2.22 with the luma-keeping clamp; noise reduction off, where every pixel that
    /// keeps three positive channels keeps its colour: 15.9 against 6.76.
    #[test]
    fn dark_noise_is_shown_as_neutral_grain_not_confetti() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut uni = move || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 40) as f32 / (1u64 << 24) as f32
        };
        vp.load_decoded(&flat_raw_with(512, |_, _, _| 66.0 * ((0..12).map(|_| uni()).sum::<f32>() - 6.0))).expect("load");
        vp.params = PipelineParams { noise_color: 0.25, ..PipelineParams::default() }; // the raw defaults: Luminance 0, Color 25
        let img = vp.export_fit_rgb8(256).expect("render");
        let n = (img.rgb.len() / 3) as f32;
        let chroma = img.rgb.chunks_exact(3).map(|p| (p.iter().max().unwrap() - p.iter().min().unwrap()) as f32).sum::<f32>() / n;
        eprintln!("dark flat frame: mean chroma {chroma:.3} codes");
        assert!(chroma < 4.0, "mean chroma {chroma:.3} codes: the noise is shown in single primaries");
    }

    /// #999 sha 4, the case the blend could touch: a dim, saturated real colour (a deep blue night sky: luma about 0.023, red a little below black after
    /// the matrix). Clamping the channel on its own gives red = 0; the luma-keeping clamp must move the picture by no more than a code or two against
    /// that, i.e. take out only what the clamp would have taken anyway and not grey a real dim colour. Reference: the same patch with red exactly at
    /// black (red 0 under either clamp). Measured (release, GPU): 0, 1 and 3 codes at red -8, -20 and -40 raw codes below black; the last is a far
    /// larger dip than the noise gives and is not asserted.
    #[test]
    fn a_dim_saturated_colour_is_not_greyed_by_the_clamp_near_black() {
        let Ok(mut vp) = Viewport::new_offscreen(64, 64, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let render = |vp: &mut Viewport, red: f32| {
            vp.load_decoded(&flat_raw_with(128, |_, _, c| [red, 60.0, 1455.0][c])).expect("load");
            vp.params = PipelineParams::default();
            vp.export_fit_rgb8(64).expect("render")
        };
        let clamped_alone = render(&mut vp, 0.0);
        let mut worst = 0u8;
        for red in [-8.0f32, -20.0] {
            let img = render(&mut vp, red);
            let d = img.rgb.iter().zip(&clamped_alone.rgb).map(|(a, b)| a.abs_diff(*b)).max().unwrap();
            eprintln!("red {red}: largest code difference from the per-channel result {d}");
            worst = worst.max(d);
        }
        assert!(worst <= 2, "the blend moved a dim saturated colour by {worst} codes");
    }

    /// #933 S4a2: the strip is the demosaic BEFORE the colour chain: with white balance (2, 1, 1.5) the window is the strip times it, and the strip
    /// is not the window; `develop_strip` puts the chain back.
    #[test]
    fn the_camera_strip_is_the_demosaic_before_the_colour_chain() {
        let Some(mut vp) = test_viewport(256, 256) else {
            crate::tests::no_gpu("GPU strip");
            return;
        };
        let mut raw = synthetic_raw(512);
        raw.uniform.wb = [2.0, 1.0, 1.5, 0.0];
        vp.load_decoded(&raw).expect("load");
        assert_eq!(vp.as_shot_wb(), Some([2.0, 1.0, 1.5]));
        let rect = [64, 100, 300, 140];
        let cam = vp.demosaic_strip(rect).expect("strip");
        let img = vp.image.as_ref().expect("loaded");
        let (bayer, uniform) = img.sensor.clone().expect("sensor");
        let tex = vp.demosaic_window(&bayer, uniform, [0, 0, 512, 512], vp.demosaic_method).expect("window");
        let win = read_rgba16(&vp, &tex);
        let (mut worst, mut differs) = (0.0f32, 0usize);
        for y in 8..rect[3] - 8 {
            for x in 8..rect[2] - 8 {
                let si = ((y * rect[2] + x) * 3) as usize;
                let wi = (((rect[1] + y) * 512 + rect[0] + x) * 4) as usize;
                for (c, m) in [2.0f32, 1.0, 1.5].into_iter().enumerate() {
                    let w = half::f16::from_bits(win[wi + c]).to_f32();
                    worst = worst.max((cam[si + c] * m - w).abs() / w.abs().max(0.05));
                    if (cam[si + c] - w).abs() > 0.01 * w.abs().max(0.05) {
                        differs += 1;
                    }
                }
            }
        }
        assert!(worst < 3e-3, "strip x white balance is the window: worst relative difference {worst}");
        assert!(differs > 1000, "and the strip itself is not the developed pixel ({differs} values differ)");
    }

    #[test]
    fn a_demosaiced_strip_matches_the_window_demosaic_of_the_same_photosites() {
        let Some(mut vp) = test_viewport(256, 256) else {
            crate::tests::no_gpu("GPU strip");
            return;
        };
        vp.load_decoded(&synthetic_raw(512)).expect("load");
        let (worst, n) = strip_vs_window_max_code_diff(&mut vp, [64, 100, 300, 140], [0, 0, 512, 512], 8);
        assert!(n > 30_000, "compared {n}");
        assert!(worst <= 1.0, "a strip differs from the window by {worst} codes");
        assert!(vp.demosaic_strip([0, 0, 0, 10]).is_none() && vp.demosaic_strip([500, 0, 20, 10]).is_none(), "an empty or outside rect is None");
    }

    /// A real raw: STORYLIGHT_STRIP_RAW (a copy on E:, read only). Prints and checks the worst difference in codes.
    #[test]
    #[ignore = "GPU, a real raw named by STORYLIGHT_STRIP_RAW"]
    fn a_demosaiced_strip_of_a_real_raw_matches_the_window_demosaic() {
        let Some(mut vp) = test_viewport(256, 256) else { return };
        let path = std::env::var("STORYLIGHT_STRIP_RAW").expect("STORYLIGHT_STRIP_RAW");
        vp.load_image(std::path::Path::new(&path)).expect("load");
        let img = vp.image.as_ref().expect("loaded");
        let (fw, fh) = (img.width * 2, img.height * 2);
        let (sx, sy, sw, sh) = (fw / 4, fh / 3, 1024.min(fw / 2), 640.min(fh / 3));
        let (worst, n) = strip_vs_window_max_code_diff(&mut vp, [sx, sy, sw, sh], [sx.saturating_sub(64), sy.saturating_sub(64), sw + 128, sh + 128], 16);
        eprintln!("strip {sw}x{sh} of {fw}x{fh}: {n} texels compared, worst difference {worst:.3} codes");
        assert!(worst <= 1.0);
    }

    /// A source with the same texels for any window of a size, and no working image.
    struct FixedWindow(std::sync::Mutex<Option<Vec<u16>>>);
    impl crate::deep::DeepSource for FixedWindow {
        fn window(&self, rect: [u32; 4]) -> Option<std::sync::Arc<Vec<u16>>> {
            let d = self.0.lock().unwrap().clone()?;
            (d.len() == rect[2] as usize * rect[3] as usize * 4).then(|| std::sync::Arc::new(d))
        }
        fn base(&self) -> Option<(u32, u32, std::sync::Arc<Vec<u16>>)> {
            None
        }
    }

    /// #933 S2a + X: the 100% window takes its texels from the source in bands (camera RGB, developed on the way in), shows the demosaic until the
    /// last band is in, then the source's, and a source that hands over the demosaic's own camera RGB changes nothing (within the half float's
    /// rounding).
    #[test]
    fn the_window_takes_the_deep_texels_in_bands_and_the_demosaic_itself_changes_nothing() {
        let Some(mut vp) = test_viewport(256, 256) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        vp.load_decoded(&synthetic_raw(2048)).expect("load"); // working image 1024 x 1024, extent 2048
        vp.panes = vec![Pane { rect: [0.0, 0.0, 1.0, 1.0], window: [0.45, 0.45, 0.1, 0.1], outline: None, label: None, label_px: 0.0, badge: None, badge_px: 0.0 }];
        drawn(&mut vp);
        let (rect, before) = {
            let d = vp.detail.as_ref().expect("zoomed in: a window");
            (d.rect, read_rgba16(&vp, &d.texture))
        };
        assert!(rect[3] > crate::deep::BAND_ROWS, "the window is more than one band tall ({} rows) so the upload is banded", rect[3]);
        // the source hands over the demosaic's own camera RGB for this window
        let cam = vp.demosaic_strip(rect).expect("camera strip");
        let cam_bits: Vec<u16> = cam.chunks_exact(3).flat_map(|p| [f16b(p[0]), f16b(p[1]), f16b(p[2]), 0x3c00]).collect();
        let src = std::sync::Arc::new(FixedWindow(std::sync::Mutex::new(None)));
        vp.set_deep_source(Some(src.clone()));
        drawn(&mut vp);
        assert!(!vp.deep_settled(), "the source is not ready: the window waits");
        *src.0.lock().unwrap() = Some(cam_bits);
        let first = vp.detail.as_ref().unwrap().texture.clone();
        let mut frames = 0;
        while !matches!(vp.detail.as_ref().unwrap().deep, DeepWindow::Off) {
            drawn(&mut vp);
            frames += 1;
            assert!(frames < 100, "the upload ends");
            if let DeepWindow::Uploading(up, ..) = &vp.detail.as_ref().unwrap().deep {
                assert!(!up.is_done() || frames > 1);
                assert!(vp.detail.as_ref().unwrap().texture == first, "until the last band is in, the demosaic is what is on screen");
            }
        }
        assert!(frames as u32 >= rect[3].div_ceil(crate::deep::BAND_ROWS), "one band a frame: {frames} frames for {} rows", rect[3]);
        assert!(vp.detail.as_ref().unwrap().texture != first, "the second texture replaced the first");
        let after = read_rgba16(&vp, &vp.detail.as_ref().unwrap().texture);
        let worst = before.chunks_exact(4).zip(after.chunks_exact(4)).flat_map(|(a, b)| (0..3).map(move |c| {
            let (x, y) = (half::f16::from_bits(a[c]).to_f32(), half::f16::from_bits(b[c]).to_f32());
            (x - y).abs() / x.abs().max(0.02)
        })).fold(0.0f32, f32::max);
        assert!(worst < 3e-3, "the demosaic's own camera RGB in: the window is the same but for half-float rounding: worst relative {worst}");
        // other texels in: the window shows them, developed (identity profile here: as they are)
        let mut changed = vec![0u16; before.len()];
        for t in changed.chunks_exact_mut(4) {
            t[0] = 0x3c00; // red 1.0
            t[3] = 0x3c00;
        }
        *src.0.lock().unwrap() = Some(changed.clone());
        vp.set_deep_source(Some(src.clone()));
        for _ in 0..100 {
            drawn(&mut vp);
            if matches!(vp.detail.as_ref().unwrap().deep, DeepWindow::Off) {
                break;
            }
        }
        assert_eq!(read_rgba16(&vp, &vp.detail.as_ref().unwrap().texture), changed, "the source's texels are in the window");
    }

    /// A source whose cleaned frame is one camera colour everywhere (#1067's tests): the working image at `base` size, and any window.
    struct ConstSource {
        base: (u32, u32),
        rgb: [f32; 3],
    }
    impl ConstSource {
        fn texels(&self, w: u32, h: u32) -> std::sync::Arc<Vec<u16>> {
            let t = [f16b(self.rgb[0]), f16b(self.rgb[1]), f16b(self.rgb[2]), 0x3c00];
            std::sync::Arc::new((0..w as usize * h as usize).flat_map(|_| t).collect())
        }
    }
    impl crate::deep::DeepSource for ConstSource {
        fn window(&self, rect: [u32; 4]) -> Option<std::sync::Arc<Vec<u16>>> {
            Some(self.texels(rect[2], rect[3]))
        }
        fn base(&self) -> Option<(u32, u32, std::sync::Arc<Vec<u16>>)> {
            Some((self.base.0, self.base.1, self.texels(self.base.0, self.base.1)))
        }
    }

    fn deep_settle(vp: &mut Viewport) {
        for _ in 0..400 {
            drawn_or_step(vp);
            if vp.deep_settled() {
                return;
            }
        }
        panic!("the deep upload did not finish");
    }

    fn drawn_or_step(vp: &mut Viewport) {
        vp.step_deep();
    }

    /// #1067: Amount mixes the plain and the cleaned camera RGB of the working image BEFORE white balance and the profile, and the mix is developed as
    /// the picture always is: 0 is the plain picture to the last bit, 1 the cleaned one, and between the two the colour of mixing the camera values.
    #[test]
    fn amount_mixes_the_plain_and_the_cleaned_camera_rgb_and_zero_is_the_plain_picture() {
        let Some(mut vp) = test_viewport(256, 256) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        vp.load_decoded(&synthetic_raw(2048)).expect("load");
        let (w, h) = {
            let i = vp.image.as_ref().expect("loaded");
            (i.width, i.height)
        };
        let plain_dev = read_rgba16(&vp, &vp.image.as_ref().expect("loaded").texture);
        let plain_cam = {
            let t = vp.plain_camera_base(w, h).expect("a raw");
            vp.read_texels_f32(&t).expect("read")
        };
        let src = std::sync::Arc::new(ConstSource { base: (w, h), rgb: [0.2, 0.1, 0.05] });
        let clean = [half::f16::from_f32(0.2).to_f32(), half::f16::from_f32(0.1).to_f32(), half::f16::from_f32(0.05).to_f32()];
        for amount in [0.0f32, 1.0, 0.25] {
            vp.params.deep_amount = amount;
            vp.set_deep_source(Some(src.clone()));
            deep_settle(&mut vp);
            let got = read_rgba16(&vp, &vp.image.as_ref().expect("loaded").texture);
            if amount == 0.0 {
                assert_eq!(got, plain_dev, "Amount 0 is the plain picture, bit for bit");
                continue;
            }
            let mixed: Vec<f32> = plain_cam.chunks_exact(3).flat_map(|p| (0..3).map(move |c| p[c] * (1.0 - amount) + clean[c] * amount)).collect();
            let want = vp.develop_strip(&mixed, w, h).expect("develop");
            let worst = got.chunks_exact(4).zip(want.chunks_exact(3)).flat_map(|(g, x)| (0..3).map(move |c| {
                let v = half::f16::from_bits(g[c]).to_f32();
                (v - x[c]).abs() / x[c].abs().max(0.02)
            })).fold(0.0f32, f32::max);
            assert!(worst < 4e-3, "Amount {amount}: the working image is the developed mix of the camera values: worst relative {worst}");
        }
    }

    /// #1067: after a move of Amount the working image follows at once, the 100 % window keeps the last mixed state until Amount has held still, and
    /// an export (`settle_deep`) makes it with the Amount asked for now: 0 gives the plain window to the last bit.
    #[test]
    fn the_window_keeps_its_last_mix_until_amount_holds_and_an_export_takes_the_final_amount() {
        let Some(mut vp) = test_viewport(256, 256) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        vp.load_decoded(&synthetic_raw(2048)).expect("load");
        vp.panes = vec![Pane { rect: [0.0, 0.0, 1.0, 1.0], window: [0.45, 0.45, 0.1, 0.1], outline: None, label: None, label_px: 0.0, badge: None, badge_px: 0.0 }];
        drawn(&mut vp);
        let plain_window = read_rgba16(&vp, &vp.detail.as_ref().expect("zoomed in: a window").texture);
        let (w, h) = {
            let i = vp.image.as_ref().expect("loaded");
            (i.width, i.height)
        };
        vp.params.deep_amount = 1.0;
        vp.set_deep_source(Some(std::sync::Arc::new(ConstSource { base: (w, h), rgb: [0.2, 0.1, 0.05] })));
        for _ in 0..400 {
            drawn(&mut vp);
            if vp.deep_settled() {
                break;
            }
        }
        assert!(vp.deep_settled());
        let cleaned_window = read_rgba16(&vp, &vp.detail.as_ref().unwrap().texture);
        assert_ne!(cleaned_window, plain_window, "Amount 1: the window is the cleaned one");
        assert_eq!(vp.detail.as_ref().unwrap().mixed, Some(1.0));
        // a drag: Amount moves to 0
        vp.params.deep_amount = 0.0;
        drawn(&mut vp);
        assert!(!vp.deep_settled(), "the window still holds Amount 1");
        assert!(vp.deep_wants_frame(), "and a frame is wanted to make it again once Amount holds");
        assert_eq!(vp.deep_mix.as_ref().unwrap().amount, 0.0, "the working image followed at once");
        assert_eq!(vp.detail.as_ref().unwrap().mixed, Some(1.0));
        assert_eq!(read_rgba16(&vp, &vp.detail.as_ref().unwrap().texture), cleaned_window, "the last mixed state stays on screen, not a wrong one");
        // an export does not wait: it settles with the Amount asked for now
        vp.settle_deep().expect("settle");
        assert!(vp.deep_settled());
        assert_eq!(vp.detail.as_ref().unwrap().mixed, Some(0.0));
        assert_eq!(read_rgba16(&vp, &vp.detail.as_ref().unwrap().texture), plain_window, "Amount 0 is the plain window, bit for bit");
        // and left alone, a window made with another Amount is made again by itself once Amount has held (the frames the render thread asks for)
        vp.params.deep_amount = 0.5;
        let t = Instant::now();
        while !vp.deep_settled() {
            drawn(&mut vp);
            assert!(t.elapsed() < Duration::from_secs(20), "the window is made again");
        }
        assert_eq!(vp.detail.as_ref().unwrap().mixed, Some(0.5));
    }

    /// #1067 (render-thread wake): once the bands are in and the window is current, nothing asks for a frame by itself, whatever Amount is and
    /// whether Trained denoise is on or off, so an idle app never wakes every 16 ms.
    #[test]
    fn nothing_wakes_the_render_thread_once_the_deep_picture_is_in() {
        let Some(mut vp) = test_viewport(256, 256) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        vp.load_decoded(&synthetic_raw(2048)).expect("load");
        vp.panes = vec![Pane { rect: [0.0, 0.0, 1.0, 1.0], window: [0.45, 0.45, 0.1, 0.1], outline: None, label: None, label_px: 0.0, badge: None, badge_px: 0.0 }];
        drawn(&mut vp);
        assert!(!vp.deep_wants_frame(), "Trained denoise off: no source, no wake");
        let (w, h) = {
            let i = vp.image.as_ref().expect("loaded");
            (i.width, i.height)
        };
        for amount in [1.0f32, 0.5, 0.0] {
            vp.params.deep_amount = amount;
            vp.set_deep_source(Some(std::sync::Arc::new(ConstSource { base: (w, h), rgb: [0.2, 0.1, 0.05] })));
            let mut frames = 0;
            while vp.deep_wants_frame() || !vp.deep_settled() {
                drawn(&mut vp);
                frames += 1;
                assert!(frames < 2000, "Amount {amount}: the wake ends by itself");
            }
            assert!(!vp.deep_wants_frame(), "Amount {amount}: the bands are in and the window is current");
        }
        vp.set_deep_source(None);
        assert!(!vp.deep_wants_frame(), "Trained denoise taken back: no wake");
    }

    /// #1067: the grain a fill carries is what the cleaned share left: none at Amount 1, all of it at 0.
    #[test]
    fn the_grain_left_for_a_fill_follows_amount() {
        let table = noise::NoiseTable { spread: [0.04; noise::BANDS] };
        assert!(deep_grain(table.clone(), 1.0).spread.iter().all(|v| *v == 0.0));
        assert_eq!(deep_grain(table.clone(), 0.0).spread, table.spread);
        assert!(deep_grain(table, 0.25).spread.iter().all(|v| (*v - 0.03).abs() < 1e-6));
    }

    /// #933 X, Tech Lead's condition 1 and 2(b): what ONE band costs the render thread with the develop dispatch included (write the band into
    /// the staging texture, set the params, the compute pass, the submit: `develop_band`'s whole call), at the 24 MP window and at the 45 MP frame's
    /// working image, and the time the GPU takes for it. A measurement: `--ignored --nocapture`.
    #[test]
    #[ignore = "GPU measurement"]
    fn what_a_developed_band_costs_the_render_thread() {
        let Some(mut vp) = test_viewport(256, 256) else { return };
        vp.load_decoded(&synthetic_raw_wh(5464, 8192)).expect("load");
        for (name, w, h, base) in [("24 MP window", 4899u32, 4899u32, false), ("45 MP working image", 2732, 4096, true)] {
            let dst = if base { allocate_image(&vp.device, w, h, 1) } else { allocate_window(&vp.device, w, h) }.expect("texture");
            let texels = vec![0x3000u16; w as usize * crate::deep::BAND_ROWS as usize * 4];
            let (mut calls, mut gpu) = (Vec::new(), Vec::new());
            for (y0, rows) in crate::deep::band_ranges(h, crate::deep::BAND_ROWS) {
                let t = std::time::Instant::now();
                vp.develop_band(&dst, w, y0, rows, &texels[..rows as usize * w as usize * 4]);
                calls.push(t.elapsed().as_secs_f32() * 1000.0);
                let t = std::time::Instant::now();
                vp.device.poll(wgpu::PollType::Wait).ok();
                gpu.push(t.elapsed().as_secs_f32() * 1000.0);
            }
            let stat = |v: &mut Vec<f32>| {
                v.sort_by(|a, b| a.partial_cmp(b).unwrap());
                (v[v.len() / 2], v[v.len() - 1])
            };
            let (first_call, first_gpu) = (calls[0], gpu[0]);
            let (c50, cmax) = stat(&mut calls[1..].to_vec());
            let (g50, gmax) = stat(&mut gpu[1..].to_vec());
            eprintln!("{name}: {} bands: the first band: call {first_call:.2} ms, GPU {first_gpu:.2} ms; the rest: develop_band on the calling thread p50 {c50:.2} ms max {cmax:.2}; the GPU then needs p50 {g50:.2} ms max {gmax:.2}", calls.len());
        }
    }

    fn f16b(v: f32) -> u16 {
        half::f16::from_f32(v).to_bits()
    }

    /// One camera colour for every texel, window and working image alike (the working image's size given).
    struct ConstCam([u16; 3], u32, u32);
    impl crate::deep::DeepSource for ConstCam {
        fn window(&self, r: [u32; 4]) -> Option<std::sync::Arc<Vec<u16>>> {
            Some(std::sync::Arc::new((0..r[2] * r[3]).flat_map(|_| [self.0[0], self.0[1], self.0[2], 0x3c00]).collect()))
        }
        fn base(&self) -> Option<(u32, u32, std::sync::Arc<Vec<u16>>)> {
            Some((self.1, self.2, std::sync::Arc::new((0..self.1 * self.2).flat_map(|_| [self.0[0], self.0[1], self.0[2], 0x3c00]).collect())))
        }
    }

    /// #933 S5: an export (the tiles) takes every tile from the deep source: the working image first, then each tile's 100 % window settled
    /// before it is drawn, edge tiles included. Without that the export draws the demosaic under a window that is still waiting.
    #[test]
    fn an_export_takes_every_tile_from_the_deep_source_edge_tiles_included() {
        let Ok(mut vp) = Viewport::new_offscreen(100, 100, wgpu::TextureFormat::Rgba8Unorm) else { return crate::tests::no_gpu("GPU adapter") };
        let mut raw = synthetic_raw(512);
        raw.uniform.wb = [1.0, 1.0, 1.0, 0.0];
        vp.load_decoded(&raw).expect("load");
        let plain = vp.export_rgb8(200, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export");
        assert_eq!((plain.w, plain.h), (512, 512));
        // the pin (the Code Reviewer's condition 3): with no deep source the raw export is main's, byte for byte (recorded on 70c03628)
        let pin = plain.rgb.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3));
        eprintln!("PIN raw={pin:#018x}");
        if !crate::tests::on_software_adapter() {
            assert_eq!(pin, 0x89c8a9b5121bdde0, "the flag-off raw export is main's picture"); // the reference GPU's bytes; the software adapter draws its own
        }
        vp.set_deep_source(Some(std::sync::Arc::new(ConstCam([f16b(0.2), f16b(0.1), f16b(0.05)], raw.w, raw.h))));
        let deep = vp.export_rgb8(200, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export");
        assert!(vp.deep_base_applied(), "the working image was the deep one");
        let at = |x: u32, y: u32| [deep.rgb[((y * 512 + x) * 3) as usize], deep.rgb[((y * 512 + x) * 3) as usize + 1], deep.rgb[((y * 512 + x) * 3) as usize + 2]];
        let centre = at(256, 256);
        assert_ne!(plain.rgb, deep.rgb, "the deep source is what was drawn, not the demosaic");
        // every tile, the last column and row (112 px) and the corner included, is the source's one colour
        for (x, y) in [(10, 10), (250, 10), (450, 10), (511, 10), (10, 450), (511, 511), (300, 511), (205, 205)] {
            let p = at(x, y);
            assert!((0..3).all(|c| (p[c] as i32 - centre[c] as i32).abs() <= 1), "({x},{y}) is {p:?}, the source's colour is {centre:?}");
        }
        let worst = deep.rgb.chunks_exact(3).map(|p| (0..3).map(|c| (p[c] as i32 - centre[c] as i32).abs()).max().unwrap()).max().unwrap();
        assert!(worst <= 1, "every pixel of every tile is the source's colour: worst {worst} codes off");
    }

    /// #933 X, the Code Reviewer's and Tech Lead's condition: the cache holds camera RGB and the viewport develops it with the photo's CURRENT
    /// profile. The same source, under one profile and then another (a channel-swapping matrix, white balance too), shows the colours of each; the
    /// working image and the 100% window both.
    #[test]
    fn the_deep_colours_follow_the_profile_and_the_white_balance() {
        let Some(mut vp) = test_viewport(256, 256) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        let cam = [f16b(0.2), f16b(0.1), f16b(0.05)];
        let show = |vp: &mut Viewport, raw: &DecodedRaw| -> ([f32; 3], [f32; 3]) {
            vp.load_decoded(raw).expect("load");
            vp.panes = vec![Pane { rect: [0.0, 0.0, 1.0, 1.0], window: [0.45, 0.45, 0.1, 0.1], outline: None, label: None, label_px: 0.0, badge: None, badge_px: 0.0 }];
            drawn(vp);
            vp.set_deep_source(Some(std::sync::Arc::new(ConstCam(cam, raw.w, raw.h))));
            for _ in 0..200 {
                drawn(vp);
                if vp.deep_settled() {
                    break;
                }
            }
            assert!(vp.deep_settled());
            let at = |t: &wgpu::Texture| {
                let d = read_rgba16(vp, t);
                let i = (d.len() / 8) & !3; // a texel in the middle
                [0, 1, 2].map(|c| half::f16::from_bits(d[i + c]).to_f32())
            };
            (at(&vp.detail.as_ref().expect("window").texture), at(&vp.image.as_ref().expect("image").texture))
        };
        let mut plain = synthetic_raw(2048);
        plain.uniform.wb = [1.0, 1.0, 1.0, 0.0];
        let (win1, base1) = show(&mut vp, &plain);
        for t in [win1, base1] {
            assert!((t[0] - 0.2).abs() < 2e-3 && (t[1] - 0.1).abs() < 2e-3 && (t[2] - 0.05).abs() < 2e-3, "identity profile: the camera colour as it is: {t:?}");
        }
        let mut other = synthetic_raw(2048);
        other.uniform.wb = [2.0, 1.0, 1.5, 0.0];
        other.uniform.cam_to_srgb = [[0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [1.0, 0.0, 0.0, 0.0]]; // red <- green, green <- blue, blue <- red
        let (win2, base2) = show(&mut vp, &other);
        // wb first (0.4, 0.1, 0.075), then the matrix: (0.1, 0.075, 0.4)
        for t in [win2, base2] {
            assert!((t[0] - 0.1).abs() < 2e-3 && (t[1] - 0.075).abs() < 2e-3 && (t[2] - 0.4).abs() < 4e-3, "the other profile and white balance: the colours follow: {t:?}");
        }
    }

    /// The noise-reduction wiring in a real Viewport (review of 0fbd733 #6):
    /// the working image's copy appears with noise reduction on; zoomed in, the
    /// full-resolution window gets one too; a slider change re-runs both into
    /// the same textures; turning it off drops both; zooming out drops the
    /// window.
    #[test]
    fn noise_reduction_follows_the_sliders_and_the_zoom() {
        let Some(mut vp) = test_viewport(256, 256) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        vp.load_decoded(&synthetic_raw(512)).expect("load");
        let working = |vp: &Viewport| vp.image.as_ref().unwrap().denoised.as_ref().map(|d| (d.texture.clone(), d.noise));
        let window = |vp: &Viewport| vp.detail.as_ref().and_then(|d| d.denoised.as_ref()).map(|d| (d.texture.clone(), d.noise));

        drawn(&mut vp);
        assert!(working(&vp).is_none(), "noise reduction off: no copy");

        vp.params.noise_color = 0.25;
        drawn(&mut vp);
        let (first, _) = working(&vp).expect("the working image's copy");

        // 4×: the pane shows a quarter of the frame's width at 256 px.
        vp.panes = vec![Pane {
            rect: [0.0, 0.0, 1.0, 1.0],
            window: [0.375, 0.375, 0.25, 0.25],
            outline: None,
            label: None,
            label_px: 0.0,
            badge: None,
            badge_px: 0.0,
        }];
        drawn(&mut vp);
        let (window_copy, _) = window(&vp).expect("zoomed in: the window's copy");

        vp.params.noise_color = 0.5;
        drawn(&mut vp);
        let (again, noise) = working(&vp).unwrap();
        assert!(again == first && noise == [0.0, 0.5], "the working copy re-ran in place");
        let (again, noise) = window(&vp).unwrap();
        assert!(again == window_copy && noise == [0.0, 0.5], "the window's copy re-ran in place");

        vp.params.noise_color = 0.0;
        drawn(&mut vp);
        assert!(working(&vp).is_none() && window(&vp).is_none(), "off: both copies dropped");
        assert!(vp.detail.is_some(), "the window itself stays while zoomed in");

        vp.panes.clear();
        drawn(&mut vp);
        assert!(vp.detail.is_none(), "zoomed out: the window is dropped");
    }

    /// #627: a viewport's histogram shader compiles on its own thread; when it lands, the registered hook is called (the app publishes
    /// `histogram.ready`), and by then `histogram()` answers.
    #[test]
    fn the_histogram_ready_hook_is_called_when_the_shader_lands() {
        static SAID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        set_histogram_ready_hook(|| {
            SAID.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        });
        let Ok(vp) = Viewport::new_offscreen(64, 64, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        // an offscreen viewport has no histogram (only the window's has): the pass itself is made on its device, as the window's is
        let pass = HistogramPass::new(&vp.device);
        let t = std::time::Instant::now();
        // The hook is process-wide, so another test's pass (the full run is parallel) can call it first: wait for THIS pass's pipeline as
        // well as for a call, or the assert below would look at a pass that has not landed yet.
        while (SAID.load(std::sync::atomic::Ordering::SeqCst) == 0 || pass.pipeline.get().is_none()) && t.elapsed() < std::time::Duration::from_secs(60) {
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(SAID.load(std::sync::atomic::Ordering::SeqCst) >= 1, "the hook was called once the shader had compiled");
        assert!(pass.pipeline.get().is_some(), "...and the pipeline is there by then, so a read is no longer refused");
    }

    /// #913: the Remove tool's guides are drawn over the live picture (a circle's ring, the chosen spot yellow with a dot at its centre), change nothing
    /// away from the spots, and go with an empty list.
    #[test]
    fn the_spot_guides_are_drawn_over_the_photo_and_go_when_the_list_is_empty() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw(512)).expect("load");
        drawn(&mut vp);
        let plain = vp.read_offscreen().expect("the photo alone");
        let at = |buf: &[u8], x: usize, y: usize| {
            let i = (y * 256 + x) * 4;
            [buf[i], buf[i + 1], buf[i + 2]]
        };
        let ring = |buf: &[u8], cx: usize, cy: usize| (cx - 2..=cx + 2).any(|x| (cy - 2..=cy + 2).any(|y| at(buf, x, y).iter().all(|c| *c > 245)));
        let yellow = |buf: &[u8], cx: usize, cy: usize| (cx - 2..=cx + 2).any(|x| (cy - 2..=cy + 2).any(|y| { let p = at(buf, x, y); p[0] > 240 && p[1] > 190 && p[2] < 110 }));
        // a circle at the middle, radius 0.1 of the long edge: 25.6 px on a 256 px picture; a second one, not chosen, at the upper left; chosen: the first
        let spots = [spot_guides::Guide::Circle { cx: 0.5, cy: 0.5, r: 0.1 }, spot_guides::Guide::Circle { cx: 0.2, cy: 0.2, r: 0.05 }];
        vp.set_spot_guides(&spots, Some(0));
        drawn(&mut vp);
        let with = vp.read_offscreen().expect("the photo with guides");
        assert!(yellow(&with, 128, 128), "the chosen spot has its dot at the centre");
        assert!(yellow(&with, 128 + 26, 128) || yellow(&with, 128, 128 - 26), "and its ring is the chosen colour");
        assert!(ring(&with, 51 + 13, 51), "the other spot has a white ring (radius 12.8 px at 51, 51)");
        assert!(!ring(&with, 230, 230) && at(&with, 240, 20) == at(&plain, 240, 20), "and nothing is drawn away from the spots");
        vp.set_spot_guides(&[], None);
        drawn(&mut vp);
        assert_eq!(vp.read_offscreen().unwrap(), plain, "an empty list draws nothing");
    }

    /// #913: the guides never reach an export, whatever was drawn before it: the same viewport exports the same bytes with the guides set and drawn
    /// as without.
    #[test]
    fn the_spot_guides_never_reach_an_export() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw(512)).expect("load");
        busy_params(&mut vp);
        drawn(&mut vp);
        let plain = vp.export_rgb8(256, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export");
        let fit_plain = vp.export_fit_rgb8(128).expect("fit");
        drawn(&mut vp);
        let again = vp.export_rgb8(256, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export again");
        let diff = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(x, y)| x != y).count();
        assert_eq!(diff(&again.rgb, &plain.rgb), 0, "control: a second draw with no guides changes nothing");
        vp.set_spot_guides(&[spot_guides::Guide::Circle { cx: 0.5, cy: 0.5, r: 0.2 }, spot_guides::Guide::Brush { points: vec![[0.1, 0.1], [0.9, 0.9]], size: 0.05 }], Some(1));
        drawn(&mut vp);
        let with = vp.export_rgb8(256, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export with guides set");
        assert_eq!(with.rgb, plain.rgb, "an export with the guides on is byte-identical to one with them off");
        assert_eq!(vp.export_fit_rgb8(128).expect("fit").rgb, fit_plain.rgb, "and so is the fit render (a thumbnail)");
    }

    /// #624: the zoom percentage is drawn over the photo, in the pane's bottom-right corner, and only there: the pixels outside its rectangle
    /// are the photo exactly as without it, the digits are lighter than the photo under them and the backing around them darker.
    #[test]
    fn the_zoom_badge_is_drawn_over_the_photo_and_changes_nothing_else() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw(512)).expect("load");
        drawn(&mut vp);
        let plain = vp.read_offscreen().expect("the photo alone");
        let pane = |badge: Option<&str>| Pane {
            rect: [0.0, 0.0, 1.0, 1.0],
            window: [0.0, 0.0, 1.0, 1.0],
            outline: None,
            label: None,
            label_px: 0.0,
            badge: badge.map(str::to_string),
            badge_px: 4.0,
        };
        vp.panes = vec![pane(Some("47%"))];
        drawn(&mut vp);
        let with = vp.read_offscreen().expect("the photo with the badge");
        // three characters at 4 px a font pixel: (3 * 6 - 1) * 4 + 2 * 4 = 76 wide, 9 * 4 = 36 tall, 8 px in from the corner
        let (bx, by, bw, bh) = (256 - 76 - 8, 256 - 36 - 8, 76, 36);
        let at = |buf: &[u8], x: usize, y: usize| {
            let i = (y * 256 + x) * 4;
            [buf[i] as i32, buf[i + 1] as i32, buf[i + 2] as i32]
        };
        let (mut outside_changed, mut lighter, mut darker) = (0, 0, 0);
        for y in 0..256usize {
            for x in 0..256usize {
                let inside = x >= bx && x < bx + bw && y >= by && y < by + bh;
                let (a, b) = (at(&plain, x, y), at(&with, x, y));
                let lum = |c: [i32; 3]| c[0] + c[1] + c[2];
                if !inside && a != b {
                    outside_changed += 1;
                } else if inside && lum(b) > lum(a) + 6 {
                    lighter += 1;
                } else if inside && lum(b) + 6 < lum(a) {
                    darker += 1;
                }
            }
        }
        assert_eq!(outside_changed, 0, "the photo outside the badge's rectangle is untouched");
        assert!(lighter > 100, "the digits are drawn lighter than the photo ({lighter} pixels)");
        assert!(darker > 100, "the backing round them is darker ({darker} pixels)");
        // #832: the backing is a real dark pill (55% black), not a hint: most of the rectangle is at 45% of the photo or less, so
        // the white digits read over a light, busy photo as well
        let mut backed = 0;
        for y in by..by + bh {
            for x in bx..bx + bw {
                let lum = |c: [i32; 3]| c[0] + c[1] + c[2];
                let (a, b) = (at(&plain, x, y), at(&with, x, y));
                if lum(b) * 100 <= lum(a) * 47 + 12 {
                    backed += 1;
                }
            }
        }
        assert!(backed > bw * bh / 2, "the backing darkens at least half the badge's rectangle to 45% of the photo ({backed} of {})", bw * bh);
        // no badge text (or an empty one): the photo as it was
        vp.panes = vec![pane(Some(""))];
        drawn(&mut vp);
        assert_eq!(vp.read_offscreen().unwrap(), plain, "an empty badge draws nothing");
        vp.panes = vec![pane(None)];
        drawn(&mut vp);
        assert_eq!(vp.read_offscreen().unwrap(), plain, "no badge draws nothing");
    }

    /// #958: the word after the percent follows the full-resolution window's state, and every word fits the badge.
    #[test]
    fn the_badge_word_follows_the_full_resolution_windows_state() {
        assert_eq!(badge_text("824%", true, true, false), "824% · full res");
        assert_eq!(badge_text("824%", true, false, false), "824% · preview ▸ full res…");
        assert_eq!(badge_text("824%", true, false, true), "824% · preview (zoom again to retry)");
        assert_eq!(badge_text("47%", false, false, false), "47%", "a picture not past the working image says only the percent");
        assert_eq!(badge_text("47%", false, false, true), "47%", "...whatever the window did for another pane");
        for word in [BADGE_FULL_RES, BADGE_LOADING, BADGE_FAILED] {
            let text = format!("4.9%{word}");
            assert!(text.chars().count() <= BADGE_MAX, "{text:?} fits in {BADGE_MAX} glyphs");
            assert!(text.chars().all(|c| badge_code(c).is_some()), "{text:?} has a glyph for every character");
        }
    }

    /// The glyph bitmaps of display.wgsl's FONT, parsed from the shader source: seven rows a glyph, five bits a row, leftmost pixel in bit 4.
    fn wgsl_font() -> Vec<[u32; 7]> {
        let src = include_str!("shaders/display.wgsl");
        let body = &src[src.find("var<private> FONT").expect("the font")..];
        let body = &body[body.find("array<u32,").unwrap()..];
        let body = &body[body.find('(').unwrap()..body.find(");").unwrap()];
        let rows: Vec<u32> = body
            .lines()
            .map(|l| l.split("//").next().unwrap())
            .flat_map(|l| l.split(',').map(str::trim).filter(|t| t.starts_with("0x")).map(|t| u32::from_str_radix(t.trim_start_matches("0x").trim_end_matches('u'), 16).unwrap()).collect::<Vec<_>>())
            .collect();
        assert_eq!(rows.len() % 7, 0, "whole glyphs of seven rows");
        rows.chunks(7).map(|c| [c[0], c[1], c[2], c[3], c[4], c[5], c[6]]).collect()
    }

    /// #958: the badge is free text now, up to BADGE_MAX glyphs of six bits each (four to a float, twelve floats), so it can say '824% · full res'
    /// or 'preview ▸ full res…'. Every character the words need has its own code, and the shader's font has a glyph for each code.
    #[test]
    fn the_badge_text_packs_into_six_bit_codes_and_every_code_has_a_glyph() {
        let decode = |t: &str| -> Vec<u32> {
            let f = encode_badge(t);
            (0..BADGE_MAX).map(|i| ((f[i / 4] as u32) >> (6 * (i % 4))) & 63).collect()
        };
        assert_eq!(&decode("4.9%")[..5], &[4, 13, 9, 12, 63], "digits, point, percent, then the end code");
        assert_eq!(BADGE_MAX, 48);
        let long = "824% · preview ▸ full res… (zoom again to retry) and some more words";
        assert_eq!(decode(long).iter().filter(|&&c| c != 63).count(), BADGE_MAX, "cut at BADGE_MAX glyphs, never spilling past the twelve floats");
        // every character the badge's words use, none of them a blank by accident
        let font = wgsl_font();
        for ch in "0123456789×%.·▸…()+-Rabcdefghijklmnopqrstuvwxyz".chars() {
            let code = badge_code(ch).unwrap_or_else(|| panic!("{ch:?} has no badge code"));
            assert!((code as usize) < font.len(), "{ch:?} (code {code}) has a glyph in the shader's font ({} glyphs)", font.len());
            assert!(font[code as usize].iter().any(|&r| r != 0), "{ch:?} is not blank");
        }
        assert_eq!(badge_code(' '), Some(11));
        assert_eq!(badge_code('Q'), None, "a character the font lacks has no code (it is drawn as a space)");
        assert_eq!(decode("a Q")[..4], [20, 11, 11, 63], "...and encodes as a space");
        // no two letters look alike
        let letters: Vec<char> = ('a'..='z').chain(['R']).collect();
        for (i, a) in letters.iter().enumerate() {
            for b in &letters[i + 1..] {
                assert_ne!(font[badge_code(*a).unwrap() as usize], font[badge_code(*b).unwrap() as usize], "{a} and {b} are drawn the same");
            }
        }
    }

    /// #958, offscreen: every glyph the badge gained is drawn as its bitmap. Twelve to a badge at three device pixels a font pixel; each lit font
    /// pixel is white, each unlit one is the photo darkened by the backing, so a lit pixel is at least 250 on every channel and an unlit one is not.
    #[test]
    fn every_new_badge_glyph_is_drawn_as_its_bitmap() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        vp.load_decoded(&synthetic_raw(512)).expect("load");
        drawn(&mut vp);
        let font = wgsl_font();
        let s = 3usize;
        let groups = ["abcdefghijkl", "mnopqrstuvwx", "yzR·▸…()+-  ", "824% · full"];
        for text in groups {
            vp.panes = vec![Pane { rect: [0.0, 0.0, 1.0, 1.0], window: [0.0, 0.0, 1.0, 1.0], outline: None, label: None, label_px: 0.0, badge: Some(text.to_string()), badge_px: s as f32 }];
            drawn(&mut vp);
            let img = vp.read_offscreen().expect("the photo with the badge");
            let n = text.chars().count();
            let (bw, bh) = ((n * 6 - 1) * s + 2 * s, 9 * s);
            let (bx, by) = (256 - bw - 2 * s, 256 - bh - 2 * s);
            for (gi, ch) in text.chars().enumerate() {
                let rows = font[badge_code(ch).expect("a code") as usize];
                for cy in 0..7usize {
                    for cx in 0..5usize {
                        let (x, y) = (bx + s + gi * 6 * s + cx * s + s / 2, by + s + cy * s + s / 2);
                        let i = (y * 256 + x) * 4;
                        let lit = img[i] >= 250 && img[i + 1] >= 250 && img[i + 2] >= 250;
                        let want = (rows[cy] >> (4 - cx)) & 1 == 1;
                        assert_eq!(lit, want, "glyph {ch:?} (#{gi} of {text:?}) font pixel ({cx}, {cy}): lit {lit}, its bitmap says {want}");
                    }
                }
            }
        }
        // a long badge draws its last glyph too (the old label held twelve): 26 glyphs at two device pixels
        let text = "824% · preview ▸ full res…";
        let (mut wide, s2) = (Viewport::new_offscreen(512, 256, wgpu::TextureFormat::Rgba8Unorm).expect("a second viewport"), 2usize);
        wide.load_decoded(&synthetic_raw(512)).expect("load");
        drawn(&mut wide);
        wide.panes = vec![Pane { rect: [0.0, 0.0, 1.0, 1.0], window: [0.0, 0.0, 1.0, 1.0], outline: None, label: None, label_px: 0.0, badge: Some(text.to_string()), badge_px: s2 as f32 }];
        drawn(&mut wide);
        let img = wide.read_offscreen().expect("wide");
        let n = text.chars().count();
        let (bw, bh) = ((n * 6 - 1) * s2 + 2 * s2, 9 * s2);
        let (bx, by) = (512 - bw - 2 * s2, 256 - bh - 2 * s2);
        let last = font[badge_code('…').unwrap() as usize];
        let (gi, cy) = (n - 1, 6usize);
        let lit_at = |cx: usize| {
            let (x, y) = (bx + s2 + gi * 6 * s2 + cx * s2 + s2 / 2, by + s2 + cy * s2 + s2 / 2);
            let i = (y * 512 + x) * 4;
            img[i] >= 250 && img[i + 1] >= 250 && img[i + 2] >= 250
        };
        assert_eq!(last[cy], 0x15, "the ellipsis is three dots on the bottom row");
        assert!(lit_at(0) && !lit_at(1) && lit_at(2) && !lit_at(3) && lit_at(4), "the last of 26 glyphs is drawn: three dots");
    }

    /// The badge's glyphs: '%' and '.' have codes, and every other character the font lacks is a space.
    #[test]
    fn the_label_font_has_a_percent_sign_and_a_point() {
        assert_eq!(encode_label("4.9%"), encode_label("4.9%"));
        let codes = |t: &str| {
            let [a, b] = encode_label(t);
            let (a, b) = (a as u32, b as u32);
            (0..12).map(|i| if i < 6 { (a >> (4 * i)) & 15 } else { (b >> (4 * (i - 6))) & 15 }).collect::<Vec<u32>>()
        };
        assert_eq!(&codes("4.9%")[..5], &[4, 13, 9, 12, 15], "digits, point, percent, then the end code");
        assert_eq!(&codes("a")[..2], &[11, 15], "a letter the font lacks is a space");
    }

    /// #78 1a, measured: Luminance noise reduction reaches the 100% picture, not just the fit
    /// view. A grainy raw is drawn from the working image (`export_fit_rgb8`, the fit view) and at
    /// 100% through the full-resolution window (`export_rgb8` tiles, what the 100% view and a
    /// full-size export show), with Luminance off and at full; the grain left in each, as a share
    /// of the grain with it off, must fall by about the same amount in both.
    #[test]
    fn luminance_noise_reduction_reaches_the_full_resolution_window_and_the_export() {
        let Ok(mut vp) = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        // High-ISO grain: about +-7% around a mid-shadow, not the fixture's +-33%, which a filter
        // that keeps edges rightly keeps.
        let mut raw = synthetic_raw(512);
        for (i, v) in raw.bayer.iter_mut().enumerate() {
            // A hash, not `i * k % m`: that is a lattice, not noise.
            let mut x = (i as u32).wrapping_mul(0x9E37_79B1);
            x ^= x >> 15;
            x = x.wrapping_mul(0x85EB_CA6B);
            x ^= x >> 13;
            x = x.wrapping_mul(0xC2B2_AE35);
            x ^= x >> 16;
            *v = (1600.0 + ((x & 0xFFFF) as f32 / 65535.0 - 0.5) * 240.0) as u16;
        }
        vp.load_decoded(&raw).expect("load");
        // The grain (spread of luma around its 3x3 average) of a square export, on the whole frame.
        let grain = |e: &ExportImage| {
            assert_eq!(e.w, e.h);
            let s = e.w as usize;
            let img: Vec<[f32; 3]> = e.rgb.chunks_exact(3).map(|p| [p[0] as f32 / 255.0, p[1] as f32 / 255.0, p[2] as f32 / 255.0]).collect();
            // Away from the border: the blur there averages in what is outside the picture.
            let inside: Vec<bool> = (0..s * s).map(|k| (4..s - 4).contains(&(k % s)) && (4..s - 4).contains(&(k / s))).collect();
            measure(&img, s, &inside, &vec![false; s * s])[1]
        };
        let mut left = Vec::new(); // [off, on] for fit and for 100%
        for lum in [0.0f32, 1.0] {
            vp.params.noise_luminance = lum;
            let fit = vp.export_fit_rgb8(256).expect("fit view");
            let full = vp.export_rgb8(256, 8, &mut |_, _| true).expect("100% export");
            left.push((grain(&fit), grain(&full)));
        }
        let (fit_ratio, full_ratio) = (left[1].0 / left[0].0, left[1].1 / left[0].1);
        eprintln!("grain left with Luminance 100: fit view {fit_ratio:.3} (of {:.4}), 100% {full_ratio:.3} (of {:.4})", left[0].0, left[0].1);
        assert!(left[0].0 > 0.001 && left[0].1 > 0.001, "the fixture has grain to remove: {left:?}");
        assert!(fit_ratio < 0.7, "the fit view is denoised: {fit_ratio}");
        assert!(full_ratio < 0.7, "the 100% picture is denoised too: {full_ratio}");
    }

    /// How long one denoise rebuild takes on the largest window it can get
    /// (DETAIL_MAX_PX). It is submitted from the render thread when a noise
    /// slider moves, so its GPU time has to stay short.
    /// `cargo test -p storylight-pipeline --lib denoise_pass_timing -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn denoise_pass_timing() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        // The window at its 24 MP cap, and the working image of a 45 MP raw (11.6 MP: what a slider drag in fit view re-runs).
        for (w, h) in [(6000u32, 4000u32), (4096u32, 2732u32)] {
        let make = |usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("timing"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage,
                view_formats: &[],
            })
        };
        let src = make(wgpu::TextureUsages::TEXTURE_BINDING);
        let dst = make(wgpu::TextureUsages::STORAGE_BINDING);
        let pass = DenoisePass::new(&device);
        // An ordinary photo, and a noisy one (shadows at 0.018, like _T1A7296): the noisy one also runs the wide colour rings.
        for (name, table) in [("ordinary", noise::NoiseTable::default()), ("noisy", noise::NoiseTable { spread: [0.018; 8] })] {
            for amounts in [[0.0, 0.25], [1.0, 0.25], [1.0, 1.0]] {
                pass.run(&device, &queue, &src, &dst, amounts, 1.0, &table); // warm up
                device.poll(wgpu::PollType::Wait).unwrap();
                let t = Instant::now();
                for _ in 0..5 {
                    pass.run(&device, &queue, &src, &dst, amounts, 1.0, &table);
                }
                device.poll(wgpu::PollType::Wait).unwrap();
                eprintln!("denoise {name} {amounts:?} on {w}x{h}: {:.1} ms per rebuild", t.elapsed().as_secs_f32() * 1000.0 / 5.0);
            }
        }
        }
    }

    /// #933 S2 (Tech Lead's check): how much the DEFAULT Color noise reduction (25) changes a picture that is already deep-denoised, in 8-bit display
    /// codes (white-balanced, sRGB encoded), and what it changes in the noisy original for reference. Two raw f32 files, 512 x 512 x 3 sensor values
    /// (#933's research script color_check_data.py makes them from a tile of a high-ISO raw): STORYLIGHT_CC_NOISY and STORYLIGHT_CC_DEEP. The noise table is
    /// measured on the noisy tile, as the app measures it from the as-shot pixels. A measurement, not a check.
    #[test]
    #[ignore = "GPU measurement on a raw's tile"]
    fn what_default_color_nr_does_to_a_deep_denoised_tile() {
        let Some(vp) = Viewport::new_offscreen(64, 64, wgpu::TextureFormat::Rgba8Unorm).ok() else { return };
        let read = |name: &str| -> Vec<[f32; 3]> {
            let b = std::fs::read(std::env::var(name).unwrap_or_else(|_| panic!("{name}"))).unwrap();
            let f: Vec<f32> = b.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect();
            f.chunks_exact(3).map(|p| [p[0], p[1], p[2]]).collect()
        };
        let (noisy, deep) = (read("STORYLIGHT_CC_NOISY"), read("STORYLIGHT_CC_DEEP"));
        let wb = [1343.0f32 / 1024.0, 1.0, 2796.0 / 1024.0];
        let luma: Vec<f32> = noisy.iter().map(|p| 0.2126 * p[0] * wb[0] + 0.7152 * p[1] * wb[1] + 0.0722 * p[2] * wb[2]).collect();
        let table = noise::measure(&luma, 512, 512, 1.0);
        let code = |v: f32, c: usize| {
            let l = (v * wb[c]).clamp(0.0, 1.0);
            255.0 * if l <= 0.003_130_8 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 }
        };
        for (name, img) in [("deep-denoised tile", &deep), ("noisy tile (the app today)", &noisy)] {
            for color in [0.25f32, 0.0] {
                let out = run_denoise_shaped(&vp.device, &vp.queue, img, 512, 512, DenoisePass::shape([0.0, color]), &table, 1.0);
                let mut d: Vec<f32> = (0..img.len()).flat_map(|i| (0..3).map(move |c| (i, c))).map(|(i, c)| (code(out[i][c], c) - code(img[i][c], c)).abs()).collect();
                d.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let mean = d.iter().sum::<f32>() / d.len() as f32;
                eprintln!("{name}, Color {:>3}: change vs input in codes: mean {mean:.2}, p50 {:.2}, p99 {:.2}, max {:.2}", (color * 100.0) as u32, d[d.len() / 2], d[d.len() * 99 / 100], d[d.len() - 1]);
            }
        }
    }

    /// #999: the classic noise reduction must keep the MEAN of a dark flat frame whose noise goes below black (signed pixels, white balance already in:
    /// sd 0.0060, 0.0046, 0.0126 = 66 raw codes x gains 1.31, 1.00, 2.73 over 14336). The floored version averaged a positive floor into every pixel
    /// (about 0.4 x sd: 0.0024, 0.0018, 0.0050) however much it was asked to smooth.
    #[test]
    fn noise_reduction_keeps_the_mean_of_a_dark_flat_frame() {
        let Some(vp) = test_viewport(64, 64) else {
            crate::tests::no_gpu("GPU dark flat noise reduction");
            return;
        };
        let (w, h) = (256u32, 256u32);
        let sd = [0.0060f32, 0.0046, 0.0126];
        let mut state = 0x9E37_79B9_7F4A_7C15u64;
        let mut uni = move || {
            state = state.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            (state >> 40) as f32 / (1u64 << 24) as f32
        };
        let mut gauss = move || (0..12).map(|_| uni()).sum::<f32>() - 6.0;
        let img: Vec<[f32; 3]> = (0..w * h).map(|_| [sd[0] * gauss(), sd[1] * gauss(), sd[2] * gauss()]).collect();
        let mean_in: Vec<f32> = (0..3).map(|c| img.iter().map(|p| p[c]).sum::<f32>() / img.len() as f32).collect();
        for amounts in [[0.5f32, 0.5], [0.0, 0.25], [0.5, 0.0]] {
            let out = run_denoise(&vp.device, &vp.queue, &img, w, h, amounts);
            for c in 0..3 {
                let mean = out.iter().map(|p| p[c]).sum::<f32>() / out.len() as f32;
                assert!(
                    (mean - mean_in[c]).abs() < 0.0006,
                    "amounts {amounts:?} colour {c}: mean {mean:.5} against {:.5} in (floored: about +{:.4})",
                    mean_in[c],
                    0.4 * sd[c]
                );
            }
        }
    }

    /// Run the noise-reduction pass over a `w`×`h` linear RGB image (one
    /// photosite per pixel) and read the result back.
    fn run_denoise(device: &wgpu::Device, queue: &wgpu::Queue, rgb: &[[f32; 3]], w: u32, h: u32, amounts: [f32; 2]) -> Vec<[f32; 3]> {
        run_denoise_shaped(device, queue, rgb, w, h, DenoisePass::shape(amounts), &noise::NoiseTable::default(), 1.0)
    }

    /// [`run_denoise`] with the shader's own (luminance, colour mix, spacing).
    #[allow(clippy::too_many_arguments)]
    fn run_denoise_shaped(device: &wgpu::Device, queue: &wgpu::Queue, rgb: &[[f32; 3]], w: u32, h: u32, shaped: [f32; 4], table: &noise::NoiseTable, site: f32) -> Vec<[f32; 3]> {
        let make = |usage| {
            device.create_texture(&wgpu::TextureDescriptor {
                label: Some("test-denoise"),
                size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba16Float,
                usage,
                view_formats: &[],
            })
        };
        let src = make(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST);
        let dst = make(wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC);
        let pixels: Vec<half::f16> =
            rgb.iter().flat_map(|&[r, g, b]| [r, g, b, 1.0]).map(half::f16::from_f32).collect();
        queue.write_texture(
            src.as_image_copy(),
            bytemuck::cast_slice(&pixels),
            wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(w * 8), rows_per_image: Some(h) },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        DenoisePass::new(device).run_shaped(device, queue, &src, &dst, shaped, site, table);
        let row_bytes = w * 8;
        let padded = (row_bytes + 255) & !255;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-denoise-readback"),
            size: (padded * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut encoder = device.create_command_encoder(&Default::default());
        encoder.copy_texture_to_buffer(
            dst.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(padded), rows_per_image: Some(h) },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);
        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map readback"));
        device.poll(wgpu::PollType::Wait).expect("poll");
        let mapped = slice.get_mapped_range();
        let mut out = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            let row = &mapped[(y * padded) as usize..(y * padded + row_bytes) as usize];
            for px in bytemuck::cast_slice::<u8, half::f16>(row).chunks_exact(4) {
                out.push([px[0].to_f32(), px[1].to_f32(), px[2].to_f32()]);
            }
        }
        out
    }

    #[test]
    fn sharpening_crisps_edges_and_masking_spares_faint_ones() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (w, h) = (32u32, 4u32);
        // Columns 0-15 at 0.2, 16-31 at 0.6: a strong edge between 15 and 16.
        let strong: Vec<f32> = (0..w * h).map(|i| if i % w < 16 { 0.2 } else { 0.6 }).collect();
        let at = |img: &[f32], x: u32| img[(w + x) as usize]; // row 1
        let one_px = [1.0 / w as f32, 1.0 / h as f32];

        let plain = render_grey(&device, &queue, &strong, w, h, [0.0; 4]);
        assert!((at(&plain, 15) - 0.2).abs() < 0.01 && (at(&plain, 16) - 0.6).abs() < 0.01, "amount 0 changes nothing");

        let sharp = render_grey(&device, &queue, &strong, w, h, [1.0, one_px[0], one_px[1], 0.0]);
        assert!(at(&sharp, 15) < 0.15, "dark side darker: {}", at(&sharp, 15));
        assert!(at(&sharp, 16) > 0.65, "light side lighter: {}", at(&sharp, 16));
        for x in [3, 28] {
            assert!((at(&sharp, x) - at(&plain, x)).abs() < 0.01, "flat area at {x} untouched");
        }

        // A faint step (0.20 -> 0.21) beside the strong one, with Masking at 100.
        let both: Vec<f32> = (0..w * h)
            .map(|i| match i % w {
                x if x < 8 => 0.2,
                x if x < 16 => 0.21,
                _ => 0.6,
            })
            .collect();
        let plain = render_grey(&device, &queue, &both, w, h, [0.0; 4]);
        let masked = render_grey(&device, &queue, &both, w, h, [1.0, one_px[0], one_px[1], 1.0]);
        assert!((at(&masked, 8) - at(&plain, 8)).abs() < 0.003, "faint step spared: {} vs {}", at(&masked, 8), at(&plain, 8));
        assert!(at(&masked, 16) > 0.65, "strong edge still sharpened: {}", at(&masked, 16));

        // An underexposed frame pushed back up is judged like one exposed
        // right: the same strong edge a hundred times darker, at +6.64 EV, is
        // still an edge under Masking, and is sharpened by the same proportion.
        let dark: Vec<[f32; 3]> = strong.iter().map(|v| [v * 0.01; 3]).collect();
        let push = 100f32.log2();
        let dark_plain = render_rgb_ev(&device, &queue, &dark, w, h, [0.0; 4], 0, push);
        let dark_masked =
            render_rgb_ev(&device, &queue, &dark, w, h, [1.0, one_px[0], one_px[1], 1.0], 0, push);
        let gain = dark_masked[(w + 16) as usize][1] / dark_plain[(w + 16) as usize][1];
        assert!(gain > 1.1, "a pushed frame's edge is sharpened under Masking: x{gain}");
    }

    /// Masking keeps sharpening off shadow grain: noise in a dark area is a
    /// big difference next to its tiny brightness, but a small one on screen.
    #[test]
    fn masking_keeps_sharpening_off_shadow_grain() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (w, h) = (32u32, 16u32);
        // A deep shadow, 0.02 linear, with ±40% grain (high ISO).
        let grain: Vec<[f32; 3]> = (0..w * h).map(|i| [0.02 * (1.0 + 0.8 * speckle(i, 0)); 3]).collect();
        let px = [1.0 / w as f32, 1.0 / h as f32];
        let inner = |img: &[[f32; 3]]| -> Vec<f32> {
            (3..h - 3).flat_map(|y| (3..w - 3).map(move |x| (x, y))).map(|(x, y)| img[(y * w + x) as usize][1]).collect()
        };
        let plain = spread(&inner(&render_rgb_flags(&device, &queue, &grain, w, h, [0.0; 4], 0)));
        let unmasked =
            spread(&inner(&render_rgb_flags(&device, &queue, &grain, w, h, [1.0, px[0], px[1], 0.0], 0)));
        let masked =
            spread(&inner(&render_rgb_flags(&device, &queue, &grain, w, h, [1.0, px[0], px[1], 1.0], 0)));
        assert!(unmasked > plain * 1.3, "without Masking the grain is sharpened: {plain} -> {unmasked}");
        assert!(masked < plain * 1.1, "with Masking it is left alone: {plain} -> {masked}");
    }

    /// Label glyph packing: six 4-bit codes per float, 15 marks the end, and
    /// anything the font lacks becomes a space.
    #[test]
    fn labels_pack_into_glyph_codes() {
        let [a, b] = encode_label("4096 × 2732");
        let codes = |f: f32| (0..6).map(move |i| (f as u32 >> (4 * i)) & 15).collect::<Vec<_>>();
        assert_eq!(codes(a), vec![4, 0, 9, 6, 11, 10]);
        assert_eq!(codes(b), vec![11, 2, 7, 3, 2, 15]);
        let [a, _] = encode_label("8k");
        assert_eq!(codes(a), vec![8, 11, 15, 15, 15, 15]);
        // Too long: cut at LABEL_MAX, never spilling past two floats.
        let [_, b] = encode_label("1234567890123456");
        assert_eq!(codes(b), vec![7, 8, 9, 0, 1, 2]);
    }

    /// #1185: what is around the photo takes the chosen colour, in the letterbox and where nothing is drawn, and goes back to Develop's own grey.
    #[test]
    fn the_surround_is_the_chosen_colour_until_it_is_taken_back() {
        let Ok(mut vp) = Viewport::new_offscreen(40, 40, wgpu::TextureFormat::Rgba8Unorm) else {
            crate::tests::no_gpu("GPU window");
            return;
        };
        vp.load_preview(&vec![255u8; 40 * 20 * 4], 40, 20).expect("shown");
        let corner = |vp: &mut Viewport| {
            vp.render().expect("render");
            let px = vp.read_offscreen().expect("read");
            assert!(px[20 * 40 * 4 + 20 * 4] > 200, "the photo is drawn across the middle");
            [px[0], px[1], px[2]]
        };
        let own = corner(&mut vp);
        assert_eq!(own, SURROUND.map(|v| (v * 255.0).round() as u8));
        vp.set_surround(Some([0.2, 0.4, 0.6]));
        assert_eq!(corner(&mut vp), [51, 102, 153]);
        vp.set_surround(None);
        assert_eq!(corner(&mut vp), own);
    }

    /// The Params uniform is written as a flat float array; its length must
    /// match the WGSL struct or every field after the gap reads the wrong value.
    #[test]
    fn params_floats_match_the_wgsl_struct() {
        let src = include_str!("shaders/pipeline_common.wgsl");
        let body = &src[src.find("struct Params").unwrap()..];
        let body = &body[..body.find("};").unwrap()];
        let vec4s = body.lines().filter(|l| l.trim_end().ends_with("vec4<f32>,")).count();
        assert_eq!(vec4s * 4, PARAMS_FLOATS);
    }

    /// Run the demosaic compute pass on a raw Bayer plane and read the
    /// Rgba16Float result back as f32s (r, g, b, a per half-res pixel).
    fn run_gpu_demosaic(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &[u16],
        full_w: u32,
        full_h: u32,
        uniform: DemosaicUniform,
        look: &[f32],
    ) -> Vec<f32> {
        run_gpu_pass(device, queue, data, full_w, full_h, uniform, look, false)
    }

    /// As `run_gpu_demosaic`, choosing the entry point: `full` runs
    /// `demosaic_full_cs` over `uniform.window` (r, g, b, a per photosite of
    /// the window).
    #[allow(clippy::too_many_arguments)]
    fn run_gpu_pass(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &[u16],
        full_w: u32,
        full_h: u32,
        uniform: DemosaicUniform,
        look: &[f32],
        full: bool,
    ) -> Vec<f32> {
        run_gpu_pass_m(device, queue, data, full_w, full_h, uniform, look, full, DemosaicMethod::Mhc)
    }

    /// `run_gpu_pass` with the full-resolution window demosaiced by `method`.
    fn run_gpu_pass_m(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &[u16],
        full_w: u32,
        full_h: u32,
        uniform: DemosaicUniform,
        look: &[f32],
        full: bool,
        method: DemosaicMethod,
    ) -> Vec<f32> {
        run_gpu_pass_b(device, queue, data, full_w, full_h, uniform, look, full, method, RCD_BAND_PX)
    }

    /// `run_gpu_pass_m` with the RCD bands cut to a `budget` of photosites.
    fn run_gpu_pass_b(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        data: &[u16],
        full_w: u32,
        full_h: u32,
        uniform: DemosaicUniform,
        look: &[f32],
        full: bool,
        method: DemosaicMethod,
        budget: u64,
    ) -> Vec<f32> {
        let (w, h) = if full {
            (uniform.window[2], uniform.window[3])
        } else {
            (uniform.cfa_dims[2], uniform.cfa_dims[3])
        };
        let mut pass = DemosaicPass::new(device);
        pass.upload_look(device, queue, look);
        queue.write_buffer(&pass.params_buf, 0, bytemuck::bytes_of(&uniform));

        let bayer_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-bayer"),
            size: wgpu::Extent3d { width: full_w, height: full_h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R16Uint,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &bayer_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            bytemuck::cast_slice::<u16, u8>(data),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(full_w * 2),
                rows_per_image: Some(full_h),
            },
            wgpu::Extent3d { width: full_w, height: full_h, depth_or_array_layers: 1 },
        );

        let out_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("test-out"),
            size: wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba16Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });

        let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("test-bind"),
            layout: &pass.bind_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::TextureView(&bayer_tex.create_view(&Default::default())),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&out_tex.create_view(&Default::default())),
                },
                wgpu::BindGroupEntry { binding: 2, resource: pass.params_buf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 3, resource: pass.look_buf.as_entire_binding() },
            ],
        });

        // copy_texture_to_buffer needs 256-byte-aligned rows.
        let row_bytes = w * 8;
        let padded = (row_bytes + 255) & !255;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("test-readback"),
            size: (padded * h) as u64,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let mut encoder =
            device.create_command_encoder(&wgpu::CommandEncoderDescriptor { label: Some("test") });
        if full && method == DemosaicMethod::Rcd {
            encode_rcd(device, queue, &pass, &mut encoder, &bind, &uniform, uniform.window, budget);
        } else {
            let mut cp = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("test-demosaic"),
                timestamp_writes: None,
            });
            cp.set_pipeline(if full { &pass.full_pipeline } else { &pass.pipeline });
            cp.set_bind_group(0, &bind, &[]);
            cp.dispatch_workgroups(w.div_ceil(16), h.div_ceil(16), 1);
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &out_tex,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: &readback,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        queue.submit([encoder.finish()]);

        let slice = readback.slice(..);
        slice.map_async(wgpu::MapMode::Read, |r| r.expect("map readback"));
        device.poll(wgpu::PollType::Wait).expect("poll");

        let mapped = slice.get_mapped_range();
        let mut out = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            let row = &mapped[(y * padded) as usize..(y * padded + row_bytes) as usize];
            for px in bytemuck::cast_slice::<u8, half::f16>(row) {
                out.push(px.to_f32());
            }
        }
        out
    }

    /// The GPU pass must match the CPU demosaic math for every CFA layout:
    /// black subtraction, range normalization, clamping at both ends, green
    /// averaging, and WB gains.
    #[test]
    fn an_r5_channel_between_the_stated_white_and_the_real_top_keeps_its_own_value() {
        // R is above the stated white (1.0) but under the real top 1.074; G sits exactly at the stated white (real light, not clipped); B is low
        let raw = [1.05f32, 1.0, 0.6];
        let cam = [raw[0] * 2.0, raw[1], raw[2] * 1.5];
        let old = reconstruct_highlights(cam, raw);
        assert!(old[0] == cam[0] && old[1] > cam[1], "the old rule lifts a channel at the stated white to the peak: {old:?}");
        let new = reconstruct_highlights_at(cam, raw, 1.074);
        assert_eq!(new[1], cam[1], "the real top leaves it alone: {new:?}");
        // below the lift zone (0.95 * top) nothing is lifted at all
        let low = reconstruct_highlights_at([0.9, 0.5, 0.4], [0.9, 0.5, 0.4], 1.074);
        assert_eq!(low, [0.9, 0.5, 0.4]);
        // a ramp in one channel from 0.9 to the top: strictly increasing output until the lift zone, then lifts only in the last 5%
        let mut last = -1.0f32;
        for i in 0..=100 {
            let r = 0.9 + (1.074 - 0.9) * i as f32 / 100.0;
            let out = reconstruct_highlights_at([r * 2.0, 0.8, 0.7], [r, 0.8, 0.7], 1.074);
            assert!(out[0] >= last, "the ramp never falls: {r} -> {}", out[0]);
            last = out[0];
            if r < 0.95 * 1.074 {
                assert_eq!(out[1], 0.8, "below 0.95 of the top nothing is lifted: r {r}");
            }
        }
        // top = 1.0 is bit-identical to the old rule
        for raw in [[1.0f32, 1.0, 1.0], [0.97, 0.9, 1.1], [0.2, 0.3, 0.4]] {
            let cam = [raw[0] * 2.0, raw[1], raw[2] * 1.4];
            assert_eq!(reconstruct_highlights_at(cam, raw, 1.0), reconstruct_highlights(cam, raw));
        }
    }

    /// The GPU pass must match the CPU math also with a real top (black_range.w) above 1.0.
    #[test]
    fn gpu_demosaic_matches_cpu_math_with_a_real_top() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (full_w, full_h) = (8u32, 6u32);
        let (w, h) = (full_w / 2, full_h / 2);
        let data: Vec<u16> = (0..full_w * full_h).map(|i| (i * 137 % 5000) as u16).collect();
        let (black, range, top) = (100.0f32, 3900.0f32, 1.15f32);
        let (wr, wg, wb_) = (2.1f32, 1.0f32, 1.4f32);
        let cfa = rawler::CFA::new("RGGB");
        let (r_off, b_off) = cfa_quad_offsets(&cfa);
        let uniform = DemosaicUniform {
            wb: [wr, wg, wb_, 0.0],
            black_range: [black, 1.0 / range, 0.0, top],
            cfa_dims: [r_off.0 | (r_off.1 << 1), b_off.0 | (b_off.1 << 1), w, h],
            cam_to_srgb: color::ColorProfile::passthrough().to_uniform_rows(),
            ..<DemosaicUniform as bytemuck::Zeroable>::zeroed()
        };
        let gpu = run_gpu_demosaic(&device, &queue, &data, full_w, full_h, uniform, &[]);
        // signed, as the demosaic is since #999 (the one clamp at black is at the top of graded_color)
        let norm = |v: u16| (v as f32 - black) / range;
        let px = |dx: u32, dy: u32, x: u32, y: u32| data[((y * 2 + dy) * full_w + x * 2 + dx) as usize];
        let mut lifted_between = 0;
        for y in 0..h {
            for x in 0..w {
                let r = norm(px(r_off.0, r_off.1, x, y));
                let b = norm(px(b_off.0, b_off.1, x, y));
                let mut gsum = 0.0;
                for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                    if (dx, dy) != (r_off.0, r_off.1) && (dx, dy) != (b_off.0, b_off.1) {
                        gsum += norm(px(dx, dy, x, y));
                    }
                }
                let g = gsum * 0.5;
                if [r, g, b].iter().any(|v| *v > 1.0 && *v < 0.95 * top) {
                    lifted_between += 1;
                }
                let expect = reconstruct_highlights_at([r * wr, g * wg, b * wb_], [r, g, b], top);
                let i = ((y * w + x) * 4) as usize;
                for c in 0..3 {
                    assert!((gpu[i + c] - expect[c]).abs() <= 0.002, "pixel ({x},{y}) ch{c}: gpu {} vs cpu {}", gpu[i + c], expect[c]);
                }
            }
        }
        assert!(lifted_between > 0, "the data has samples between the stated white and the real top, or the test proves nothing");
    }

    #[test]
    fn gpu_demosaic_matches_cpu_math() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };

        let (full_w, full_h) = (8u32, 6u32);
        let (w, h) = (full_w / 2, full_h / 2);
        // Values spanning below-black, mid-range, and above-white.
        let data: Vec<u16> = (0..full_w * full_h)
            .map(|i| (i * 137 % 5000) as u16)
            .collect();
        let black = 100.0f32;
        let range = 3900.0f32; // white 4000
        let (wr, wg, wb_) = (2.1f32, 1.0f32, 1.4f32);

        for pat in ["RGGB", "BGGR", "GRBG", "GBRG"] {
            let cfa = rawler::CFA::new(pat);
            let (r_off, b_off) = cfa_quad_offsets(&cfa);
            let uniform = DemosaicUniform {
                wb: [wr, wg, wb_, 0.0],
                black_range: [black, 1.0 / range, 0.0, 0.0],
                cfa_dims: [r_off.0 | (r_off.1 << 1), b_off.0 | (b_off.1 << 1), w, h],
                // Passthrough: this test checks CFA offsets in isolation, so
                // the colour profile must not perturb the comparison.
                cam_to_srgb: color::ColorProfile::passthrough().to_uniform_rows(),
                ..<DemosaicUniform as bytemuck::Zeroable>::zeroed()
            };
            let gpu = run_gpu_demosaic(&device, &queue, &data, full_w, full_h, uniform, &[]);

            // CPU reference: demosaic_half's exact math.
            let norm = |v: u16| ((v as f32 - black) / range);
            let px = |dx: u32, dy: u32, x: u32, y: u32| data[((y * 2 + dy) * full_w + x * 2 + dx) as usize];
            for y in 0..h {
                for x in 0..w {
                    let r = norm(px(r_off.0, r_off.1, x, y));
                    let b = norm(px(b_off.0, b_off.1, x, y));
                    let mut gsum = 0.0;
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        if (dx, dy) != (r_off.0, r_off.1) && (dx, dy) != (b_off.0, b_off.1) {
                            gsum += norm(px(dx, dy, x, y));
                        }
                    }
                    // No .min(1.0): the demosaic no longer clamps. Values
                    // above 1.0 are real headroom that the display and
                    // histogram stages clamp for themselves — clipping here
                    // would discard out-of-gamut colour permanently.
                    // Highlight reconstruction runs after WB on both paths, and
                    // this test's data spans past the white level, so the CPU
                    // reference must reconstruct too or the mirror would drift.
                    let g = gsum * 0.5;
                    let expect = reconstruct_highlights([r * wr, g * wg, b * wb_], [r, g, b]);
                    let i = ((y * w + x) * 4) as usize;
                    for c in 0..3 {
                        let got = gpu[i + c];
                        assert!(
                            (got - expect[c]).abs() <= 0.002,
                            "{pat} pixel ({x},{y}) ch{c}: gpu {got} vs cpu {}",
                            expect[c]
                        );
                    }
                    assert_eq!(gpu[i + 3], 1.0, "{pat} alpha at ({x},{y})");
                }
            }
        }
    }

    /// CPU mirror of `demosaic_full_cs` with a passthrough profile:
    /// Malvar-He-Cutler over `rect`, edges reflected, then white balance and
    /// highlight reconstruction. One [r, g, b] per photosite, row by row.
    fn demosaic_window(data: &[u16], full_w: u32, u: &DemosaicUniform, rect: [u32; 4]) -> Vec<[f32; 3]> {
        let size = [u.cfa_dims[2] as i32 * 2, u.cfa_dims[3] as i32 * 2];
        let reflect = |v: i32, s: i32| {
            let a = v.abs();
            if a >= s { 2 * (s - 1) - a } else { a }
        };
        let site = |x: i32, y: i32| {
            let (x, y) = (reflect(x, size[0]) as u32, reflect(y, size[1]) as u32);
            ((data[(y * full_w + x) as usize] as f32 - u.black_range[0]) * u.black_range[1])
        };
        let r_off = (u.cfa_dims[0] & 1, u.cfa_dims[0] >> 1);
        let b_off = (u.cfa_dims[1] & 1, u.cfa_dims[1] >> 1);
        let mut out = Vec::new();
        for y in rect[1] as i32..(rect[1] + rect[3]) as i32 {
            for x in rect[0] as i32..(rect[0] + rect[2]) as i32 {
                let par = ((x & 1) as u32, (y & 1) as u32);
                let c = site(x, y);
                let h1 = site(x - 1, y) + site(x + 1, y);
                let v1 = site(x, y - 1) + site(x, y + 1);
                let h2 = site(x - 2, y) + site(x + 2, y);
                let v2 = site(x, y - 2) + site(x, y + 2);
                let d4 = site(x - 1, y - 1) + site(x + 1, y - 1) + site(x - 1, y + 1) + site(x + 1, y + 1);
                let rgb = if par == r_off || par == b_off {
                    let g = (4.0 * c + 2.0 * (h1 + v1) - (h2 + v2)) / 8.0;
                    let o = (6.0 * c + 2.0 * d4 - 1.5 * (h2 + v2)) / 8.0;
                    if par == r_off { [c, g, o] } else { [o, g, c] }
                } else {
                    let row = (5.0 * c + 4.0 * h1 - h2 - d4 + 0.5 * v2) / 8.0;
                    let col = (5.0 * c + 4.0 * v1 - v2 - d4 + 0.5 * h2) / 8.0;
                    if (par.0 ^ 1, par.1) == r_off { [row, c, col] } else { [col, c, row] }
                };
                let wb = [rgb[0] * u.wb[0], rgb[1] * u.wb[1], rgb[2] * u.wb[2]];
                out.push(reconstruct_highlights(wb, rgb));
            }
        }
        out
    }

    fn passthrough_uniform(pat: &str, black: f32, range: f32, wb: [f32; 3], half: (u32, u32)) -> DemosaicUniform {
        let (r_off, b_off) = cfa_quad_offsets(&rawler::CFA::new(pat));
        DemosaicUniform {
            wb: [wb[0], wb[1], wb[2], 0.0],
            black_range: [black, 1.0 / range, 0.0, 0.0],
            cfa_dims: [r_off.0 | (r_off.1 << 1), b_off.0 | (b_off.1 << 1), half.0, half.1],
            cam_to_srgb: color::ColorProfile::passthrough().to_uniform_rows(),
            ..<DemosaicUniform as bytemuck::Zeroable>::zeroed()
        }
    }

    /// The full-resolution pass must match its CPU mirror for every CFA
    /// layout, over the whole sensor (so every edge reflection is exercised)
    /// and over an offset window (so the window origin is honoured).
    #[test]
    fn gpu_full_demosaic_matches_cpu_math() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (full_w, full_h) = (10u32, 8u32);
        // Below black, mid-range and above white, in no particular order.
        let data: Vec<u16> = (0..full_w * full_h).map(|i| (i * 137 % 5000) as u16).collect();
        for pat in ["RGGB", "BGGR", "GRBG", "GBRG"] {
            for rect in [[0, 0, full_w, full_h], [3, 1, 5, 6]] {
                let u = DemosaicUniform {
                    window: rect,
                    ..passthrough_uniform(pat, 100.0, 3900.0, [2.1, 1.0, 1.4], (full_w / 2, full_h / 2))
                };
                let gpu = run_gpu_pass(&device, &queue, &data, full_w, full_h, u, &[], true);
                let cpu = demosaic_window(&data, full_w, &u, rect);
                for (i, expect) in cpu.iter().enumerate() {
                    for c in 0..3 {
                        let got = gpu[i * 4 + c];
                        // f16 storage: about three decimal digits.
                        assert!(
                            (got - expect[c]).abs() <= 0.002 + 0.001 * expect[c].abs(),
                            "{pat} {rect:?} site {i} ch{c}: gpu {got} vs cpu {}",
                            expect[c]
                        );
                    }
                    assert_eq!(gpu[i * 4 + 3], 1.0, "{pat} alpha at site {i}");
                }
            }
        }
    }

    /// A mosaic with texture in it, in 0..65535 integer samples: smooth ramps, an edge and fine noise, so RCD's
    /// direction choices differ from place to place.
    fn rcd_test_mosaic(w: u32, h: u32) -> Vec<u16> {
        let mut state = 12345u32;
        (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                state = state.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = ((state >> 16) as f32 / 65535.0 - 0.5) * 0.03;
                let ramp = 0.15 + 0.5 * (x / w as f32) + 0.2 * (y / h as f32);
                let edge = if (x * 0.7 + y) as i32 % 23 < 11 { 0.18 } else { 0.0 };
                let tex = 0.08 * ((x * 0.9).sin() * (y * 0.6).cos());
                (((ramp + edge + tex + noise).clamp(0.0, 1.0)) * 3900.0 + 100.0) as u16
            })
            .collect()
    }

    /// CPU RCD of `rect` of a mosaic through the same steps the GPU takes: normalise, white balance and scale, `rcd::rcd`,
    /// unscale, then the white balance and the highlight reconstruction that `develop` applies. Returns the whole window.
    fn cpu_rcd_window(data: &[u16], full_w: u32, u: &DemosaicUniform, rect: [u32; 4]) -> Vec<[f32; 3]> {
        let (w, h) = (rect[2] as usize, rect[3] as usize);
        let r_off = (u.cfa_dims[0] & 1, u.cfa_dims[0] >> 1);
        let b_off = (u.cfa_dims[1] & 1, u.cfa_dims[1] >> 1);
        // the pattern as the window sees it: its first photosite is the sensor's (rect[0], rect[1])
        let flip = |o: (u32, u32)| ((o.0 ^ (rect[0] & 1)) as usize, (o.1 ^ (rect[1] & 1)) as usize);
        let pattern = rcd::Cfa { red: flip(r_off), blue: flip(b_off) };
        let k = u.wb[0].max(u.wb[1]).max(u.wb[2]);
        let scale = [u.wb[0] / k, u.wb[1] / k, u.wb[2] / k];
        let norm = |x: u32, y: u32| ((data[(y * full_w + x) as usize] as f32 - u.black_range[0]) * u.black_range[1]);
        let mut cfa = vec![0f32; w * h];
        for y in 0..h {
            for x in 0..w {
                cfa[y * w + x] = norm(rect[0] + x as u32, rect[1] + y as u32) * scale[pattern.fc(y, x)];
            }
        }
        let mut out = rcd::rcd(&cfa, w, h, pattern);
        rcd::match_sharpen(&mut out, w, h, RCD_MATCH_AMOUNT, 0.6);
        out.into_iter()
            .map(|v| {
                let raw = [v[0] / scale[0], v[1] / scale[1], v[2] / scale[2]];
                let wb = [raw[0] * u.wb[0], raw[1] * u.wb[1], raw[2] * u.wb[2]];
                reconstruct_highlights(wb, raw)
            })
            .collect()
    }

    /// #711: the GPU's RCD passes give what `rcd::rcd` gives, for every CFA layout, a window at an odd origin (so the
    /// pattern is shifted), and a window cut into bands (so the footprint rows between bands are right).
    #[test]
    fn gpu_rcd_matches_the_cpu_port() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (full_w, full_h) = (96u32, 80u32);
        let data = rcd_test_mosaic(full_w, full_h);
        for pat in ["RGGB", "BGGR", "GRBG", "GBRG"] {
            for rect in [[0, 0, full_w, full_h], [5, 3, 70, 61]] {
                let u = DemosaicUniform {
                    window: rect,
                    ..passthrough_uniform(pat, 100.0, 3900.0, [2.1, 1.0, 1.4], (full_w / 2, full_h / 2))
                };
                let cpu = cpu_rcd_window(&data, full_w, &u, rect);
                // one band, and bands of 16 rows (a budget of 34 rows of the window)
                for budget in [RCD_BAND_PX, rect[2] as u64 * 34] {
                let gpu = run_gpu_pass_b(&device, &queue, &data, full_w, full_h, u, &[], true, DemosaicMethod::Rcd, budget);
                let (w, h) = (rect[2] as usize, rect[3] as usize);
                let rim = rcd::FOOTPRINT + 2; // the window's own rim is Malvar-He-Cutler, mirrored differently at the edge
                // Float maths differs in the last bits between the two (a ratio of nearly equal numbers, a direction score
                // near a tie), so a handful of photosites may sit further off than f16 storage alone allows: the test
                // holds the count of those, and how far the worst is, to small numbers.
                let (mut checked, mut over, mut worst, mut offenders) = (0usize, 0usize, 0f32, Vec::new());
                for y in rim..h - rim {
                    for x in rim..w - rim {
                        for c in 0..3 {
                            let got = gpu[(y * w + x) * 4 + c];
                            let expect = cpu[y * w + x][c];
                            let off = (got - expect).abs();
                            worst = worst.max(off / (1.0 + expect.abs()));
                            if off > 0.004 + 0.002 * expect.abs() {
                                over += 1;
                                if offenders.len() < 6 {
                                    offenders.push(format!("({x},{y}) ch{c}: gpu {got} vs cpu {expect}"));
                                }
                            }
                        }
                        checked += 1;
                    }
                }
                assert!(checked > 1000, "{pat} {rect:?}: only {checked} photosites compared");
                assert!(over * 1000 <= checked * 3, "{pat} {rect:?} band budget {budget}: {over} of {} values off, worst {worst}: {offenders:?}", checked * 3);
                assert!(worst < 0.05, "{pat} {rect:?} band budget {budget}: worst relative error {worst}: {offenders:?}");
                }
            }
        }
    }

    /// Zooming in must not change the picture, only its detail: on a mosaic
    /// with one flat level per colour, every full-resolution pixel equals the
    /// half-resolution pixel of its quad.
    #[test]
    fn full_and_half_resolution_agree_on_flat_colour() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let (full_w, full_h) = (12u32, 8u32);
        for pat in ["RGGB", "GBRG"] {
            let cfa = rawler::CFA::new(pat);
            let level = [1000u16, 2000, 600]; // R, G, B
            let data: Vec<u16> = (0..full_h as usize)
                .flat_map(|y| (0..full_w as usize).map(move |x| (x, y)))
                .map(|(x, y)| level[cfa.color_at(y, x).min(2)])
                .collect();
            let half = passthrough_uniform(pat, 0.0, 4000.0, [2.0, 1.0, 1.5], (full_w / 2, full_h / 2));
            let full = DemosaicUniform { window: [0, 0, full_w, full_h], ..half };
            let h = run_gpu_demosaic(&device, &queue, &data, full_w, full_h, half, &[]);
            let f = run_gpu_pass(&device, &queue, &data, full_w, full_h, full, &[], true);
            for y in 0..full_h {
                for x in 0..full_w {
                    let fi = ((y * full_w + x) * 4) as usize;
                    let hi = (((y / 2) * (full_w / 2) + x / 2) * 4) as usize;
                    for c in 0..3 {
                        assert!(
                            (f[fi + c] - h[hi + c]).abs() <= 0.002,
                            "{pat} ({x},{y}) ch{c}: full {} vs half {}",
                            f[fi + c],
                            h[hi + c]
                        );
                    }
                }
            }
        }
    }

    fn close(a: [f32; 4], b: [f32; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-4)
    }

    /// Which part of the image a zoomed pane shows, through the same mapping
    /// the display shader uses: plain, rotated by EXIF, and cropped.
    #[test]
    fn a_pane_window_maps_to_the_image_area_it_shows() {
        let p = PipelineParams::default();
        let plain = FrameGeometry::new(&p, 1.5, 1, None);
        assert!(close(plain.image_rect([0.25, 0.25, 0.5, 0.5]), [0.25, 0.25, 0.5, 0.5]));

        // Orientation 6 (90° CW): display x runs down the stored image, and
        // display y runs back along it.
        let turned = FrameGeometry::new(&p, 1.0 / 1.5, 6, None);
        let r = turned.image_rect([0.1, 0.2, 0.3, 0.4]);
        assert!(close(r, [0.2, 0.6, 0.4, 0.3]), "{r:?}");

        // Cropped to the right half: the whole frame is that half.
        let cropped = PipelineParams { crop_x: 0.5, crop_w: 0.5, ..PipelineParams::default() };
        let r = FrameGeometry::new(&cropped, 1.5, 1, None).image_rect([0.0, 0.0, 1.0, 1.0]);
        assert!(close(r, [0.5, 0.0, 0.5, 1.0]), "{r:?}");

        // A straightened photo shows a little more than the window's own
        // rectangle, never less.
        let tilted = PipelineParams { straighten: 10.0, ..PipelineParams::default() };
        let r = FrameGeometry::new(&tilted, 1.5, 1, None).image_rect([0.4, 0.4, 0.2, 0.2]);
        assert!(r[2] > 0.2 * 0.5 && r[0] < 0.5 && r[0] + r[2] > 0.5, "{r:?}");
    }

    /// #738: a positive straighten turns the picture clockwise on screen, as Lightroom's Crop Angle does. A marker
    /// at the picture's top-right moves down; so the pixel the screen's top-right corner shows comes from higher up.
    #[test]
    fn a_positive_straighten_turns_the_picture_clockwise() {
        let p = PipelineParams { straighten: 5.0, crop_overlay: true, ..PipelineParams::default() };
        let g = FrameGeometry::new(&p, 1.0, 1, None);
        let from = g.to_image([0.9, 0.1]);
        assert!(from[1] < 0.1 && from[0] < 0.9, "{from:?}: the top-right corner shows content from higher up");
        let back = FrameGeometry::new(&PipelineParams { straighten: -5.0, ..p }, 1.0, 1, None).to_image([0.9, 0.1]);
        assert!(back[1] > 0.1, "{back:?}: a negative straighten turns it the other way");
        // What the shaders receive agrees with the CPU mapping.
        let (c, s) = straighten_cos_sin(5.0);
        assert!((c - g.cos).abs() < 1e-6 && (s - g.sin).abs() < 1e-6);
    }

    /// #604: a pane at the frame's left edge, once a barrel lens is corrected, reads
    /// the source further in than the window's own rectangle, and the full-frame
    /// pane still reads all of it.
    #[test]
    fn a_lens_correction_moves_the_part_of_the_image_a_pane_reads() {
        use crate::lensfun::{Correction, DistModel, Distortion};
        let d = Distortion { focal: 24.0, model: DistModel::Poly5, k: [-0.06, 0.0, 0.0] };
        let lens = lens::LensCorrection::new(&Correction { distortion: Some(d), ..Correction::default() }, 1.0, 1.0, 1.5);
        let p = PipelineParams::default();
        let plain = FrameGeometry::new(&p, 1.5, 1, None).image_rect([0.0, 0.4, 0.1, 0.2]);
        let bent = FrameGeometry::new(&p, 1.5, 1, lens).image_rect([0.0, 0.4, 0.1, 0.2]);
        assert!(plain[0] < 1e-6, "{plain:?}");
        assert!(bent[0] > 0.05, "the edge of a barrel-corrected frame reads inside the source: {bent:?}");
        let whole = FrameGeometry::new(&p, 1.5, 1, lens).image_rect([0.0, 0.0, 1.0, 1.0]);
        assert!(whole[0] > 0.0 && whole[0] + whole[2] < 1.0, "a barrel correction leaves the source's rim unread: {whole:?}");
    }

    #[test]
    fn the_full_resolution_window_has_room_to_pan() {
        let extent = [8000, 6000];
        // Eighths, so every product below is exact in f32.
        let visible = [0.5, 0.5, 0.125, 0.125];
        let exact = sensor_rect(visible, extent, 0.0).unwrap();
        assert_eq!(exact, [3975, 2975, 1050, 800], "1000 x 750 photosites visible, 25 more each side (WINDOW_PAD)");
        let roomy = sensor_rect(visible, extent, DETAIL_MARGIN).unwrap();
        assert!(contains(roomy, exact));
        // A small pan stays inside the window built with a margin.
        let panned = sensor_rect([0.5078125, 0.5078125, 0.125, 0.125], extent, 0.0).unwrap();
        assert!(contains(roomy, panned) && !contains(exact, panned));
        // Clipped to the sensor at its edges; nothing left is None.
        let edge = sensor_rect([0.875, 0.0, 0.25, 0.125], extent, 0.0).unwrap();
        assert_eq!(edge[0] + edge[2], 8000);
        assert_eq!(sensor_rect([1.0, 0.0, 0.0, 0.0], extent, 0.0), None);
    }

    /// A window is reused while panning, rebuilt smaller on each zoom in, and
    /// rebuilt when the view leaves it.
    #[test]
    fn the_full_resolution_window_follows_the_zoom() {
        let extent = [8192, 5464];
        let at = |x: f32, y: f32, size: f32| sensor_rect([x, y, size, size], extent, 0.0).unwrap();
        let window = detail_rect([0.25, 0.25, 0.5, 0.5], extent, DETAIL_MAX_PX).unwrap();
        assert!(reuse_window(window, at(0.25, 0.25, 0.5)), "the view it was built for");
        assert!(reuse_window(window, at(0.2, 0.22, 0.5)), "a small pan");
        assert!(!reuse_window(window, at(0.4, 0.4, 0.5)), "panned out of it");
        assert!(!reuse_window(window, at(0.375, 0.375, 0.25)), "zoomed in a level: rebuild smaller");
        assert!(!reuse_window(window, at(0.0, 0.0, 1.0)), "zoomed out past it");
    }

    /// Near the cap the margin shrinks to fit rather than vanishing, so a pan
    /// still reuses the window; when not even DETAIL_MIN_MARGIN fits, no
    /// window at all (the working image is near 1:1 there).
    #[test]
    fn a_big_window_shrinks_its_margin_to_fit_the_cap() {
        let extent = [8192, 5464]; // an R5: 44.8 MP
        let small = [0.25, 0.25, 0.25, 0.25];
        assert_eq!(detail_rect(small, extent, DETAIL_MAX_PX), sensor_rect(small, extent, DETAIL_MARGIN), "full margin");

        // About 20.7 MP needed: the full margin would pass the cap.
        let big = [0.1, 0.1, 0.68, 0.68];
        assert!(area(sensor_rect(big, extent, DETAIL_MARGIN).unwrap()) > DETAIL_MAX_PX);
        let window = detail_rect(big, extent, DETAIL_MAX_PX).expect("fits with a smaller margin");
        assert!(area(window) <= DETAIL_MAX_PX);
        let panned = sensor_rect([0.105, 0.105, 0.68, 0.68], extent, 0.0).unwrap();
        assert!(reuse_window(window, panned), "a small pan reuses it, not a rebuild per frame");

        // About 23.5 MP needed: no room for even the minimum margin.
        assert_eq!(detail_rect([0.1, 0.1, 0.725, 0.725], extent, DETAIL_MAX_PX), None);
    }

    /// A window the GPU refuses is None — the pane shows the working image —
    /// rather than wgpu's default panic on an uncaptured error.
    #[test]
    fn a_refused_window_is_none_not_a_panic() {
        let Some((device, _queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        assert!(allocate_window(&device, 64, 64).is_some());
        let too_wide = device.limits().max_texture_dimension_2d + 1;
        assert!(allocate_window(&device, too_wide, 4).is_none());
    }

    /// Only a 2×2 Bayer sensor gets the full-resolution pass.
    #[test]
    fn only_a_bayer_mosaic_is_demosaiced_at_full_resolution() {
        for pat in ["RGGB", "BGGR", "GRBG", "GBRG"] {
            assert!(is_bayer_2x2(&rawler::CFA::new(pat)), "{pat}");
        }
        let xtrans = "GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG";
        assert!(!is_bayer_2x2(&rawler::CFA::new(xtrans)), "X-Trans");
        assert!(!is_bayer_2x2(&rawler::CFA::new("RGBE")), "four-colour");
        assert!(!is_bayer_2x2(&rawler::CFA::new("")), "monochrome / no CFA");
    }

    /// #1087: STORYLIGHT_GPU=warp (any case) asks for the software adapter; unset, empty or anything else does not.
    #[test]
    fn storylight_gpu_warp_asks_for_the_software_adapter_and_nothing_else_does() {
        assert!(wants_software_adapter(Some("warp")) && wants_software_adapter(Some("WARP")));
        assert!(!wants_software_adapter(None) && !wants_software_adapter(Some("")) && !wants_software_adapter(Some("0")) && !wants_software_adapter(Some("dx12")));
    }

    /// #426: a raw with a sensor this build cannot demosaic is refused with a message that names why, not
    /// developed into a wrong picture; every Bayer order is still accepted.
    #[test]
    fn a_sensor_that_is_not_plain_bayer_is_refused_with_its_reason() {
        for pat in ["RGGB", "BGGR", "GRBG", "GBRG"] {
            assert!(check_supported_sensor(1, &rawler::CFA::new(pat), "Canon EOS R5").is_ok(), "{pat}");
        }
        let xtrans = "GGRGGBGGBGGRBRGRBGGGBGGRGGRGGBRBGBRG";
        let why = |cpp: usize, pat: &str| check_supported_sensor(cpp, &rawler::CFA::new(pat), "Fujifilm X-T5").unwrap_err().to_string();
        let x = why(1, xtrans);
        // JW 12-17 (#1087): "Storylight can't develop this camera's raw files yet", with the camera named (the layout stays as the reason)
        assert!(x.starts_with("Storylight can't develop this camera's raw files yet") && x.contains("Fujifilm X-T5") && x.contains("X-Trans") && x.contains("6x6"), "{x}");
        assert!(why(1, "RGBE").contains("four-colour"));
        assert!(why(1, "").contains("monochrome"));
        assert!(why(3, "RGGB").contains("3 components"), "a linear-RGB raw is still refused");
    }

    /// The GPU shader must reconstruct blown highlights exactly like the CPU: a
    /// fully-clipped quad (a blown neutral) comes back grey — never the magenta a
    /// per-channel WB would leave — and matches `reconstruct_highlights` to f16.
    #[test]
    fn gpu_reconstructs_a_blown_neutral() {
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        // One output pixel from a 2×2 quad, every site at the white level so the
        // normalized raw is 1.0 on all channels — fully clipped.
        let (full_w, full_h) = (2u32, 2u32);
        let (black, white) = (0.0f32, 1000.0f32);
        let data: Vec<u16> = vec![1000, 1000, 1000, 1000];
        let (wr, wg, wb_) = (1.9f32, 1.0f32, 1.5f32); // non-neutral -> magenta without the fix
        let cfa = rawler::CFA::new("RGGB");
        let (r_off, b_off) = cfa_quad_offsets(&cfa);
        let uniform = DemosaicUniform {
            wb: [wr, wg, wb_, 0.0],
            black_range: [black, 1.0 / (white - black), 0.0, 0.0],
            cfa_dims: [r_off.0 | (r_off.1 << 1), b_off.0 | (b_off.1 << 1), 1, 1],
            cam_to_srgb: color::ColorProfile::passthrough().to_uniform_rows(),
            ..<DemosaicUniform as bytemuck::Zeroable>::zeroed()
        };
        let gpu = run_gpu_demosaic(&device, &queue, &data, full_w, full_h, uniform, &[]);

        let (r, g, b) = (gpu[0], gpu[1], gpu[2]);
        let spread = r.max(g).max(b) - r.min(g).min(b);
        assert!(spread < 0.002, "GPU blown neutral not neutralised: [{r}, {g}, {b}] (spread {spread})");
        // Exact agreement with the CPU reference.
        let cpu = reconstruct_highlights([wr, wg, wb_], [1.0, 1.0, 1.0]);
        for c in 0..3 {
            assert!((gpu[c] - cpu[c]).abs() <= 0.002, "GPU vs CPU ch{c}: {} vs {}", gpu[c], cpu[c]);
        }
    }

    /// End-to-end parity on a real raw file: decode once, demosaic on both
    /// paths, require f16-level agreement. Ignored (it needs a raw this repository does not hold): run it with
    /// `STORYLIGHT_TEST_RAW=<raw> cargo test -p storylight-pipeline --lib -- --ignored gpu_demosaic_matches_cpu_on_real_raw`;
    /// without the raw it FAILS, not passes (#349).
    #[test]
    #[ignore = "needs STORYLIGHT_TEST_RAW: a raw file"]
    fn gpu_demosaic_matches_cpu_on_real_raw() {
        let path = std::env::var("STORYLIGHT_TEST_RAW").expect("set STORYLIGHT_TEST_RAW to a raw file (see this test's doc)");
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };

        let mut raw = rawler::decode_file(Path::new(&path)).expect("decode test raw");
        crop_to_visible_frame(&mut raw); // as decode_raw does: both paths see the picture
        assert_eq!(raw.cpp, 1, "test raw must be a Bayer mosaic");
        let (cpu_rgb, w, h) = demosaic_half(&raw).expect("cpu demosaic");

        let data: &[u16] = match &raw.data {
            rawler::RawImageData::Integer(d) => &d[..],
            rawler::RawImageData::Float(_) => panic!("float raw not expected in this test"),
        };
        // The camera's own measured profile — this test is about GPU/CPU
        // parity on the default path, so no Adobe profile is involved.
        let profile = color::camera_neutral(&raw);
        let (look, _) = pack_look(&profile);
        let uniform = demosaic_uniform(&raw, w, h, &profile);
        let gpu =
            run_gpu_demosaic(&device, &queue, data, raw.width as u32, raw.height as u32, uniform, &look);

        // Value-scaled tolerance: the Rgba16Float target's resolution is relative,
        // and highlight reconstruction lifts clipped channels into the range where
        // one f16 step exceeds a flat 0.002. See gpu_demosaic_parity_live_tests.
        let mut worst = 0.0f32;
        for i in 0..(w * h) as usize {
            for c in 0..3 {
                let cpu_v = cpu_rgb[i * 3 + c];
                let tol = 0.002 + cpu_v.abs() * 0.0015;
                let diff = (gpu[i * 4 + c] - cpu_v).abs();
                worst = worst.max(diff);
                assert!(
                    diff <= tol,
                    "pixel {i} ch{c}: gpu {} vs cpu {cpu_v} (tol {tol})",
                    gpu[i * 4 + c]
                );
            }
        }
        eprintln!("real-raw parity: {w}×{h}, worst channel diff {worst}");
    }

    /// Real-raw GPU/CPU parity over the gitignored `live-tests/` corpus (#127):
    /// a spread of actually-blown Canon frames (R5 CR3, 5D3/40D CR2 — neutral
    /// skies plus a coloured highlight). This enforces the highlight-
    /// reconstruction mirror on *real* clipped data, not just synthetic pixels.
    /// Ignored (the corpus is gitignored, so a fresh clone or a worktree has none): `cargo test -p storylight-pipeline --lib --
    /// --ignored gpu_demosaic_parity_live_tests` runs it, and an empty directory FAILS rather than passes (#349). See
    /// live-tests/README.md.
    #[test]
    #[ignore = "needs raws in crates/pipeline/live-tests (gitignored)"]
    fn gpu_demosaic_parity_live_tests() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("live-tests");
        let exts = ["cr3", "cr2", "crw", "nef", "arw", "raf", "rw2", "orf", "pef"];
        let mut raws: Vec<std::path::PathBuf> = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.extension()
                    .and_then(|x| x.to_str())
                    .map(|x| exts.contains(&x.to_ascii_lowercase().as_str()))
                    .unwrap_or(false)
            })
            .collect();
        raws.sort();
        assert!(!raws.is_empty(), "no raws in {}: this test needs the live-tests corpus (see live-tests/README.md)", dir.display());
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };

        for path in &raws {
            let name = path.file_name().unwrap().to_string_lossy().into_owned();
            let mut raw = rawler::decode_file(path).expect("decode live-test raw");
            crop_to_visible_frame(&mut raw); // as decode_raw does: both paths see the picture
            if raw.cpp != 1 {
                eprintln!("skip (not Bayer): {name}");
                continue;
            }
            let data: &[u16] = match &raw.data {
                rawler::RawImageData::Integer(d) => &d[..],
                rawler::RawImageData::Float(_) => {
                    eprintln!("skip (float): {name}");
                    continue;
                }
            };
            let (cpu_rgb, w, h) = demosaic_half(&raw).expect("cpu demosaic");
            let profile = color::camera_neutral(&raw);
            let (look, _) = pack_look(&profile);
            let uniform = demosaic_uniform(&raw, w, h, &profile);
            let gpu = run_gpu_demosaic(
                &device,
                &queue,
                data,
                raw.width as u32,
                raw.height as u32,
                uniform,
                &look,
            );

            // The GPU target is Rgba16Float, whose resolution is RELATIVE — one
            // f16 step at value 4 is ~0.004. Highlight reconstruction lifts clipped
            // channels to exactly those high values, so parity uses a value-scaled
            // tolerance (a small absolute floor + ~0.15% of the value) rather than a
            // flat 0.002 that only ever fit the low synthetic range.
            let mut worst = 0.0f32;
            for i in 0..(w * h) as usize {
                for c in 0..3 {
                    let cpu_v = cpu_rgb[i * 3 + c];
                    let tol = 0.002 + cpu_v.abs() * 0.0015;
                    let diff = (gpu[i * 4 + c] - cpu_v).abs();
                    worst = worst.max(diff);
                    assert!(
                        diff <= tol,
                        "{name}: pixel {i} ch{c}: gpu {} vs cpu {cpu_v} (tol {tol})",
                        gpu[i * 4 + c]
                    );
                }
            }
            eprintln!("live parity OK: {name:<16} {w}×{h}  worst {worst:.5}");
        }
    }

    /// The same parity check, but through every Adobe profile installed for the test raw's camera: matrix, hue/sat
    /// map, tone curve and look table, all reimplemented in WGSL.
    ///
    /// This is the one that matters. The shader duplicates several hundred
    /// lines of colour maths (HSV round trip, trilinear over a 3D grid, a
    /// binary search along the tone curve), and every one of those is a place
    /// the two paths can quietly disagree. A mismatch here means slcli and the
    /// viewport render the same photo differently. Adobe Standard has no tone curve, so the Camera Matching
    /// profiles are the ones that cover `curve_at` (#363): the test fails if none of the profiles checked has one.
    ///
    /// Ignored (it needs a raw and the installed Adobe profiles): run it with `STORYLIGHT_TEST_RAW=<raw> cargo test -p
    /// storylight-pipeline --lib -- --ignored gpu_matches_cpu_through_every_adobe_profile`; without the raw it FAILS, not
    /// passes (#349).
    #[test]
    #[ignore = "needs STORYLIGHT_TEST_RAW: a raw file, and its Adobe profiles installed"]
    fn gpu_matches_cpu_through_every_adobe_profile() {
        let path = std::env::var("STORYLIGHT_TEST_RAW").expect("set STORYLIGHT_TEST_RAW to a raw file (see this test's doc)");
        let Some((device, queue)) = gpu_device() else {
            crate::tests::no_gpu("DX12 adapter");
            return;
        };
        let mut raw = rawler::decode_file(Path::new(&path)).expect("decode test raw");
        crop_to_visible_frame(&mut raw); // as decode_raw does: both paths see the picture
        let model = format!("{} {}", raw.clean_make, raw.clean_model);
        let profiles = dcp::for_camera(&model);
        assert!(!profiles.is_empty(), "no Adobe profile is installed for {model}: this test needs them");
        // In name order, so a failure names the same profile every run.
        let mut names: Vec<&String> = profiles.keys().collect();
        names.sort();
        let mut with_curve = 0;
        for name in names {
            let d = dcp::read(&profiles[name]).expect("parse profile");
            let Some(profile) = color::ColorProfile::from_dcp(&d, 0) else {
                eprintln!("skipping {name}: profile has no forward matrix");
                continue;
            };
            with_curve += d.tone_curve.is_some() as usize;
            let (cpu_rgb, w, h) = demosaic_half_with(&raw, &profile).expect("cpu demosaic");
            let data: &[u16] = match &raw.data {
                rawler::RawImageData::Integer(d) => &d[..],
                rawler::RawImageData::Float(_) => panic!("float raw not expected in this test"),
            };
            let (look, _) = pack_look(&profile);
            let uniform = demosaic_uniform(&raw, w, h, &profile);
            let gpu = run_gpu_demosaic(&device, &queue, data, raw.width as u32, raw.height as u32, uniform, &look);

            let mut worst = 0.0f32;
            for i in 0..(w * h) as usize {
                for c in 0..3 {
                    let diff = (gpu[i * 4 + c] - cpu_rgb[i * 3 + c]).abs();
                    worst = worst.max(diff);
                    assert!(
                        diff <= 0.004,
                        "pixel {i} ch{c}: gpu {} vs cpu {} (profile {})",
                        gpu[i * 4 + c],
                        cpu_rgb[i * 3 + c],
                        profile.name
                    );
                }
            }
            eprintln!("adobe-profile parity ({}, tone curve: {}): worst channel diff {worst}", profile.name, d.tone_curve.is_some());
        }
        assert!(with_curve > 0, "none of the {} profiles for {model} has a tone curve, so the shader's curve lookup was not checked", profiles.len());
    }

    /// A thread is lowered to below normal and put back to normal: what the wanted
    /// list's workers rely on to run the photo the user waits for at normal
    /// priority after an entry they did not. On a thread of its own, so the test
    /// thread's priority is not touched.
    #[cfg(windows)]
    #[test]
    fn a_thread_is_lowered_to_below_normal_and_restored_to_normal() {
        use windows::Win32::System::Threading::{
            GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL,
        };
        let seen = std::thread::spawn(|| {
            // SAFETY: GetCurrentThread is a pseudo-handle to the calling thread.
            let now = || unsafe { GetThreadPriority(GetCurrentThread()) };
            let start = now();
            lower_current_thread_priority();
            let lowered = now();
            restore_current_thread_priority();
            (start, lowered, now())
        })
        .join()
        .unwrap();
        assert_eq!(
            seen,
            (THREAD_PRIORITY_NORMAL.0, THREAD_PRIORITY_BELOW_NORMAL.0, THREAD_PRIORITY_NORMAL.0),
            "(at the start, lowered, restored)"
        );
    }
}

#[cfg(test)]
mod visible_frame_tests {
    use super::*;
    use rawler::imgop::{Dim2, Point, Rect};

    /// #219. A plane with a 2-pixel optical-black border of zeros and a gradient
    /// inside: the crop is exactly the gradient.
    #[test]
    fn cropping_a_plane_keeps_exactly_the_rectangle() {
        let (fw, fh) = (12usize, 8usize);
        let mut plane = vec![0u16; fw * fh];
        for y in 2..fh - 2 {
            for x in 2..fw - 2 {
                plane[y * fw + x] = (100 + y * 20 + x) as u16;
            }
        }
        let c = crop_plane(&plane, fw, [2, 2, 8, 4]);
        assert_eq!(c.len(), 8 * 4);
        for y in 0..4 {
            for x in 0..8 {
                assert_eq!(c[y * 8 + x], plane[(y + 2) * fw + x + 2], "pixel ({x},{y})");
            }
        }
        assert!(c.iter().all(|v| *v != 0), "no optical-black pixel is left in the crop");
    }

    /// The crop's rectangle: the camera's default crop, else the active area, else
    /// the whole plane; clamped to the plane and made an even size (the half-size
    /// demosaic works on 2x2 quads). An odd ORIGIN is kept: the pattern is shifted
    /// instead (see the test below).
    #[test]
    fn the_visible_rectangle_is_the_crop_then_the_active_area_then_the_plane() {
        let r = |x: usize, y: usize, w: usize, h: usize| Rect::new(Point::new(x, y), Dim2::new(w, h));
        let (crop, active) = (r(8, 4, 80, 50), r(6, 2, 90, 56));
        assert_eq!(visible_rect_of(Some(crop), Some(active), 100, 60), [8, 4, 80, 50], "the camera's crop wins");
        assert_eq!(visible_rect_of(None, Some(active), 100, 60), [6, 2, 90, 56], "else the active area");
        assert_eq!(visible_rect_of(None, None, 100, 60), [0, 0, 100, 60], "else the whole plane");
        assert_eq!(visible_rect_of(Some(r(5, 3, 81, 51)), None, 100, 60), [5, 3, 80, 50], "an odd origin is kept; the size is made even");
        let big = visible_rect_of(Some(r(90, 50, 40, 40)), None, 100, 60);
        assert!(big[0] + big[2] <= 100 && big[1] + big[3] <= 60 && big[2] % 2 == 0 && big[3] % 2 == 0, "clamped into the plane: {big:?}");
        assert_eq!(visible_rect_of(Some(r(10, 10, 0, 0)), None, 100, 60), [0, 0, 100, 60], "a degenerate rectangle is the whole plane");
        assert_eq!(visible_rect_of(None, None, 101, 61), [0, 0, 100, 60], "an odd plane loses its last column and row");
    }

    /// The R5 frame, by hand (the raw lives on JW's drive; set STORYLIGHT_TEST_RAW to
    /// a CR3, the R5 frame `_T1A8048.CR3`): the working image is the
    /// frame Lightroom reports for it, 8192x5464, not the 8352x5586 sensor plane.
    #[test]
    #[ignore]
    fn a_real_r5_frame_decodes_to_the_frame_lightroom_shows() {
        let Ok(path) = std::env::var("STORYLIGHT_TEST_RAW") else {
            eprintln!("set STORYLIGHT_TEST_RAW to the R5 raw; nothing to run");
            return;
        };
        let raw = rawler::decode_file(Path::new(&path)).expect("decode the raw");
        eprintln!("sensor plane {}x{}, crop_area {:?}, active_area {:?}", raw.width, raw.height, raw.crop_area, raw.active_area);
        let d = Viewport::decode_raw(Path::new(&path), None, &CancelFlag::default(), true).expect("decode_raw");
        eprintln!("working frame {}x{} (half-size {}x{})", d.full_w, d.full_h, d.w, d.h);
        assert_eq!((d.full_w, d.full_h), (8192, 5464), "the frame Lightroom reports for an R5");
        assert!((d.full_w as usize) < raw.width && (d.full_h as usize) < raw.height, "the optical-black border is gone");
    }

    /// An odd origin keeps the frame exactly the camera's (what Lightroom crops
    /// to): the 2x2 pattern is SHIFTED to the origin instead. Each half-size quad of
    /// the cropped plane, read with the shifted pattern, equals the quad over the
    /// same four sensor pixels read from the full plane with its own pattern, for
    /// every phase a Bayer sensor can have.
    #[test]
    fn a_pattern_shifted_to_an_odd_origin_demosaics_to_the_same_colours_as_the_uncropped_plane() {
        for pattern in ["RGGB", "GRBG", "GBRG", "BGGR"] {
            let cfa = rawler::CFA::new(pattern);
            let (fw, fh) = (24usize, 16usize);
            // Every pixel a different value, so a mixed-up pixel shows.
            let plane: Vec<u16> = (0..fw * fh).map(|i| 1000 + i as u16).collect();
            for (ox, oy) in [(0usize, 0usize), (1, 0), (0, 1), (1, 1), (3, 5), (6, 2)] {
                let rect = [ox, oy, 12, 8];
                let cropped = crop_plane(&plane, fw, rect);
                let shifted = cfa.shift(ox, oy);
                let (r_off, b_off) = cfa_quad_offsets(&shifted);
                let (r_off, b_off) = ((r_off.0 as usize, r_off.1 as usize), (b_off.0 as usize, b_off.1 as usize));
                for qy in 0..rect[3] / 2 {
                    for qx in 0..rect[2] / 2 {
                        let got = quad_rgb(&cropped, rect[2], qx * 2, qy * 2, r_off, b_off);
                        // The same four sensor pixels, classified by the FULL plane's own pattern.
                        let (sx, sy) = (ox + qx * 2, oy + qy * 2);
                        let mut r = 0.0f32;
                        let mut b = 0.0f32;
                        let mut g = 0.0f32;
                        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                            let v = plane[(sy + dy) * fw + sx + dx] as f32;
                            match cfa.color_at(sy + dy, sx + dx) {
                                0 => r = v,
                                2 => b = v,
                                _ => g += v * 0.5,
                            }
                        }
                        assert_eq!(got, [r, g, b], "{pattern} origin ({ox},{oy}) quad ({qx},{qy})");
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod geometry_tests {
    use super::*;

    fn params(straighten: f32, crop: [f32; 4]) -> PipelineParams {
        PipelineParams {
            crop_x: crop[0],
            crop_y: crop[1],
            crop_w: crop[2],
            crop_h: crop[3],
            straighten,
            ..Default::default()
        }
    }

    /// With no straighten the crop is passed through untouched — the shrink
    /// must not quietly nibble a frame nobody rotated.
    #[test]
    fn an_unrotated_crop_is_left_alone() {
        let c = params(0.0, [0.1, 0.2, 0.5, 0.6]).effective_crop(1.5);
        assert!((c.x - 0.1).abs() < 1e-5, "{c:?}");
        assert!((c.y - 0.2).abs() < 1e-5, "{c:?}");
        assert!((c.w - 0.5).abs() < 1e-5, "{c:?}");
        assert!((c.h - 0.6).abs() < 1e-5, "{c:?}");
    }

    /// Straightening a full-frame crop has to shrink it, or the corners sample
    /// outside the picture and the user sees background wedges.
    #[test]
    fn straightening_shrinks_a_full_frame_crop() {
        let c = params(10.0, [0.0, 0.0, 1.0, 1.0]).effective_crop(1.5);
        assert!(c.w < 1.0 && c.h < 1.0, "expected a shrink, got {c:?}");
        // Still centred, and still the same shape.
        assert!(((c.x + c.w / 2.0) - 0.5).abs() < 1e-4, "{c:?}");
        assert!(((c.y + c.h / 2.0) - 0.5).abs() < 1e-4, "{c:?}");
        assert!((c.w / c.h - 1.0).abs() < 1e-4, "aspect drifted: {c:?}");
    }

    /// The rotated rect must stay inside the image for every angle and aspect —
    /// this is the property the shader relies on to skip a bounds check.
    #[test]
    fn the_rotated_crop_always_fits_inside_the_image() {
        for &aspect in &[0.5_f32, 1.0, 1.5, 2.0] {
            for &angle in &[-45.0_f32, -17.0, -1.0, 0.0, 1.0, 17.0, 45.0] {
                for &rect in &[[0.0, 0.0, 1.0, 1.0], [0.0, 0.0, 0.4, 0.3], [0.7, 0.6, 0.3, 0.4]] {
                    let c = params(angle, rect).effective_crop(aspect);
                    let th = angle.to_radians().abs();
                    let (s, co) = (th.sin(), th.cos());
                    // Half-extents of the rotated rect's bounding box, in the
                    // square space the rotation happens in.
                    let (pw, ph) = (c.w * aspect, c.h);
                    let (hw, hh) = ((pw * co + ph * s) * 0.5, (pw * s + ph * co) * 0.5);
                    let (cx, cy) = ((c.x + c.w / 2.0) * aspect, c.y + c.h / 2.0);
                    let eps = 1e-4;
                    assert!(
                        cx - hw >= -eps && cx + hw <= aspect + eps && cy - hh >= -eps && cy + hh <= 1.0 + eps,
                        "escaped: aspect {aspect} angle {angle} rect {rect:?} -> {c:?}"
                    );
                }
            }
        }
    }

    /// #1164: a turned edit shows the picture turned, whatever crop, straighten and flips it has, for every EXIF orientation: each point of
    /// the new frame reads the same pixel as the point it came from in the old one.
    #[test]
    fn a_turned_edit_shows_the_picture_turned_the_way_it_looks() {
        let geometry = |t: Turn, straighten: f32, exif: u32| {
            let [l, top, r, b] = t.crop;
            let p = PipelineParams { crop_x: l, crop_y: top, crop_w: 1.0 - l - r, crop_h: 1.0 - top - b, straighten, rotate_quarters: t.quarters, flip_h: t.flip_h, flip_v: t.flip_v, ..PipelineParams::default() };
            let o = compose_quarter_turns(exif, t.quarters);
            let aspect = if o >= 5 { 2.0 / 3.0 } else { 3.0 / 2.0 };
            FrameGeometry::new(&p, aspect, o, None)
        };
        let points = [[0.1, 0.2], [0.8, 0.3], [0.5, 0.5], [0.25, 0.9]];
        for exif in 1..=8u32 {
            for crop in [[0.0; 4], [0.1, 0.2, 0.3, 0.05]] {
                for straighten in [0.0, 7.0] {
                    for (flip_h, flip_v) in [(false, false), (true, false), (false, true), (true, true)] {
                        for dir in [1, -1] {
                            let was = Turn { crop, quarters: 0, flip_h, flip_v };
                            let (old, new) = (geometry(was, straighten, exif), geometry(was.turned(dir), straighten, exif));
                            for [x, y] in points {
                                let moved = if dir > 0 { [1.0 - y, x] } else { [y, 1.0 - x] };
                                let (a, b) = (old.to_image([x, y]), new.to_image(moved));
                                assert!((a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4, "exif {exif} crop {crop:?} straighten {straighten} flips {flip_h}/{flip_v} dir {dir}: {a:?} != {b:?}");
                            }
                        }
                    }
                }
            }
        }
    }

    /// #1164: four turns give back the edit exactly, and left then right changes nothing.
    #[test]
    fn four_turns_give_back_the_exact_edit() {
        for (flip_h, flip_v) in [(false, false), (true, false), (false, true)] {
            let was = Turn { crop: [0.1, 0.2, 0.3, 0.05], quarters: 3, flip_h, flip_v };
            assert_eq!(was.turned(1).turned(1).turned(1).turned(1), was);
            assert_eq!(was.turned(-1).turned(-1).turned(-1).turned(-1), was);
            assert_eq!(was.turned(1).turned(-1), was);
        }
    }

    /// Four quarter-turns is the identity, for every EXIF orientation — the
    /// property that makes composing them safe rather than a lookup that drifts.
    #[test]
    fn four_quarter_turns_return_the_original_orientation() {
        for o in 1..=8u32 {
            assert_eq!(compose_quarter_turns(o, 4), o, "orientation {o}");
            assert_eq!(compose_quarter_turns(o, 0), o, "orientation {o}");
            assert_eq!(compose_quarter_turns(compose_quarter_turns(o, 1), 3), o, "orientation {o}");
            // Negative turns are the inverse of positive ones.
            assert_eq!(compose_quarter_turns(o, -1), compose_quarter_turns(o, 3), "orientation {o}");
        }
    }

    /// The known EXIF rotation cycles: 1→6→3→8 for the plain rotations, and
    /// 2→7→4→5 for the mirrored ones.
    #[test]
    fn quarter_turns_follow_the_exif_cycles() {
        assert_eq!(compose_quarter_turns(1, 1), 6);
        assert_eq!(compose_quarter_turns(6, 1), 3);
        assert_eq!(compose_quarter_turns(3, 1), 8);
        assert_eq!(compose_quarter_turns(8, 1), 1);
        assert_eq!(compose_quarter_turns(2, 1), 7);
        assert_eq!(compose_quarter_turns(7, 1), 4);
        assert_eq!(compose_quarter_turns(4, 1), 5);
        assert_eq!(compose_quarter_turns(5, 1), 2);
    }
}

#[cfg(test)]
mod float_raw_tests {
    use super::*;
    use rawler::RawImageData;

    /// A 4x4 RGGB raw with the given plane and white level, black 0.
    fn raw_of(data: RawImageData, white: u32) -> rawler::RawImage {
        use rawler::decoders::Camera;
        use rawler::pixarray::PixU16;
        use rawler::rawimage::{RawPhotometricInterpretation, WhiteLevel};
        let mut raw = rawler::RawImage::new(
            Camera::default(),
            PixU16::new_with(vec![0; 16], 4, 4),
            1,
            [2.0, 1.0, 1.5, f32::NAN],
            RawPhotometricInterpretation::BlackIsZero,
            None,
            Some(WhiteLevel::new(vec![white])),
            false,
        );
        raw.camera.cfa = rawler::CFA::new("RGGB");
        raw.data = data;
        raw
    }

    fn passthrough() -> color::ColorProfile {
        color::ColorProfile { name: "test".into(), cam_to_srgb: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], look: None }
    }

    /// The CPU path reads a float raw as what it is (HDR WP3): the same picture as
    /// the integer plane it was made from, not the plane truncated to whole numbers.
    #[test]
    fn a_float_raw_demosaics_like_the_integer_raw_it_was_made_from() {
        let ints: Vec<u16> = (0..16).map(|i| 200 + 40 * i as u16).collect();
        let floats: Vec<f32> = ints.iter().map(|v| *v as f32 / 1000.0).collect();
        let (a, ..) = demosaic_half_with(&raw_of(RawImageData::Integer(ints), 1000), &passthrough()).unwrap();
        let (b, w, h) = demosaic_half_with(&raw_of(RawImageData::Float(floats), 1), &passthrough()).unwrap();
        assert_eq!((w, h), (2, 2));
        for (x, y) in a.iter().zip(&b) {
            assert!((x - y).abs() < 1e-5, "{a:?} vs {b:?}");
        }
    }

    /// Values above the white point are the recovered headroom of a merge: they
    /// stay as they are, and are not treated as clipped sensor values.
    #[test]
    fn a_float_raw_keeps_the_values_above_one() {
        let (out, ..) = demosaic_half_with(&raw_of(RawImageData::Float(vec![3.0; 16]), 1), &passthrough()).unwrap();
        // White balance (2.0, 1.0, 1.5) on a flat 3.0: green stays 3.0.
        assert!((out[1] - 3.0).abs() < 1e-5, "green {out:?}");
        assert!((out[0] - 6.0).abs() < 1e-5, "red {out:?}");
    }
}

#[cfg(test)]
mod profile_request_tests {
    use super::*;

    /// #346: no name, and Adobe Standard by name, ask for the same decode (the default); the camera's matrix by name
    /// and any other DCP by name are their own.
    #[test]
    fn adobe_standard_by_name_is_the_default_request() {
        assert_eq!(profile_request(None), (false, None));
        assert_eq!(profile_request(Some(color::DEFAULT_PROFILE)), (false, None), "by name or not, the default");
        assert_eq!(profile_request(Some(color::CAMERA_NEUTRAL)), (true, None));
        assert_eq!(profile_request(Some("Camera Standard")), (false, Some("Camera Standard")), "another DCP waits for the index");
    }
}

#[cfg(test)]
mod orientation_agreement_tests {
    use super::*;

    /// XC-14: the eight EXIF orientations are applied in two places, ingest's `orient` (thumbnails, previews, crops, subject detection)
    /// and the display's coordinate swizzle that `FrameGeometry` mirrors. They must put the same stored pixel at the same place for every
    /// tag. A stored picture of distinct pixels is turned by `orient`; for each upright pixel the geometry names the stored pixel it
    /// samples, and that pixel must be the one `orient` put there.
    #[test]
    fn the_display_and_ingests_orient_agree_on_every_pixel_for_all_eight_tags() {
        let (w, h) = (6u32, 4u32);
        let stored = image::RgbImage::from_fn(w, h, |x, y| image::Rgb([x as u8 * 30, y as u8 * 40, 7]));
        for o in 1u32..=8 {
            let upright = storylight_ingest::orient(stored.clone(), o);
            let (uw, uh) = upright.dimensions();
            assert_eq!((uw, uh) == (h, w), o >= 5, "tag {o}: the sides swap exactly for the transposing tags");
            let aspect = uw as f32 / uh as f32;
            let g = FrameGeometry::new(&PipelineParams::default(), aspect, o, None);
            for v in 0..uh {
                for u in 0..uw {
                    let t = [(u as f32 + 0.5) / uw as f32, (v as f32 + 0.5) / uh as f32];
                    let [sx, sy] = g.to_image(t);
                    let (px, py) = (((sx * w as f32).floor() as u32).min(w - 1), ((sy * h as f32).floor() as u32).min(h - 1));
                    assert_eq!(stored.get_pixel(px, py), upright.get_pixel(u, v), "tag {o}: upright ({u},{v}) samples stored ({px},{py})");
                }
            }
        }
    }
}

#[cfg(test)]
mod fills_tests {
    use super::*;
    use crate::fills::FillPatch;

    /// A `w` x `h` grey picture (sRGB byte `grey`) of EXIF `orientation`, loaded into an offscreen viewport with no grain in its noise table.
    fn grey_viewport(w: u32, h: u32, orientation: u32, grey: u8) -> Option<Viewport> {
        let mut vp = Viewport::new_offscreen(256, 256, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        let px: Vec<u8> = (0..w * h).flat_map(|_| [grey, grey, grey, 255]).collect();
        let d = DecodedImage { samples: Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation, decode_ms: 0.0 };
        vp.load_decoded_image(&d).expect("load");
        vp.image.as_mut().expect("loaded").noise = noise::NoiseTable { spread: [0.0; noise::BANDS] };
        Some(vp)
    }

    fn develop(vp: &mut Viewport, w: u32, h: u32) -> ExportImage {
        vp.export_rgb8(w.max(h), EXPORT_TILE_MARGIN, &mut |_, _| true).expect("export")
    }

    fn white_patch(rect: [f32; 4], seed: u64) -> FillPatch {
        FillPatch { rect, w: 8, h: 8, rgb: vec![0.8; 8 * 8 * 3], alpha: vec![1.0; 64], seed }
    }

    fn px(img: &ExportImage, x: u32, y: u32) -> [u8; 3] {
        let i = ((y * img.w + x) * 3) as usize;
        [img.rgb[i], img.rgb[i + 1], img.rgb[i + 2]]
    }

    /// #913 3b-1: a fill is written into the working image: the box it covers is the fill, nothing outside it changes, and an empty
    /// list puts every pixel back exactly. The same list again (same key) does nothing; a later patch draws over an earlier one.
    #[test]
    fn a_fill_is_written_where_its_box_is_and_taken_back_exactly() {
        let Some(mut vp) = grey_viewport(64, 64, 1, 60) else { return crate::tests::no_gpu("GPU adapter") };
        let before = develop(&mut vp, 64, 64);
        assert_eq!(vp.set_fills(1, vec![white_patch([0.25, 0.25, 0.5, 0.5], 1)]), 1);
        let with = develop(&mut vp, 64, 64);
        assert_ne!(px(&with, 24, 24), px(&before, 24, 24), "inside the box the fill is there");
        assert!(px(&with, 24, 24)[0] > px(&before, 24, 24)[0] + 40, "lighter: {:?} vs {:?}", px(&with, 24, 24), px(&before, 24, 24));
        for (x, y) in [(5, 5), (60, 60), (10, 40), (40, 10), (50, 24)] {
            assert_eq!(px(&with, x, y), px(&before, x, y), "outside the box ({x},{y}) is as it was");
        }
        assert_eq!(vp.set_fills(1, vec![white_patch([0.0, 0.0, 0.1, 0.1], 9)]), 1, "the same key: nothing is redone");
        assert_eq!(develop(&mut vp, 64, 64).rgb, with.rgb, "and the picture is the same");
        // two overlapping patches: the later one is on top, and both come off
        let dark = FillPatch { rgb: vec![0.001; 8 * 8 * 3], ..white_patch([0.3, 0.3, 0.45, 0.45], 2) };
        assert_eq!(vp.set_fills(2, vec![white_patch([0.25, 0.25, 0.5, 0.5], 1), dark]), 2);
        let two = develop(&mut vp, 64, 64);
        assert!(px(&two, 24, 24)[0] < px(&before, 24, 24)[0], "the later, dark patch is over the white one: {:?}", px(&two, 24, 24));
        assert_eq!(vp.set_fills(3, Vec::new()), 0);
        assert_eq!(develop(&mut vp, 64, 64).rgb, before.rgb, "an empty list puts every pixel back exactly");
    }

    /// A source whose working image is `w` x `h` texels all of one linear grey, as f16 bits, and no window.
    struct FlatBase(u32, u32, u16);
    impl crate::deep::DeepSource for FlatBase {
        fn window(&self, _: [u32; 4]) -> Option<std::sync::Arc<Vec<u16>>> {
            None
        }
        fn base(&self) -> Option<(u32, u32, std::sync::Arc<Vec<u16>>)> {
            let n = (self.0 * self.1) as usize;
            Some((self.0, self.1, std::sync::Arc::new((0..n).flat_map(|_| [self.2, self.2, self.2, 0x3c00]).collect())))
        }
    }

    fn settle(vp: &mut Viewport) {
        for _ in 0..50 {
            vp.step_deep();
            if vp.deep_settled() {
                return;
            }
        }
        panic!("the deep upload did not finish");
    }

    /// #933 S2b: the working image is replaced by the source's (mip pyramid included), and what is made from it (the export here) follows.
    #[test]
    fn the_working_image_is_replaced_by_the_deep_one() {
        let Some(mut vp) = grey_viewport(64, 64, 1, 60) else { return crate::tests::no_gpu("GPU adapter") };
        let before = develop(&mut vp, 64, 64);
        // linear 0.5 as f16 is 0x3800: sRGB code 188
        vp.set_deep_source(Some(std::sync::Arc::new(FlatBase(64, 64, 0x3800))));
        assert!(!vp.deep_settled());
        settle(&mut vp);
        let after = develop(&mut vp, 64, 64);
        assert!(px(&before, 10, 10)[0] < 70, "it was grey 60: {:?}", px(&before, 10, 10));
        let g = px(&after, 10, 10)[0];
        assert!((g as i32 - 188).abs() <= 2, "now linear 0.5, sRGB 188: {g}");
        // a source of another size is ignored
        vp.set_deep_source(Some(std::sync::Arc::new(FlatBase(32, 32, 0x3c00))));
        settle(&mut vp);
        assert_eq!(develop(&mut vp, 64, 64).rgb, after.rgb, "a wrong-sized working image changes nothing");
    }

    /// #933 S2b, the Code Reviewer's condition: a fill is applied, the deep image swapped in, and the fill taken back gives the DENOISED pixels,
    /// not the ones from before; the fill itself is still on the picture meanwhile.
    #[test]
    fn a_fill_taken_back_after_the_deep_swap_gives_the_denoised_pixels() {
        let Some(mut vp) = grey_viewport(64, 64, 1, 60) else { return crate::tests::no_gpu("GPU adapter") };
        assert_eq!(vp.set_fills(1, vec![white_patch([0.25, 0.25, 0.5, 0.5], 1)]), 1);
        vp.set_deep_source(Some(std::sync::Arc::new(FlatBase(64, 64, 0x3800))));
        settle(&mut vp);
        let with = develop(&mut vp, 64, 64);
        assert!(px(&with, 24, 24)[0] > 215, "the fill is still on the picture: {:?}", px(&with, 24, 24));
        assert!((px(&with, 5, 5)[0] as i32 - 188).abs() <= 2, "outside it, the deep picture: {:?}", px(&with, 5, 5));
        assert_eq!(vp.set_fills(2, Vec::new()), 0);
        let back = develop(&mut vp, 64, 64);
        for (x, y) in [(24, 24), (5, 5), (40, 40)] {
            assert!((px(&back, x, y)[0] as i32 - 188).abs() <= 2, "({x},{y}) taken back is the denoised grey, not 60: {:?}", px(&back, x, y));
        }
    }

    /// The spread of a flat white patch's 8-bit values over the box it covers (the grain makes it vary; no grain leaves it flat). The box is inside the patch: a rect is [x0, y0, x1, y1] in fractions, so [0.25, 0.25, 0.5, 0.5] on 64 px is 16..32.
    fn patch_spread(img: &ExportImage, x0: u32, y0: u32, n: u32) -> f32 {
        let v: Vec<f32> = (y0..y0 + n).flat_map(|y| (x0..x0 + n).map(move |x| (x, y))).map(|(x, y)| px(img, x, y)[0] as f32).collect();
        let m = v.iter().sum::<f32>() / v.len() as f32;
        (v.iter().map(|a| (a - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
    }

    /// #933 with #913 (the Tech Lead's 3559 (c)): when the denoised base is in use, a fill gets no grain from the photo's noise table (the
    /// base has none left to match), and without it the fill still has its grain. A fill drawn before the swap is drawn again without it.
    #[test]
    fn a_fill_on_the_denoised_base_has_no_grain_and_on_the_original_it_has() {
        let Some(mut vp) = grey_viewport(64, 64, 1, 60) else { return crate::tests::no_gpu("GPU adapter") };
        vp.image.as_mut().expect("loaded").noise = noise::NoiseTable { spread: [0.05; noise::BANDS] };
        // a bright fill (linear 0.8) so the grain shows in 8-bit codes
        assert_eq!(vp.set_fills(1, vec![white_patch([0.25, 0.25, 0.5, 0.5], 1)]), 1);
        let on_original = patch_spread(&develop(&mut vp, 64, 64), 18, 18, 12);
        assert!(on_original > 1.0, "on the original the fill has the photo's grain: spread {on_original}");
        vp.set_deep_source(Some(std::sync::Arc::new(FlatBase(64, 64, 0x3800))));
        settle(&mut vp);
        let after = develop(&mut vp, 64, 64);
        let on_denoised = patch_spread(&after, 18, 18, 12);
        assert!(on_denoised < 0.5, "on the denoised base the same fill is drawn again with no grain: spread {on_denoised}");
        // a list set AFTER the swap gets none either
        assert_eq!(vp.set_fills(2, vec![white_patch([0.25, 0.25, 0.5, 0.5], 3)]), 1);
        let later = patch_spread(&develop(&mut vp, 64, 64), 18, 18, 12);
        assert!(later < 0.5, "a fill made after the swap: spread {later}");
        // taking the denoised base away (a reload is the one way back) puts the grain back for the next list
        vp.set_deep_source(None);
        vp.load_decoded_image(&DecodedImage { samples: Samples::Rgba8((0..64 * 64).flat_map(|_| [60u8, 60, 60, 255]).collect()), w: 64, h: 64, full_w: 64, full_h: 64, orientation: 1, decode_ms: 0.0 }).expect("load");
        vp.image.as_mut().expect("loaded").noise = noise::NoiseTable { spread: [0.05; noise::BANDS] };
        assert_eq!(vp.set_fills(3, vec![white_patch([0.25, 0.25, 0.5, 0.5], 1)]), 1);
        assert!(patch_spread(&develop(&mut vp, 64, 64), 18, 18, 12) > 1.0, "back on the original: the grain again");
    }

    /// The fill is before tone: an Exposure change after it lights the fill as it lights the picture.
    #[test]
    fn the_fill_takes_the_tone_the_picture_takes() {
        let Some(mut vp) = grey_viewport(64, 64, 1, 60) else { return crate::tests::no_gpu("GPU adapter") };
        vp.set_fills(1, vec![white_patch([0.25, 0.25, 0.5, 0.5], 1)]);
        let flat = develop(&mut vp, 64, 64);
        vp.params.exposure_ev = -1.0;
        let dim = develop(&mut vp, 64, 64);
        assert!(px(&dim, 24, 24)[0] < px(&flat, 24, 24)[0] && px(&dim, 5, 5)[0] < px(&flat, 5, 5)[0], "both the fill and the picture follow Exposure");
        assert!(px(&dim, 24, 24)[0] > px(&dim, 5, 5)[0] + 20, "and the fill is still the lighter of the two after the change: {:?} vs {:?}", px(&dim, 24, 24), px(&dim, 5, 5));
    }

    /// The patch is in the UPRIGHT picture: on a picture stored turned (orientation 6) the fill still shows where it was placed.
    #[test]
    fn a_fill_lands_where_it_was_placed_on_a_turned_picture() {
        for o in [6u32, 8, 3] {
            let (w, h) = (64u32, 32u32);
            let Some(mut vp) = grey_viewport(w, h, o, 60) else { return crate::tests::no_gpu("GPU adapter") };
            let (uw, uh) = if o >= 5 { (h, w) } else { (w, h) }; // the developed picture's size
            let before = develop(&mut vp, uw, uh);
            assert_eq!((before.w, before.h), (uw, uh), "orientation {o}");
            // upright top-right corner area
            vp.set_fills(1, vec![white_patch([0.7, 0.05, 0.95, 0.3], 1)]);
            let with = develop(&mut vp, uw, uh);
            let (x, y) = ((uw as f32 * 0.82) as u32, (uh as f32 * 0.17) as u32);
            assert!(px(&with, x, y)[0] > px(&before, x, y)[0] + 40, "orientation {o}: lit at the upright top right ({x},{y})");
            for (x, y) in [(uw / 10, uh / 10), (uw / 10, uh * 9 / 10), (uw * 9 / 10, uh * 9 / 10), (uw / 2, uh / 2)] {
                assert_eq!(px(&with, x, y), px(&before, x, y), "orientation {o}: ({x},{y}) is untouched");
            }
        }
    }

    /// The noise table the grain is matched to is there once a photo is loaded, and its frame is what the fills are made against.
    #[test]
    fn the_viewport_hands_out_the_photos_noise_table_and_frame() {
        let Some(vp) = grey_viewport(64, 32, 6, 60) else { return crate::tests::no_gpu("GPU adapter") };
        assert!(vp.noise_table().is_some());
        assert_eq!(vp.working_frame(), Some((64, 32, 6, 1.0)));
    }

    /// #913 3b-2: the crop the model is shown is the picture as developed, before the fills: with two overlapping fills on it, a crop
    /// over both is the original grey everywhere, and one beside them is too; nothing is read on the calling thread's GPU wait.
    #[test]
    fn a_crop_for_the_model_never_shows_a_fill() {
        let Some(mut vp) = grey_viewport(64, 64, 1, 60) else { return crate::tests::no_gpu("GPU adapter") };
        let crop = |vp: &Viewport, rect: [u32; 4]| -> (u32, u32, Vec<f32>) {
            let (tx, rx) = std::sync::mpsc::channel();
            let caller = std::thread::current().id();
            vp.crop_unedited(rect, move |r| {
                let _ = tx.send((std::thread::current().id(), r));
            })
            .expect("a crop inside the picture");
            let (on, r) = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("answered");
            assert_ne!(on, caller, "the answer is made on the crop worker, the caller never waits on the map");
            r.expect("read")
        };
        let (w, h, plain) = crop(&vp, [0, 0, 64, 64]);
        assert_eq!((w, h, plain.len()), (64, 64, 64 * 64 * 3));
        let grey = plain[0];
        assert!(grey > 0.03 && grey < 0.07, "sRGB 60 is about 0.045 in linear light: {grey}");
        let dark = FillPatch { rgb: vec![0.001; 8 * 8 * 3], ..white_patch([0.3, 0.3, 0.45, 0.45], 2) };
        vp.set_fills(7, vec![white_patch([0.25, 0.25, 0.5, 0.5], 1), dark]);
        for rect in [[0, 0, 64, 64], [14, 14, 30, 30], [40, 2, 10, 10], [20, 20, 5, 5]] {
            let (w, h, got) = crop(&vp, rect);
            assert_eq!((w, h), (rect[2], rect[3]));
            let worst = got.iter().map(|v| (v - grey).abs()).fold(0.0f32, f32::max);
            assert!(worst < 1e-3, "crop {rect:?} still shows a fill: off by {worst}");
        }
        assert!(vp.crop_unedited([100, 100, 5, 5], |_| {}).is_none(), "a rectangle outside the picture is not read");
    }

    /// Cost of `set_fills` on the render thread, the number the plan (3b-1, answer 3) is waiting for: a working image of 12 MP (a 24 MP
    /// raw's) and 22.5 MP (a 45 MP raw's), one patch, then again after a change. The CPU time of the call is what the render thread
    /// waits for; the GPU time adds a wait for the queue and is the work the next frame sits behind. Under 16 ms is one frame. Not run
    /// by default: it makes two big images (run it with --ignored --nocapture).
    #[test]
    #[ignore]
    fn the_cost_of_set_fills_at_24_and_45_mp() {
        for (label, w, h) in [("24 MP raw (4000 x 3000 working)", 4000u32, 3000u32), ("45 MP raw (5400 x 4150 working)", 5400, 4150)] {
            let Some(mut vp) = grey_viewport(w, h, 1, 90) else { return crate::tests::no_gpu("GPU adapter") };
            let patch = |seed| white_patch([0.40, 0.40, 0.42, 0.43], seed);
            for round in 0..3u64 {
                let t = Instant::now();
                let n = vp.set_fills(round + 1, vec![patch(round)]);
                let cpu = t.elapsed().as_secs_f32() * 1000.0;
                vp.device.poll(wgpu::PollType::Wait).expect("poll");
                let gpu = t.elapsed().as_secs_f32() * 1000.0;
                eprintln!("{label}: set_fills round {round} ({n} patch): {cpu:.2} ms on the CPU, {gpu:.2} ms until the GPU is done");
            }
            let t = Instant::now();
            vp.set_fills(99, Vec::new());
            vp.device.poll(wgpu::PollType::Wait).expect("poll");
            eprintln!("{label}: taking them all back: {:.2} ms", t.elapsed().as_secs_f32() * 1000.0);
        }
    }
}
