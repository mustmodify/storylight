//! How good a frame's tone is, from the numbers `crate::tone` measures: the
//! exposure, contrast and colour sub-scores the rank uses.
//!
//! Each sub-score is 0..1 in the rank; here it is a [`Score`] (0..4, the
//! sub-score times four, which is exact) and [`Score::unit_interval`] turns it
//! back. The analysis record stores the measurement, not these scores, so they
//! are judged here on every read and a change below reaches every frame at
//! once. The penalties, bands and constants below are the whole judgement;
//! nothing here reads pixels.
//!
//! First-pass, tuned by eye on real shoots (docs/design/best-of-stack.md), not
//! fitted to labels.

use super::{Quantity, Rubric, Score, Unit};
use crate::tone::ToneMeasure;

/// Exposure: penalise heavy clipping (highlights weigh more) and a mean far
/// from a broad midtone band. Low-key and high-key are legitimate, so these are
/// soft penalties. It judges three numbers together (the highlight share, the
/// shadow share and the mean), so it is not a single-value [`Rubric`].
pub struct Exposure;

impl Exposure {
    pub fn id(&self) -> &'static str {
        "exposure"
    }

    /// The score, or `None` when a quantity is in the wrong unit or isn't a
    /// finite number. Expects [`Unit::FrameFraction`] for both clips and
    /// [`Unit::MeanBrightness`] for the mean.
    pub fn score(&self, hi_clip: Quantity, lo_clip: Quantity, mean: Quantity) -> Option<Score> {
        let ok = |q: Quantity, u: Unit| q.unit == u && q.value.is_finite();
        (ok(hi_clip, Unit::FrameFraction) && ok(lo_clip, Unit::FrameFraction) && ok(mean, Unit::MeanBrightness))
            .then(|| self.judge(hi_clip.value, lo_clip.value, mean.value))
    }

    pub fn judge(&self, hi_clip: f64, lo_clip: f64, mean: f64) -> Score {
        let pen_hi = ((hi_clip - 0.01) * 5.0).clamp(0.0, 1.0);
        let pen_lo = ((lo_clip - 0.02) * 4.0).clamp(0.0, 1.0);
        let bri_pen = if mean < 70.0 {
            (70.0 - mean) / 140.0
        } else if mean > 190.0 {
            (mean - 190.0) / 130.0
        } else {
            0.0
        };
        let sub = (1.0 - 0.7 * pen_hi - 0.5 * pen_lo - 0.4 * bri_pen).clamp(0.0, 1.0);
        Score::new((sub * 4.0) as f32)
    }
}

/// Contrast: the 5th to 95th percentile brightness spread; a healthy range is
/// rewarded, capped. 0 at a spread of 30 or less, 4 at 160 or more.
pub struct Contrast;

impl Rubric for Contrast {
    fn id(&self) -> &'static str {
        "contrast"
    }
    fn unit(&self) -> Unit {
        Unit::BrightnessSpread
    }
    fn judge(&self, spread: f64) -> Score {
        Score::new((((spread - 30.0) / 130.0).clamp(0.0, 1.0) * 4.0) as f32)
    }
}

/// Colour: a mild reward for colourfulness, with a low weight in the rank so it
/// can't out-vote a technically better but muted frame. 0 for grey, 4 at an
/// index of 80 or more.
pub struct Colour;

impl Rubric for Colour {
    fn id(&self) -> &'static str {
        "colour"
    }
    fn unit(&self) -> Unit {
        Unit::Colourfulness
    }
    fn judge(&self, index: f64) -> Score {
        Score::new(((index / 80.0).clamp(0.0, 1.0) * 4.0) as f32)
    }
}

/// The rank's three tone sub-scores, each 0..1: exposure, contrast, colour.
pub fn sub_scores(t: &ToneMeasure) -> (f32, f32, f32) {
    let exposure = Exposure.judge(t.hi_clip, t.lo_clip, t.mean);
    (exposure.unit_interval(), Contrast.judge(t.spread).unit_interval(), Colour.judge(t.colourfulness).unit_interval())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The function this replaced, copied here so the rubrics are proven
    /// identical to it. It measured and judged together; the images below are
    /// pushed through it whole.
    fn old_tone_of(thumb_jpeg: &[u8]) -> Option<(f32, f32, f32)> {
        let rgb = image::load_from_memory(thumb_jpeg).ok()?.to_rgb8();
        old_tone_rgb(&rgb)
    }

    fn old_tone_rgb(rgb: &image::RgbImage) -> Option<(f32, f32, f32)> {
        let n = (rgb.width() * rgb.height()) as f64;
        if n < 16.0 {
            return None;
        }
        let mut hist = [0u32; 256];
        let (mut s_rg, mut s_rg2, mut s_yb, mut s_yb2) = (0f64, 0f64, 0f64, 0f64);
        for px in rgb.pixels() {
            let (r, g, b) = (px.0[0] as f64, px.0[1] as f64, px.0[2] as f64);
            let lum = (0.2126 * r + 0.7152 * g + 0.0722 * b).round().clamp(0.0, 255.0) as usize;
            hist[lum] += 1;
            let rg = r - g;
            let yb = 0.5 * (r + g) - b;
            s_rg += rg;
            s_rg2 += rg * rg;
            s_yb += yb;
            s_yb2 += yb * yb;
        }
        let frac = |lo: usize, hi: usize| (lo..=hi).map(|i| hist[i]).sum::<u32>() as f64 / n;
        let hi_clip = frac(250, 255);
        let lo_clip = frac(0, 4);
        let mean = (0..256).map(|i| i as f64 * hist[i] as f64).sum::<f64>() / n;
        let pen_hi = ((hi_clip - 0.01) * 5.0).clamp(0.0, 1.0);
        let pen_lo = ((lo_clip - 0.02) * 4.0).clamp(0.0, 1.0);
        let bri_pen = if mean < 70.0 {
            (70.0 - mean) / 140.0
        } else if mean > 190.0 {
            (mean - 190.0) / 130.0
        } else {
            0.0
        };
        let exposure = (1.0 - 0.7 * pen_hi - 0.5 * pen_lo - 0.4 * bri_pen).clamp(0.0, 1.0) as f32;
        let pct = |q: f64| -> f64 {
            let target = (q * n) as u32;
            let mut acc = 0u32;
            for i in 0..256 {
                acc += hist[i];
                if acc >= target {
                    return i as f64;
                }
            }
            255.0
        };
        let spread = (pct(0.95) - pct(0.05)).max(0.0);
        let contrast = (((spread - 30.0) / 130.0).clamp(0.0, 1.0)) as f32;
        let std = |s: f64, s2: f64| ((s2 / n - (s / n).powi(2)).max(0.0)).sqrt();
        let mean_c = ((s_rg / n).powi(2) + (s_yb / n).powi(2)).sqrt();
        let std_c = (std(s_rg, s_rg2).powi(2) + std(s_yb, s_yb2).powi(2)).sqrt();
        let color = (((std_c + 0.3 * mean_c) / 80.0).clamp(0.0, 1.0)) as f32;
        Some((exposure, contrast, color))
    }

    fn old_exposure(hi_clip: f64, lo_clip: f64, mean: f64) -> f32 {
        let pen_hi = ((hi_clip - 0.01) * 5.0).clamp(0.0, 1.0);
        let pen_lo = ((lo_clip - 0.02) * 4.0).clamp(0.0, 1.0);
        let bri_pen = if mean < 70.0 {
            (70.0 - mean) / 140.0
        } else if mean > 190.0 {
            (mean - 190.0) / 130.0
        } else {
            0.0
        };
        (1.0 - 0.7 * pen_hi - 0.5 * pen_lo - 0.4 * bri_pen).clamp(0.0, 1.0) as f32
    }

    fn bits(t: (f32, f32, f32)) -> (u32, u32, u32) {
        (t.0.to_bits(), t.1.to_bits(), t.2.to_bits())
    }

    #[test]
    fn exposure_is_identical_to_the_old_formula_over_a_sweep() {
        let mut n = 0u32;
        // Clip shares 0..1 in 1/400 steps (past both penalty edges: 0.01, 0.21,
        // 0.02, 0.27), mean 0..255 in steps of 1.25, plus the band edges.
        let means = (0..=204).map(|i| i as f64 * 1.25).chain([69.999, 70.0, 70.001, 189.999, 190.0, 190.001]);
        let means: Vec<f64> = means.collect();
        for h in 0..=400 {
            let hi = h as f64 / 400.0;
            for l in (0..=400).step_by(7) {
                let lo = l as f64 / 400.0;
                for &m in &means {
                    assert_eq!(Exposure.judge(hi, lo, m).unit_interval().to_bits(), old_exposure(hi, lo, m).to_bits(), "hi {hi} lo {lo} mean {m}");
                    n += 1;
                }
            }
        }
        for (hi, lo) in [(0.01, 0.02), (0.21, 0.27), (0.0, 0.0), (1.0, 1.0), (0.010000001, 0.020000001)] {
            for m in [0.0, 70.0, 130.0, 190.0, 255.0] {
                assert_eq!(Exposure.judge(hi, lo, m).unit_interval().to_bits(), old_exposure(hi, lo, m).to_bits());
                n += 1;
            }
        }
        eprintln!("exposure: {n} inputs identical");
    }

    #[test]
    fn contrast_and_colour_are_identical_to_the_old_formulas() {
        let mut n = 0u32;
        // Spread comes in whole steps 0..255.
        for s in 0..=255_u32 {
            let s = s as f64;
            let old = (((s - 30.0) / 130.0).clamp(0.0, 1.0)) as f32;
            assert_eq!(Contrast.judge(s).unit_interval().to_bits(), old.to_bits(), "spread {s}");
            n += 1;
        }
        for s in [29.999_f64, 30.0, 30.001, 159.999, 160.0, 160.001, -3.0] {
            let old = (((s - 30.0) / 130.0).clamp(0.0, 1.0)) as f32;
            assert_eq!(Contrast.judge(s).unit_interval().to_bits(), old.to_bits(), "spread {s}");
            n += 1;
        }
        // Colourfulness: 0..200 in steps of 0.01, plus the 80 edge.
        for i in 0..=20_000 {
            let c = i as f64 * 0.01;
            let old = ((c / 80.0).clamp(0.0, 1.0)) as f32;
            assert_eq!(Colour.judge(c).unit_interval().to_bits(), old.to_bits(), "index {c}");
            n += 1;
        }
        for c in [79.999_f64, 80.0, 80.001, 0.0, 1e-9] {
            let old = ((c / 80.0).clamp(0.0, 1.0)) as f32;
            assert_eq!(Colour.judge(c).unit_interval().to_bits(), old.to_bits(), "index {c}");
            n += 1;
        }
        eprintln!("contrast and colour: {n} inputs identical");
    }

    /// A synthetic 64x48 image from a pixel function.
    fn img(f: impl Fn(u32, u32) -> [u8; 3]) -> image::RgbImage {
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb(f(x, y)))
    }

    fn jpeg_of(rgb: &image::RgbImage) -> Vec<u8> {
        let mut out = Vec::new();
        image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 92).encode_image(rgb).unwrap();
        out
    }

    /// Cheap deterministic noise, so no test depends on a random generator.
    fn noise(x: u32, y: u32, k: u32) -> u8 {
        let mut h = x.wrapping_mul(374761393) ^ y.wrapping_mul(668265263) ^ k.wrapping_mul(2246822519);
        h = (h ^ (h >> 13)).wrapping_mul(1274126177);
        ((h ^ (h >> 16)) & 0xff) as u8
    }

    #[test]
    fn the_whole_pipeline_is_identical_on_synthetic_images() {
        let cases: Vec<(&str, image::RgbImage)> = vec![
            ("flat mid grey", img(|_, _| [128, 128, 128])),
            ("flat black", img(|_, _| [0, 0, 0])),
            ("flat white", img(|_, _| [255, 255, 255])),
            ("high contrast", img(|x, _| if x < 32 { [5, 5, 5] } else { [250, 250, 250] })),
            ("blown (30% white)", img(|x, _| if x < 20 { [255, 255, 255] } else { [120, 130, 110] })),
            ("blown (1% white edge)", img(|x, y| if x == 0 && y < 7 { [255, 255, 255] } else { [120, 120, 120] })),
            ("crushed (40% black)", img(|x, _| if x < 26 { [0, 0, 0] } else { [90, 80, 70] })),
            ("colourful", img(|x, y| [noise(x, y, 1), noise(x, y, 2), noise(x, y, 3)])),
            ("saturated red/blue", img(|x, _| if x % 2 == 0 { [255, 0, 0] } else { [0, 0, 255] })),
            ("grey gradient", img(|x, _| [(x * 4) as u8; 3])),
            ("dark low-key", img(|x, y| [20 + noise(x, y, 4) / 16, 18, 22])),
            ("bright high-key", img(|x, y| [200 + noise(x, y, 5) / 8, 205, 210])),
            ("warm cast", img(|x, y| [190 + noise(x, y, 6) / 8, 140, 90])),
            ("tiny 3x3 (too small)", image::RgbImage::from_fn(3, 3, |_, _| image::Rgb([9, 9, 9]))),
        ];
        for (name, rgb) in &cases {
            // The pixels directly (no codec), then the JPEG bytes the app feeds it.
            let old = old_tone_rgb(rgb);
            let new = crate::tone::measure_rgb(rgb).map(|t| sub_scores(&t));
            assert_eq!(old.map(bits), new.map(bits), "{name} (pixels): {old:?} vs {new:?}");
            if rgb.width() >= 8 {
                let j = jpeg_of(rgb);
                let (old, new) = (old_tone_of(&j), crate::tone::measure(&j).map(|t| sub_scores(&t)));
                assert_eq!(old.map(bits), new.map(bits), "{name} (jpeg): {old:?} vs {new:?}");
                eprintln!("{name}: {new:?}");
            }
        }
        assert_eq!(old_tone_of(b"not a jpeg"), None);
        assert_eq!(crate::tone::measure(b"not a jpeg"), None);
    }

    #[test]
    fn the_wrong_unit_is_refused_not_converted() {
        let f = Quantity::fraction;
        let mean = Quantity::new(128.0, Unit::MeanBrightness);
        assert!(Exposure.score(f(0.0), f(0.0), mean).is_some());
        assert_eq!(Exposure.score(f(0.0), f(0.0), Quantity::new(128.0, Unit::BrightnessSpread)), None);
        assert_eq!(Exposure.score(Quantity::new(0.0, Unit::SubScore), f(0.0), mean), None);
        assert_eq!(Contrast.score(Quantity::new(100.0, Unit::MeanBrightness)), None);
        assert_eq!(Colour.score(Quantity::new(50.0, Unit::Colourfulness)).map(Score::get), Some(2.5));
    }
}
