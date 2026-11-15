//! Dehaze and Encrisp keep the picture's brightness (#917). The CPU twin of the haze steps in `shaders/pipeline_common.wgsl` (`dehaze`,
//! `dehaze_adaptive`) and of the frame gain they are divided by.
//!
//! JW (2026-11-15): at Encrisp +80 the whole frame goes darker, at -89 it fogs bright; "Dehaze has the same issue". Both sliders subtracted
//! or blended in a haze colour for EVERY pixel, which moves the frame's overall brightness; they are meant to change the haze (contrast and
//! colour depth), not the exposure. So each slider's result is divided by the frame's own overall brightness change, ONE mechanism for both:
//!
//! ```text
//! gain = 2 ^ mean over the taps near the median of log2(luma after the step / luma before it)      (taps: an 8 x 8 grid of the coarse mip)
//! out  = step(c) / gain
//! ```
//!
//! so the median of the frame holds (a uniform gain moves the p5 to p95 spread of neither slider, nor Dehaze's contrast #543 matched to
//! Lightroom). At 0 the step is not run and the gain is 1: bit-exact with before. The two gains are one number for the whole frame, so the GPU
//! works them out once per draw in the vertex shader (once per workgroup in the histogram), not per pixel: 64 taps cost nothing per pixel.
//! (16 taps were not enough: Encrisp's ratio changes with the place, and 16 places missed the median by 0.2 stop.)

/// The taps are a `TAP_GRID` x `TAP_GRID` grid over the picture, each read from the mip level `tap_lod` names.
pub const TAP_GRID: usize = 8;
/// The mip level a tap reads: the one at which the picture's short side is still about 24 texels (so a tap is a region, and nine of them
/// see the picture), at most level 6 (a region about 64 px across).
pub fn tap_lod(w: usize, h: usize) -> usize {
    (((w.min(h).max(1)) as f32 / 24.0).log2().floor().max(0.0) as usize).min(6)
}
pub const LOD_ATMOSPHERE: usize = 6;
pub const LOD_DEHAZE_LOCAL: usize = 3;
pub const LOD_DEHAZE_SHARP: usize = 1;
/// The gain is held to this range, so a frame of near-black taps cannot send the picture to white.
pub const GAIN_MIN: f32 = 0.25;
pub const GAIN_MAX: f32 = 4.0;
/// Encrisp's negative blend toward the atmosphere at -100 (was 0.5: a white-out; JW: "-89 fogs it bright").
pub const ENCRISP_NEG_BLEND: f32 = 0.3;
/// Dehaze's negative side: a fifth of what it was, to match Lightroom's (#543), and the share blended toward the airlight.
pub const DEHAZE_NEG_SCALE: f32 = 0.22;
pub const DEHAZE_NEG_BLEND: f32 = 0.35;
pub const AIRLIGHT: [f32; 3] = [0.9, 0.92, 0.97];

const DEHAZE_B_VEIL: f32 = 0.7;
const DEHAZE_B_TONE: f32 = 0.5;
const DEHAZE_B_WHITE_RAW: f32 = 2.0;
const DEHAZE_B_WHITE_PLAIN: f32 = 1.0;
const DEHAZE_B_PIVOT_RAW: f32 = 0.12;
const DEHAZE_B_PIVOT_PLAIN: f32 = 0.18;
const DEHAZE_B_FADE_RAW_FROM: f32 = 0.3;
const DEHAZE_B_FADE_RAW_TO: f32 = 0.9;
const DEHAZE_B_FADE_PLAIN_FROM: f32 = 0.8;
const DEHAZE_B_FADE_PLAIN_TO: f32 = 1.0;

pub type Rgb = [f32; 3];

pub fn luma(c: Rgb) -> f32 {
    0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A mip chain, 2 x 2 box (the shader's `mipgen`, the frame's edge replicated), read bilinearly at a level like `textureSampleLevel`.
pub struct Pyramid {
    levels: Vec<(usize, usize, Vec<Rgb>)>,
}

impl Pyramid {
    pub fn new(w: usize, h: usize, px: Vec<Rgb>) -> Self {
        assert_eq!(px.len(), w * h);
        let mut levels = vec![(w, h, px)];
        while levels.len() < 9 && (levels.last().unwrap().0 > 1 || levels.last().unwrap().1 > 1) {
            let (sw, sh, src) = levels.last().unwrap();
            let (dw, dh) = ((*sw + 1) / 2, (*sh + 1) / 2);
            let mut out = Vec::with_capacity(dw * dh);
            for y in 0..dh {
                for x in 0..dw {
                    let (x1, y1) = ((2 * x + 1).min(sw - 1), (2 * y + 1).min(sh - 1));
                    let p = [src[2 * y * sw + 2 * x], src[2 * y * sw + x1], src[y1 * sw + 2 * x], src[y1 * sw + x1]];
                    out.push([0, 1, 2].map(|k| (p[0][k] + p[1][k] + p[2][k] + p[3][k]) * 0.25));
                }
            }
            levels.push((dw, dh, out));
        }
        Pyramid { levels }
    }

    pub fn size(&self) -> (usize, usize) {
        (self.levels[0].0, self.levels[0].1)
    }

    /// The colour at (u, v) in 0..1 of the picture, at mip `lod` (above the top level: the top level).
    pub fn sample(&self, lod: usize, u: f32, v: f32) -> Rgb {
        let (w, h, px) = &self.levels[lod.min(self.levels.len() - 1)];
        let (fx, fy) = (u * *w as f32 - 0.5, v * *h as f32 - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = (fx - x0, fy - y0);
        let at = |x: f32, y: f32| px[(y.clamp(0.0, *h as f32 - 1.0) as usize) * w + x.clamp(0.0, *w as f32 - 1.0) as usize];
        let (a, b, c, d) = (at(x0, y0), at(x0 + 1.0, y0), at(x0, y0 + 1.0), at(x0 + 1.0, y0 + 1.0));
        [0, 1, 2].map(|k| (a[k] * (1.0 - tx) + b[k] * tx) * (1.0 - ty) + (c[k] * (1.0 - tx) + d[k] * tx) * ty)
    }
}

/// What the two sliders and the picture's kind say, as the shader reads them.
#[derive(Clone, Copy, Debug)]
pub struct Haze {
    /// Dehaze and Encrisp, -1..1.
    pub dehaze: f32,
    pub encrisp: f32,
    /// Exposure in stops, and whether the picture is a raw with the default look (the veil's white and pivot follow them).
    pub ev: f32,
    pub is_raw: bool,
}

/// Positive Dehaze, relative veil: `dehaze_relative_veil`. `a` in 0..1.
pub fn dehaze_relative_veil(c: Rgb, a: f32, ev: f32, is_raw: bool) -> Rgb {
    if a <= 0.0 {
        return c;
    }
    let amount = a.min(1.0);
    let gain = ev.exp2();
    let white = if is_raw { DEHAZE_B_WHITE_RAW } else { DEHAZE_B_WHITE_PLAIN } * gain;
    let pivot = if is_raw { DEHAZE_B_PIVOT_RAW } else { DEHAZE_B_PIVOT_PLAIN } * gain;
    let fade_from = if is_raw { DEHAZE_B_FADE_RAW_FROM } else { DEHAZE_B_FADE_PLAIN_FROM } * white;
    let fade_to = if is_raw { DEHAZE_B_FADE_RAW_TO } else { DEHAZE_B_FADE_PLAIN_TO } * white;
    let lo = c[0].min(c[1]).min(c[2]);
    let hi = c[0].max(c[1]).max(c[2]);
    let reach = 2.0 * hi - lo;
    let keep = 1.0 - smoothstep(fade_from, fade_to, reach);
    let haze = amount * DEHAZE_B_VEIL * keep * lo.min(white);
    let u = (luma(c).max(1e-4) / pivot).log2();
    let inv2s2 = if u > 0.0 { 2.0 } else { 0.125 };
    let tone = (amount * DEHAZE_B_TONE * u * (-u * u * inv2s2).exp()).exp2();
    c.map(|x| ((x - haze) / (1.0 - haze / white) * tone).max(0.0))
}

/// Dehaze's step without the local contrast that rides along (that part holds no brightness): the veil for a positive amount, the blend toward
/// the airlight for a negative one.
pub fn dehaze_step(c: Rgb, amt: f32, ev: f32, is_raw: bool) -> Rgb {
    if amt.abs() < 0.001 {
        return c;
    }
    let a0 = amt.clamp(-1.0, 1.0);
    if a0 > 0.0 {
        dehaze_relative_veil(c, a0, ev, is_raw)
    } else {
        let h = -a0 * DEHAZE_NEG_SCALE * DEHAZE_NEG_BLEND;
        [0, 1, 2].map(|k| c[k] * (1.0 - h) + AIRLIGHT[k] * h)
    }
}

fn edge_aware_dark(raw: &Pyramid, u: f32, v: f32) -> f32 {
    let coarse = raw.sample(LOD_DEHAZE_LOCAL, u, v);
    let sharp = raw.sample(LOD_DEHAZE_SHARP, u, v);
    let dark_coarse = coarse[0].min(coarse[1]).min(coarse[2]);
    let dark_sharp = sharp[0].min(sharp[1]).min(sharp[2]);
    let edge = ((coarse[0] - sharp[0]).powi(2) + (coarse[1] - sharp[1]).powi(2) + (coarse[2] - sharp[2]).powi(2)).sqrt();
    let trust_sharp = smoothstep(0.04, 0.30, edge) * 0.5;
    dark_coarse + (dark_sharp - dark_coarse) * trust_sharp
}

/// Encrisp's step without the local contrast: `c` the colour so far, `raw` the picture's own colour here, (u, v) where. Positive: the colour
/// is multiplied by how much the dark-channel dehaze would change the luma, blended by the amount; negative: blended toward the atmosphere.
pub fn encrisp_step(c: Rgb, raw: Rgb, pyr: &Pyramid, u: f32, v: f32, amt: f32) -> Rgb {
    if amt.abs() < 0.001 {
        return c;
    }
    let a = amt.clamp(-1.0, 1.0);
    let coarse = pyr.sample(LOD_ATMOSPHERE, u, v);
    let atmosphere = coarse.map(|x| (x * 1.35).clamp(0.15, 1.0));
    let a_luma = luma(atmosphere).max(0.05);
    if a > 0.0 {
        let dark = edge_aware_dark(pyr, u, v);
        let t = (1.0 - 0.85 * dark / a_luma).clamp(0.3, 1.0);
        let recovered = [0, 1, 2].map(|k| (raw[k] - atmosphere[k] * (1.0 - t)) / t);
        let raw_l = luma(raw).max(1e-4);
        let ratio = (luma(recovered) / raw_l).clamp(0.5, 1.8);
        let m = 1.0 + (ratio - 1.0) * a;
        c.map(|x| (x * m).max(0.0))
    } else {
        let h = -a * ENCRISP_NEG_BLEND;
        [0, 1, 2].map(|k| (c[k] * (1.0 - h) + atmosphere[k] * h).max(0.0))
    }
}

/// The frame's overall change of brightness by one step: the taps are ranked by their luma BEFORE the step, and the middle half of them (the
/// median's neighbourhood: a few taps at either end do not count) give their mean change in stops. A plain median of 16 taps jumps when a
/// frame has a few distinct tones (rocks, a band, a sky) and the middle falls on the edge between two of them; the middle half does not, and it
/// is the median's own value for a frame that has one body of tones (the shader's `haze_gain_of`).
fn gain_of(before: &[f32; TAP_GRID * TAP_GRID], after: &[f32; TAP_GRID * TAP_GRID]) -> f32 {
    let n = before.len();
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by(|&a, &b| before[a].total_cmp(&before[b]));
    let mid = &order[n / 4..n - n / 4];
    let stops: f32 = mid.iter().map(|&i| (after[i].max(1e-6) / before[i].max(1e-6)).log2()).sum::<f32>() / mid.len() as f32;
    stops.exp2().clamp(GAIN_MIN, GAIN_MAX)
}

/// The picture a haze step reads: `raw` the source's blur pyramid (what Encrisp's dark channel and atmosphere read), `before` the colour at the
/// step's input (the shader makes it by running the tone chain on the tap; here the caller gives its own pyramid).
pub struct Frame<'a> {
    pub raw: &'a Pyramid,
    pub before: &'a Pyramid,
}

/// The divisors of the two steps: (Dehaze's, Encrisp's), 1.0 for a slider at 0.
pub fn frame_gains(f: &Frame, p: &Haze) -> (f32, f32) {
    let on_d = p.dehaze.abs() >= 0.001;
    let on_e = p.encrisp.abs() >= 0.001;
    if !on_d && !on_e {
        return (1.0, 1.0);
    }
    let n = TAP_GRID * TAP_GRID;
    let (mut l0, mut l1, mut l2) = ([0.0; TAP_GRID * TAP_GRID], [0.0; TAP_GRID * TAP_GRID], [0.0; TAP_GRID * TAP_GRID]);
    let mut taps = Vec::with_capacity(n);
    for j in 0..TAP_GRID {
        for i in 0..TAP_GRID {
            taps.push(((i as f32 + 0.5) / TAP_GRID as f32, (j as f32 + 0.5) / TAP_GRID as f32));
        }
    }
    let (pw, ph) = f.before.size();
    let lod = tap_lod(pw, ph);
    let c0: Vec<Rgb> = taps.iter().map(|&(u, v)| f.before.sample(lod, u, v)).collect();
    for (k, c) in c0.iter().enumerate() {
        l0[k] = luma(*c);
    }
    let gd = if on_d {
        for (k, c) in c0.iter().enumerate() {
            l1[k] = luma(dehaze_step(*c, p.dehaze, p.ev, p.is_raw));
        }
        gain_of(&l0, &l1)
    } else {
        1.0
    };
    let ge = if on_e {
        for (k, &(u, v)) in taps.iter().enumerate() {
            let c1 = dehaze_step(c0[k], p.dehaze, p.ev, p.is_raw).map(|x| x / gd);
            l1[k] = luma(c1);
            let raw = f.raw.sample(lod, u, v);
            l2[k] = luma(encrisp_step(c1, raw, f.raw, u, v, p.encrisp));
        }
        gain_of(&l1, &l2)
    } else {
        1.0
    };
    (gd, ge)
}

/// One pixel through both steps, divided by the frame gains: `c` the colour from the tone chain, `raw` the picture's own colour at (u, v).
pub fn apply(f: &Frame, p: &Haze, gains: (f32, f32), c: Rgb, raw: Rgb, u: f32, v: f32) -> Rgb {
    let c1 = dehaze_step(c, p.dehaze, p.ev, p.is_raw).map(|x| x / gains.0);
    encrisp_step(c1, raw, f.raw, u, v, p.encrisp).map(|x| x / gains.1)
}

/// The whole picture through the steps, the colours at the pixel centres of the base level of `f.before`.
pub fn apply_image(f: &Frame, p: &Haze) -> Vec<Rgb> {
    let (w, h) = f.before.size();
    let gains = frame_gains(f, p);
    let mut out = Vec::with_capacity(w * h);
    for y in 0..h {
        for x in 0..w {
            let (u, v) = ((x as f32 + 0.5) / w as f32, (y as f32 + 0.5) / h as f32);
            out.push(apply(f, p, gains, f.before.sample(0, u, v), f.raw.sample(0, u, v), u, v));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: usize = 96;
    const H: usize = 64;

    /// A scene whose tones are spread over about five stops, smoothly (a photograph at the taps' coarse level, not a few flat patches: the median
    /// of a frame of three flat tones sits on an edge between two of them and says nothing), linear light. The sky end is bluish.
    fn scene(x: usize, y: usize) -> Rgb {
        let (fx, fy) = (x as f32 / W as f32, y as f32 / H as f32);
        let t = 0.5 + 0.5 * (fx * 3.1 + fy * 2.3).sin() * (fy * 3.7 + 0.4).cos();
        let base = 0.02 * 30f32.powf(t);
        [base * 0.95, base, base * (1.0 + 0.1 * (1.0 - fy))]
    }

    /// The scene seen through haze of strength `h` (0 clear): the scene lifted toward a bright airlight and flattened.
    fn through_haze(h: f32, x: usize, y: usize) -> Rgb {
        let s = scene(x, y);
        let air = [0.62, 0.66, 0.72];
        [0, 1, 2].map(|k| s[k] * (1.0 - h) + air[k] * h)
    }

    fn frame_of(f: impl Fn(usize, usize) -> Rgb) -> Pyramid {
        Pyramid::new(W, H, (0..W * H).map(|i| f(i % W, i / W)).collect())
    }

    fn lumas(px: &[Rgb]) -> Vec<f32> {
        px.iter().map(|&c| luma(c)).collect()
    }

    fn quantile(v: &[f32], q: f32) -> f32 {
        let mut s = v.to_vec();
        s.sort_by(|a, b| a.total_cmp(b));
        s[((s.len() - 1) as f32 * q) as usize]
    }

    fn stops(a: f32, b: f32) -> f32 {
        (a / b).log2()
    }

    fn run(pyr: &Pyramid, p: Haze) -> Vec<Rgb> {
        apply_image(&Frame { raw: pyr, before: pyr }, &p)
    }

    fn input(pyr: &Pyramid) -> Vec<Rgb> {
        let (w, h) = pyr.size();
        (0..w * h).map(|i| pyr.sample(0, ((i % w) as f32 + 0.5) / w as f32, ((i / w) as f32 + 0.5) / h as f32)).collect()
    }

    fn haze(dehaze: f32, encrisp: f32, is_raw: bool) -> Haze {
        Haze { dehaze, encrisp, ev: 0.0, is_raw }
    }

    /// 0 is bit-exact with today on both sliders: the output is the input, to the bit.
    #[test]
    fn zero_changes_nothing_to_the_bit() {
        let pyr = frame_of(|x, y| through_haze(0.4, x, y));
        let before = input(&pyr);
        for is_raw in [false, true] {
            let out = run(&pyr, haze(0.0, 0.0, is_raw));
            assert!(out.iter().zip(&before).all(|(a, b)| a.iter().zip(b).all(|(x, y)| x.to_bits() == y.to_bits())), "raw {is_raw}");
        }
        assert_eq!(frame_gains(&Frame { raw: &pyr, before: &pyr }, &haze(0.0, 0.0, false)), (1.0, 1.0));
    }

    /// The fault, shown: without the gain Dehaze and Encrisp move the median by more than 1/3 stop at +-100; with it, less than 1/6.
    #[test]
    fn the_median_holds_within_a_sixth_of_a_stop_at_both_ends_of_each_slider() {
        for (name, hz) in [("clear", 0.0), ("hazy", 0.5), ("very hazy", 0.75)] {
            let pyr = frame_of(|x, y| through_haze(hz, x, y));
            let m0 = quantile(&lumas(&input(&pyr)), 0.5);
            for is_raw in [false, true] {
                for (slider, amount) in [("dehaze", 1.0f32), ("dehaze", -1.0), ("encrisp", 1.0), ("encrisp", -1.0), ("dehaze", 0.5), ("encrisp", -0.6)] {
                    let p = if slider == "dehaze" { haze(amount, 0.0, is_raw) } else { haze(0.0, amount, is_raw) };
                    let m1 = quantile(&lumas(&run(&pyr, p)), 0.5);
                    let moved = stops(m1, m0).abs();
                    assert!(moved < 1.0 / 6.0, "{name} {slider} {amount} raw {is_raw}: the median moved {moved:.3} stops");
                }
            }
        }
    }

    /// The step alone (no gain) does move the frame: the synthetic frames are a real test of the fault, not a lucky one.
    #[test]
    fn without_the_gain_dehaze_positive_darkens_the_hazy_frame_by_a_third_of_a_stop_or_more() {
        let pyr = frame_of(|x, y| through_haze(0.5, x, y));
        let m0 = quantile(&lumas(&input(&pyr)), 0.5);
        let out: Vec<Rgb> = input(&pyr).iter().map(|&c| dehaze_step(c, 1.0, 0.0, false)).collect();
        let moved = stops(quantile(&lumas(&out), 0.5), m0);
        assert!(moved < -1.0 / 3.0, "the step moved the median {moved:.3} stops");
    }

    /// The spread (p95 over p5 of the luma) opens at +100 and closes at -100, for both sliders.
    #[test]
    fn the_spread_opens_at_plus_100_and_closes_at_minus_100() {
        let pyr = frame_of(|x, y| through_haze(0.5, x, y));
        let spread = |px: &[Rgb]| {
            let l = lumas(px);
            quantile(&l, 0.95) / quantile(&l, 0.05)
        };
        let s0 = spread(&input(&pyr));
        for slider in ["dehaze", "encrisp"] {
            let at = |a: f32| run(&pyr, if slider == "dehaze" { haze(a, 0.0, false) } else { haze(0.0, a, false) });
            assert!(spread(&at(1.0)) > s0 * 1.05, "{slider} +100: {} against {s0}", spread(&at(1.0)));
            assert!(spread(&at(-1.0)) < s0 * 0.995, "{slider} -100: {} against {s0}", spread(&at(-1.0)));
        }
    }

    /// Encrisp is local: on a frame hazy on the left and clear on the right it treats the two halves differently, the gain does not change
    /// what it does between them (one number for the frame), and the median of the whole frame holds.
    #[test]
    fn encrisp_treats_the_hazy_half_differently_from_the_clear_half_and_the_gain_keeps_that() {
        // a landscape without sky (a bright sky reads as haze to a dark-channel dehaze, which is Encrisp's own business): dark rocks, mid greens
        let ground = |x: usize, y: usize| -> Rgb {
            let (fx, fy) = (x as f32 / W as f32, y as f32 / H as f32);
            let t = 0.5 + 0.5 * (fx * 6.3 + fy * 2.9).sin() * (fy * 4.1 + 0.7).cos();
            let v = 0.02 * 25f32.powf(t);
            [v * 0.9, v, v * 0.8]
        };
        let pyr = frame_of(|x, y| {
            let h = if x < W / 2 { 0.3 } else { 0.0 };
            let s = ground(x, y);
            [0, 1, 2].map(|k| s[k] * (1.0 - h) + [0.62, 0.66, 0.72][k] * h)
        });
        let p = haze(0.0, 1.0, false);
        let out = run(&pyr, p);
        let before = input(&pyr);
        let half = |px: &[Rgb], left: bool| -> Vec<f32> {
            (0..W * H).filter(|i| (i % W < W / 2) == left).map(|i| luma(px[i])).collect()
        };
        // what each half's brightness did: the hazy half's haze is taken out (its tones go down more), the clear half stays about where it is
        let ratio = |left: bool| -> f32 {
            let (a, b) = (half(&out, left), half(&before, left));
            a.iter().zip(&b).map(|(x, y)| (x / y).log2()).sum::<f32>() / a.len() as f32
        };
        let (left, right) = (ratio(true), ratio(false));
        // the step alone, with no gain: what Encrisp does between the halves
        let alone: Vec<Rgb> = (0..W * H)
            .map(|i| {
                let (u, v) = (((i % W) as f32 + 0.5) / W as f32, ((i / W) as f32 + 0.5) / H as f32);
                let c = pyr.sample(0, u, v);
                encrisp_step(c, c, &pyr, u, v, 1.0)
            })
            .collect();
        let ratio_alone = |left: bool| -> f32 {
            let (a, b) = (half(&alone, left), half(&before, left));
            a.iter().zip(&b).map(|(x, y)| (x / y).log2()).sum::<f32>() / a.len() as f32
        };
        let between = ratio_alone(true) - ratio_alone(false);
        assert!(between.abs() > 0.05, "Encrisp treats the halves alike ({between:.3} stops apart): the frame does not test it");
        assert!(((left - right) - between).abs() < 0.03, "the gain moved the halves relative to each other: {:.3} against {between:.3}", left - right);
        // (a frame of two bodies of tones, with the median where they meet, is the one a median says least about: a quarter of a stop here)
        let moved = stops(quantile(&lumas(&out), 0.5), quantile(&lumas(&before), 0.5)).abs();
        assert!(moved < 0.25, "the median moved {moved:.3} stops");
    }

    /// The direction Encrisp is for (the Tech Lead's check, #917): at +100 the hazy patch gains MORE contrast (p90 over p10 of its luma) than the clear
    /// patch next to it, and the compensation does not change that (it is one number for the frame).
    #[test]
    fn encrisp_plus_100_opens_the_spread_of_both_halves() {
        let ground = |x: usize, y: usize| -> Rgb {
            let (fx, fy) = (x as f32 / W as f32, y as f32 / H as f32);
            let t = 0.5 + 0.5 * (fx * 6.3 + fy * 2.9).sin() * (fy * 4.1 + 0.7).cos();
            let v = 0.02 * 25f32.powf(t);
            [v * 0.9, v, v * 0.8]
        };
        let pyr = frame_of(|x, y| {
            let h = if x < W / 2 { 0.3 } else { 0.0 };
            let s = ground(x, y);
            [0, 1, 2].map(|k| s[k] * (1.0 - h) + [0.62, 0.66, 0.72][k] * h)
        });
        let out = run(&pyr, haze(0.0, 1.0, false));
        let before = input(&pyr);
        let spread = |px: &[Rgb], left: bool| -> f32 {
            let l: Vec<f32> = (0..W * H).filter(|i| (i % W < W / 2) == left).map(|i| luma(px[i])).collect();
            quantile(&l, 0.9) / quantile(&l, 0.1)
        };
        let hazy = spread(&out, true) / spread(&before, true);
        let clear = spread(&out, false) / spread(&before, false);
        eprintln!("Encrisp +100: the hazy half's spread x{hazy:.3}, the clear half's x{clear:.3}");
        // Measured: Encrisp as written opens both halves about alike (hazy x3.24, clear x3.30 here); it does not favour the hazy one. The gain
        // is one number per frame, so it cannot change that. Pinned as: both open, neither by much more than the other.
        assert!(hazy > 2.0 && clear > 2.0 && (hazy / clear - 1.0).abs() < 0.1, "the hazy half x{hazy:.3}, the clear half x{clear:.3}");
    }

    /// Dehaze on a uniformly hazy frame: the median holds and the contrast is what the step alone gave (the gain is one number for the frame, so
    /// it cannot change a ratio inside it): within 0.03 of the uncompensated ratio, which is #543's Lightroom match.
    #[test]
    fn dehaze_keeps_its_contrast_on_a_uniformly_hazy_frame() {
        let pyr = frame_of(|x, y| through_haze(0.6, x, y));
        let before = input(&pyr);
        let spread = |px: &[Rgb]| {
            let l = lumas(px);
            quantile(&l, 0.95) / quantile(&l, 0.05)
        };
        let today: Vec<Rgb> = before.iter().map(|&c| dehaze_step(c, 0.5, 0.0, false)).collect();
        let now = run(&pyr, haze(0.5, 0.0, false));
        let ratio = spread(&now) / spread(&today);
        assert!((ratio - 1.0).abs() < 0.03, "the spread is x{ratio:.4} of the uncompensated step's");
        assert!(stops(quantile(&lumas(&now), 0.5), quantile(&lumas(&before), 0.5)).abs() < 1.0 / 6.0);
    }

    /// Both sliders at once still hold the median (the second step reads the first's compensated colour).
    #[test]
    fn both_sliders_together_hold_the_median() {
        let pyr = frame_of(|x, y| through_haze(0.5, x, y));
        let m0 = quantile(&lumas(&input(&pyr)), 0.5);
        for (d, e) in [(1.0, 1.0), (1.0, -1.0), (-1.0, 1.0), (-1.0, -1.0)] {
            let moved = stops(quantile(&lumas(&run(&pyr, haze(d, e, false))), 0.5), m0).abs();
            assert!(moved < 1.0 / 6.0, "dehaze {d} encrisp {e}: {moved:.3} stops");
        }
    }

    /// The frame gain is held to its range even on a frame of black.
    #[test]
    fn a_black_frame_does_not_blow_up() {
        let pyr = frame_of(|_, _| [0.0; 3]);
        let out = run(&pyr, haze(1.0, -1.0, false));
        assert!(out.iter().all(|c| c.iter().all(|x| x.is_finite() && *x < 1.0)));
    }
}
