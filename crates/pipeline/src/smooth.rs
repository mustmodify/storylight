//! Smooth (#907): a mask local that flattens the broad, low-frequency luminance of what the mask selects (creases and ridges in a paper
//! backdrop, from about 5 to 300 px at 1440 px wide) and keeps the grain, the colour and the large-scale falloff of the light.
//! Ported from C:\Users\jw\photo-tools\floor_smooth.py, which JW tried on a studio floor ("that worked pretty well").
//!
//! The work is a FIELD on a coarse grid (the GPU builds the same field in smooth.wgsl; this is its CPU twin, and what its parity test compares
//! against), then one gain per pixel in the display shader:
//!
//! ```text
//! gain = 2^-((log2 L_small - field.large) * field.weight)       (L_small: the pixel's luminance blurred to about 5 px)
//! ```
//!
//! which is `L_new = L - (L_small - L_large) * M` of the prototype, in log luminance. The field's two numbers per texel:
//!   * `large`: log2 of the LIT mask pixels' luminance, a normalised Gaussian of sigma 300 px (at 1440 wide): blurred with the mask's own weight, so
//!     only selected, lit pixels feed it and the frame's edge adds nothing (zero padding, divided by the weight that was there);
//!   * `weight` (M): the lit mask's weight feathered out (sigma 20 px), the mask's strength included. A feather that reaches the frame's
//!     edge stays up there (the edge is replicated), so the bottom of the frame is not left with a band that is not smoothed.
//! Cast shadows are kept: a pixel is LIT when its 8 px blur is not more than [`LIT_DROP_EV`] under the broad level of the mask; shadows neither feed
//! `large` nor get any weight. (The prototype used the mask's median for the broad level; the broad level of a first normalised blur does the
//! same without a median on the GPU.)
//! The creases right under the subject are left alone by the MASK, not here: the mask is the AI subject inverted, eroded by a margin (JW's
//! third constraint); this module takes the weight image as it is.

/// Sigma of the broad blur, in pixels at 1440 wide (the prototype's `--large`): ridges up to this size are flattened.
pub const SIGMA_LARGE: f32 = 300.0;
/// Sigma of the small blur, in pixels at 1440 wide (the prototype's `--small`): detail under this (grain) is kept.
pub const SIGMA_SMALL: f32 = 5.0;
/// Sigma that feathers the weight out, in pixels at 1440 wide.
pub const SIGMA_FEATHER: f32 = 20.0;
/// Sigma of the blur that the lit test looks at, in pixels at 1440 wide.
pub const SIGMA_LIT: f32 = 8.0;
/// A pixel is a cast shadow when its blurred luminance is this many EV under the mask's broad level (the prototype: 20 of 255 L*, about half an EV).
pub const LIT_DROP_EV: f32 = 0.5;
/// The coarse grid's long side, in texels, the field is built at.
pub const FIELD_SIDE: u32 = 256;
/// The reference width the sigmas are given at.
pub const REFERENCE_WIDTH: f32 = 1440.0;
/// A weight under this is outside the mask.
pub const WEIGHT_MIN: f32 = 0.02;

/// The field of one photo: `w` x `h` texels, `large[i]` the log2 of the broad luminance, `weight[i]` M in 0..1.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub w: usize,
    pub h: usize,
    pub large: Vec<f32>,
    pub weight: Vec<f32>,
}

/// The sigmas in texels of a reference sigma (across, down), for a `w` x `h` grid that is the WHOLE picture, whose own aspect (width over height) is
/// `aspect`: the reference sigmas are for a picture 1440 wide, and a texel covers `picture width / w` pixels across but `picture height / h` down.
pub fn sigma_texels(reference: f32, w: usize, h: usize, aspect: f32) -> (f32, f32) {
    (reference * w as f32 / REFERENCE_WIDTH, reference * h as f32 * aspect / REFERENCE_WIDTH)
}

/// A separable Gaussian over `ch` interleaved channels of a `w` x `h` plane. `edge`: replicate the frame's edge (true) or treat outside as zero
/// (false, for the weighted sums that are divided by their weight afterwards).
fn kernel(sigma: f32) -> Vec<f32> {
    let r = (sigma * 3.0).ceil() as i64;
    let k: Vec<f32> = (-r..=r).map(|d| (-(d * d) as f32 / (2.0 * sigma * sigma)).exp()).collect();
    let norm: f32 = k.iter().sum();
    k.iter().map(|v| v / norm).collect()
}

fn blur(src: &[f32], ch: usize, w: usize, h: usize, sigma: (f32, f32), replicate: bool) -> Vec<f32> {
    let (kx, ky) = (if sigma.0 < 0.3 { vec![1.0] } else { kernel(sigma.0) }, if sigma.1 < 0.3 { vec![1.0] } else { kernel(sigma.1) });
    let at = |x: i64, y: i64, c: usize, buf: &[f32]| -> f32 {
        let (xi, yi) = if replicate { (x.clamp(0, w as i64 - 1), y.clamp(0, h as i64 - 1)) } else { (x, y) };
        if xi < 0 || yi < 0 || xi >= w as i64 || yi >= h as i64 {
            0.0
        } else {
            buf[(yi as usize * w + xi as usize) * ch + c]
        }
    };
    let mut tmp = vec![0.0f32; src.len()];
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            for c in 0..ch {
                let mut s = 0.0;
                let r = (kx.len() / 2) as i64;
                for (i, kv) in kx.iter().enumerate() {
                    s += kv * at(x + i as i64 - r, y, c, src);
                }
                tmp[(y as usize * w + x as usize) * ch + c] = s;
            }
        }
    }
    let mut out = vec![0.0f32; src.len()];
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            for c in 0..ch {
                let mut s = 0.0;
                let r = (ky.len() / 2) as i64;
                for (i, kv) in ky.iter().enumerate() {
                    s += kv * at(x, y + i as i64 - r, c, &tmp);
                }
                out[(y as usize * w + x as usize) * ch + c] = s;
            }
        }
    }
    out
}

/// The field of a photo: `lum` its linear luminance and `weight` the mask's weight (alpha times the Smooth strength, 0..1), both `w` x `h` on the
/// coarse grid; `aspect` is the picture's width over its height (the grid is the whole picture, whatever its shape).
pub fn field(lum: &[f32], weight: &[f32], w: usize, h: usize, aspect: f32) -> Field {
    let n = w * h;
    assert!(lum.len() == n && weight.len() == n);
    let s_large = sigma_texels(SIGMA_LARGE, w, h, aspect);
    let s_lit = sigma_texels(SIGMA_LIT, w, h, aspect);
    let s_feather = sigma_texels(SIGMA_FEATHER, w, h, aspect);
    let lum: Vec<f32> = lum.iter().map(|v| v.max(1e-5)).collect();
    let core0: Vec<f32> = weight.iter().map(|v| if *v >= WEIGHT_MIN { v.clamp(0.0, 1.0) } else { 0.0 }).collect();
    // 1. the broad level of everything the mask selects (a first normalised blur)
    let mut nd = vec![0.0f32; n * 2];
    for i in 0..n {
        nd[i * 2] = lum[i] * core0[i];
        nd[i * 2 + 1] = core0[i];
    }
    let first = blur(&nd, 2, w, h, s_large, false);
    // 2. lit: the pixel's own 8 px blur is not a cast shadow's depth under that broad level
    let near = blur(&lum, 1, w, h, s_lit, true);
    let mut lit_nd = vec![0.0f32; n * 2];
    let mut core = vec![0.0f32; n];
    for i in 0..n {
        if core0[i] <= 0.0 {
            continue;
        }
        let broad = if first[i * 2 + 1] > 1e-4 { first[i * 2] / first[i * 2 + 1] } else { lum[i] };
        let lit = (near[i] / broad.max(1e-5)).log2() > -LIT_DROP_EV;
        if lit {
            core[i] = core0[i];
            lit_nd[i * 2] = lum[i] * core[i];
            lit_nd[i * 2 + 1] = core[i];
        }
    }
    // 3. the broad luminance of the lit mask pixels, and the feathered weight
    let broad = blur(&lit_nd, 2, w, h, s_large, false);
    let m = blur(&core, 1, w, h, s_feather, true);
    let mut large = vec![0.0f32; n];
    for i in 0..n {
        large[i] = if broad[i * 2 + 1] > 1e-4 { (broad[i * 2] / broad[i * 2 + 1]).max(1e-5).log2() } else { lum[i].log2() };
    }
    Field { w, h, large, weight: m.iter().map(|v| v.clamp(0.0, 1.0)).collect() }
}

/// The gain the display shader multiplies a pixel by: `small_log` the log2 of its luminance blurred to [`SIGMA_SMALL`], `large` and `weight` the
/// field there.
pub fn gain(small_log: f32, large: f32, weight: f32) -> f32 {
    (-(small_log - large) * weight).exp2()
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 256;
    const H: usize = 170;

    /// A paper floor, lower two thirds of the frame: a gentle falloff, creases (sinusoids, wavelength 30 to 90 px at 1440 wide, 0.12 EV deep), grain
    /// (a per-pixel pattern, 0.04 EV) and a cast shadow (a soft dark patch, -1.2 EV). The weight image is the floor, 1 inside, 0 above.
    fn scene() -> (Vec<f32>, Vec<f32>, Vec<f32>) {
        let s = W as f32 / 1440.0;
        let (mut lum, mut weight, mut clean) = (vec![0.0; W * H], vec![0.0; W * H], vec![0.0; W * H]);
        for y in 0..H {
            for x in 0..W {
                let (fx, fy) = (x as f32 / s, y as f32 / s); // reference pixels
                let falloff = -0.6 * (x as f32 / W as f32); // EV, a broad light falloff
                let crease = 0.12 * ((fx / 40.0).sin() + (fy / 70.0 + fx / 130.0).sin() * 0.7);
                let grain = 0.04 * (((x * 7 + y * 13) % 5) as f32 / 2.0 - 1.0);
                let (cx, cy) = (W as f32 * 0.7, H as f32 * 0.78);
                let d = (((x as f32 - cx) / 26.0).powi(2) + ((y as f32 - cy) / 14.0).powi(2)).sqrt();
                let shadow = -1.2 * (1.0 - (d / 1.0).min(1.0)).max(0.0);
                let ev = falloff + crease + grain + shadow;
                lum[y * W + x] = 0.4 * ev.exp2();
                clean[y * W + x] = 0.4 * (falloff + shadow).exp2();
                weight[y * W + x] = if y as f32 / H as f32 > 0.30 { 1.0 } else { 0.0 };
            }
        }
        (lum, weight, clean)
    }

    /// The photo after Smooth, by the twin: each luminance by the gain with its own small blur (a 5 px blur of the scene).
    fn smoothed(lum: &[f32], weight: &[f32]) -> Vec<f32> {
        let f = field(lum, weight, W, H, W as f32 / H as f32);
        let small = blur(lum, 1, W, H, sigma_texels(SIGMA_SMALL, W, H, W as f32 / H as f32), true);
        (0..W * H).map(|i| lum[i] * gain(small[i].log2(), f.large[i], f.weight[i])).collect()
    }

    fn spread(v: &[f32], from_y: usize, to_y: usize, x0: usize, x1: usize) -> f32 {
        let mut vals = vec![];
        for y in from_y..to_y {
            for x in x0..x1 {
                vals.push(v[y * W + x].log2());
            }
        }
        let mean = vals.iter().sum::<f32>() / vals.len() as f32;
        (vals.iter().map(|a| (a - mean) * (a - mean)).sum::<f32>() / vals.len() as f32).sqrt()
    }

    #[test]
    fn creases_go_and_grain_falloff_and_shadow_stay() {
        let (lum, weight, clean) = scene();
        let out = smoothed(&lum, &weight);
        // creases: compare the deviation from the clean (falloff + shadow only) scene, in EV, over the lit floor left of the shadow
        let dev = |v: &[f32]| -> f32 {
            let mut s = 0.0;
            let mut n = 0.0;
            for y in 70..150 {
                for x in 20..120 {
                    let d = v[y * W + x].log2() - clean[y * W + x].log2();
                    s += d * d;
                    n += 1.0;
                }
            }
            (s / n).sqrt()
        };
        let (before, after) = (dev(&lum), dev(&out));
        assert!(after < before * 0.55, "creases and grain-free ridges drop by about half or more: {before} -> {after}");
        // the grain is the 5 px detail: its own spread stays (measured on the high-pass of both)
        let hp = |v: &[f32]| -> f32 {
            let lo = blur(v, 1, W, H, (1.6, 1.6), true);
            let mut s = 0.0;
            let mut n = 0.0;
            for y in 70..150 {
                for x in 20..120 {
                    let d = v[y * W + x].log2() - lo[y * W + x].log2();
                    s += d * d;
                    n += 1.0;
                }
            }
            (s / n).sqrt()
        };
        assert!(hp(&out) > hp(&lum) * 0.9, "the grain stays: {} -> {}", hp(&lum), hp(&out));
        // the broad falloff stays: left to right the mean level still falls by about the same
        let level = |v: &[f32], x0: usize, x1: usize| -> f32 { (70..150).map(|y| (x0..x1).map(|x| v[y * W + x].log2()).sum::<f32>()).sum::<f32>() / (80.0 * (x1 - x0) as f32) };
        let fall_before = level(&lum, 10, 40) - level(&lum, 200, 240);
        let fall_after = level(&out, 10, 40) - level(&out, 200, 240);
        assert!((fall_after - fall_before).abs() < 0.12, "falloff kept: {fall_before} -> {fall_after}");
        // the cast shadow stays: its darkest centre moves by well under a tenth of its depth
        let (cx, cy) = (W * 7 / 10, H * 78 / 100);
        let depth_before = lum[cy * W + cx].log2() - lum[cy * W + cx - 60].log2();
        let depth_after = out[cy * W + cx].log2() - out[cy * W + cx - 60].log2();
        assert!((depth_after - depth_before).abs() < 0.2 * depth_before.abs().max(0.2), "the shadow is kept: {depth_before} -> {depth_after}");
    }

    #[test]
    fn nothing_outside_the_mask_changes() {
        let (lum, weight, _) = scene();
        let out = smoothed(&lum, &weight);
        // the upper quarter, far from the feather (20 px at 1440 is about 4 texels)
        for y in 0..(H * 20 / 100) {
            for x in 0..W {
                assert!((out[y * W + x] / lum[y * W + x] - 1.0).abs() < 1e-4, "({x},{y}) changed outside the mask");
            }
        }
    }

    #[test]
    fn a_strength_of_zero_is_the_identity_and_half_is_between() {
        let (lum, weight, _) = scene();
        let zero = smoothed(&lum, &weight.iter().map(|_| 0.0).collect::<Vec<_>>());
        assert!(zero.iter().zip(&lum).all(|(a, b)| (a / b - 1.0).abs() < 1e-6));
        let half = smoothed(&lum, &weight.iter().map(|w| w * 0.5).collect::<Vec<_>>());
        let full = smoothed(&lum, &weight);
        let s = |v: &[f32]| spread(v, 70, 150, 20, 120);
        assert!(s(&full) < s(&half) && s(&half) < s(&lum), "{} {} {}", s(&lum), s(&half), s(&full));
    }

    #[test]
    fn the_bottom_edge_of_the_frame_is_smoothed_like_the_rest_of_the_floor() {
        // the prototype left a smudge along the bottom of the frame: the last rows must be flattened as much as rows well inside
        let (lum, weight, clean) = scene();
        let out = smoothed(&lum, &weight);
        let dev = |v: &[f32], y0: usize, y1: usize| -> f32 {
            let mut s = 0.0;
            let mut n = 0.0;
            for y in y0..y1 {
                for x in 20..120 {
                    let d = v[y * W + x].log2() - clean[y * W + x].log2();
                    s += d * d;
                    n += 1.0;
                }
            }
            (s / n).sqrt()
        };
        let (edge, inside) = (dev(&out, H - 4, H), dev(&out, H - 40, H - 36));
        let (edge_before, inside_before) = (dev(&lum, H - 4, H), dev(&lum, H - 40, H - 36));
        assert!(edge / edge_before < inside / inside_before + 0.25, "the bottom edge keeps its ridges: {edge_before}->{edge} against {inside_before}->{inside}");
        assert!(edge < edge_before * 0.8, "{edge_before} -> {edge}");
    }

    #[test]
    fn an_empty_mask_gives_a_neutral_field() {
        let lum = vec![0.3f32; W * H];
        let f = field(&lum, &vec![0.0; W * H], W, H, W as f32 / H as f32);
        assert!(f.weight.iter().all(|w| *w == 0.0));
    }
}
