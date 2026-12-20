//! Auto (#71): the sliders Lightroom's Auto would reach for, from one number about the photo.
//!
//! Fitted on JW's R5 raws against Lightroom's own Auto exports (`examples/auto_fit.rs`, leave-one-out; the constants are the fit on the 27
//! exports of batch C, docs/design/auto-and-fix-it.md "Refit on batch C", #734): Lightroom's
//! Light and Colour sliders barely move from photo to photo except Exposure, which follows how bright the photo is.
//! So Auto is a fixed recipe plus an Exposure line through [`log_mean`]. It sets sliders only (no white balance); the
//! caller measures the photo after its lens correction and white balance (#71 ORDER).

/// Which Auto this is, kept with every run of it in the record (#864). Bump it whenever a constant below, or the way [`values`] uses them,
/// changes, so a run is never read as if an older or newer Auto had made it (the test `the_version_goes_with_the_constants` fails until you do).
pub const VERSION: u32 = 3;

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

// ---- Auto WB (#1069): as shot blended with grey world, held near as shot ------------------------------------------------------------------
// JW (2026-12-12): Auto corrects the white balance. No single estimator matches Lightroom's Auto WB (#739's gated pull toward 3200 K is gone with its gate);
// the best two-term line, fitted on JW's 296 raws against Lightroom's Auto Temp in mired and tested on the half it did not see, takes the camera's as-shot
// light and the light that makes the scene's average grey (`wb::grey_world_k`): 18.8 mired median / 36.2 p90 from Lightroom's, where as shot alone is
// 25.0 / 81.8. The move from as shot is held to WB_CLAMP_MIRED. Tint is left as shot. A camera or a frame that gives no grey-world light gets no move.

/// `target_mired = A + B * shot_mired + C * grey_world_mired`: the fit (JW's raws against Lightroom's Auto; the research tables are not in the repo, the numbers are all that is kept).
pub const WB_BLEND: [f32; 3] = [-3.73, 0.57, 0.44];
/// The move from the as-shot light is never more than this, in mired. Set from data (Tech Lead 4518): the 95th percentile of Lightroom's own Auto WB move from
/// as shot over JW's raws is 113.2 mired (299 photos with both readings; median 25.0, p90 81.8, max 218), which rounds to 115, above 60, so the cap stays at 60.
/// The 60 is the most Lightroom's Auto moves on about 3 photos in 4 and a move our blend only reaches when grey world and as shot disagree strongly.
pub const WB_CLAMP_MIRED: f32 = 60.0;

/// The light Auto moves a frame to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WbTarget {
    /// The light the blend asked for, in kelvin, before the clamp.
    pub asked_k: f32,
    /// The light Auto moves to, in kelvin: the asked one held within [`WB_CLAMP_MIRED`] of as shot.
    pub target_k: f32,
    /// Did the clamp hold it?
    pub clamped: bool,
}

/// The light to move a frame to, from its as-shot and grey-world light (kelvin). `None` when either is not a usable light: no move.
pub fn wb_target(shot_k: f32, grey_k: f32) -> Option<WbTarget> {
    let ok = |k: f32| k.is_finite() && (1000.0..=40000.0).contains(&k);
    if !ok(shot_k) || !ok(grey_k) {
        return None;
    }
    let (shot, grey) = (1.0e6 / shot_k, 1.0e6 / grey_k);
    let asked = WB_BLEND[0] + WB_BLEND[1] * shot + WB_BLEND[2] * grey;
    let held = asked.clamp(shot - WB_CLAMP_MIRED, shot + WB_CLAMP_MIRED);
    Some(WbTarget { asked_k: 1.0e6 / asked, target_k: 1.0e6 / held, clamped: held != asked })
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
/// `strength / 100` of the way, in mired, to `target_k`. Found through the blackbody colour of each light: the patch that should become
/// neutral is rgb(new) / rgb(as shot), and with Tint at 0 its Temp is (b - r) / (r + b) / 0.3 (`color::white_balance_for_neutral` with k = 0).
pub fn wb_temp(shot_k: f32, target_k: f32, strength: f64) -> f64 {
    let frac = (strength as f32 / 100.0).clamp(0.0, 1.0);
    let m0 = 1.0e6 / shot_k.clamp(1667.0, 25000.0);
    let m1 = m0 + frac * (1.0e6 / target_k.clamp(1667.0, 25000.0) - m0);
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
        let now = format!("{EXPOSURE_A} {EXPOSURE_B} {EXPOSURE_RANGE:?} {RECIPE:?} {WB_BLEND:?} {WB_CLAMP_MIRED}");
        let v3 = "-0.24 -0.3 (-2.0, 3.0) [(\"contrast\", 6.0), (\"highlights\", -65.0), (\"shadows\", 55.0), (\"whites\", 6.0), (\"blacks\", -18.0), (\"vibrance\", 20.0), (\"saturation\", 4.0)] [-3.73, 0.57, 0.44] 60";
        assert_eq!((VERSION, now.as_str()), (3, v3), "Auto's constants changed: bump auto::VERSION and put the new fingerprint here");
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

    /// A flat grey picture read by Auto the way the app reads a photo: `lens` and `temp` first, then `log_mean`.
    fn reading(lens: bool, temp: f32) -> Option<f32> {
        let (w, h) = (192u32, 144u32);
        let px: Vec<u8> = (0..w * h).flat_map(|_| [110u8, 110, 110, 255]).collect();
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

    /// #739: the as-shot light from the daylight weight runs 2856 K (0) to 6504 K (1), mired-linear.
    #[test]
    fn the_as_shot_kelvin_runs_from_tungsten_to_daylight_in_mired() {
        assert!((shot_kelvin(0.0) - 2856.0).abs() < 0.5 && (shot_kelvin(1.0) - 6504.0).abs() < 0.5);
        let mid = shot_kelvin(0.5);
        assert!((1.0e6 / mid - (1.0e6 / 2856.0 + 1.0e6 / 6504.0) / 2.0).abs() < 0.5, "halfway in mired: {mid}");
        assert_eq!(shot_kelvin(7.0), shot_kelvin(1.0), "clamped");
    }

    /// #1069: the blend is the fitted line, in mired: as shot 200 mired (5000 K) and grey world 220 mired (4545 K) ask for -3.73 + 0.57*200 + 0.44*220.
    #[test]
    fn the_target_is_the_fitted_line_in_mired() {
        let t = wb_target(5000.0, 1.0e6 / 220.0).unwrap();
        let asked = -3.73 + 0.57 * 200.0 + 0.44 * 220.0;
        assert!((1.0e6 / t.asked_k - asked).abs() < 0.01, "asked {} mired, want {asked}", 1.0e6 / t.asked_k);
        assert!(!t.clamped && (t.target_k - t.asked_k).abs() < 0.01, "{t:?}");
        // the same light twice (the two estimates agree) moves it by the line's own offset only: about -3.7 + 0.01 * 200 = -1.7 mired
        let same = wb_target(5000.0, 5000.0).unwrap();
        assert!((1.0e6 / same.target_k - 200.0).abs() < 3.0, "{same:?}");
        // a warmer grey world (lower Kelvin, more mired) moves the target warmer, a cooler one cooler
        assert!(wb_target(5000.0, 4000.0).unwrap().target_k < 5000.0 && wb_target(5000.0, 6500.0).unwrap().target_k > 5000.0);
    }

    /// #1069: the cap is pinned to its derivation: Lightroom's own Auto moves the light 113.2 mired (p95, rounded to 115) from as shot on JW's raws; the cap is
    /// that number or 60, whichever is lower, so 60. A refit that changes the rule changes this test with its numbers.
    #[test]
    fn the_cap_is_the_lower_of_sixty_and_lightrooms_own_95th_percentile_move() {
        let p95_rounded = ((113.2f32 / 5.0).round() * 5.0).max(5.0);
        assert_eq!(p95_rounded, 115.0);
        assert_eq!(WB_CLAMP_MIRED, p95_rounded.min(60.0));
    }

    /// #1069: the move from as shot never exceeds 60 mired, on either side, and says when the clamp held.
    #[test]
    fn the_move_is_held_to_sixty_mired_either_way() {
        // grey world far warmer than as shot: 5000 K shot (200 mired), 2500 K grey (400 mired) would ask +85 mired
        let warm = wb_target(5000.0, 2500.0).unwrap();
        assert!(warm.clamped);
        assert!((1.0e6 / warm.target_k - 260.0).abs() < 0.05, "held at +60 mired: {warm:?}");
        let cool = wb_target(3000.0, 20000.0).unwrap(); // 333 mired shot, 50 mired grey would ask -70
        assert!(cool.clamped);
        assert!((1.0e6 / cool.target_k - (1.0e6 / 3000.0 - 60.0)).abs() < 0.05, "held at -60 mired: {cool:?}");
        // just inside the limit is not clamped
        let inside = wb_target(5000.0, 4200.0).unwrap(); // 200 and 238 mired: asks -3.73 + 114 + 104.7 = 215
        assert!(!inside.clamped, "{inside:?}");
    }

    /// #1069: no usable light, no move.
    #[test]
    fn a_missing_or_nonsense_light_gives_no_target() {
        for (s, g) in [(f32::NAN, 5000.0), (5000.0, f32::NAN), (0.0, 5000.0), (5000.0, -1.0), (5000.0, f32::INFINITY), (500.0, 5000.0)] {
            assert_eq!(wb_target(s, g), None, "{s} {g}");
        }
    }

    /// #1069: a target equal to the as-shot light is no move; a warmer target is a negative Temp (the correction is cooler to bring a warm light to neutral),
    /// strength scales it, it is whole and inside the slider.
    #[test]
    fn the_temp_follows_the_target_and_the_strength() {
        assert_eq!(wb_temp(5000.0, 5000.0, 100.0), 0.0, "already there");
        let warmer = wb_temp(5000.0, 4000.0, 100.0);
        let cooler = wb_temp(5000.0, 6500.0, 100.0);
        assert!(warmer < 0.0 && cooler > 0.0, "{warmer} {cooler}");
        let (a, b, c) = (wb_temp(5000.0, 4000.0, 25.0), wb_temp(5000.0, 4000.0, 50.0), warmer);
        assert!(a.abs() < b.abs() && b.abs() < c.abs() && a != 0.0, "{a} {b} {c}");
        assert!((c - 2.0 * b).abs() <= 3.0, "twice the strength is about twice the move: {b} {c}");
        assert_eq!(wb_temp(5000.0, 4000.0, 0.0), 0.0, "no strength, no move");
        for t in [a, b, c, cooler] {
            assert_eq!(t, t.round(), "a whole slider value");
        }
        assert!(wb_temp(2000.0, 25000.0, 100.0).abs() <= 100.0, "inside the slider");
        // the largest move the clamp allows (60 mired) takes the slider to its end and no further: Temp at -100 is as far as it goes
        let big = wb_temp(5000.0, 1.0e6 / 260.0, 100.0);
        assert!(big <= -60.0 && big >= -100.0, "{big}");
        let small = wb_temp(5000.0, 1.0e6 / 215.0, 100.0); // a 15 mired move
        assert!(small < 0.0 && small > -60.0, "{small}");
    }
}
