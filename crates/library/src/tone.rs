//! What a frame's tone looks like, as numbers: the clipped shares, the mean and
//! spread of brightness, and the colourfulness index, read from the 320 px
//! thumbnail's JPEG bytes. Global statistics only, no model.
//!
//! This is measurement and nothing else. How good those numbers are (how much
//! clipping is too much, what mean brightness is healthy) is judged by
//! `crate::rubric::tone`. What counts as clipped (the histogram bins 250..=255
//! and 0..=4) is part of what is measured, so it lives here.

/// The raw tone numbers of one thumbnail. The analysis record stores these
/// (`analysis::Measured::tone_measure`), and the rank's sub-scores are judged
/// from them on every read, so a rubric change reaches every frame without a
/// decode.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct ToneMeasure {
    /// Share of pixels (0..1) with brightness 250 or more.
    pub hi_clip: f64,
    /// Share of pixels (0..1) with brightness 4 or less.
    pub lo_clip: f64,
    /// Mean brightness, 0..255.
    pub mean: f64,
    /// Brightness at the 95th percentile minus the 5th, in 0..255 steps.
    pub spread: f64,
    /// Hasler-Susstrunk colourfulness: the spread of the red-green and
    /// yellow-blue opponent channels plus 0.3 of their mean offset, on a
    /// 0..255 channel scale (about 0 for grey, 100+ for vivid).
    pub colourfulness: f64,
}

/// Measure the tone of a JPEG thumbnail, or `None` when it won't decode or has
/// fewer than 16 pixels.
pub fn measure(thumb_jpeg: &[u8]) -> Option<ToneMeasure> {
    let rgb = image::load_from_memory(thumb_jpeg).ok()?.to_rgb8();
    measure_rgb(&rgb)
}

pub(crate) fn measure_rgb(rgb: &image::RgbImage) -> Option<ToneMeasure> {
    let n = (rgb.width() * rgb.height()) as f64;
    if n < 16.0 {
        return None;
    }

    let mut hist = [0u32; 256];
    // Colourfulness (Hasler-Susstrunk): rg = R-G, yb = 0.5(R+G)-B.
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

    let std = |s: f64, s2: f64| ((s2 / n - (s / n).powi(2)).max(0.0)).sqrt();
    let mean_c = ((s_rg / n).powi(2) + (s_yb / n).powi(2)).sqrt();
    let std_c = (std(s_rg, s_rg2).powi(2) + std(s_yb, s_yb2).powi(2)).sqrt();
    let colourfulness = std_c + 0.3 * mean_c;

    Some(ToneMeasure { hi_clip, lo_clip, mean, spread, colourfulness })
}
