//! What a frame's tone looks like, as numbers: brightness, contrast, clipping,
//! colour, read from the 320 px thumbnail (the one the grid shows). Global
//! statistics only, no model. This is the one brightness and contrast
//! measurement in the app: the develop-state tags (`crate::tags_from_stats`),
//! the rank's exposure, contrast and colour sub-scores (`crate::rubric::tone`)
//! and the Analysis view all read it.
//!
//! This is measurement and nothing else. How good those numbers are (how much
//! clipping is too much, what mean brightness is healthy) is judged by
//! `crate::rubric::tone`, and what they say about the frame's develop state by
//! `crate::tags_from_stats`. What counts as clipped (Rec. 709 luma at 251 or
//! more, or at 4 or less) is part of what is measured, so it lives here; the
//! blown-area measure (`crate::blown`) uses the same white line.

use serde::{Deserialize, Serialize};

/// The version of how [`ImageStats`] is measured. Stored inside every
/// measurement, so a measurement made another way (an older version, or none
/// at all: 0) is measured again, from the cached thumbnail, by the next pass
/// that wants it. Bump when [`measure_rgb`], the image it reads, or a field's
/// definition changes.
pub const STATS_VERSION: u32 = 2;

/// A frame's tone, measured once from its 320 px thumbnail. The analysis
/// record (`analysis::Measured::stats`) and the catalog (`stats_json`) store
/// it; every score and tag is judged from it on read.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ImageStats {
    /// [`STATS_VERSION`] when measured; 0 for a measurement from before the
    /// field existed (the 512 px stats image), which is not current.
    #[serde(default)]
    pub v: u32,
    /// Mean brightness (Rec. 709 luma), 0..255.
    pub luma_mean: f64,
    /// Standard deviation of brightness, 0..255 steps.
    pub luma_std: f64,
    /// Brightness at the 95th percentile minus the 5th, in whole 0..255 steps.
    #[serde(default)]
    pub luma_spread: f64,
    /// Share of pixels (0..1) at brightness 4 or less.
    pub clip_low: f64,
    /// Share of pixels (0..1) at brightness 251 or more.
    pub clip_high: f64,
    /// Share of pixels below quarter brightness (64): the low-key sense.
    pub dark_frac: f64,
    /// Share of pixels above three-quarter brightness (192): the high-key sense.
    pub bright_frac: f64,
    /// Mean saturation, 0..1: each pixel's largest channel minus its smallest,
    /// over 255.
    pub chroma_mean: f64,
    /// Hasler-Susstrunk colourfulness: the spread of the red-green and
    /// yellow-blue opponent channels plus 0.3 of their mean offset, on a
    /// 0..255 channel scale (about 0 for grey, 100+ for vivid).
    #[serde(default)]
    pub colourfulness: f64,
    pub r_mean: f64,
    pub g_mean: f64,
    pub b_mean: f64,
    /// How dark the corners are against the picture just inside them, 0 (no darker) to 1 (black): each corner's
    /// brightness 2% of the way to the centre over its brightness 30% of the way in, and this is 1 minus the higher
    /// of the two corners of the best side (the top, the bottom, the left or the right), so both must be dark: a dark
    /// tree in one corner, or in two opposite ones, is not it. A corner is judged only where the inner point is
    /// bright enough to say (50 of 255); 0 when no side has both judged. An ND filter, hood or
    /// holder in the way of a 15 mm lens leaves a corner at a few percent of the picture inside it (#689; 5811-5813 on
    /// Juniper Picnic 91); a lens's own vignetting stays near 70%.
    #[serde(default)]
    pub corner_dark: f64,
}

impl ImageStats {
    /// Measured the current way, so it can be trusted and judged.
    pub fn is_current(&self) -> bool {
        self.v == STATS_VERSION
    }
}

/// Whether a stored measurement (as the catalog holds it, JSON) is current.
/// `false` for anything that doesn't parse.
pub fn stats_json_is_current(json: &str) -> bool {
    serde_json::from_str::<ImageStats>(json).is_ok_and(|s| s.is_current())
}

/// Measure a JPEG thumbnail, or `None` when it won't decode or has fewer than
/// 16 pixels.
pub fn measure(thumb_jpeg: &[u8]) -> Option<ImageStats> {
    let rgb = image::load_from_memory(thumb_jpeg).ok()?.to_rgb8();
    measure_rgb(&rgb)
}

pub(crate) fn measure_rgb(rgb: &image::RgbImage) -> Option<ImageStats> {
    let n = (rgb.width() as u64 * rgb.height() as u64) as f64;
    if n < 16.0 {
        return None;
    }

    // Whole-step histogram, for the percentiles.
    let mut hist = [0u64; 256];
    let (mut sum_l, mut sum_l2) = (0f64, 0f64);
    let (mut clo, mut chi, mut dk, mut br) = (0u64, 0u64, 0u64, 0u64);
    let (mut sr, mut sg, mut sb, mut sc) = (0f64, 0f64, 0f64, 0f64);
    // Colourfulness (Hasler-Susstrunk): rg = R-G, yb = 0.5(R+G)-B.
    let (mut s_rg, mut s_rg2, mut s_yb, mut s_yb2) = (0f64, 0f64, 0f64, 0f64);
    for px in rgb.pixels() {
        let (r, g, b) = (px.0[0] as f64, px.0[1] as f64, px.0[2] as f64);
        let l = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        hist[l.round().clamp(0.0, 255.0) as usize] += 1;
        sum_l += l;
        sum_l2 += l * l;
        clo += (l <= 4.0) as u64;
        chi += (l >= crate::blown::BLOWN_LUMA) as u64;
        dk += (l < 64.0) as u64;
        br += (l > 192.0) as u64;
        sr += r;
        sg += g;
        sb += b;
        sc += (r.max(g).max(b) - r.min(g).min(b)) / 255.0;
        let rg = r - g;
        let yb = 0.5 * (r + g) - b;
        s_rg += rg;
        s_rg2 += rg * rg;
        s_yb += yb;
        s_yb2 += yb * yb;
    }

    let luma_mean = sum_l / n;
    let pct = |q: f64| -> f64 {
        let target = (q * n) as u64;
        let mut acc = 0u64;
        for (i, &c) in hist.iter().enumerate() {
            acc += c;
            if acc >= target {
                return i as f64;
            }
        }
        255.0
    };
    let std = |s: f64, s2: f64| ((s2 / n - (s / n).powi(2)).max(0.0)).sqrt();
    let mean_c = ((s_rg / n).powi(2) + (s_yb / n).powi(2)).sqrt();
    let std_c = (std(s_rg, s_rg2).powi(2) + std(s_yb, s_yb2).powi(2)).sqrt();

    Some(ImageStats {
        v: STATS_VERSION,
        luma_mean,
        luma_std: std(sum_l, sum_l2),
        luma_spread: (pct(0.95) - pct(0.05)).max(0.0),
        clip_low: clo as f64 / n,
        clip_high: chi as f64 / n,
        dark_frac: dk as f64 / n,
        bright_frac: br as f64 / n,
        chroma_mean: sc / n,
        colourfulness: std_c + 0.3 * mean_c,
        r_mean: sr / n,
        g_mean: sg / n,
        b_mean: sb / n,
        corner_dark: corner_dark(rgb),
    })
}

/// How far toward the centre the corner sample and the reference sample are, as a share of the way.
const CORNER_AT: f64 = 0.02;
const REFERENCE_AT: f64 = 0.30;
/// An inner point darker than this (of 255) says too little to judge a corner against: a night sky, a dark scene.
const CORNER_REFERENCE_MIN: f64 = 50.0;

/// [`ImageStats::corner_dark`].
fn corner_dark(rgb: &image::RgbImage) -> f64 {
    let (w, h) = (rgb.width() as f64, rgb.height() as f64);
    // 3x3 mean luma around the point `t` of the way from (cx, cy) to the centre
    let at = |cx: f64, cy: f64, t: f64| -> f64 {
        let (x, y) = (cx + (w / 2.0 - cx) * t, cy + (h / 2.0 - cy) * t);
        let (mut sum, mut n) = (0f64, 0f64);
        for yy in (y.round() as i64 - 1)..=(y.round() as i64 + 1) {
            for xx in (x.round() as i64 - 1)..=(x.round() as i64 + 1) {
                if xx >= 0 && yy >= 0 && (xx as u32) < rgb.width() && (yy as u32) < rgb.height() {
                    let p = rgb.get_pixel(xx as u32, yy as u32).0;
                    sum += 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                    n += 1.0;
                }
            }
        }
        sum / n.max(1.0)
    };
    // TL, TR, BL, BR: the ratio where the inner point is bright enough to judge
    let ratio = |cx: f64, cy: f64| -> Option<f64> {
        let reference = at(cx, cy, REFERENCE_AT);
        (reference >= CORNER_REFERENCE_MIN).then(|| (at(cx, cy, CORNER_AT) / reference).clamp(0.0, 1.0))
    };
    let (tl, tr, bl, br) = (ratio(0.0, 0.0), ratio(w - 1.0, 0.0), ratio(0.0, h - 1.0), ratio(w - 1.0, h - 1.0));
    // an obstruction darkens the two corners of a side together; the worse (higher) ratio of a pair is what both reach
    [(tl, tr), (bl, br), (tl, bl), (tr, br)]
        .iter()
        .filter_map(|&(a, b)| Some(1.0 - a?.max(b?)))
        .fold(0.0, f64::max)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn img(w: u32, h: u32, f: impl Fn(u32, u32) -> [u8; 3]) -> image::RgbImage {
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb(f(x, y)))
    }

    /// Each field against a value worked out by hand.
    #[test]
    fn each_field_measures_what_it_says() {
        // Left quarter black, next quarter white, right half mid grey (128).
        let s = measure_rgb(&img(80, 40, |x, _| match x {
            0..=19 => [0, 0, 0],
            20..=39 => [255, 255, 255],
            _ => [128, 128, 128],
        }))
        .unwrap();
        assert_eq!(s.v, STATS_VERSION);
        let l255 = 0.2126 * 255.0 + 0.7152 * 255.0 + 0.0722 * 255.0;
        let l128 = 0.2126 * 128.0 + 0.7152 * 128.0 + 0.0722 * 128.0;
        let mean = 0.25 * l255 + 0.5 * l128;
        assert!((s.luma_mean - mean).abs() < 1e-9, "{s:?}");
        let var = 0.25 * l255 * l255 + 0.5 * l128 * l128 - mean * mean;
        assert!((s.luma_std - var.sqrt()).abs() < 1e-9, "{s:?}");
        assert_eq!((s.clip_low, s.clip_high, s.dark_frac, s.bright_frac), (0.25, 0.25, 0.25, 0.25));
        assert_eq!(s.luma_spread, 255.0, "5th percentile black, 95th white");
        assert_eq!((s.chroma_mean, s.colourfulness), (0.0, 0.0), "grey has no colour");
        assert!((s.r_mean - (0.25 * 255.0 + 0.5 * 128.0)).abs() < 1e-9);

        // Saturated red and blue: colourful, not blown, though a channel is 255.
        let rb = measure_rgb(&img(64, 48, |x, _| if x % 2 == 0 { [255, 0, 0] } else { [0, 0, 255] })).unwrap();
        assert_eq!((rb.clip_high, rb.chroma_mean), (0.0, 1.0));
        assert!(rb.colourfulness > 100.0, "{rb:?}");
    }

    /// A frame of `edge` brightness with a quarter-disc of `corner` brightness (radius an eighth of the width) cut
    /// from the corners listed (0 top-left, 1 top-right, 2 bottom-left, 3 bottom-right).
    fn with_corners(edge: u8, corner: u8, which: &[u32]) -> image::RgbImage {
        let (w, h) = (200u32, 150u32);
        let r = (w / 8) as f64;
        img(w, h, |x, y| {
            let hit = which.iter().any(|c| {
                let (cx, cy) = (if c % 2 == 0 { 0.0 } else { w as f64 }, if *c < 2 { 0.0 } else { h as f64 });
                ((x as f64 - cx).powi(2) + (y as f64 - cy).powi(2)).sqrt() < r
            });
            let v = if hit { corner } else { edge };
            [v, v, v]
        })
    }

    /// #689: corners at 10% of the picture inside them are an obstruction and read as dark corners; a lens's own vignetting (70% of
    /// the edge) is far from it, and a frame whose edges are too dark to judge (a night sky) says nothing.
    #[test]
    fn dark_corners_read_a_blocked_corner_and_not_vignetting_or_a_night_sky() {
        assert_eq!(STATS_VERSION, 2, "corner_dark changes what is measured: bump the version so a catalog measures again");
        let dark = |e, c, which: &[u32]| measure_rgb(&with_corners(e, c, which)).unwrap().corner_dark;
        let all = [0, 1, 2, 3];
        assert!(dark(160, 16, &all) > 0.85, "10% corners: {}", dark(160, 16, &all));
        let two = dark(160, 10, &[0, 1]);
        assert!(two > 0.85, "two blocked corners (Juniper Picnic 91's top pair): {two}");
        assert_eq!(dark(160, 10, &[0]), 0.0, "one dark corner is a tree or a shadow, not an obstruction");
        assert_eq!(dark(160, 10, &[0, 3]), 0.0, "two opposite corners are a scene, not an obstruction");
        let vignette = dark(160, 112, &all);
        assert!((vignette - 0.30).abs() < 0.05 && vignette < 0.70, "70% of the edge is a lens vignette: {vignette}");
        assert_eq!(dark(160, 160, &all), 0.0, "no dark corner");
        assert_eq!(dark(20, 0, &all), 0.0, "a night sky's edges are too dark to judge a corner against");
        assert_eq!(dark(160, 220, &all), 0.0, "a brighter corner is not dark");
    }

    /// The old stored measurement has no corner reading: it reads as 0 and, for being an old version, is measured again.
    #[test]
    fn an_old_stored_measurement_has_no_corner_reading() {
        let old = r#"{"v":1,"luma_mean":120.5,"luma_std":50.0,"clip_low":0.0,"clip_high":0.01,"dark_frac":0.1,"bright_frac":0.2,"chroma_mean":0.2,"r_mean":130.0,"g_mean":120.0,"b_mean":110.0}"#;
        let s: ImageStats = serde_json::from_str(old).unwrap();
        assert_eq!(s.corner_dark, 0.0);
        assert!(!stats_json_is_current(old), "version 1 is measured again");
    }

    /// The white line is the blown-area measure's (251), on the exact luma,
    /// computed the same way, so the two count the same pixels as blown.
    #[test]
    fn the_clip_lines_are_the_blown_measures_and_4() {
        let at = |v: u8| measure_rgb(&img(8, 8, |_, _| [v, v, v])).unwrap();
        for v in [249u8, 250, 251, 252, 255] {
            let blown = crate::blown::blown_of(&img(8, 8, |_, _| [v, v, v])).unwrap().blown as f64;
            assert_eq!(at(v).clip_high, blown, "grey {v}");
        }
        assert_eq!((at(250).clip_high, at(252).clip_high), (0.0, 1.0));
        assert_eq!((at(4).clip_low, at(5).clip_low), (1.0, 0.0));
        assert_eq!(measure_rgb(&img(3, 3, |_, _| [9, 9, 9])), None, "too small");
        assert_eq!(measure(b"not a jpeg"), None);
    }

    /// A measurement from before `v` and the fields only the thumbnail
    /// measures existed (the 512 px stats image, as the catalog stored it) still
    /// reads, and is not current.
    #[test]
    fn an_old_measurement_reads_and_is_not_current() {
        let old = r#"{"luma_mean":120.5,"luma_std":50.0,"clip_low":0.0,"clip_high":0.01,"dark_frac":0.1,"bright_frac":0.2,"chroma_mean":0.2,"r_mean":130.0,"g_mean":120.0,"b_mean":110.0}"#;
        let s: ImageStats = serde_json::from_str(old).unwrap();
        assert_eq!((s.v, s.luma_mean, s.luma_spread), (0, 120.5, 0.0));
        assert!(!s.is_current() && !stats_json_is_current(old) && !stats_json_is_current("nonsense"));
        let new = measure_rgb(&img(8, 8, |_, _| [9, 9, 9])).unwrap();
        assert!(stats_json_is_current(&serde_json::to_string(&new).unwrap()));
    }

    /// The stored measurement must come back exactly, or a score judged from
    /// it could differ from the one judged at measure time.
    #[test]
    fn a_stored_measurement_reads_back_exactly() {
        let mut x: u64 = 0x9E3779B97F4A7C15;
        let mut next = || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            (x >> 11) as f64 / (1u64 << 53) as f64
        };
        for _ in 0..20_000 {
            let s = ImageStats {
                v: STATS_VERSION,
                luma_mean: next() * 255.0,
                luma_std: next() * 128.0,
                luma_spread: (next() * 255.0).round(),
                clip_low: next(),
                clip_high: next(),
                dark_frac: next(),
                bright_frac: next(),
                chroma_mean: next(),
                colourfulness: next() * 150.0,
                r_mean: next() * 255.0,
                g_mean: next() * 255.0,
                b_mean: next() * 255.0,
                corner_dark: next(),
            };
            let back: ImageStats = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
            assert_eq!(serde_json::to_string(&back).unwrap(), serde_json::to_string(&s).unwrap());
            assert_eq!(back.luma_mean.to_bits(), s.luma_mean.to_bits());
            assert_eq!(back.clip_high.to_bits(), s.clip_high.to_bits());
            assert_eq!(back.colourfulness.to_bits(), s.colourfulness.to_bits());
        }
    }
}
