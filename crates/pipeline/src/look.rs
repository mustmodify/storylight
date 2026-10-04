//! What a picture LOOKS like, as numbers (todo #685, docs/design/presets-match-the-look.md).
//!
//! A preset that saves slider positions does not give two photos the same look: the same Temp on a photo shot in
//! shade and one shot at sunset gives two colours. So a look is measured on the developed picture instead: its
//! colour cast, how bright it is and how that brightness is spread, and how colourful it is. [`measure`] turns a
//! small sRGB picture into those numbers; [`solve`] (next to it) finds the slider values that make another photo
//! measure the same. Everything is judged in CIELAB (D65), the space the eye measures in.
//!
//! What is measured, and why:
//! - **Light**: L* at the 1st, 5th, 10th, 25th, 50th, 75th, 90th, 95th and 99th percentile of all the pixels, and the
//!   share of pixels that are clipped white. A distribution carries "as bright, as contrasty, as much shadow and
//!   highlight" and ignores where things are in the frame, so it carries across compositions. If a face was judged,
//!   its mean L* is kept too: portraits match on the face.
//! - **Cast**: the mean a* and b* of the pixels that should be neutral, the low-chroma mid-tones, weighted by how
//!   neutral and how mid they are. A white dress or a grey road lands at the same tint in both photos. (If almost
//!   nothing in the picture is neutral, all the mid-tones count, weighted toward the less coloured.)
//! - **Colour strength**: the mean chroma C* and its 90th percentile, over the pixels that are not near black
//!   (their colour is noise). Saturation moves the mean; Vibrance moves the low end more than the top, which the
//!   p90 to mean ratio shows.

/// Bump when what [`measure`] computes changes: a preset saved under an older version is measured again from its
/// source photo.
pub const MEASURE_VERSION: u32 = 1;

/// The percentiles of L* that are kept, in order.
pub const L_PERCENTILES: [f32; 9] = [1.0, 5.0, 10.0, 25.0, 50.0, 75.0, 90.0, 95.0, 99.0];

/// A pixel counts as clipped white from this channel value (of 255).
const CLIP_FROM: u8 = 254;
/// Pixels below this L* are too dark for their colour to mean anything.
const COLOUR_MIN_L: f32 = 5.0;
/// The neutral test for the cast: chroma under this, L* between the two bounds.
const NEUTRAL_MAX_C: f32 = 25.0;
const MID_L_LO: f32 = 25.0;
const MID_L_HI: f32 = 90.0;
/// With less than this share of the picture neutral, the cast falls back to every mid-tone.
const NEUTRAL_MIN_SHARE: f32 = 0.01;

/// The colour half of a look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColourTargets {
    /// The cast: mean a* and b* of the neutral mid-tones (0, 0 is no cast; positive b* is yellow, positive a* magenta-red).
    pub cast_a: f32,
    pub cast_b: f32,
    /// Mean and 90th-percentile chroma C* of the pixels that are not near black.
    pub chroma_mean: f32,
    pub chroma_p90: f32,
}

/// The light half of a look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightTargets {
    /// L* at [`L_PERCENTILES`].
    pub lstar_p: [f32; 9],
    /// The share of pixels (0..1) that are clipped white.
    pub clip_white: f32,
    /// Mean L* inside the judged face, when there is one.
    pub face_lstar: Option<f32>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookTargets {
    pub colour: ColourTargets,
    pub light: LightTargets,
}

/// sRGB (8 bits per channel) to CIELAB, D65.
pub fn srgb8_to_lab(r: u8, g: u8, b: u8) -> [f32; 3] {
    let lin = |v: u8| -> f32 {
        let c = v as f32 / 255.0;
        if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (r, g, b) = (lin(r), lin(g), lin(b));
    let x = 0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b;
    let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175_0 * b;
    let z = 0.019_333_9 * r + 0.119_192_0 * g + 0.950_304_1 * b;
    let f = |t: f32| -> f32 {
        const D: f32 = 6.0 / 29.0;
        if t > D * D * D { t.cbrt() } else { t / (3.0 * D * D) + 4.0 / 29.0 }
    };
    let (fx, fy, fz) = (f(x / 0.950_47), f(y), f(z / 1.088_83));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// The `p`th percentile (0..100) of `sorted`, linear between neighbours.
fn percentile(sorted: &[f32], p: f32) -> f32 {
    if sorted.is_empty() {
        return 0.0;
    }
    let at = (p / 100.0) * (sorted.len() - 1) as f32;
    let (lo, hi) = (at.floor() as usize, at.ceil() as usize);
    sorted[lo] + (sorted[hi] - sorted[lo]) * (at - lo as f32)
}

/// Measure a picture: `rgb` is `w * h` pixels of sRGB, 3 bytes each, row by row. `face` is the judged face as a
/// rectangle `(x, y, w, h)` in fractions of the picture, if there is one.
pub fn measure(rgb: &[u8], w: u32, h: u32, face: Option<(f32, f32, f32, f32)>) -> LookTargets {
    let n = (w as usize) * (h as usize);
    assert!(rgb.len() >= n * 3, "{} bytes for {w} x {h}", rgb.len());
    let mut l_all: Vec<f32> = Vec::with_capacity(n);
    let mut chroma: Vec<f32> = Vec::with_capacity(n);
    let (mut neutral_a, mut neutral_b, mut neutral_w) = (0.0f64, 0.0f64, 0.0f64);
    let (mut mid_a, mut mid_b, mut mid_w) = (0.0f64, 0.0f64, 0.0f64);
    let mut neutral_count = 0usize;
    let mut clipped = 0usize;
    let (mut face_sum, mut face_n) = (0.0f64, 0usize);
    let face_px = face.map(|(fx, fy, fw, fh)| {
        let (x0, y0) = ((fx * w as f32).max(0.0) as u32, (fy * h as f32).max(0.0) as u32);
        let (x1, y1) = (((fx + fw) * w as f32).min(w as f32) as u32, ((fy + fh) * h as f32).min(h as f32) as u32);
        (x0, y0, x1, y1)
    });
    for y in 0..h {
        for x in 0..w {
            let i = (y as usize * w as usize + x as usize) * 3;
            let (r, g, b) = (rgb[i], rgb[i + 1], rgb[i + 2]);
            if r >= CLIP_FROM || g >= CLIP_FROM || b >= CLIP_FROM {
                clipped += 1;
            }
            let [l, a, bb] = srgb8_to_lab(r, g, b);
            l_all.push(l);
            if let Some((x0, y0, x1, y1)) = face_px {
                if x >= x0 && x < x1 && y >= y0 && y < y1 {
                    face_sum += l as f64;
                    face_n += 1;
                }
            }
            let c = (a * a + bb * bb).sqrt();
            if l >= COLOUR_MIN_L {
                chroma.push(c);
            }
            if (MID_L_LO..=MID_L_HI).contains(&l) {
                // how mid: 1 at L* 55, falling to 0 at the bounds
                let mid = 1.0 - ((l - 55.0).abs() / 35.0).min(1.0);
                // the fallback weighting: toward the less coloured
                let soft = 1.0 / (1.0 + c / 10.0);
                mid_a += (a * mid * soft) as f64;
                mid_b += (bb * mid * soft) as f64;
                mid_w += (mid * soft) as f64;
                if c < NEUTRAL_MAX_C {
                    let wgt = (1.0 - c / NEUTRAL_MAX_C) * mid;
                    neutral_a += (a * wgt) as f64;
                    neutral_b += (bb * wgt) as f64;
                    neutral_w += wgt as f64;
                    neutral_count += 1;
                }
            }
        }
    }
    let (cast_a, cast_b) = if n > 0 && neutral_count as f32 / n as f32 >= NEUTRAL_MIN_SHARE && neutral_w > 0.0 {
        ((neutral_a / neutral_w) as f32, (neutral_b / neutral_w) as f32)
    } else if mid_w > 0.0 {
        ((mid_a / mid_w) as f32, (mid_b / mid_w) as f32)
    } else {
        (0.0, 0.0)
    };
    l_all.sort_unstable_by(|a, b| a.total_cmp(b));
    chroma.sort_unstable_by(|a, b| a.total_cmp(b));
    let mut lstar_p = [0.0f32; 9];
    for (slot, p) in lstar_p.iter_mut().zip(L_PERCENTILES) {
        *slot = percentile(&l_all, p);
    }
    let chroma_mean = if chroma.is_empty() { 0.0 } else { (chroma.iter().map(|&c| c as f64).sum::<f64>() / chroma.len() as f64) as f32 };
    LookTargets {
        colour: ColourTargets { cast_a, cast_b, chroma_mean, chroma_p90: percentile(&chroma, 90.0) },
        light: LightTargets {
            lstar_p,
            clip_white: if n == 0 { 0.0 } else { clipped as f32 / n as f32 },
            face_lstar: (face_n > 0).then(|| (face_sum / face_n as f64) as f32),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture of one colour.
    fn flat(w: u32, h: u32, c: [u8; 3]) -> Vec<u8> {
        (0..w * h).flat_map(|_| c).collect()
    }

    fn near(a: f32, b: f32, tol: f32, what: &str) {
        assert!((a - b).abs() <= tol, "{what}: {a} vs {b} (tolerance {tol})");
    }

    /// The conversion is the standard one: published CIELAB values (D65) for the sRGB primaries and white.
    #[test]
    fn srgb_to_lab_matches_the_published_values() {
        let [l, a, b] = srgb8_to_lab(255, 255, 255);
        near(l, 100.0, 0.05, "white L*");
        near(a, 0.0, 0.05, "white a*");
        near(b, 0.0, 0.05, "white b*");
        let [l, a, b] = srgb8_to_lab(255, 0, 0);
        near(l, 53.24, 0.1, "red L*");
        near(a, 80.09, 0.2, "red a*");
        near(b, 67.20, 0.2, "red b*");
        let [l, a, b] = srgb8_to_lab(0, 0, 0);
        near(l, 0.0, 0.05, "black L*");
        near(a, 0.0, 0.05, "black a*");
        near(b, 0.0, 0.05, "black b*");
        // sRGB 119 grey is L* 50 (the middle of the scale).
        near(srgb8_to_lab(119, 119, 119)[0], 50.0, 0.3, "grey L*");
    }

    /// A grey card at a known tone: every percentile is that tone, no cast, no colour, nothing clipped.
    #[test]
    fn a_grey_card_measures_as_its_own_tone_and_no_colour() {
        let t = measure(&flat(32, 32, [119, 119, 119]), 32, 32, None);
        for p in t.light.lstar_p {
            near(p, 50.0, 0.3, "L* percentile");
        }
        near(t.colour.cast_a, 0.0, 0.05, "cast a*");
        near(t.colour.cast_b, 0.0, 0.05, "cast b*");
        near(t.colour.chroma_mean, 0.0, 0.05, "chroma");
        assert_eq!(t.light.clip_white, 0.0);
        assert_eq!(t.light.face_lstar, None);
    }

    /// A cast is read off the neutral pixels, not off the colourful ones: half a grey-ish card with a warm tint, half a
    /// strongly red patch. The cast is the card's; the colour strength is both's.
    #[test]
    fn the_cast_comes_from_the_neutral_pixels_and_the_strength_from_all() {
        let warm = [135u8, 120, 105]; // a warm grey: b* positive, a* a little positive
        let [_, wa, wb] = srgb8_to_lab(warm[0], warm[1], warm[2]);
        let mut px = flat(32, 16, warm);
        px.extend(flat(32, 16, [255, 0, 0]));
        let t = measure(&px, 32, 32, None);
        near(t.colour.cast_a, wa, 0.2, "cast a*");
        near(t.colour.cast_b, wb, 0.2, "cast b*");
        assert!(t.colour.cast_b > 5.0, "a warm card reads warm: b* {}", t.colour.cast_b);
        // p90 is the red patch's chroma (104.55); the mean is half of it plus half the card's.
        near(t.colour.chroma_p90, 104.55, 0.5, "chroma p90");
        let card_c = (wa * wa + wb * wb).sqrt();
        near(t.colour.chroma_mean, (104.55 + card_c) / 2.0, 0.5, "chroma mean");
    }

    /// With nothing neutral at all, the cast falls back to every mid-tone, weighted toward the less coloured.
    #[test]
    fn a_picture_with_nothing_neutral_still_has_a_cast() {
        let t = measure(&flat(16, 16, [200, 90, 60]), 16, 16, None);
        let [l, a, b] = srgb8_to_lab(200, 90, 60);
        assert!((MID_L_LO..=MID_L_HI).contains(&l));
        near(t.colour.cast_a, a, 0.1, "cast a*");
        near(t.colour.cast_b, b, 0.1, "cast b*");
    }

    /// A warmer copy of a picture reads warmer, a magenta one reads more magenta, and and the same tint stays warm at another brightness.
    #[test]
    fn the_cast_follows_the_colour_and_not_the_brightness() {
        let card = |c: [u8; 3]| measure(&flat(16, 16, c), 16, 16, None).colour;
        let base = card([128, 128, 128]);
        let warm = card([150, 128, 104]);
        let magenta = card([150, 118, 150]);
        assert!(warm.cast_b > base.cast_b + 5.0, "warm {warm:?} base {base:?}");
        assert!(magenta.cast_a > base.cast_a + 5.0, "magenta {magenta:?} base {base:?}");
        let bright_warm = card([180, 164, 140]);
        let dim_warm = card([100, 90, 78]);
        assert!(bright_warm.cast_b > 5.0 && dim_warm.cast_b > 5.0, "warm at two brightnesses: {bright_warm:?} {dim_warm:?}");
    }

    /// A ramp from black to white spreads the L* percentiles evenly; they never go down.
    #[test]
    fn a_ramp_spreads_the_percentiles_evenly() {
        let (w, h) = (256u32, 4u32);
        let px: Vec<u8> = (0..h).flat_map(|_| (0..w).flat_map(|x| [x as u8; 3])).collect();
        let t = measure(&px, w, h, None);
        assert!(t.light.lstar_p.windows(2).all(|p| p[1] >= p[0]), "{:?}", t.light.lstar_p);
        near(t.light.lstar_p[4], srgb8_to_lab(127, 127, 127)[0], 1.5, "the median of a ramp");
        assert!(t.light.lstar_p[0] < 5.0 && t.light.lstar_p[8] > 95.0, "{:?}", t.light.lstar_p);
    }

    /// The clipped-white share is the share of near-white pixels.
    #[test]
    fn the_clipped_share_is_counted() {
        let mut px = flat(20, 10, [255, 255, 255]);
        px.extend(flat(20, 40, [90, 90, 90]));
        near(measure(&px, 20, 50, None).light.clip_white, 0.2, 1e-6, "clipped share");
        assert_eq!(measure(&flat(8, 8, [250, 250, 250]), 8, 8, None).light.clip_white, 0.0);
    }

    /// The judged face's mean L* is the mean inside its rectangle and nothing else.
    #[test]
    fn the_face_is_measured_inside_its_rectangle_only() {
        // left half dark, right half light; the face is on the right.
        let mut px = Vec::new();
        for _ in 0..16 {
            for x in 0..32 {
                px.extend(if x < 16 { [40u8; 3] } else { [200u8; 3] });
            }
        }
        let t = measure(&px, 32, 16, Some((0.5, 0.0, 0.5, 1.0)));
        near(t.light.face_lstar.unwrap(), srgb8_to_lab(200, 200, 200)[0], 0.2, "face L*");
        let none = measure(&px, 32, 16, Some((2.0, 2.0, 0.1, 0.1)));
        assert_eq!(none.light.face_lstar, None, "a rectangle off the picture holds no pixel");
    }

    /// The picture's size does not matter, only its content: the same flat colour at two sizes measures the same.
    #[test]
    fn size_does_not_change_the_measure() {
        let a = measure(&flat(8, 8, [150, 120, 100]), 8, 8, None);
        let b = measure(&flat(64, 40, [150, 120, 100]), 64, 40, None);
        assert_eq!(a, b);
    }
}
