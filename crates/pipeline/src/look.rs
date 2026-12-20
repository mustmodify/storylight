//! What a picture LOOKS like, as numbers (todo #685, docs/design/vibes-match-the-look.md).
//!
//! A vibe that saves slider positions does not give two photos the same look: the same Temp on a photo shot in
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
//! - **Colour mixer** (#79, version 2): for each of the eight bands of Develop > Color (the bands' own OKLab hue centres and crossfades, hsl_grade.rs),
//!   how far the band's pixels sit from its centre in hue, how colourful they are and how light. What the band's Hue, Saturation and Luminance
//!   sliders move, read off a developed picture.
//! - **Colour grading** (#79, version 2): for the shadows, midtones and highlights (the grading's own zones), the mean OKLab a and b of the pixels
//!   in them: the tint the three wheels put there.
//! These two are measured and kept; the solve does not move their sliders (a vibe copies them, #828 slice 2 is what matches them).

/// Bump when what [`measure`] computes changes: a vibe saved under an older version is measured again from its
/// source photo.
pub const MEASURE_VERSION: u32 = 2;

/// The percentiles of L* that are kept, in order.
pub const L_PERCENTILES: [f32; 9] = [1.0, 5.0, 10.0, 25.0, 50.0, 75.0, 90.0, 95.0, 99.0];

use crate::hsl_grade::{band_weights, to_oklab, HslGrade, BAND_HUE_DEG};
use crate::PipelineParams;
use anyhow::Result;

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

/// One band of the colour mixer, read off a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BandTarget {
    /// The band's share of the picture: its weight summed over the pixels, over the pixel count.
    pub weight: f32,
    /// The mean hue of the band's pixels less the band's centre, in OKLab degrees (-180..180); what the band's Hue slider moves.
    pub hue_shift: f32,
    /// The mean OKLab chroma of the band's pixels; what its Saturation slider moves.
    pub chroma: f32,
    /// The mean OKLab lightness of the band's pixels; what its Luminance slider moves.
    pub lightness: f32,
}

/// The eight bands, in [`hsl_grade::BANDS`] order.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MixerTargets {
    pub bands: [BandTarget; 8],
}

impl MixerTargets {
    /// Not measured (a look made before version 2, or a stand-in): every band empty.
    pub const NONE: MixerTargets = MixerTargets { bands: [BandTarget { weight: 0.0, hue_shift: 0.0, chroma: 0.0, lightness: 0.0 }; 8] };
}

/// One tonal zone of the colour grading, read off a picture.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ZoneTarget {
    /// The zone's share of the picture.
    pub weight: f32,
    /// The mean OKLab a and b of the pixels in the zone, weighted by how much each belongs to it: the tint there.
    pub a: f32,
    pub b: f32,
}

/// Shadows, midtones, highlights, as the grading's own zones (Blending 50, Balance 0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GradingTargets {
    pub zones: [ZoneTarget; 3],
}

impl GradingTargets {
    pub const NONE: GradingTargets = GradingTargets { zones: [ZoneTarget { weight: 0.0, a: 0.0, b: 0.0 }; 3] };
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LookTargets {
    pub colour: ColourTargets,
    pub light: LightTargets,
    pub mixer: MixerTargets,
    pub grading: GradingTargets,
}

/// A pixel's band weight counts in full from this OKLab chroma (a grey has no hue; under it the weight scales down to nothing at 0).
const BAND_FULL_CHROMA: f32 = 0.06;
/// Pixels with OKLab lightness under this are too dark for their colour to mean anything.
const BAND_MIN_LIGHTNESS: f32 = 0.08;

/// The colour mixer's and the colour grading's numbers of a picture (`rgb`: `w * h` sRGB pixels).
fn measure_hsl(rgb: &[u8], n: usize) -> (MixerTargets, GradingTargets) {
    let t = tables();
    let grade = HslGrade::default();
    let (mut sw, mut sh, mut sc, mut sl) = ([0.0f64; 8], [0.0f64; 8], [0.0f64; 8], [0.0f64; 8]);
    let (mut zw, mut za, mut zb) = ([0.0f64; 3], [0.0f64; 3], [0.0f64; 3]);
    for px in rgb[..n * 3].chunks_exact(3) {
        let lab = to_oklab([t.lin[px[0] as usize], t.lin[px[1] as usize], t.lin[px[2] as usize]]);
        let zones = grade.zone_weights(lab[0]);
        for z in 0..3 {
            zw[z] += zones[z] as f64;
            za[z] += (zones[z] * lab[1]) as f64;
            zb[z] += (zones[z] * lab[2]) as f64;
        }
        let chroma = (lab[1] * lab[1] + lab[2] * lab[2]).sqrt();
        if lab[0] < BAND_MIN_LIGHTNESS || chroma < 1e-4 {
            continue;
        }
        let hue = lab[2].atan2(lab[1]).to_degrees().rem_euclid(360.0);
        let gate = (chroma / BAND_FULL_CHROMA).min(1.0);
        let bands = band_weights(hue);
        for k in 0..8 {
            let w = (bands[k] * gate) as f64;
            if w <= 0.0 {
                continue;
            }
            let mut off = hue - BAND_HUE_DEG[k];
            if off > 180.0 {
                off -= 360.0;
            } else if off < -180.0 {
                off += 360.0;
            }
            sw[k] += w;
            sh[k] += w * off as f64;
            sc[k] += w * chroma as f64;
            sl[k] += w * lab[0] as f64;
        }
    }
    let total = n.max(1) as f64;
    let mut mixer = MixerTargets::NONE;
    for k in 0..8 {
        if sw[k] > 1e-9 {
            mixer.bands[k] = BandTarget { weight: (sw[k] / total) as f32, hue_shift: (sh[k] / sw[k]) as f32, chroma: (sc[k] / sw[k]) as f32, lightness: (sl[k] / sw[k]) as f32 };
        }
    }
    let mut grading = GradingTargets::NONE;
    for z in 0..3 {
        if zw[z] > 1e-9 {
            grading.zones[z] = ZoneTarget { weight: (zw[z] / total) as f32, a: (za[z] / zw[z]) as f32, b: (zb[z] / zw[z]) as f32 };
        }
    }
    (mixer, grading)
}

/// Lookup tables for the conversion: sRGB byte to linear light, and the Lab companding function f(t) for t in
/// 0..=F_MAX (4096 steps, interpolated). The solve measures about 140 renders a photo, so this is the hot loop.
struct Tables {
    lin: [f32; 256],
    f: Vec<f32>,
}
const F_MAX: f32 = 1.2;
const F_STEPS: usize = 4096;

fn lab_f(t: f32) -> f32 {
    const D: f32 = 6.0 / 29.0;
    if t > D * D * D { t.cbrt() } else { t / (3.0 * D * D) + 4.0 / 29.0 }
}

fn tables() -> &'static Tables {
    static T: std::sync::OnceLock<Tables> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut lin = [0.0f32; 256];
        for (v, slot) in lin.iter_mut().enumerate() {
            let c = v as f32 / 255.0;
            *slot = if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        }
        let f = (0..=F_STEPS).map(|i| lab_f(i as f32 * F_MAX / F_STEPS as f32)).collect();
        Tables { lin, f }
    })
}

/// sRGB (8 bits per channel) to CIELAB, D65.
pub fn srgb8_to_lab(r: u8, g: u8, b: u8) -> [f32; 3] {
    let t = tables();
    let (r, g, b) = (t.lin[r as usize], t.lin[g as usize], t.lin[b as usize]);
    let x = 0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b;
    let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175_0 * b;
    let z = 0.019_333_9 * r + 0.119_192_0 * g + 0.950_304_1 * b;
    let f = |v: f32| -> f32 {
        let at = v.clamp(0.0, F_MAX) * (F_STEPS as f32 / F_MAX);
        let i = (at as usize).min(F_STEPS - 1);
        let w = at - i as f32;
        t.f[i] + (t.f[i + 1] - t.f[i]) * w
    };
    let (fx, fy, fz) = (f(x / 0.950_47), f(y), f(z / 1.088_83));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// A histogram of values in `0..max` in equal bins, for percentiles in one pass instead of a sort.
struct Hist {
    bins: Vec<u32>,
    max: f32,
    n: usize,
}

impl Hist {
    fn new(bins: usize, max: f32) -> Hist {
        Hist { bins: vec![0; bins], max, n: 0 }
    }
    fn add(&mut self, v: f32) {
        let last = self.bins.len() - 1;
        let i = ((v.max(0.0) / self.max) * self.bins.len() as f32) as usize;
        self.bins[i.min(last)] += 1;
        self.n += 1;
    }
    /// The `p`th percentile (0..100), linear inside the bin it falls in.
    fn percentile(&self, p: f32) -> f32 {
        if self.n == 0 {
            return 0.0;
        }
        let want = (p / 100.0) * (self.n - 1) as f32 + 0.5;
        let width = self.max / self.bins.len() as f32;
        let mut below = 0.0f32;
        for (i, &c) in self.bins.iter().enumerate() {
            if c > 0 && below + c as f32 >= want {
                return (i as f32 + ((want - below) / c as f32).clamp(0.0, 1.0)) * width;
            }
            below += c as f32;
        }
        self.max
    }
}

/// Measure a picture: `rgb` is `w * h` pixels of sRGB, 3 bytes each, row by row. `face` is the judged face as a
/// rectangle `(x, y, w, h)` in fractions of the picture, if there is one.
pub fn measure(rgb: &[u8], w: u32, h: u32, face: Option<(f32, f32, f32, f32)>) -> LookTargets {
    let n = (w as usize) * (h as usize);
    assert!(rgb.len() >= n * 3, "{} bytes for {w} x {h}", rgb.len());
    let mut l_hist = Hist::new(5000, 100.01);
    let mut c_hist = Hist::new(6000, 300.0);
    let (mut c_sum, mut c_n) = (0.0f64, 0usize);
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
            l_hist.add(l);
            if let Some((x0, y0, x1, y1)) = face_px {
                if x >= x0 && x < x1 && y >= y0 && y < y1 {
                    face_sum += l as f64;
                    face_n += 1;
                }
            }
            let c = (a * a + bb * bb).sqrt();
            if l >= COLOUR_MIN_L {
                c_hist.add(c);
                c_sum += c as f64;
                c_n += 1;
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
    let mut lstar_p = [0.0f32; 9];
    for (slot, p) in lstar_p.iter_mut().zip(L_PERCENTILES) {
        *slot = l_hist.percentile(p);
    }
    let chroma_mean = if c_n == 0 { 0.0 } else { (c_sum / c_n as f64) as f32 };
    let (mixer, grading) = measure_hsl(rgb, n);
    LookTargets {
        mixer,
        grading,
        colour: ColourTargets { cast_a, cast_b, chroma_mean, chroma_p90: c_hist.percentile(90.0) },
        light: LightTargets {
            lstar_p,
            clip_white: if n == 0 { 0.0 } else { clipped as f32 / n as f32 },
            face_lstar: (face_n > 0).then(|| (face_sum / face_n as f64) as f32),
        },
    }
}

// ---- The solve ---------------------------------------------------------------------------------------------------

/// The sliders the solve moves. Everything else in the params is the caller's and is left alone.
type Field = fn(&mut PipelineParams) -> &mut f32;
const EV_RANGE: f32 = 4.0;

fn temp(p: &mut PipelineParams) -> &mut f32 {
    &mut p.temp
}
fn tint(p: &mut PipelineParams) -> &mut f32 {
    &mut p.tint
}
fn exposure(p: &mut PipelineParams) -> &mut f32 {
    &mut p.exposure_ev
}
fn contrast(p: &mut PipelineParams) -> &mut f32 {
    &mut p.contrast
}
fn highlights(p: &mut PipelineParams) -> &mut f32 {
    &mut p.highlights
}
fn shadows(p: &mut PipelineParams) -> &mut f32 {
    &mut p.shadows
}
fn whites(p: &mut PipelineParams) -> &mut f32 {
    &mut p.whites
}
fn blacks(p: &mut PipelineParams) -> &mut f32 {
    &mut p.blacks
}
fn saturation(p: &mut PipelineParams) -> &mut f32 {
    &mut p.saturation
}
fn vibrance(p: &mut PipelineParams) -> &mut f32 {
    &mut p.vibrance
}

/// The groups a look matches, set to neutral: the photo's own Light and Colour values must not leak into the solve.
pub fn reset_matched(p: &mut PipelineParams) {
    for f in [temp, tint, exposure, contrast, highlights, shadows, whites, blacks, saturation, vibrance] {
        *f(p) = 0.0;
    }
}

/// The gap between two photos' NEUTRAL casts (a*, b*, as `hypot`) under which they are "in the same light" (#685,
/// measured on JW's edits: 1.0 sat on a plateau of 0.5 to 1.0 on one set and did no harm on a second; a gate on the
/// lightness gap did harm). Applying a vibe carries the look over inside it and copies the numbers outside it.
pub const SAME_LIGHT_CAST_GAP: f32 = 1.0;

/// The tonal range of a look: L* at the 95th percentile less L* at the 5th.
pub fn tonal_spread(t: &LookTargets) -> f32 {
    t.light.lstar_p[7] - t.light.lstar_p[1]
}

/// A vibe's result whose tonal range is under this share of the source's (it comes out flat, "dull") is not put on the
/// photo (#685). JW rated 12 of the studio pairs by eye: the four he called dull land at 0.30, 0.39, 0.76 and 0.79 of
/// the source's range; the seven he called great or eh land at 0.93 to 1.09; one he called "somewhat interesting" lands at
/// 0.69 (a dark frame) and is skipped too. Twelve photos: a candidate rule to be tried on more.
///
/// OFF (0.0): on the Pisgah set, where one vibe sits on every frame and copying is exactly right, the rule would have
/// skipped 6 of 22 pairs (ratios 0.56 to 0.73: scenes with a flat light against a source with a wide one). A rule that
/// costs exact copies is not shipped; every result still reports `tonal_range_vs_source` so ratings can be collected
/// (another set next). Raise this to turn it on.
pub const FLATTER_THAN_SOURCE: f32 = 0.0;

/// How far apart the casts of two looks are: the distance between their (a*, b*) points.
pub fn cast_gap(a: &LookTargets, b: &LookTargets) -> f32 {
    ((a.colour.cast_a - b.colour.cast_a).powi(2) + (a.colour.cast_b - b.colour.cast_b).powi(2)).sqrt()
}

/// The look a target photo should reach when it takes what a source's edit CHANGED, not the source's picture:
/// `neutral_t + (developed_s - neutral_s)`, kept in range. The face target is dropped (a face is not in both).
pub fn relative_targets(neutral_t: &LookTargets, neutral_s: &LookTargets, developed_s: &LookTargets) -> LookTargets {
    let mut t = *neutral_t;
    t.colour.cast_a += developed_s.colour.cast_a - neutral_s.colour.cast_a;
    t.colour.cast_b += developed_s.colour.cast_b - neutral_s.colour.cast_b;
    t.colour.chroma_mean = (t.colour.chroma_mean + developed_s.colour.chroma_mean - neutral_s.colour.chroma_mean).max(0.0);
    t.colour.chroma_p90 = (t.colour.chroma_p90 + developed_s.colour.chroma_p90 - neutral_s.colour.chroma_p90).max(0.0);
    for k in 0..9 {
        t.light.lstar_p[k] = (t.light.lstar_p[k] + developed_s.light.lstar_p[k] - neutral_s.light.lstar_p[k]).clamp(0.0, 100.0);
    }
    for k in 1..9 {
        t.light.lstar_p[k] = t.light.lstar_p[k].max(t.light.lstar_p[k - 1]);
    }
    t.light.clip_white = (t.light.clip_white + developed_s.light.clip_white - neutral_s.light.clip_white).clamp(0.0, 1.0);
    t.light.face_lstar = None;
    // The colour mixer and the grading (#79): the same change, band by band and zone by zone. A band the target has none of keeps its own numbers: a
    // hue shift of nothing is not a hue shift.
    for k in 0..8 {
        let (s, d) = (&neutral_s.mixer.bands[k], &developed_s.mixer.bands[k]);
        if t.mixer.bands[k].weight > 0.0 && s.weight > 0.0 && d.weight > 0.0 {
            let b = &mut t.mixer.bands[k];
            b.hue_shift = (b.hue_shift + d.hue_shift - s.hue_shift).clamp(-180.0, 180.0);
            b.chroma = (b.chroma + d.chroma - s.chroma).max(0.0);
            b.lightness = (b.lightness + d.lightness - s.lightness).clamp(0.0, 1.0);
        }
    }
    for z in 0..3 {
        let (s, d) = (&neutral_s.grading.zones[z], &developed_s.grading.zones[z]);
        if t.grading.zones[z].weight > 0.0 && s.weight > 0.0 && d.weight > 0.0 {
            t.grading.zones[z].a += d.a - s.a;
            t.grading.zones[z].b += d.b - s.b;
        }
    }
    t
}

/// What a solve found.
#[derive(Clone, Copy, Debug)]
pub struct Solved {
    /// The caller's params with the matched sliders set.
    pub params: PipelineParams,
    /// How far the result still is from the targets: the mean ΔE76 over a patch set (the nine L* percentiles at the
    /// cast, and the two chroma targets). Under about 3 the look is matched; a night shot given a noon look stays large.
    pub residual: f32,
    /// Renders it took.
    pub renders: u32,
}

/// A rendered small picture: sRGB8, `w` x `h`.
pub type Picture = (Vec<u8>, u32, u32);

struct Search<'a> {
    render: &'a mut dyn FnMut(&PipelineParams) -> Result<Picture>,
    face: Option<(f32, f32, f32, f32)>,
    renders: u32,
}

impl Search<'_> {
    fn look(&mut self, p: &PipelineParams) -> Result<LookTargets> {
        self.renders += 1;
        let (rgb, w, h) = (self.render)(p)?;
        Ok(measure(&rgb, w, h, self.face))
    }

    /// Move one slider to where `energy` (smaller is better) is least, by a parabola through three points `delta`
    /// apart; it moves only when the energy gets lower, and by at most `2 * delta`.
    fn descend(&mut self, p: &mut PipelineParams, field: Field, delta: f32, range: f32, energy: &dyn Fn(&LookTargets) -> f32) -> Result<()> {
        let x0 = *field(p);
        let (xm, xp) = ((x0 - delta).clamp(-range, range), (x0 + delta).clamp(-range, range));
        let mut at = |s: &mut Self, x: f32| -> Result<f32> {
            let mut q = *p;
            *field(&mut q) = x;
            Ok(energy(&s.look(&q)?))
        };
        let (e0, em, ep) = (at(self, x0)?, at(self, xm)?, at(self, xp)?);
        let mut best = if xm < x0 && xp > x0 && ep + em - 2.0 * e0 > 1e-6 {
            vertex(xm, em, x0, e0, xp, ep)
        } else if em < e0 && em <= ep {
            xm
        } else if ep < e0 {
            xp
        } else {
            x0
        };
        best = best.clamp(x0 - 2.0 * delta, x0 + 2.0 * delta).clamp(-range, range);
        if (best - x0).abs() > 1e-4 && at(self, best)? < e0 {
            *field(p) = best;
        }
        Ok(())
    }
}

/// The x of the least point of the parabola through three (x, y) points; the middle x if they are not a valley.
fn vertex(x0: f32, y0: f32, x1: f32, y1: f32, x2: f32, y2: f32) -> f32 {
    let d = (x0 - x1) * (x0 - x2) * (x1 - x2);
    if d.abs() < 1e-12 {
        return x1;
    }
    let a = (x2 * (y1 - y0) + x1 * (y0 - y2) + x0 * (y2 - y1)) / d;
    let b = (x2 * x2 * (y0 - y1) + x1 * x1 * (y2 - y0) + x0 * x0 * (y1 - y2)) / d;
    if a <= 1e-9 { x1 } else { -b / (2.0 * a) }
}

/// The squared L* error over the percentiles (the median is the face's mean L* when both pictures have a face), and
/// the clipped-white share counted in percent.
fn light_energy(m: &LookTargets, t: &LookTargets, by_face: bool) -> f32 {
    let mut e = 0.0;
    for i in 0..9 {
        let (mut a, mut b) = (m.light.lstar_p[i], t.light.lstar_p[i]);
        if by_face && i == 4 {
            (a, b) = (m.light.face_lstar.unwrap_or(a), t.light.face_lstar.unwrap_or(b));
        }
        e += (a - b) * (a - b);
    }
    let c = (m.light.clip_white - t.light.clip_white) * 100.0;
    e + 0.1 * c * c
}

fn colour_energy(m: &LookTargets, t: &LookTargets) -> f32 {
    let (a, b) = (m.colour.chroma_mean - t.colour.chroma_mean, m.colour.chroma_p90 - t.colour.chroma_p90);
    a * a + b * b
}

fn delta_e(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The mean ΔE76 over the patch set (see [`Solved::residual`]).
pub fn residual(m: &LookTargets, t: &LookTargets) -> f32 {
    let mut sum = 0.0;
    for i in 0..9 {
        sum += delta_e([m.light.lstar_p[i], m.colour.cast_a, m.colour.cast_b], [t.light.lstar_p[i], t.colour.cast_a, t.colour.cast_b]);
    }
    sum += delta_e([55.0, m.colour.chroma_mean, 0.0], [55.0, t.colour.chroma_mean, 0.0]);
    sum += delta_e([55.0, m.colour.chroma_p90, 0.0], [55.0, t.colour.chroma_p90, 0.0]);
    sum / 11.0
}

/// Find the Temp, Tint, Exposure, the five other Light sliders, Saturation and Vibrance that make the picture
/// `render` draws measure like `targets`. `render` draws the photo at a small size with the params it is given;
/// `start` supplies everything the solve does not move (the matched groups in it are reset first). `face` is the
/// judged face in this photo, if any; it replaces the median as the brightness target when the targets have a face too.
pub fn solve(
    render: &mut dyn FnMut(&PipelineParams) -> Result<Picture>,
    start: &PipelineParams,
    targets: &LookTargets,
    face: Option<(f32, f32, f32, f32)>,
) -> Result<Solved> {
    solve_opts(render, start, targets, face, true)
}

/// [`solve`] with a choice: `white_balance` false leaves Temp and Tint as `start` has them (Auto tone sets the Light
/// sliders, Vibrance and Saturation and never the white balance).
pub fn solve_opts(
    render: &mut dyn FnMut(&PipelineParams) -> Result<Picture>,
    start: &PipelineParams,
    targets: &LookTargets,
    face: Option<(f32, f32, f32, f32)>,
    white_balance: bool,
) -> Result<Solved> {
    solve_groups(render, start, targets, face, Groups { white_balance, light: true, strength: true })
}

/// Which sliders a solve moves (#1095). The others stay exactly as `start` has them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Groups {
    /// Temp and Tint.
    pub white_balance: bool,
    /// Exposure, Contrast, Highlights, Shadows, Whites, Blacks.
    pub light: bool,
    /// Vibrance and Saturation.
    pub strength: bool,
}

impl Groups {
    /// Everything a look decides (what [`solve`] does).
    pub const ALL: Groups = Groups { white_balance: true, light: true, strength: true };
    /// "light": brightness and tone only.
    pub const LIGHT: Groups = Groups { white_balance: false, light: true, strength: false };
    /// "colour": white balance, Vibrance and Saturation; the tone sliders stay.
    pub const COLOUR: Groups = Groups { white_balance: true, light: false, strength: true };
}

/// [`solve`] limited to the sliders of `groups`.
pub fn solve_groups(
    render: &mut dyn FnMut(&PipelineParams) -> Result<Picture>,
    start: &PipelineParams,
    targets: &LookTargets,
    face: Option<(f32, f32, f32, f32)>,
    groups: Groups,
) -> Result<Solved> {
    let white_balance = groups.white_balance;
    let mut s = Search { render, face, renders: 0 };
    let mut p = *start;
    reset_matched(&mut p);
    if !groups.white_balance {
        p.temp = start.temp;
        p.tint = start.tint;
    }
    if !groups.light {
        for f in [exposure as Field, contrast, highlights, shadows, whites, blacks] {
            let mut was = *start;
            *f(&mut p) = *f(&mut was);
        }
    }
    if !groups.strength {
        p.saturation = start.saturation;
        p.vibrance = start.vibrance;
    }
    let by_face = face.is_some() && targets.light.face_lstar.is_some();
    let t = *targets;

    // Two rounds: the second corrects the white balance for what the Light and Colour steps did to it.
    for round in 0..2 {
    // 1. White balance: Newton on the cast, the Jacobian from finite differences.
    let wb_steps = if white_balance { 3 } else { 0 };
    for _ in 0..wb_steps {
        let m = s.look(&p)?;
        let err = [m.colour.cast_a - t.colour.cast_a, m.colour.cast_b - t.colour.cast_b];
        if err[0].abs() < 0.3 && err[1].abs() < 0.3 {
            break;
        }
        let h = 0.1;
        let (mut pt, mut pn) = (p, p);
        pt.temp = (p.temp + h).clamp(-1.0, 1.0);
        pn.tint = (p.tint + h).clamp(-1.0, 1.0);
        let (mt, mn) = (s.look(&pt)?, s.look(&pn)?);
        let (dt, dn) = ((pt.temp - p.temp).max(1e-3), (pn.tint - p.tint).max(1e-3));
        // rows: a, b; columns: temp, tint
        let j = [
            [(mt.colour.cast_a - m.colour.cast_a) / dt, (mn.colour.cast_a - m.colour.cast_a) / dn],
            [(mt.colour.cast_b - m.colour.cast_b) / dt, (mn.colour.cast_b - m.colour.cast_b) / dn],
        ];
        let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
        if det.abs() < 1e-3 {
            break;
        }
        let step = [(j[1][1] * err[0] - j[0][1] * err[1]) / det, (-j[1][0] * err[0] + j[0][0] * err[1]) / det];
        p.temp = (p.temp - step[0]).clamp(-1.0, 1.0);
        p.tint = (p.tint - step[1]).clamp(-1.0, 1.0);
    }

    // 2. Exposure: secant on the brightness target (the median, or the face).
    if round == 0 && groups.light {
    let bright = |m: &LookTargets| {
        if by_face { m.light.face_lstar.unwrap_or(m.light.lstar_p[4]) - t.light.face_lstar.unwrap_or(0.0) } else { m.light.lstar_p[4] - t.light.lstar_p[4] }
    };
    let (mut x0, mut f0) = (p.exposure_ev, bright(&s.look(&p)?));
    let mut x1 = x0 - f0.signum() * 0.5;
    for _ in 0..4 {
        if f0.abs() < 0.3 {
            break;
        }
        let mut q = p;
        q.exposure_ev = x1.clamp(-EV_RANGE, EV_RANGE);
        let f1 = bright(&s.look(&q)?);
        p.exposure_ev = q.exposure_ev;
        let slope = (f1 - f0) / (q.exposure_ev - x0);
        let next = if slope.abs() > 1e-3 { q.exposure_ev - f1 / slope } else { q.exposure_ev };
        (x0, f0) = (q.exposure_ev, f1);
        x1 = next.clamp(q.exposure_ev - 2.0, q.exposure_ev + 2.0);
        if f1.abs() < 0.3 {
            break;
        }
    }
    }

    // 3. The Light sliders, coordinate descent on the percentile error; Exposure goes round again with them.
    let light = |m: &LookTargets| light_energy(m, &t, by_face);
    for _ in 0..(if groups.light { 2 } else { 0 }) {
        for (field, range) in [(exposure as Field, EV_RANGE), (whites, 1.0), (blacks, 1.0), (highlights, 1.0), (shadows, 1.0), (contrast, 1.0)] {
            s.descend(&mut p, field, 0.25, range, &light)?;
        }
    }

    // 4. Colour strength: Saturation moves the mean, Vibrance the low end, so the p90 tells which is which.
    let colour = |m: &LookTargets| colour_energy(m, &t);
    for _ in 0..(if groups.strength { 2 } else { 0 }) {
        for field in [saturation as Field, vibrance] {
            s.descend(&mut p, field, 0.25, 1.0, &colour)?;
        }
    }
    }

    let last = s.look(&p)?;
    Ok(Solved { params: p, residual: residual(&last, &t), renders: s.renders })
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

    /// A relative target is the target's own neutral look moved by what the source's edit changed.
    #[test]
    fn a_relative_target_is_the_targets_neutral_plus_what_the_source_edit_changed() {
        let grey = |tone: [u8; 3]| measure(&flat(32, 32, tone), 32, 32, None);
        let (nt, ns, ds) = (grey([100, 100, 100]), grey([119, 119, 119]), grey([140, 140, 140]));
        let rel = relative_targets(&nt, &ns, &ds);
        // The source's edit lifted it by (L* of 140 - L* of 119); the target's own neutral is lower, and moves by the same.
        let lift = ds.light.lstar_p[4] - ns.light.lstar_p[4];
        near(rel.light.lstar_p[4], nt.light.lstar_p[4] + lift, 0.01, "median L*");
        assert!(rel.light.lstar_p.windows(2).all(|w| w[0] <= w[1]), "the percentiles stay in order");
        assert_eq!(rel.light.face_lstar, None);
        // Nothing changed: the target keeps its own look.
        let same = relative_targets(&nt, &ns, &ns);
        near(same.light.lstar_p[4], nt.light.lstar_p[4], 0.001, "no change");
        // Colour: a source edit that warmed its cast by +4 b* warms the target's by +4.
        let mut warm = ns;
        warm.colour.cast_b += 4.0;
        near(relative_targets(&nt, &ns, &warm).colour.cast_b, nt.colour.cast_b + 4.0, 0.001, "cast b*");
    }

    /// The same-light gate is the distance between the two casts.
    #[test]
    fn the_cast_gap_is_the_distance_between_two_casts() {
        let mut a = measure(&flat(8, 8, [119, 119, 119]), 8, 8, None);
        let mut b = a;
        a.colour.cast_a = 1.0;
        a.colour.cast_b = 2.0;
        b.colour.cast_a = 4.0;
        b.colour.cast_b = 6.0;
        near(cast_gap(&a, &b), 5.0, 1e-5, "3-4-5");
        near(cast_gap(&a, &a), 0.0, 1e-6, "same");
        assert!(SAME_LIGHT_CAST_GAP > 0.0);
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
        for (x, y) in a.light.lstar_p.iter().zip(b.light.lstar_p) {
            near(*x, y, 0.05, "L* percentile");
        }
        near(a.colour.cast_a, b.colour.cast_a, 0.01, "cast a*");
        near(a.colour.cast_b, b.colour.cast_b, 0.01, "cast b*");
        near(a.colour.chroma_mean, b.colour.chroma_mean, 0.01, "chroma");
        near(a.colour.chroma_p90, b.colour.chroma_p90, 0.1, "chroma p90");
    }

    /// A picture with a spread of tones and some colour: neutral ramps above and below, coloured bands between.
    fn scene() -> crate::DecodedImage {
        let (w, h) = (192u32, 144u32);
        let mut px = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                let t = x as f32 / (w - 1) as f32;
                let g = 25.0 + 200.0 * t;
                let rgb = match y * 6 / h {
                    0 | 5 => [g, g, g],
                    1 => [g * 1.0, g * 0.55, g * 0.45],
                    2 => [g * 0.5, g * 0.9, g * 0.5],
                    3 => [g * 0.5, g * 0.6, g * 1.0],
                    _ => [g * 0.9, g * 0.8, g * 0.3],
                };
                px.extend_from_slice(&[rgb[0].min(255.0) as u8, rgb[1].min(255.0) as u8, rgb[2].min(255.0) as u8, 255]);
            }
        }
        crate::DecodedImage { samples: crate::Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 }
    }

    /// The scene drawn with `p` at 192 px, or None with no GPU adapter.
    fn renderer() -> Option<impl FnMut(&PipelineParams) -> Result<Picture>> {
        let mut vp = crate::Viewport::new_offscreen(192, 144, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        vp.load_decoded_image(&scene()).expect("load");
        Some(move |p: &PipelineParams| {
            vp.params = *p;
            let img = vp.export_fit_rgb8(192)?;
            Ok((img.rgb, img.w, img.h))
        })
    }

    fn targets_of(render: &mut impl FnMut(&PipelineParams) -> Result<Picture>, p: &PipelineParams) -> LookTargets {
        let (rgb, w, h) = render(p).unwrap();
        measure(&rgb, w, h, None)
    }

    /// A look made by settings is found again from its numbers: starting from neutral, the solve lands within a
    /// small colour difference of the picture those settings made, and not by spending hundreds of renders (about 140; trimming it is a tuning job).
    #[test]
    fn a_look_made_by_settings_is_matched_from_its_numbers() {
        let Some(mut render) = renderer() else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let mut made = PipelineParams::default();
        made.exposure_ev = 0.5;
        made.temp = 0.25;
        made.contrast = 0.3;
        made.saturation = 0.3;
        let t = targets_of(&mut render, &made);
        let neutral = PipelineParams::default();
        let before = residual(&targets_of(&mut render, &neutral), &t);
        let solved = solve(&mut render, &neutral, &t, None).expect("solve");
        eprintln!("residual {before:.2} -> {:.2} in {} renders: {:?}", solved.residual, solved.renders, solved.params);
        assert!(before > 5.0, "the target is a real change from neutral: {before}");
        assert!(solved.residual < 3.0 && solved.residual < before / 2.0, "residual {} (neutral {before})", solved.residual);
        assert!(solved.renders < 160, "{} renders", solved.renders);
    }

    /// A photo half a stop darker than its target comes back half a stop up: the solve reads brightness as brightness.
    #[test]
    fn half_a_stop_of_brightness_is_found_as_half_a_stop() {
        let Some(mut render) = renderer() else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let mut made = PipelineParams::default();
        made.exposure_ev = 0.5;
        let t = targets_of(&mut render, &made);
        let solved = solve(&mut render, &PipelineParams::default(), &t, None).expect("solve");
        eprintln!("{:?} residual {:.2}", solved.params, solved.residual);
        assert!((solved.params.exposure_ev - 0.5).abs() < 0.2, "exposure {}", solved.params.exposure_ev);
        assert!(solved.residual < 2.0, "residual {}", solved.residual);
    }

    /// The photo's own Light and Colour values do not leak in: a solve from a photo with a heavy edit ends where a
    /// solve from neutral does, and the groups the solve does not match stay as they were.
    #[test]
    fn the_photos_own_matched_values_are_reset_and_the_rest_kept() {
        let Some(mut render) = renderer() else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let mut made = PipelineParams::default();
        made.exposure_ev = -0.4;
        made.temp = -0.2;
        let t = targets_of(&mut render, &made);
        let mut busy = PipelineParams::default();
        busy.exposure_ev = 2.0;
        busy.contrast = -0.8;
        busy.vibrance = 0.9;
        busy.sharpen_amount = 0.6;
        busy.vignette_amount = -0.3;
        let solved = solve(&mut render, &busy, &t, None).expect("solve");
        assert_eq!((solved.params.sharpen_amount, solved.params.vignette_amount), (0.6, -0.3));
        assert!(solved.residual < 3.0, "residual {}", solved.residual);
    }

    /// #1095: "light" moves only the six tone sliders (Temp, Tint, Vibrance, Saturation stay as the photo has them),
    /// "colour" the reverse, and both together are what `solve` always did.
    #[test]
    fn a_solve_limited_to_light_or_colour_leaves_the_other_group_alone() {
        let Some(mut render) = renderer() else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        let mut made = PipelineParams::default();
        made.exposure_ev = 0.5;
        made.temp = 0.25;
        made.saturation = 0.3;
        let t = targets_of(&mut render, &made);
        let mut start = PipelineParams::default();
        start.temp = -0.1;
        start.tint = 0.05;
        start.vibrance = 0.2;
        start.saturation = -0.1;
        start.exposure_ev = -0.3;
        start.contrast = 0.1;
        let light = solve_groups(&mut render, &start, &t, None, Groups::LIGHT).expect("light");
        let l = light.params;
        assert_eq!((l.temp, l.tint, l.vibrance, l.saturation), (start.temp, start.tint, start.vibrance, start.saturation), "colour sliders stay");
        assert!((l.exposure_ev - 0.5).abs() < 0.3, "the brightness is found: {}", l.exposure_ev);
        let colour = solve_groups(&mut render, &start, &t, None, Groups::COLOUR).expect("colour");
        let c = colour.params;
        assert_eq!((c.exposure_ev, c.contrast, c.highlights, c.shadows, c.whites, c.blacks), (start.exposure_ev, start.contrast, start.highlights, start.shadows, start.whites, start.blacks), "tone sliders stay");
        assert!(c.temp > start.temp, "the warmth moves toward the target: {}", c.temp);
        // no limit: exactly what solve gives
        let all = solve_groups(&mut render, &start, &t, None, Groups::ALL).expect("all");
        let plain = solve(&mut render, &start, &t, None).expect("solve");
        assert_eq!(format!("{:?}", all.params), format!("{:?}", plain.params));
    }

    // ---- the colour mixer and the grading (#79) --------------------------------------------------------------------

    /// sRGB bytes of an HSV colour (hue in degrees, s and v 0..1).
    fn hsv(h: f32, s: f32, v: f32) -> [u8; 3] {
        let (c, hp) = (v * s, (h / 60.0).rem_euclid(6.0));
        let x = c * (1.0 - ((hp % 2.0) - 1.0).abs());
        let (r, g, b) = match hp as u32 {
            0 => (c, x, 0.0),
            1 => (x, c, 0.0),
            2 => (0.0, c, x),
            3 => (0.0, x, c),
            4 => (x, 0.0, c),
            _ => (c, 0.0, x),
        };
        let m = v - c;
        [((r + m) * 255.0).round() as u8, ((g + m) * 255.0).round() as u8, ((b + m) * 255.0).round() as u8]
    }

    /// A picture of every band's colours at three lightnesses, and three greys: 27 patches of 8 x 8 pixels.
    fn palette() -> (Vec<u8>, u32, u32) {
        let mut patches: Vec<[u8; 3]> = vec![];
        for hue in [0.0, 30.0, 60.0, 120.0, 180.0, 240.0, 270.0, 300.0] {
            for v in [0.3, 0.6, 0.95] {
                patches.push(hsv(hue, 0.7, v));
            }
        }
        for g in [60u8, 128, 220] {
            patches.push([g, g, g]);
        }
        let (w, h) = (patches.len() as u32 * 8, 8u32);
        let mut px = Vec::with_capacity((w * h * 3) as usize);
        for _ in 0..h {
            for p in &patches {
                for _ in 0..8 {
                    px.extend_from_slice(p);
                }
            }
        }
        (px, w, h)
    }

    /// The palette as a developed picture: each pixel through the grade, in linear light.
    fn graded(grade: &crate::hsl_grade::HslGrade) -> Vec<u8> {
        let (px, _, _) = palette();
        let lin = |v: u8| {
            let c = v as f32 / 255.0;
            if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
        };
        let enc = |l: f32| {
            let l = l.clamp(0.0, 1.0);
            let c = if l <= 0.003_130_8 { l * 12.92 } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
            (c * 255.0).round() as u8
        };
        px.chunks_exact(3)
            .flat_map(|p| {
                let o = grade.apply([lin(p[0]), lin(p[1]), lin(p[2])]);
                [enc(o[0]), enc(o[1]), enc(o[2])]
            })
            .collect()
    }

    fn look_of(px: &[u8]) -> LookTargets {
        let (_, w, h) = palette();
        measure(px, w, h, None)
    }

    #[test]
    fn the_mixer_and_grading_of_a_picture_are_measured_and_a_plain_one_is_neutral() {
        let (px, w, h) = palette();
        let t = measure(&px, w, h, None);
        assert!(t.mixer.bands.iter().all(|b| b.weight > 0.0 && b.chroma > 0.05 && b.lightness > 0.1), "every band has pixels in the palette: {:?}", t.mixer);
        assert!(t.mixer.bands.iter().all(|b| b.hue_shift.abs() < 25.0), "a band's mean sits near its own centre: {:?}", t.mixer.bands.map(|b| b.hue_shift));
        let sum: f32 = t.grading.zones.iter().map(|z| z.weight).sum();
        assert!((sum - 1.0).abs() < 1e-3, "the three zones are the whole picture: {sum}");
        let grey = measure(&flat(16, 16, [128, 128, 128]), 16, 16, None);
        assert!(grey.mixer.bands.iter().all(|b| b.weight == 0.0 && b.chroma == 0.0), "a grey has no hue: {:?}", grey.mixer);
        assert!(grey.grading.zones.iter().all(|z| z.a.abs() < 1e-3 && z.b.abs() < 1e-3), "and no tint: {:?}", grey.grading);
    }

    /// What the colour mixer's sliders do to a picture shows in its band, and only there.
    #[test]
    fn a_band_slider_moves_its_own_band_numbers_and_no_other() {
        let before = look_of(&palette().0);
        let move_one = |f: &dyn Fn(&mut crate::hsl_grade::HslGrade)| {
            let mut g = crate::hsl_grade::HslGrade::default();
            f(&mut g);
            look_of(&graded(&g))
        };
        // Hue +100 on blue (band 5): the band's mean hue moves, its colourfulness and lightness hardly do
        let hue = move_one(&|g| g.hue[5] = 1.0);
        let moved = (hue.mixer.bands[5].hue_shift - before.mixer.bands[5].hue_shift).abs();
        assert!(moved > 8.0, "the blue band's hue moved by {moved} degrees");
        assert!((hue.mixer.bands[1].hue_shift - before.mixer.bands[1].hue_shift).abs() < 1.5, "the orange band did not");
        // Saturation +100 on blue: its chroma rises
        let sat = move_one(&|g| g.sat[5] = 1.0);
        assert!(sat.mixer.bands[5].chroma > before.mixer.bands[5].chroma * 1.25, "{} -> {}", before.mixer.bands[5].chroma, sat.mixer.bands[5].chroma);
        assert!((sat.mixer.bands[3].chroma / before.mixer.bands[3].chroma - 1.0).abs() < 0.05, "the green band's colour stayed");
        // Luminance -100 on blue: its lightness falls
        let lum = move_one(&|g| g.lum[5] = -1.0);
        assert!(lum.mixer.bands[5].lightness < before.mixer.bands[5].lightness - 0.03, "{} -> {}", before.mixer.bands[5].lightness, lum.mixer.bands[5].lightness);
        assert!((lum.mixer.bands[3].lightness - before.mixer.bands[3].lightness).abs() < 0.01, "the green band's light stayed");
    }

    /// The grading's wheels tint their own zone: blue shadows pull the shadows' b toward blue (negative), the highlights stay.
    #[test]
    fn a_wheel_tints_its_own_zone_and_no_other() {
        let before = look_of(&palette().0);
        let mut g = crate::hsl_grade::HslGrade::default();
        g.wheel_hue[0] = 240.0;
        g.wheel_sat[0] = 0.6;
        let after = look_of(&graded(&g));
        let (s0, s2) = (&before.grading.zones[0], &before.grading.zones[2]);
        let (s1, s3) = (&after.grading.zones[0], &after.grading.zones[2]);
        assert!(s1.b < s0.b - 0.008, "the shadows are bluer: b {} -> {}", s0.b, s1.b);
        assert!((s3.b - s2.b).abs() < (s1.b - s0.b).abs() * 0.4, "the highlights hardly moved: {} -> {}", s2.b, s3.b);
    }

    /// A relative target takes the source's change band by band and zone by zone; with nothing changed the target keeps its own.
    #[test]
    fn a_relative_target_carries_the_mixer_and_grading_change() {
        let neutral = look_of(&palette().0);
        let mut g = crate::hsl_grade::HslGrade::default();
        g.hue[5] = 1.0;
        g.sat[0] = 0.5;
        g.wheel_hue[0] = 240.0;
        g.wheel_sat[0] = 0.6;
        let developed = look_of(&graded(&g));
        // the target is the palette too: it gets exactly the source's developed numbers
        let rel = relative_targets(&neutral, &neutral, &developed);
        for k in 0..8 {
            near(rel.mixer.bands[k].hue_shift, developed.mixer.bands[k].hue_shift, 1e-3, "band hue");
            near(rel.mixer.bands[k].chroma, developed.mixer.bands[k].chroma, 1e-4, "band chroma");
        }
        for z in 0..3 {
            near(rel.grading.zones[z].b, developed.grading.zones[z].b, 1e-4, "zone b");
        }
        // nothing changed: the target keeps its own
        let same = relative_targets(&neutral, &neutral, &neutral);
        assert_eq!((same.mixer, same.grading), (neutral.mixer, neutral.grading));
        // a band the target has none of (a grey picture) stays empty: a shift of nothing is not a shift
        let grey = measure(&flat(16, 16, [128, 128, 128]), 16, 16, None);
        let rel_grey = relative_targets(&grey, &neutral, &developed);
        assert_eq!(rel_grey.mixer, MixerTargets::NONE);
    }
}
