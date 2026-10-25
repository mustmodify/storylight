//! The default look for a raw: Lightroom's own default rendering, measured.
//!
//! A raw has no look of its own. Lightroom gives it one by default: it lifts
//! the midtones about a stop and rolls the highlights off smoothly instead of
//! clipping them, which keeps a bright sky blue. Without it a raw looks duller
//! and darker than the same photo in Lightroom (JW, 2026-08-23).
//!
//! This curve was measured, not designed: `examples/lr_calibrate.rs` matched
//! JW's Lightroom export of `Witchy Vibe Test Shoot 1/_T1A8902.CR3` (default
//! settings, Adobe Standard) against our linear Adobe Standard render of the
//! same raw, percentile by percentile, so no pixel had to line up. It maps
//! scene-linear luminance to display-linear luminance and already includes the
//! R5's baseline exposure. It is applied the DNG SDK's way, in linear ProPhoto
//! with the hue kept ([`crate::acr3_curve::rgb_tone`]), after every edit and
//! before the sRGB encode. Raws only: a JPEG was finished by whatever made it.
//!
//! Below 2^-8 the export's data is JPEG quantisation and noise, so the table
//! there is a straight line through black that meets the measured curve at
//! 2^-8 (the shadows keep their detail and black stays black).
//!
//! Re-measure for another camera, or if Lightroom's default changes. One frame
//! of one camera is the evidence; see TODO #167.

/// Output linear luminance at 64 inputs spaced evenly in stops, from 2^-12 to
/// 2^2 (`BASE_TONE_MIN_STOP` .. `BASE_TONE_MAX_STOP`).
pub const BASE_TONE: [f32; 64] = [
    0.000214, 0.000249, 0.000291, 0.000340, 0.000396, 0.000462, 0.000539, 0.000629, 0.000733, 0.000856,
    0.000998, 0.001164, 0.001358, 0.001584, 0.001848, 0.002156, 0.002515, 0.002933, 0.003422, 0.003861,
    0.004484, 0.005304, 0.006372, 0.007762, 0.009512, 0.011702, 0.014433, 0.017840, 0.022138, 0.027537,
    0.034285, 0.042662, 0.053073, 0.065994, 0.081802, 0.101080, 0.124627, 0.153431, 0.188982, 0.232158,
    0.282568, 0.339440, 0.401598, 0.466713, 0.531595, 0.594311, 0.653865, 0.709232, 0.759152, 0.802658,
    0.840231, 0.872486, 0.899426, 0.920540, 0.935744, 0.946159, 0.953477, 0.959609, 0.968923, 0.983676,
    0.996069, 1.000000, 1.000000, 1.000000,
];

pub const BASE_TONE_MIN_STOP: f32 = -12.0;
pub const BASE_TONE_MAX_STOP: f32 = 2.0;

/// Linear sRGB (D65) to linear ProPhoto (D50), Bradford-adapted, and back:
/// the curve is applied in ProPhoto, as Adobe applies its tone curves.
pub const SRGB_TO_PROPHOTO: [[f32; 3]; 3] = [
    [0.529_3, 0.330_0, 0.140_7],
    [0.098_4, 0.873_4, 0.028_2],
    [0.016_9, 0.117_7, 0.865_4],
];
pub const PROPHOTO_TO_SRGB: [[f32; 3]; 3] = [
    [2.034_2, -0.727_6, -0.306_6],
    [-0.228_8, 1.231_7, -0.002_9],
    [-0.008_6, -0.153_3, 1.161_9],
];

/// What the default look adds in stops, by ISO, on a Canon R5 (#544): Lightroom brightens a raw by a little that depends
/// on the ISO, and the curve above was fitted on one frame at ISO 800. Measured on 17 R5 frames (ISO 100 to 12800),
/// Adobe Standard, Lightroom everything zeroed against ours all zero: the EV at which our median matches Lightroom's, in
/// the central 40% of the frame (`tools/lr-calibration/baseline_by_iso.py`). Lightroom is about 0.2 EV brighter at ISO
/// 125 to 200 (0.13 to 0.29 over five frames), level at ISO 100 (one usable frame), and 0.05 to 0.14 darker from ISO 400
/// up. The step between 200 and 400 is where nothing was measured; Lightroom's own table steps at 250. Linear in log2 of
/// the ISO between the rows. `(ISO, stops)`.
pub const ISO_BASELINE: [(f32, f32); 7] =
    [(100.0, 0.05), (125.0, 0.20), (200.0, 0.20), (250.0, -0.05), (400.0, -0.07), (3200.0, -0.07), (12800.0, -0.13)];

/// The R5's own baseline exposure that the curve above has baked in, in stops (#495). The curve was fitted against Lightroom
/// at ISO 800, and [`ISO_BASELINE`] is only the residual by ISO on top of it. A profile that carries its own tone curve gets
/// no default look, so this baked part is added back before its curve. Evidence: the baseline Lightroom wrote into its Smart
/// Previews (DNG tag 50730), minus the residual row at the same ISO, is 0.47 (ISO 100), 0.41 (125 to 200), 0.46 (250) and
/// 0.46 (400): about 0.45 whatever the ISO. A Canon R5 only.
pub const BAKED_BASELINE_STOPS: f32 = 0.45;

/// [`ISO_BASELINE`] at `iso`, in stops. Below the first row and above the last, the row's value.
pub fn iso_baseline_stops(iso: f32) -> f32 {
    let t = &ISO_BASELINE;
    if !(iso > t[0].0) {
        return t[0].1;
    }
    for w in t.windows(2) {
        let ((a, va), (b, vb)) = (w[0], w[1]);
        if iso <= b {
            let f = (iso.log2() - a.log2()) / (b.log2() - a.log2());
            return va + (vb - va) * f;
        }
    }
    t[t.len() - 1].1
}

/// The curve at scene-linear `x`. Below the table it is linear through black;
/// above it, white.
pub fn base_tone(x: f32) -> f32 {
    if x <= 0.0 {
        return 0.0;
    }
    let n = (BASE_TONE.len() - 1) as f32;
    let f = (x.log2() - BASE_TONE_MIN_STOP) * n / (BASE_TONE_MAX_STOP - BASE_TONE_MIN_STOP);
    if f <= 0.0 {
        return x * BASE_TONE[0] / BASE_TONE_MIN_STOP.exp2();
    }
    if f >= n {
        return 1.0;
    }
    let i = f.floor() as usize;
    let t = f - i as f32;
    BASE_TONE[i] * (1.0 - t) + BASE_TONE[i + 1] * t
}

fn mul(m: &[[f32; 3]; 3], v: [f32; 3]) -> [f32; 3] {
    [0, 1, 2].map(|i| m[i][0] * v[0] + m[i][1] * v[1] + m[i][2] * v[2])
}

/// One pixel through the default look: linear sRGB in (edits applied), linear
/// sRGB out in 0..1. The CPU twin of `base_tone` in pipeline_common.wgsl.
pub fn apply(rgb: [f32; 3]) -> [f32; 3] {
    let pp = mul(&SRGB_TO_PROPHOTO, rgb).map(|c| c.max(0.0));
    let toned = crate::acr3_curve::rgb_tone(pp, base_tone);
    mul(&PROPHOTO_TO_SRGB, toned).map(|c| c.clamp(0.0, 1.0))
}

/// The sRGB transfer function (encode), as the display does it.
pub fn srgb_encode(v: f32) -> f32 {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.003_130_8 {
        12.92 * v
    } else {
        1.055 * v.powf(1.0 / 2.4) - 0.055
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_curve_rises_from_black_and_reaches_white() {
        assert!(BASE_TONE.windows(2).all(|w| w[1] >= w[0]), "monotone");
        assert_eq!(base_tone(0.0), 0.0);
        assert_eq!(base_tone(10.0), 1.0);
        // Continuous at the bottom of the table.
        let x0 = BASE_TONE_MIN_STOP.exp2();
        assert!((base_tone(x0 * 0.999) - base_tone(x0 * 1.001)).abs() < 1e-5);
    }

    #[test]
    fn it_lifts_the_mids_and_keeps_headroom_above_white() {
        // Scene 4 stops under white: about a stop brighter than linear.
        let mid = base_tone(1.0 / 16.0);
        assert!(mid > 0.11 && mid < 0.16, "{mid}");
        // Scene white is below display white: the highlights roll off...
        let w = base_tone(1.0);
        assert!(w > 0.9 && w < 0.97, "{w}");
        // ...and the stop above white still has somewhere to go.
        assert!(base_tone(2.0) > w);
    }

    /// No plateau and no lifted black in the deep shadows: the curve is
    /// linear through black below 2^-8, so every stop down halves the output.
    #[test]
    fn the_deep_shadows_keep_their_detail() {
        for s in [-14.0f32, -12.0, -10.5, -9.0] {
            let (a, b) = (base_tone(s.exp2()), base_tone((s + 1.0).exp2()));
            assert!((b / a - 2.0).abs() < 0.02, "stop {s}: {a} -> {b}");
        }
        assert!(srgb_encode(base_tone(1e-6)) < 1.0 / 255.0, "black stays black");
    }

    /// The measured rows read back, the steps in between are interpolated in log ISO, and nothing is added off the table.
    #[test]
    fn the_baseline_by_iso_reads_back_what_was_measured() {
        for (iso, stops) in ISO_BASELINE {
            assert!((iso_baseline_stops(iso) - stops).abs() < 1e-6, "ISO {iso}");
        }
        // Lightroom is brighter at ISO 125-200 and darker from ISO 400: the signs are the finding.
        assert!(iso_baseline_stops(160.0) > 0.15 && iso_baseline_stops(160.0) < 0.25);
        assert!(iso_baseline_stops(800.0) < 0.0 && iso_baseline_stops(6400.0) < 0.0);
        // Half way (in stops) between ISO 200 and 250 is between their rows.
        let mid = iso_baseline_stops((200.0f32 * 250.0).sqrt());
        assert!(mid < 0.2 && mid > -0.05, "{mid}");
        // Off the table: the end rows.
        assert_eq!(iso_baseline_stops(50.0), 0.05);
        assert_eq!(iso_baseline_stops(51200.0), -0.13);
        assert_eq!(iso_baseline_stops(f32::NAN), 0.05, "a nonsense ISO falls on the first row, never NaN");
    }

    #[test]
    fn grey_stays_grey() {
        let g = apply([0.2, 0.2, 0.2]);
        assert!((g[0] - g[1]).abs() < 1e-3 && (g[1] - g[2]).abs() < 1e-3, "{g:?}");
    }

    /// The shader carries its own copy of the table; they must agree.
    #[test]
    fn the_shader_table_matches() {
        let src = include_str!("shaders/pipeline_common.wgsl");
        let head = "var<private> BASE_TONE: array<f32, 64> = array<f32, 64>(";
        let start = src.find(head).expect("BASE_TONE in the shader") + head.len();
        let body = &src[start..start + src[start..].find(");").unwrap()];
        let nums: Vec<f32> = body
            .split(|c: char| c == ',' || c.is_whitespace())
            .filter(|s| !s.is_empty())
            .map(|s| s.parse().unwrap())
            .collect();
        assert_eq!(nums.len(), 64);
        for (a, b) in nums.iter().zip(BASE_TONE.iter()) {
            assert!((a - b).abs() < 1e-6, "{a} vs {b}");
        }
    }
}
