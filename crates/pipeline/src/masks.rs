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
    /// This component's weight at luminance `v` (0..1), before its invert.
    fn weight(&self, v: f32) -> f32 {
        match self.kind {
            Kind::Luminance { lo, lo_feather, hi, hi_feather } => ease_up(lo - lo_feather, lo, v) * ease_down(hi, hi + hi_feather, v),
        }
    }
}

impl Mask {
    /// The mask's alpha at a pixel of luminance `v`: the components in order, then the mask's invert,
    /// then Amount. The shader's `mask_alpha`, line for line.
    pub fn alpha(&self, v: f32) -> f32 {
        let mut a = 0.0f32;
        for c in self.components.iter().take(MAX_COMPONENTS) {
            let w = c.weight(v);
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
/// A block: head `(amount, invert, components, 0)`; local rows `(exposure, contrast, highlights,
/// shadows)`, `(whites, blacks, temp, tint)`, `(saturation, vibrance, texture, clarity)`; then per
/// component `(op, invert, kind, 0)` and `(lo, lo_feather, hi, hi_feather)`.
pub fn pack(masks: &[Mask]) -> Vec<f32> {
    let mut out = vec![0.0f32; BUFFER_FLOATS];
    for (i, m) in masks.iter().take(MAX_MASKS).enumerate() {
        let b = &mut out[i * BLOCK_FLOATS..(i + 1) * BLOCK_FLOATS];
        let comps = &m.components[..m.components.len().min(MAX_COMPONENTS)];
        let l = &m.local;
        b[0..4].copy_from_slice(&[m.amount, m.invert as u8 as f32, comps.len() as f32, 0.0]);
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
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lum(lo: f32, lof: f32, hi: f32, hif: f32) -> Component {
        Component { op: Op::Add, invert: false, kind: Kind::Luminance { lo, lo_feather: lof, hi, hi_feather: hif } }
    }

    fn mask(components: Vec<Component>) -> Mask {
        Mask { invert: false, amount: 1.0, components, local: Local::default() }
    }

    #[test]
    fn a_luminance_range_selects_its_band_and_eases_off_over_its_feathers() {
        let m = mask(vec![lum(0.4, 0.1, 0.8, 0.1)]);
        assert_eq!(m.alpha(0.5), 1.0, "inside");
        assert_eq!(m.alpha(0.2), 0.0, "below the feather");
        assert_eq!(m.alpha(0.95), 0.0, "above the feather");
        let up = m.alpha(0.35);
        assert!(up > 0.0 && up < 1.0, "on the lower ramp: {up}");
        assert!((m.alpha(0.35) - 0.5).abs() < 1e-6, "halfway up the smoothstep is a half");
        assert!((m.alpha(0.85) - 0.5).abs() < 1e-6, "and halfway down");
        let hard = mask(vec![lum(0.4, 0.0, 0.8, 0.0)]);
        assert_eq!((hard.alpha(0.39), hard.alpha(0.4), hard.alpha(0.8), hard.alpha(0.81)), (0.0, 1.0, 1.0, 0.0), "no feather is a step, edges inside");
    }

    #[test]
    fn invert_amount_and_the_three_ops_combine_as_lightcrafts_do() {
        let mut m = mask(vec![lum(0.5, 0.0, 1.0, 0.0)]);
        m.invert = true;
        assert_eq!((m.alpha(0.2), m.alpha(0.7)), (1.0, 0.0), "the mask inverted");
        m.invert = false;
        m.amount = 0.4;
        assert!((m.alpha(0.7) - 0.4).abs() < 1e-6, "Amount scales it");
        m.amount = 1.0;
        m.components[0].invert = true;
        assert_eq!((m.alpha(0.2), m.alpha(0.7)), (1.0, 0.0), "a component inverted");
        let add = mask(vec![lum(0.0, 0.0, 0.2, 0.0), lum(0.8, 0.0, 1.0, 0.0)]);
        assert_eq!((add.alpha(0.1), add.alpha(0.5), add.alpha(0.9)), (1.0, 0.0, 1.0), "Add is the union");
        let mut sub = mask(vec![lum(0.0, 0.0, 1.0, 0.0), lum(0.4, 0.0, 0.6, 0.0)]);
        sub.components[1].op = Op::Subtract;
        assert_eq!((sub.alpha(0.1), sub.alpha(0.5)), (1.0, 0.0), "Subtract takes the band out");
        let mut inter = mask(vec![lum(0.0, 0.0, 0.6, 0.0), lum(0.4, 0.0, 1.0, 0.0)]);
        inter.components[1].op = Op::Intersect;
        assert_eq!((inter.alpha(0.1), inter.alpha(0.5), inter.alpha(0.9)), (0.0, 1.0, 0.0), "Intersect keeps the overlap");
        assert_eq!(mask(vec![]).alpha(0.5), 0.0, "a mask with no components selects nothing");
    }

    #[test]
    fn the_range_value_is_the_exposed_luminance_as_the_screen_encodes_it() {
        assert_eq!(range_value(0.0, 0.0), 0.0);
        assert!((range_value(1.0, 0.0) - 1.0).abs() < 1e-6);
        assert!((range_value(0.18, 0.0) - 0.4614).abs() < 1e-3, "middle grey encodes to about 0.46");
        assert!((range_value(0.09, 1.0) - range_value(0.18, 0.0)).abs() < 1e-6, "global Exposure moves the pixel along the range");
        assert!((range_value(5.0, 0.0) - 1.0).abs() < 1e-6 && range_value(5.0, 0.0) <= 1.0, "clamped");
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
