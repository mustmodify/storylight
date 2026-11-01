//! Masks (#147, #149; docs/design/masking.md, editing-requirements.md section 3): local adjustments
//! weighted by a per-pixel alpha. LightCraft's model: a mask has an invert flag, an Amount, ordered
//! components and a set of local sliders; each component is Add (max), Subtract (a * (1 - c)) or
//! Intersect (a * c), with its own invert; the local sliders are added to the global ones weighted by
//! the mask's alpha, in the one per-pixel stage (`graded_color` in pipeline_common.wgsl), so the
//! histogram and every export tile see the same masks the screen does.
//!
//! A range mask is math on the pixel, so it needs no texture: the masks travel to the shader as a
//! small uniform buffer of fixed blocks ([`pack`]). The first kind is the luminance range; colour
//! ranges, gradients and the AI masks add kinds (and, for the stored AI rasters, a texture).
//!
//! A component of kind [`Kind::Mask`] reads ANOTHER mask's alpha (#150, docs/design/mask-reference.md): the host orders the
//! packed blocks so a mask comes after the masks it reads ([`eval_order`]), and the shader keeps each mask's alpha as it
//! computes it, so a reference is one read: no recursion, no second evaluation.
//!
//! [`Mask::alpha`] is the same arithmetic as `mask_alpha` in the shader, on the CPU: the mirror the
//! GPU is held to by a test, and what `slcli` or a render without a window would use.

/// Masks a photo may carry (the shader's block array is this long).
pub const MAX_MASKS: usize = 8;
/// Components a mask may combine.
pub const MAX_COMPONENTS: usize = 4;
/// vec4s in one packed mask: head, three local rows, and two per component.
pub const BLOCK_VEC4S: usize = 4 + 2 * MAX_COMPONENTS;
/// Floats in one packed mask.
pub const BLOCK_FLOATS: usize = BLOCK_VEC4S * 4;
/// Floats in the whole mask buffer.
pub const BUFFER_FLOATS: usize = MAX_MASKS * BLOCK_FLOATS;

/// How a component joins what the mask has so far.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// `max(a, c)`: the union.
    Add,
    /// `a * (1 - c)`.
    Subtract,
    /// `a * c`.
    Intersect,
}

/// What a component selects.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    /// By the pixel's luminance, 0..1 as the screen would show it (sRGB-encoded, after the global
    /// Exposure): full between `lo` and `hi`, easing off over `lo_feather` below `lo` and
    /// `hi_feather` above `hi`.
    Luminance { lo: f32, lo_feather: f32, hi: f32, hi_feather: f32 },
    /// By colour: the pixels whose hue is within `width` degrees of `center` (full), easing off over
    /// `feather` more degrees, and colourful enough: saturation below `min_sat` (0..1) eases to nothing
    /// over its lower half, so greys and near-greys are left out. Hue and saturation are those of the
    /// pixel as the screen would show it (sRGB-encoded, after the global Exposure).
    Hue { center: f32, width: f32, feather: f32, min_sat: f32 },
    /// A linear gradient across the picture: full at (`x0`, `y0`), nothing at (`x1`, `y1`), eased
    /// between, holding beyond either end. Points are in the picture's own space (0..1 of the
    /// EXIF-oriented, uncropped image), so the gradient stays on its content through a crop, a straighten
    /// or the user's quarter-turns.
    Linear { x0: f32, y0: f32, x1: f32, y1: f32 },
    /// An ellipse: selected inside, easing off over the outer `feather` (0..1) of its radius. `cx`, `cy`
    /// are in the picture's own space; `rx`, `ry` are in units of the picture's HEIGHT, so equal radii
    /// are a circle.
    Radial { cx: f32, cy: f32, rx: f32, ry: f32, feather: f32 },
    /// A stored raster a model made (sky, plants, the subject...): the alpha of layer `layer` of the
    /// viewport's raster textures ([`MAX_RASTERS`] of them, each [`RASTER_SIZE`] square over the picture's
    /// own space, sampled bilinearly), so it stays on its content like a gradient does.
    Raster { layer: u32 },
    /// Another mask's final alpha (after its own invert and Amount; its local sliders are not read), `target` being its
    /// place in the photo's list of masks, or [`NO_MASK`] when the reference names nothing. A target that is not evaluated
    /// before this mask (a cycle, which the edit refuses and a stored file may still hold) reads as 0.
    Mask { target: u32 },
}

/// A reference that names no mask.
pub const NO_MASK: u32 = u32::MAX;

/// How many rasters a picture's masks can use at once (the layers of the raster textures).
pub const MAX_RASTERS: usize = 8;
/// A raster layer's side in texels: every raster is resampled to this square over the picture.
pub const RASTER_SIZE: u32 = 1024;

/// A raster's value (0..1) at `pos` in the picture's own space, bilinear between texel centres, held at
/// the edges: what the shader reads from a raster layer, and how a raster is resampled onto one.
pub fn sample_raster(w: u32, h: u32, alpha: &[u8], pos: [f32; 2]) -> f32 {
    if w == 0 || h == 0 || alpha.len() < (w as usize) * (h as usize) {
        return 0.0;
    }
    let fx = (pos[0] * w as f32 - 0.5).clamp(0.0, (w - 1) as f32);
    let fy = (pos[1] * h as f32 - 0.5).clamp(0.0, (h - 1) as f32);
    let (x0, y0) = (fx.floor() as u32, fy.floor() as u32);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (tx, ty) = (fx - x0 as f32, fy - y0 as f32);
    let at = |x: u32, y: u32| alpha[(y * w + x) as usize] as f32 / 255.0;
    let top = at(x0, y0) * (1.0 - tx) + at(x1, y0) * tx;
    let bottom = at(x0, y1) * (1.0 - tx) + at(x1, y1) * tx;
    top * (1.0 - ty) + bottom * ty
}

/// What a range mask reads of a pixel: its luminance, hue and saturation as the screen would show
/// them (after the global Exposure). The shader computes the same in `apply_masks`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pixel {
    /// 0..1, sRGB-encoded luminance.
    pub luma: f32,
    /// Degrees, 0..360 (0 for a grey).
    pub hue: f32,
    /// 0..1, HSV saturation of the encoded colour.
    pub sat: f32,
    /// Where the pixel is in the picture's own space (0..1 of the oriented, uncropped image), for the
    /// gradients.
    pub pos: [f32; 2],
    /// The picture's width over its height, so a gradient works in a square space.
    pub aspect: f32,
    /// What each raster layer holds at this pixel, 0..1 (see [`sample_raster`]).
    pub raster: [f32; MAX_RASTERS],
}

impl Default for Pixel {
    fn default() -> Self {
        Pixel { luma: 0.0, hue: 0.0, sat: 0.0, pos: [0.5, 0.5], aspect: 1.5, raster: [0.0; MAX_RASTERS] }
    }
}

impl Pixel {
    /// This pixel at `pos` in a picture of `aspect`.
    pub fn at(self, pos: [f32; 2], aspect: f32) -> Pixel {
        Pixel { pos, aspect, ..self }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Component {
    pub op: Op,
    pub invert: bool,
    pub kind: Kind,
}

/// The sliders a mask carries, in the pipeline's units (the global ones': Exposure in EV, the rest
/// -1..1). They are added to the global sliders, weighted by the mask's alpha.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Local {
    pub exposure: f32,
    pub contrast: f32,
    pub highlights: f32,
    pub shadows: f32,
    pub whites: f32,
    pub blacks: f32,
    pub temp: f32,
    pub tint: f32,
    pub saturation: f32,
    pub vibrance: f32,
    pub texture: f32,
    pub clarity: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub invert: bool,
    /// 0..1: how strongly the mask applies.
    pub amount: f32,
    pub components: Vec<Component>,
    pub local: Local,
}

/// `smoothstep` with the shader's convention for a zero-width edge: a step.
fn ease_up(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x >= e0 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// `1 - smoothstep`, the zero-width edge a step that includes its own edge (`x <= e0` is inside).
fn ease_down(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x > e0 { 0.0 } else { 1.0 };
    }
    1.0 - ease_up(e0, e1, x)
}

impl Component {
    /// This component's weight at pixel `p`, before its invert. `other` is what a mask reference reads (the alpha of the mask
    /// at that place in the list, 0 when it is not available yet).
    fn weight(&self, p: Pixel, other: &dyn Fn(u32) -> f32) -> f32 {
        match self.kind {
            Kind::Luminance { lo, lo_feather, hi, hi_feather } => ease_up(lo - lo_feather, lo, p.luma) * ease_down(hi, hi + hi_feather, p.luma),
            Kind::Hue { center, width, feather, min_sat } => {
                let d = (p.hue - center).abs() % 360.0;
                let d = d.min(360.0 - d);
                ease_down(width, width + feather, d) * ease_up(min_sat * 0.5, min_sat, p.sat)
            }
            Kind::Linear { x0, y0, x1, y1 } => {
                // in a square space: x scaled by the aspect, or the gradient's angle depends on the shape
                let ab = [(x1 - x0) * p.aspect, y1 - y0];
                let ap = [(p.pos[0] - x0) * p.aspect, p.pos[1] - y0];
                let len2 = ab[0] * ab[0] + ab[1] * ab[1];
                if len2 < 1e-9 {
                    return 0.0;
                }
                let t = ((ap[0] * ab[0] + ap[1] * ab[1]) / len2).clamp(0.0, 1.0);
                1.0 - t * t * (3.0 - 2.0 * t)
            }
            Kind::Radial { cx, cy, rx, ry, feather } => {
                let v = [(p.pos[0] - cx) * p.aspect / rx.max(1e-6), (p.pos[1] - cy) / ry.max(1e-6)];
                let d = (v[0] * v[0] + v[1] * v[1]).sqrt();
                ease_down(1.0 - feather, 1.0, d)
            }
            Kind::Raster { layer } => p.raster.get(layer as usize).copied().unwrap_or(0.0),
            Kind::Mask { target } => other(target),
        }
    }
}

impl Mask {
    /// The mask's alpha at pixel `p`: the components in order, then the mask's invert, then Amount.
    /// The shader's `mask_alpha`, line for line.
    pub fn alpha(&self, p: Pixel) -> f32 {
        self.alpha_with(p, &|_| 0.0)
    }

    /// [`Mask::alpha`] where a mask reference reads `other(target)`.
    pub fn alpha_with(&self, p: Pixel, other: &dyn Fn(u32) -> f32) -> f32 {
        let mut a = 0.0f32;
        for c in self.components.iter().take(MAX_COMPONENTS) {
            let w = c.weight(p, other);
            let w = if c.invert { 1.0 - w } else { w };
            a = match c.op {
                Op::Add => a.max(w),
                Op::Subtract => a * (1.0 - w),
                Op::Intersect => a * w,
            };
        }
        if self.invert {
            a = 1.0 - a;
        }
        a * self.amount
    }
}

/// The order the masks are evaluated in (and packed in): every mask after the masks it reads, otherwise the photo's own order
/// (a depth-first walk). A reference back to a mask still being walked (a cycle) is left out of the walk, so it ends. Only the first
/// [`MAX_MASKS`] masks count. `result[k]` is the place in the list of the mask evaluated k-th.
pub fn eval_order(masks: &[Mask]) -> Vec<usize> {
    fn visit(i: usize, masks: &[Mask], n: usize, state: &mut [u8], out: &mut Vec<usize>) {
        state[i] = 1;
        for c in masks[i].components.iter().take(MAX_COMPONENTS) {
            if let Kind::Mask { target } = c.kind {
                let t = target as usize;
                if t < n && state[t] == 0 {
                    visit(t, masks, n, state, out);
                }
            }
        }
        state[i] = 2;
        out.push(i);
    }
    let n = masks.len().min(MAX_MASKS);
    let mut state = vec![0u8; n];
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        if state[i] == 0 {
            visit(i, masks, n, &mut state, &mut out);
        }
    }
    out
}

/// `pos[i]` = where mask `i` of the list is in `order` (its block index when packed).
fn positions(order: &[usize]) -> Vec<usize> {
    let mut pos = vec![0usize; order.len()];
    for (k, &i) in order.iter().enumerate() {
        pos[i] = k;
    }
    pos
}

/// Every mask's alpha at pixel `p`, in the photo's own order, references resolved the way the shader does (a reference reads
/// the target's alpha only when the target is evaluated before it).
pub fn alphas(masks: &[Mask], p: Pixel) -> Vec<f32> {
    let order = eval_order(masks);
    let pos = positions(&order);
    let n = order.len();
    let mut a = vec![0.0f32; n];
    for &i in &order {
        let v = {
            let done = &a;
            masks[i].alpha_with(p, &|t| {
                let t = t as usize;
                if t < n && pos[t] < pos[i] { done[t] } else { 0.0 }
            })
        };
        a[i] = v;
    }
    a
}

/// The block (1-based, 0 = none) the mask the user shows (`which`, 1-based, 0 = none) is packed in.
pub fn overlay_block(masks: &[Mask], which: u32) -> u32 {
    let order = eval_order(masks);
    if which == 0 || which as usize > order.len() {
        return which;
    }
    positions(&order)[which as usize - 1] as u32 + 1
}

fn encode(x: f32) -> f32 {
    let v = if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
    v.clamp(0.0, 1.0)
}

/// Hue (degrees) and saturation of an RGB colour, as HSV.
pub fn hue_sat(c: [f32; 3]) -> (f32, f32) {
    let mx = c[0].max(c[1]).max(c[2]);
    let mn = c[0].min(c[1]).min(c[2]);
    let d = mx - mn;
    let mut h = 0.0;
    if d > 1e-6 {
        h = if mx == c[0] {
            let h = (c[1] - c[2]) / d;
            if h < 0.0 { h + 6.0 } else { h }
        } else if mx == c[1] {
            2.0 + (c[2] - c[0]) / d
        } else {
            4.0 + (c[0] - c[1]) / d
        };
        h *= 60.0;
    }
    (h, if mx > 1e-6 { d / mx } else { 0.0 })
}

/// What a range mask reads of a linear working-image colour: the colour after the GLOBAL white balance
/// (the caller applies it; `graded_color` does) scaled by the global Exposure, clamped, sRGB-encoded,
/// and measured. A range follows the global sliders, so a hue picked off the screen lands where it was
/// picked; a mask's own local sliders never move what it selects.
pub fn pixel_of(linear: [f32; 3], exposure_ev: f32) -> Pixel {
    let g = exposure_ev.exp2();
    let e = [(linear[0] * g).clamp(0.0, 1.0), (linear[1] * g).clamp(0.0, 1.0), (linear[2] * g).clamp(0.0, 1.0)];
    let luma = encode(0.2126 * e[0] + 0.7152 * e[1] + 0.0722 * e[2]);
    let (hue, sat) = hue_sat([encode(e[0]), encode(e[1]), encode(e[2])]);
    Pixel { luma, hue, sat, ..Pixel::default() }
}

/// The luminance a range mask reads: the working-image luminance (linear, after the camera's white
/// balance), scaled by the global Exposure and sRGB-encoded, clamped to 0..1. The shader computes the
/// same in `apply_masks`.
pub fn range_value(linear_luma: f32, exposure_ev: f32) -> f32 {
    let x = (linear_luma * exposure_ev.exp2()).clamp(0.0, 1.0);
    let v = if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 };
    v.clamp(0.0, 1.0)
}

/// The shader's uniform: [`MAX_MASKS`] blocks of [`BLOCK_VEC4S`] vec4s, the masks beyond
/// [`MAX_MASKS`] (and the components beyond [`MAX_COMPONENTS`]) left out.
///
/// A block: head `(amount, invert, components, read)` (`read` 1 when a later mask reads this one's alpha); local rows `(exposure, contrast, highlights,
/// shadows)`, `(whites, blacks, temp, tint)`, `(saturation, vibrance, texture, clarity)`; then per
/// component `(op, invert, kind, extra)` and four numbers: kind 0 luminance `(lo, lo_feather, hi,
/// hi_feather)`; 1 hue `(centre, width, feather, min_sat)`; 2 linear `(x0, y0, x1, y1)`; 3 radial
/// `(cx, cy, rx, ry)` with its feather in `extra`; 4 raster, its layer in `extra`; 5 another mask, its block in `extra`
/// (255: none). The blocks are in [`eval_order`], so a reference's block is always an earlier one.
pub fn pack(masks: &[Mask]) -> Vec<f32> {
    let mut out = vec![0.0f32; BUFFER_FLOATS];
    let order = eval_order(masks);
    let pos = positions(&order);
    // which blocks a LATER block reads: only those keep their alpha in the shader's array (a render with no references stores nothing)
    let mut read = vec![false; order.len()];
    for (blk, &mi) in order.iter().enumerate() {
        for c in masks[mi].components.iter().take(MAX_COMPONENTS) {
            if let Kind::Mask { target } = c.kind {
                let t = target as usize;
                if t < pos.len() && pos[t] < blk {
                    read[pos[t]] = true;
                }
            }
        }
    }
    for (blk, &mi) in order.iter().enumerate() {
        let m = &masks[mi];
        let b = &mut out[blk * BLOCK_FLOATS..(blk + 1) * BLOCK_FLOATS];
        let comps = &m.components[..m.components.len().min(MAX_COMPONENTS)];
        let l = &m.local;
        b[0..4].copy_from_slice(&[m.amount, m.invert as u8 as f32, comps.len() as f32, read[blk] as u8 as f32]);
        b[4..8].copy_from_slice(&[l.exposure, l.contrast, l.highlights, l.shadows]);
        b[8..12].copy_from_slice(&[l.whites, l.blacks, l.temp, l.tint]);
        b[12..16].copy_from_slice(&[l.saturation, l.vibrance, l.texture, l.clarity]);
        for (k, c) in comps.iter().enumerate() {
            let at = 16 + k * 8;
            let op = match c.op {
                Op::Add => 0.0,
                Op::Subtract => 1.0,
                Op::Intersect => 2.0,
            };
            match c.kind {
                Kind::Luminance { lo, lo_feather, hi, hi_feather } => {
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 0.0, 0.0]);
                    b[at + 4..at + 8].copy_from_slice(&[lo, lo_feather, hi, hi_feather]);
                }
                Kind::Hue { center, width, feather, min_sat } => {
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 1.0, 0.0]);
                    b[at + 4..at + 8].copy_from_slice(&[center, width, feather, min_sat]);
                }
                Kind::Linear { x0, y0, x1, y1 } => {
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 2.0, 0.0]);
                    b[at + 4..at + 8].copy_from_slice(&[x0, y0, x1, y1]);
                }
                Kind::Radial { cx, cy, rx, ry, feather } => {
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 3.0, feather]);
                    b[at + 4..at + 8].copy_from_slice(&[cx, cy, rx, ry]);
                }
                Kind::Raster { layer } => {
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 4.0, layer as f32]);
                }
                Kind::Mask { target } => {
                    // the target's block when it is packed before this one; 255 (reads nothing) otherwise
                    let t = target as usize;
                    let slot = if t < pos.len() && pos[t] < blk { pos[t] as f32 } else { 255.0 };
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 5.0, slot]);
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey pixel of range value `v` (no hue).
    fn grey(v: f32) -> Pixel {
        Pixel { luma: v, hue: 0.0, sat: 0.0, ..Pixel::default() }
    }

    fn lum(lo: f32, lof: f32, hi: f32, hif: f32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Luminance { lo, lo_feather: lof, hi, hi_feather: hif } }
    }

    fn mask(components: Vec<Component>) -> Mask {
        Mask { invert: false, amount: 1.0, components, local: Local::default() }
    }

    #[test]
    fn a_luminance_range_selects_its_band_and_eases_off_over_its_feathers() {
        let m = mask(vec![lum(0.4, 0.1, 0.8, 0.1)]);
        assert_eq!(m.alpha(grey(0.5)), 1.0, "inside");
        assert_eq!(m.alpha(grey(0.2)), 0.0, "below the feather");
        assert_eq!(m.alpha(grey(0.95)), 0.0, "above the feather");
        let up = m.alpha(grey(0.35));
        assert!(up > 0.0 && up < 1.0, "on the lower ramp: {up}");
        assert!((m.alpha(grey(0.35)) - 0.5).abs() < 1e-6, "halfway up the smoothstep is a half");
        assert!((m.alpha(grey(0.85)) - 0.5).abs() < 1e-6, "and halfway down");
        let hard = mask(vec![lum(0.4, 0.0, 0.8, 0.0)]);
        assert_eq!((hard.alpha(grey(0.39)), hard.alpha(grey(0.4)), hard.alpha(grey(0.8)), hard.alpha(grey(0.81))), (0.0, 1.0, 1.0, 0.0), "no feather is a step, edges inside");
    }

    #[test]
    fn invert_amount_and_the_three_ops_combine_as_lightcrafts_do() {
        let mut m = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        m.invert = true;
        assert_eq!((m.alpha(grey(0.2)), m.alpha(grey(0.7))), (1.0, 0.0), "the mask inverted");
        m.invert = false;
        m.amount = 0.4;
        assert!((m.alpha(grey(0.7)) - 0.4).abs() < 1e-6, "Amount scales it");
        m.amount = 1.0;
        m.components[0].invert = true;
        assert_eq!((m.alpha(grey(0.2)), m.alpha(grey(0.7))), (1.0, 0.0), "a component inverted");
        let add = mask(vec![lum(0.0, 0.0, 0.2, 0.0), lum(0.8, 0.0, 1.0, 0.0)]);
        assert_eq!((add.alpha(grey(0.1)), add.alpha(grey(0.5)), add.alpha(grey(0.9))), (1.0, 0.0, 1.0), "Add is the union");
        let mut sub = mask(vec![lum(0.0, 0.0, 1.0, 0.0), lum(0.4, 0.0, 0.6, 0.0)]);
        sub.components[1].op = Op::Subtract;
        assert_eq!((sub.alpha(grey(0.1)), sub.alpha(grey(0.5))), (1.0, 0.0), "Subtract takes the band out");
        let mut inter = mask(vec![lum(0.0, 0.0, 0.6, 0.0), lum(0.4, 0.0, 1.0, 0.0)]);
        inter.components[1].op = Op::Intersect;
        assert_eq!((inter.alpha(grey(0.1)), inter.alpha(grey(0.5)), inter.alpha(grey(0.9))), (0.0, 1.0, 0.0), "Intersect keeps the overlap");
        assert_eq!(mask(vec![]).alpha(grey(0.5)), 0.0, "a mask with no components selects nothing");
    }

    #[test]
    fn the_range_value_is_the_exposed_luminance_as_the_screen_encodes_it() {
        assert_eq!(range_value(0.0, 0.0), 0.0);
        assert!((range_value(1.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((range_value(0.18, 0.0) - 0.4614).abs() < 1e-3, "middle grey encodes to about 0.46");
        assert!((range_value(0.09, 1.0) - range_value(0.18, 0.0)).abs() < 1e-6, "global Exposure moves the pixel along the range");
        assert!((range_value(5.0, 0.0) - 1.0).abs() < 1e-6 && range_value(5.0, 0.0) <= 1.0, "clamped");
    }

    fn hue(center: f32, width: f32, feather: f32, min_sat: f32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Hue { center, width, feather, min_sat } }
    }

    fn px(r: f32, g: f32, b: f32) -> Pixel {
        pixel_of([r, g, b], 0.0)
    }

    #[test]
    fn a_hue_range_selects_colours_near_its_hue_and_leaves_greys_out() {
        // sky blue: hue 210, within 40 degrees (full), 20 more to ease off, ignoring weak colour
        let m = mask(vec![hue(210.0, 40.0, 20.0, 0.2)]);
        let sky = px(0.1, 0.3, 0.8);
        assert!((sky.hue - 220.0).abs() < 8.0, "a blue pixel reads about 220 degrees: {}", sky.hue);
        assert_eq!(m.alpha(sky), 1.0, "sky is selected");
        assert_eq!(m.alpha(px(0.8, 0.3, 0.1)), 0.0, "an orange pixel is not");
        assert_eq!(m.alpha(px(0.2, 0.2, 0.2)), 0.0, "a grey is not, whatever its hue reads");
        let edge = m.alpha(Pixel { luma: 0.5, hue: 260.0, sat: 0.8, ..Pixel::default() });
        assert!(edge > 0.0 && edge < 1.0, "on the soft edge: {edge}");
        assert_eq!(m.alpha(Pixel { luma: 0.5, hue: 280.0, sat: 0.8, ..Pixel::default() }), 0.0, "past the soft edge");
        // the circle wraps: red at 350 degrees is near 10
        let red = mask(vec![hue(5.0, 20.0, 0.0, 0.0)]);
        assert_eq!((red.alpha(Pixel { luma: 0.5, hue: 355.0, sat: 0.9, ..Pixel::default() }), red.alpha(Pixel { luma: 0.5, hue: 20.0, sat: 0.9, ..Pixel::default() })), (1.0, 1.0), "across 0/360");
        assert_eq!(red.alpha(Pixel { luma: 0.5, hue: 100.0, sat: 0.9, ..Pixel::default() }), 0.0);
        // a brightness range and a hue range intersect: bright sky only
        let mut both = mask(vec![hue(210.0, 40.0, 20.0, 0.2), lum(0.6, 0.0, 1.0, 0.0)]);
        both.components[1].op = Op::Intersect;
        assert_eq!(both.alpha(Pixel { luma: 0.8, hue: 215.0, sat: 0.7, ..Pixel::default() }), 1.0);
        assert_eq!(both.alpha(Pixel { luma: 0.3, hue: 215.0, sat: 0.7, ..Pixel::default() }), 0.0, "dark sky is out");
    }

    fn lin(x0: f32, y0: f32, x1: f32, y1: f32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Linear { x0, y0, x1, y1 } }
    }

    fn rad(cx: f32, cy: f32, rx: f32, ry: f32, feather: f32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Radial { cx, cy, rx, ry, feather } }
    }

    fn at(x: f32, y: f32, aspect: f32) -> Pixel {
        Pixel::default().at([x, y], aspect)
    }

    #[test]
    fn a_linear_gradient_is_full_at_its_start_nothing_at_its_end_and_holds_beyond() {
        let m = mask(vec![lin(0.25, 0.5, 0.75, 0.5)]);
        assert_eq!(m.alpha(at(0.25, 0.5, 1.5)), 1.0, "at the start");
        assert_eq!(m.alpha(at(0.0, 0.1, 1.5)), 1.0, "beyond the start it holds");
        assert!((m.alpha(at(0.5, 0.9, 1.5)) - 0.5).abs() < 1e-6, "halfway is a half, whatever the height");
        assert_eq!(m.alpha(at(0.75, 0.5, 1.5)), 0.0, "at the end");
        assert_eq!(m.alpha(at(1.0, 0.5, 1.5)), 0.0, "beyond the end");
        let vertical = mask(vec![lin(0.5, 0.0, 0.5, 1.0)]);
        assert!(vertical.alpha(at(0.1, 0.1, 1.5)) > 0.9 && vertical.alpha(at(0.9, 0.9, 1.5)) < 0.1, "top to bottom");
        assert_eq!(mask(vec![lin(0.5, 0.5, 0.5, 0.5)]).alpha(at(0.5, 0.5, 1.5)), 0.0, "a gradient of no length selects nothing");
    }

    #[test]
    fn a_gradient_works_in_a_square_space_so_its_angle_does_not_depend_on_the_picture_shape() {
        // corner to corner of a 2:1 picture: the gradient runs along the picture's diagonal in pixels
        let m = mask(vec![lin(0.0, 0.0, 1.0, 1.0)]);
        let wide = m.alpha(at(1.0, 0.0, 2.0));
        let square = m.alpha(at(1.0, 0.0, 1.0));
        assert!((square - 0.5).abs() < 1e-6, "in a square picture the other corner is level with the middle");
        assert!((wide - 0.104).abs() < 0.01, "in a 2:1 picture it is nearer the start's side: {wide}");
    }

    #[test]
    fn a_radial_gradient_is_an_ellipse_in_units_of_the_pictures_height() {
        let m = mask(vec![rad(0.5, 0.5, 0.2, 0.2, 0.5)]);
        assert_eq!(m.alpha(at(0.5, 0.5, 1.5)), 1.0, "the centre");
        // 0.2 of the height to the right is 0.2 / 1.5 of the width
        assert_eq!(m.alpha(at(0.5 + 0.2 / 1.5, 0.5, 1.5)), 0.0, "on the edge the feather has eased to nothing");
        assert_eq!(m.alpha(at(0.5, 0.5 + 0.09, 1.5)), 1.0, "inside the solid part (under half the radius)");
        let on_feather = m.alpha(at(0.5, 0.5 + 0.15, 1.5));
        assert!(on_feather > 0.0 && on_feather < 1.0, "on the feather: {on_feather}");
        assert_eq!(m.alpha(at(0.9, 0.9, 1.5)), 0.0, "outside");
        let hard = mask(vec![rad(0.5, 0.5, 0.2, 0.2, 0.0)]);
        assert_eq!((hard.alpha(at(0.5, 0.69, 1.5)), hard.alpha(at(0.5, 0.71, 1.5))), (1.0, 0.0), "no feather is a hard edge");
        let tall = mask(vec![rad(0.5, 0.5, 0.1, 0.4, 0.0)]);
        assert_eq!((tall.alpha(at(0.5, 0.85, 1.5)), tall.alpha(at(0.5 + 0.15 / 1.5, 0.5, 1.5))), (1.0, 0.0), "radii are separate");
        let mut inverted = mask(vec![rad(0.5, 0.5, 0.2, 0.2, 0.0)]);
        inverted.components[0].invert = true;
        assert_eq!((inverted.alpha(at(0.5, 0.5, 1.5)), inverted.alpha(at(0.9, 0.9, 1.5))), (0.0, 1.0), "inverted, everything but the ellipse");
    }

    #[test]
    fn the_pixel_a_mask_reads_is_the_exposed_encoded_colour() {
        let p = pixel_of([0.18, 0.18, 0.18], 0.0);
        assert!((p.luma - 0.4614).abs() < 1e-3 && p.sat == 0.0 && p.hue == 0.0, "a grey");
        let (h, s) = hue_sat([1.0, 0.0, 0.0]);
        assert_eq!((h, s), (0.0, 1.0), "red");
        assert_eq!(hue_sat([0.0, 1.0, 0.0]).0, 120.0);
        assert_eq!(hue_sat([0.0, 0.0, 1.0]).0, 240.0);
        let brighter = pixel_of([0.05, 0.05, 0.05], 2.0);
        assert!((brighter.luma - pixel_of([0.2, 0.2, 0.2], 0.0).luma).abs() < 1e-6, "Exposure moves the pixel up the range");
    }

    fn reference(target: u32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Mask { target } }
    }

    /// #150: a mask that reads another is that mask's alpha, through its own invert and op, whichever of the two comes first in the list.
    #[test]
    fn a_mask_reads_another_masks_final_alpha_in_whatever_order_they_are_listed() {
        let mut sky = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        sky.amount = 0.6;
        let user = mask(vec![reference(1)]);
        let (dark, bright) = (grey(0.2), grey(0.9));
        // the user's mask is listed FIRST and reads the second
        let a = alphas(&[user.clone(), sky.clone()], bright);
        assert_eq!(a, vec![0.6, 0.6], "it reads the target after its Amount");
        assert_eq!(alphas(&[user.clone(), sky.clone()], dark), vec![0.0, 0.0]);
        // listed after: the same
        let user_last = mask(vec![reference(0)]);
        assert_eq!(alphas(&[sky.clone(), user_last.clone()], bright), vec![0.6, 0.6]);
        // the component's own invert, then the mask's op: everything the sky is not, and a Subtract of it
        let mut inv = user_last.clone();
        inv.components[0].invert = true;
        assert!((alphas(&[sky.clone(), inv.clone()], bright)[1] - 0.4).abs() < 1e-6, "1 - 0.6");
        assert_eq!(alphas(&[sky.clone(), inv.clone()], dark)[1], 1.0);
        let mut cut = mask(vec![lum(0.0, 0.0, 1.0, 0.0), reference(0)]);
        cut.components[1].op = Op::Subtract;
        assert!((alphas(&[sky.clone(), cut], bright)[1] - 0.4).abs() < 1e-6, "everything, minus the sky");
        // a chain: C reads B reads A
        let chain = [mask(vec![reference(1)]), mask(vec![reference(2)]), sky.clone()];
        assert_eq!(alphas(&chain, bright), vec![0.6, 0.6, 0.6]);
        assert_eq!(eval_order(&chain), vec![2, 1, 0], "a mask comes after the masks it reads");
        // Mask::alpha on its own has nothing to read
        assert_eq!(user_last.alpha(bright), 0.0);
    }

    /// #150 (a): a reference reads the target as the overlay shows it, after the target's own invert and its Amount: a target at Amount
    /// 50 % with invert on, read through a reference, has exactly the alpha the target itself has (`Mask::alpha`, the shader's `mask_alpha`
    /// the overlay draws), and the referencing component's own invert is applied on top of that.
    #[test]
    fn a_reference_reads_the_target_as_its_overlay_shows_it() {
        let mut target = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        target.invert = true;
        target.amount = 0.5;
        let reader = mask(vec![reference(0)]);
        let mut flipped = mask(vec![reference(0)]);
        flipped.components[0].invert = true;
        for v in [0.1, 0.4, 0.5, 0.6, 0.9] {
            let p = grey(v);
            let shown = target.alpha(p);
            let got = alphas(&[target.clone(), reader.clone(), flipped.clone()], p);
            assert_eq!(got[0], shown, "the target is its own alpha");
            assert_eq!(got[1], shown, "through a reference at {v}: exactly what the overlay shows");
            assert!((got[2] - (1.0 - shown)).abs() < 1e-6, "the reader's own invert is applied on top, at {v}");
        }
        assert_eq!((target.alpha(grey(0.1)), target.alpha(grey(0.9))), (0.5, 0.0), "the shape the test reads: half where it is inverted in, none where it is out");
    }

    /// #150: a reference to nothing, to a mask past the end, to itself or round a cycle reads 0 and the walk ends.
    #[test]
    fn a_reference_that_names_nothing_or_closes_a_cycle_reads_nothing() {
        let sky = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        let b = grey(0.9);
        assert_eq!(alphas(&[mask(vec![reference(NO_MASK)]), sky.clone()], b)[0], 0.0, "no target");
        assert_eq!(alphas(&[mask(vec![reference(7)]), sky.clone()], b)[0], 0.0, "past the end");
        assert_eq!(alphas(&[mask(vec![reference(0)])], b), vec![0.0], "itself");
        // A reads B reads A, with a luminance band in each so a leak would show
        let a = mask(vec![lum(0.5, 0.0, 1.0, 0.0), reference(1)]);
        let c = mask(vec![lum(0.5, 0.0, 1.0, 0.0), reference(0)]);
        let order = eval_order(&[a.clone(), c.clone()]);
        assert_eq!(order.len(), 2, "both are evaluated once: {order:?}");
        let got = alphas(&[a.clone(), c.clone()], b);
        assert!(got.iter().all(|v| *v == 1.0), "each is its own band joined by Add (max) with what its back edge reads (0): {got:?}");
        // a longer cycle ends too
        let ring = [mask(vec![reference(1)]), mask(vec![reference(2)]), mask(vec![reference(0)])];
        assert_eq!(alphas(&ring, b), vec![0.0; 3]);
        assert_eq!(eval_order(&ring).len(), 3);
    }

    /// #150: packing puts the blocks in evaluation order and a reference names its target's block, 255 when it is not earlier.
    #[test]
    fn packing_orders_the_blocks_so_a_reference_names_an_earlier_one() {
        let sky = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        let user = mask(vec![reference(1)]);
        let packed = pack(&[user.clone(), sky.clone()]);
        // block 0 is the sky (the user's mask reads it, so it goes first), block 1 the user's mask
        assert_eq!(packed[2], 1.0, "block 0 has one component");
        assert_eq!(&packed[20..24], &[0.5, 0.0, 1.0, 0.0], "block 0 holds the sky's range");
        let b1 = BLOCK_FLOATS;
        assert_eq!(&packed[b1 + 16..b1 + 20], &[0.0, 0.0, 5.0, 0.0], "block 1 reads block 0");
        // the shown mask (1-based, the user's list) is found in its block
        assert_eq!(overlay_block(&[user.clone(), sky.clone()], 1), 2, "the user's mask is the second block");
        assert_eq!(overlay_block(&[user.clone(), sky.clone()], 2), 1, "the sky the first");
        assert_eq!(overlay_block(&[user.clone(), sky.clone()], 0), 0, "none stays none");
        assert_eq!(overlay_block(&[user.clone(), sky.clone()], 9), 9, "past the end is left to the shader's own check");
        assert_eq!(packed[3], 1.0, "block 0 (the sky) is read by a later block, so it keeps its alpha");
        assert_eq!(packed[b1 + 3], 0.0, "block 1 is read by nobody");
        assert_eq!(pack(&[sky.clone(), sky.clone()])[3], 0.0, "no references, nothing kept");
        // a reference to nothing or round a cycle packs as 255
        let lone = pack(&[mask(vec![reference(NO_MASK)])]);
        assert_eq!(lone[16 + 3], 255.0);
        let ring = pack(&[mask(vec![reference(1)]), mask(vec![reference(0)])]);
        let slots: Vec<f32> = (0..2).map(|k| ring[k * BLOCK_FLOATS + 16 + 3]).collect();
        assert!(slots.contains(&255.0), "the back edge reads nothing: {slots:?}");
    }

    #[test]
    fn packing_puts_each_mask_in_its_block_and_leaves_the_rest_zero() {
        let mut m = mask(vec![lum(0.25, 0.05, 0.75, 0.1)]);
        m.invert = true;
        m.amount = 0.5;
        m.components[0].invert = true;
        m.local.exposure = 0.5;
        m.local.clarity = -0.2;
        let packed = pack(&[m.clone(), mask(vec![lum(0.0, 0.0, 1.0, 0.0)])]);
        assert_eq!(packed.len(), BUFFER_FLOATS);
        assert_eq!(&packed[0..4], &[0.5, 1.0, 1.0, 0.0], "head: amount, invert, components");
        assert_eq!(packed[4], 0.5, "exposure");
        assert_eq!(packed[15], -0.2, "clarity is the last of the local rows");
        assert_eq!(&packed[16..20], &[0.0, 1.0, 0.0, 0.0], "component: Add, inverted, luminance");
        assert_eq!(&packed[20..24], &[0.25, 0.05, 0.75, 0.1], "its range");
        assert_eq!(packed[BLOCK_FLOATS + 2], 1.0, "the second block has one component");
        assert!(packed[2 * BLOCK_FLOATS..].iter().all(|v| *v == 0.0), "no more masks, no more numbers");
        let many = pack(&vec![m; MAX_MASKS + 3]);
        assert_eq!(many.len(), BUFFER_FLOATS, "masks past the limit are left out");
    }
}
