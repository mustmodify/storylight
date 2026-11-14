//! Auto (#71): the sliders Lightroom's Auto would reach for, from one number about the photo.
//!
//! Fitted on JW's R5 raws against Lightroom's own Auto exports (`examples/auto_fit.rs`, leave-one-out; the constants are the fit on the 27
//! exports of batch C, docs/design/auto-and-fix-it.md "Refit on batch C", #734): Lightroom's
//! Light and Colour sliders barely move from photo to photo except Exposure, which follows how bright the photo is.
//! So Auto is a fixed recipe plus an Exposure line through [`log_mean`]. It sets sliders only (no white balance); the
//! caller measures the photo after its lens correction and white balance (#71 ORDER).

/// Which Auto this is, kept with every run of it in the record (#864). Bump it whenever a constant below, or the way [`values`] uses them,
/// changes, so a run is never read as if an older or newer Auto had made it (the test `the_version_goes_with_the_constants` fails until you do).
pub const VERSION: u32 = 2;

/// Lightroom's Exposure as a line through the photo's [`log_mean`]: `EXPOSURE_A + EXPOSURE_B * log_mean`.
pub const EXPOSURE_A: f32 = -0.24;
pub const EXPOSURE_B: f32 = -0.30;
/// Exposure is held to this range (EV).
pub const EXPOSURE_RANGE: (f32, f32) = (-2.0, 3.0);

/// The sliders that do not follow the picture, in Develop's units: the median of Lightroom's Auto on the fit set.
pub const RECIPE: [(&str, f64); 7] = [
    ("contrast", 6.0),
    ("highlights", -65.0),
    ("shadows", 55.0),
    ("whites", 6.0),
    ("blacks", -18.0),
    ("vibrance", 20.0),
    ("saturation", 4.0),
];

fn lin(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.040_45 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// The mean of log2(Y / 0.18) over an sRGB8 picture: 0 for a photo whose average is middle grey, -1 for one stop
/// darker. Pure black pixels (a lens-corrected edge, a letterbox) are left out; `None` when nothing is left.
pub fn log_mean(rgb: &[u8]) -> Option<f32> {
    let (mut sum, mut n) = (0.0f64, 0u64);
    for px in rgb.chunks_exact(3) {
        if px == [0, 0, 0] {
            continue;
        }
        let y = 0.2126 * lin(px[0]) + 0.7152 * lin(px[1]) + 0.0722 * lin(px[2]);
        let l = (y.max(1e-4) / 0.18).log2();
        if l.is_finite() {
            sum += f64::from(l);
            n += 1;
        }
    }
    (n > 0).then(|| (sum / n as f64) as f32)
}

/// Exposure (EV) for a photo of this [`log_mean`].
pub fn exposure(stat: f32) -> f32 {
    (EXPOSURE_A + EXPOSURE_B * stat).clamp(EXPOSURE_RANGE.0, EXPOSURE_RANGE.1)
}

/// Auto's sliders for a photo of this [`log_mean`], as `(setting, value)` in Develop's units (Exposure to the
/// hundredth, the rest whole).
pub fn values(stat: f32) -> Vec<(&'static str, f64)> {
    let mut out = vec![("exposure", (f64::from(exposure(stat)) * 100.0).round() / 100.0)];
    out.extend(RECIPE.iter().copied());
    out
}

// ---- Auto WB (#739): the gate and the pull toward 3200 K ------------------------------------------------------------------------------
// JW (2026-11-08, 160): "Is it magically better? No but it's good enough." No image estimate beat the camera's own white balance (the 2026-10-11 grey
// world and the bright-pixel tries were worse than as shot); what did was a fixed prior on the dark, high-ISO frames (the stage, the indoors), where
// Lightroom's own Auto WB lands at 2850 to 3250 K: on a GATED frame the light is pulled WB_PULL of the way from the as-shot Kelvin toward
// WB_TARGET_K, in mired, Tint untouched. An ungated frame's white balance is left alone. The numbers are in docs/design/auto-and-fix-it.md.

/// The light Lightroom's Auto WB lands on, on the frames the gate takes (K).
pub const WB_TARGET_K: f32 = 3200.0;
/// How much of the way to [`WB_TARGET_K`], in mired, a run at full strength goes.
pub const WB_PULL: f32 = 0.25;
/// The gate: ISO at least this...
pub const WB_MIN_ISO: u32 = 1600;
/// ...and the photo at least this dark (the mean of log2(Y / 0.18), what [`log_mean`] reads), in stops.
pub const WB_MAX_STOPS: f32 = -1.6;

/// Is this a frame Auto WB acts on: a known ISO of [`WB_MIN_ISO`] or more, and a reading of [`WB_MAX_STOPS`] or darker?
pub fn wb_gated(iso: Option<u32>, stops: f32) -> bool {
    iso.is_some_and(|i| i >= WB_MIN_ISO) && stops.is_finite() && stops <= WB_MAX_STOPS
}

/// The as-shot light in Kelvin from [`crate::color::daylight_weight`] (0 = tungsten, 2856 K; 1 = daylight, 6504 K; mired-linear between). Within 200 K of
/// Lightroom's as-shot Temp on 30 of 31 frames, and never above 6504 K.
pub fn shot_kelvin(daylight_weight: f32) -> f32 {
    let (a, d) = (1.0e6 / 2856.0f32, 1.0e6 / 6504.0f32);
    1.0e6 / (a + daylight_weight.clamp(0.0, 1.0) * (d - a))
}

/// Linear sRGB colour of a blackbody at `k` kelvin (Kim et al.'s Planckian locus, 1667 to 25000 K), at luminance 1.
fn blackbody_rgb(k: f32) -> [f32; 3] {
    let k = k.clamp(1667.0, 25000.0);
    let (t1, t2, t3) = (1.0 / k, 1.0 / (k * k), 1.0 / (k * k * k));
    let x = if k < 4000.0 {
        -0.2661239e9 * t3 - 0.2343589e6 * t2 + 0.8776956e3 * t1 + 0.179910
    } else {
        -3.0258469e9 * t3 + 2.1070379e6 * t2 + 0.2226347e3 * t1 + 0.240390
    };
    let y = if k < 2222.0 {
        -1.1063814 * x * x * x - 1.34811020 * x * x + 2.18555832 * x - 0.20219683
    } else if k < 4000.0 {
        -0.9549476 * x * x * x - 1.37418593 * x * x + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x * x * x - 5.87338670 * x * x + 3.75112997 * x - 0.37001483
    };
    let (xx, zz) = (x / y, (1.0 - x - y) / y);
    [3.2406 * xx - 1.5372 - 0.4986 * zz, -0.9689 * xx + 1.8758 + 0.0415 * zz, 0.0557 * xx - 0.2040 + 1.0570 * zz]
}

/// The Temp (Develop's Warmth, -100 to 100, warmer positive, as a move from the as-shot light, whole) that takes a frame shot at `shot_k` the share
/// `WB_PULL * strength / 100` of the way, in mired, to [`WB_TARGET_K`]. Found through the blackbody colour of each light: the patch that should become
/// neutral is rgb(new) / rgb(as shot), and with Tint at 0 its Temp is (b - r) / (r + b) / 0.3 (`color::white_balance_for_neutral` with k = 0).
pub fn wb_temp(shot_k: f32, strength: f64) -> f64 {
    let frac = WB_PULL * (strength as f32 / 100.0).clamp(0.0, 1.0);
    let m0 = 1.0e6 / shot_k.clamp(1667.0, 25000.0);
    let m1 = m0 + frac * (1.0e6 / WB_TARGET_K - m0);
    let (a, b) = (blackbody_rgb(1.0e6 / m0), blackbody_rgb(1.0e6 / m1));
    let (r, bl) = (b[0] / a[0], b[2] / a[2]);
    let t = (((bl - r) / (r + bl)) / 0.3).clamp(-1.0, 1.0);
    ((f64::from(t) * 100.0).round() + 0.0).clamp(-100.0, 100.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #864: every run of Auto is recorded with [`VERSION`]. This fails when a constant changes, as a reminder to bump the version and
    /// write the new fingerprint here, so the record never mixes two Autos under one number.
    #[test]
    fn the_version_goes_with_the_constants() {
        let now = format!("{EXPOSURE_A} {EXPOSURE_B} {EXPOSURE_RANGE:?} {RECIPE:?} {WB_TARGET_K} {WB_PULL} {WB_MIN_ISO} {WB_MAX_STOPS}");
        let v2 = "-0.24 -0.3 (-2.0, 3.0) [(\"contrast\", 6.0), (\"highlights\", -65.0), (\"shadows\", 55.0), (\"whites\", 6.0), (\"blacks\", -18.0), (\"vibrance\", 20.0), (\"saturation\", 4.0)] 3200 0.25 1600 -1.6";
        assert_eq!((VERSION, now.as_str()), (2, v2), "Auto's constants changed: bump auto::VERSION and put the new fingerprint here");
    }

    /// A flat picture of one grey, as sRGB8.
    fn grey(v: u8, pixels: usize) -> Vec<u8> {
        vec![v; pixels * 3]
    }

    #[test]
    fn mid_grey_reads_zero_and_each_stop_is_one() {
        // sRGB 118 is linear 0.18
        let s = log_mean(&grey(118, 100)).unwrap();
        assert!(s.abs() < 0.02, "{s}");
        // one stop darker is linear 0.09: sRGB 84
        let dark = log_mean(&grey(84, 100)).unwrap();
        assert!((dark + 1.0).abs() < 0.03, "{dark}");
    }

    #[test]
    fn black_pixels_are_ignored_and_an_all_black_picture_has_no_reading() {
        let mut px = grey(118, 50);
        px.extend(grey(0, 50));
        assert!((log_mean(&px).unwrap() - log_mean(&grey(118, 50)).unwrap()).abs() < 1e-6);
        assert_eq!(log_mean(&grey(0, 10)), None);
        assert_eq!(log_mean(&[]), None);
    }

    #[test]
    fn a_dark_photo_is_lifted_a_bright_one_lowered_and_the_range_holds() {
        assert!(exposure(-3.0) > exposure(0.0) && exposure(3.0) < exposure(0.0));
        assert_eq!(exposure(-100.0), EXPOSURE_RANGE.1);
        assert_eq!(exposure(100.0), EXPOSURE_RANGE.0);
    }

    /// #734: the line and the medians are the fit on the 27 Lightroom Auto exports of batch C (docs/design/auto-and-fix-it.md, "Refit on batch C"):
    /// Exposure -0.24 - 0.30 x the mean log luminance, and the median of each other slider.
    #[test]
    fn the_constants_are_the_batch_c_fit() {
        assert!((exposure(0.0) + 0.24).abs() < 0.005, "{}", exposure(0.0));
        assert!((exposure(-1.0) - 0.06).abs() < 0.005, "{}", exposure(-1.0));
        let at = |k: &str| values(0.0).into_iter().find(|(n, _)| *n == k).map(|(_, v)| v).unwrap();
        let want = [("contrast", 6.0), ("highlights", -65.0), ("shadows", 55.0), ("whites", 6.0), ("blacks", -18.0), ("vibrance", 20.0), ("saturation", 4.0)];
        for (k, v) in want {
            assert_eq!(at(k), v, "{k}");
        }
    }

    #[test]
    fn auto_sets_the_light_sliders_and_colour_but_never_white_balance() {
        let v = values(-1.0);
        let keys: Vec<&str> = v.iter().map(|(k, _)| *k).collect();
        for k in ["exposure", "contrast", "highlights", "shadows", "whites", "blacks", "vibrance", "saturation"] {
            assert!(keys.contains(&k), "{k} missing");
        }
        assert!(!keys.contains(&"temp") && !keys.contains(&"tint"));
    }

    /// A flat picture (a muted orange: white balance keeps a GREY's brightness, #466 COL-24, so only a colour shows it moving) read by Auto
    /// the way the app reads a photo: `lens` and `temp` first, then `log_mean`.
    fn reading(lens: bool, temp: f32) -> Option<f32> {
        let (w, h) = (192u32, 144u32);
        let px: Vec<u8> = (0..w * h).flat_map(|_| [150u8, 100, 60, 255]).collect();
        let image = crate::DecodedImage { samples: crate::Samples::Rgba8(px), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 };
        let mut vp = crate::Viewport::new_offscreen(w, h, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        vp.load_decoded_image(&image).expect("load");
        if lens {
            let vignetting = crate::lensfun::Vignetting { focal: 24.0, aperture: 2.8, distance: 1000.0, k: [-0.6, 0.0, 0.0] };
            // lensfun's gain is 1 + k1 r^2: the lens darkens the corners, the correction divides it out (lifts them)
            let profile = crate::lensfun::LensProfile { correction: crate::lensfun::Correction { vignetting: Some(vignetting), ..Default::default() }, lens_crop: 1.0, camera_crop: 1.0 };
            vp.set_lens_profile(Some(profile));
        }
        let mut p = crate::PipelineParams::default();
        p.temp = temp;
        vp.params = p;
        let img = vp.export_fit_rgb8(192).ok()?;
        log_mean(&img.rgb)
    }

    /// #71 ORDER: Auto reads the photo after its lens correction and its white balance, so the same raw gives a
    /// different Exposure with the correction off, and with another white balance.
    #[test]
    fn auto_reads_the_photo_after_the_lens_correction_and_the_white_balance() {
        let (Some(off), Some(on)) = (reading(false, 0.0), reading(true, 0.0)) else {
            crate::tests::no_gpu("GPU adapter");
            return;
        };
        assert!(on != off, "the lens correction must change the reading ({on} vs {off})");
        assert!(exposure(on) != exposure(off), "...and so Auto's Exposure");
        let warm = reading(false, 0.5).unwrap();
        assert!((warm - off).abs() > 0.01, "a warmer white balance changes the reading ({warm} vs {off})");
    }

    /// #739: the gate is a known ISO of 1600 or more AND a reading of -1.6 stops or darker.
    #[test]
    fn the_wb_gate_needs_a_high_iso_and_a_dark_photo() {
        assert!(wb_gated(Some(1600), -1.6), "both on the line");
        assert!(wb_gated(Some(12800), -2.4));
        assert!(!wb_gated(Some(800), -2.4), "dark but a low ISO");
        assert!(!wb_gated(Some(6400), -1.0), "a high ISO but bright");
        assert!(!wb_gated(None, -3.0), "no ISO known: not gated");
        assert!(!wb_gated(Some(6400), f32::NAN), "an unreadable reading is not gated");
    }

    /// #739: the as-shot light from the daylight weight runs 2856 K (0) to 6504 K (1), mired-linear.
    #[test]
    fn the_as_shot_kelvin_runs_from_tungsten_to_daylight_in_mired() {
        assert!((shot_kelvin(0.0) - 2856.0).abs() < 0.5 && (shot_kelvin(1.0) - 6504.0).abs() < 0.5);
        let mid = shot_kelvin(0.5);
        assert!((1.0e6 / mid - (1.0e6 / 2856.0 + 1.0e6 / 6504.0) / 2.0).abs() < 0.5, "halfway in mired: {mid}");
        assert_eq!(shot_kelvin(7.0), shot_kelvin(1.0), "clamped");
    }

    /// #739: a gated frame moves 25% toward 3200 K in mired: a 4000 K frame cools (negative Temp), a 2900 K frame warms, one at 3200 K stays; strength scales it.
    #[test]
    fn the_wb_pull_moves_the_light_a_quarter_of_the_way_to_3200_k_in_mired() {
        let cool = wb_temp(4003.0, 100.0);
        assert!(cool < 0.0, "a 4003 K frame is pulled toward the warmer 3200 K light by CORRECTING warm: Temp goes negative, {cool}");
        assert!(wb_temp(2900.0, 100.0) > 0.0, "a frame shot warmer than... cooler than the target (2900 K) is pulled the other way");
        assert_eq!(wb_temp(3200.0, 100.0), 0.0, "already at the target");
        // 25 / 50 / 100 % of the strength, whole numbers, monotone and about linear in the share of the way
        let (a, b, c) = (wb_temp(4003.0, 25.0), wb_temp(4003.0, 50.0), wb_temp(4003.0, 100.0));
        assert!(a.abs() < b.abs() && b.abs() < c.abs() && a != 0.0, "{a} {b} {c}");
        assert!((c - 2.0 * b).abs() <= 2.0, "twice the strength is about twice the move: {b} {c}");
        assert_eq!(wb_temp(4003.0, 0.0), 0.0, "no strength, no move");
        for t in [a, b, c] {
            assert_eq!(t, t.round(), "a whole slider value");
        }
        assert!(wb_temp(6504.0, 100.0).abs() <= 100.0, "inside the slider");
        // the research numbers (docs/design/auto-and-fix-it.md, as-shot 4011 K: -3.1 b* at 25%) say it is a small move
        assert!(cool.abs() < 30.0, "a quarter of the way is a small move, not a swing: {cool}");
    }
}
