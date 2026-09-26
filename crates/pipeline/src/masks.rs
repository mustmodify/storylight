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
    /// By colour: the pixels whose hue is within `width` degrees of `center` (full), easing off over
    /// `feather` more degrees, and colourful enough: saturation below `min_sat` (0..1) eases to nothing
    /// over its lower half, so greys and near-greys are left out. Hue and saturation are those of the
    /// pixel as the screen would show it (sRGB-encoded, after the global Exposure).
    Hue { center: f32, width: f32, feather: f32, min_sat: f32 },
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
    /// This component's weight at pixel `p`, before its invert.
    fn weight(&self, p: Pixel) -> f32 {
        match self.kind {
            Kind::Luminance { lo, lo_feather, hi, hi_feather } => ease_up(lo - lo_feather, lo, p.luma) * ease_down(hi, hi + hi_feather, p.luma),
            Kind::Hue { center, width, feather, min_sat } => {
                let d = (p.hue - center).abs() % 360.0;
                let d = d.min(360.0 - d);
                ease_down(width, width + feather, d) * ease_up(min_sat * 0.5, min_sat, p.sat)
            }
        }
    }
}

impl Mask {
    /// The mask's alpha at pixel `p`: the components in order, then the mask's invert, then Amount.
    /// The shader's `mask_alpha`, line for line.
    pub fn alpha(&self, p: Pixel) -> f32 {
        let mut a = 0.0f32;
        for c in self.components.iter().take(MAX_COMPONENTS) {
            let w = c.weight(p);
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
    Pixel { luma, hue, sat }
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
                Kind::Hue { center, width, feather, min_sat } => {
                    b[at..at + 4].copy_from_slice(&[op, c.invert as u8 as f32, 1.0, 0.0]);
                    b[at + 4..at + 8].copy_from_slice(&[center, width, feather, min_sat]);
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
        Pixel { luma: v, hue: 0.0, sat: 0.0 }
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
        let edge = m.alpha(Pixel { luma: 0.5, hue: 260.0, sat: 0.8 });
        assert!(edge > 0.0 && edge < 1.0, "on the soft edge: {edge}");
        assert_eq!(m.alpha(Pixel { luma: 0.5, hue: 280.0, sat: 0.8 }), 0.0, "past the soft edge");
        // the circle wraps: red at 350 degrees is near 10
        let red = mask(vec![hue(5.0, 20.0, 0.0, 0.0)]);
        assert_eq!((red.alpha(Pixel { luma: 0.5, hue: 355.0, sat: 0.9 }), red.alpha(Pixel { luma: 0.5, hue: 20.0, sat: 0.9 })), (1.0, 1.0), "across 0/360");
        assert_eq!(red.alpha(Pixel { luma: 0.5, hue: 100.0, sat: 0.9 }), 0.0);
        // a brightness range and a hue range intersect: bright sky only
        let mut both = mask(vec![hue(210.0, 40.0, 20.0, 0.2), lum(0.6, 0.0, 1.0, 0.0)]);
        both.components[1].op = Op::Intersect;
        assert_eq!(both.alpha(Pixel { luma: 0.8, hue: 215.0, sat: 0.7 }), 1.0);
        assert_eq!(both.alpha(Pixel { luma: 0.3, hue: 215.0, sat: 0.7 }), 0.0, "dark sky is out");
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
