//! Auto (#71): the sliders Lightroom's Auto would reach for, from one number about the photo.
//!
//! Fitted on JW's R5 raws against Lightroom's own Auto exports (`examples/auto_fit.rs`, leave-one-out; the constants are the fit on the 27
//! exports of batch C, docs/design/auto-and-fix-it.md "Refit on batch C", #734): Lightroom's
//! Light and Colour sliders barely move from photo to photo except Exposure, which follows how bright the photo is.
//! So Auto is a fixed recipe plus an Exposure line through [`log_mean`]. It sets sliders only (no white balance); the
//! caller measures the photo after its lens correction and white balance (#71 ORDER).

/// Which Auto this is, kept with every run of it in the record (#864). Bump it whenever a constant below, or the way [`values`] uses them,
/// changes, so a run is never read as if an older or newer Auto had made it (the test `the_version_goes_with_the_constants` fails until you do).
pub const VERSION: u32 = 1;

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

#[cfg(test)]
mod tests {
    use super::*;

    /// #864: every run of Auto is recorded with [`VERSION`]. This fails when a constant changes, as a reminder to bump the version and
    /// write the new fingerprint here, so the record never mixes two Autos under one number.
    #[test]
    fn the_version_goes_with_the_constants() {
        let now = format!("{EXPOSURE_A} {EXPOSURE_B} {EXPOSURE_RANGE:?} {RECIPE:?}");
        let v1 = "-0.24 -0.3 (-2.0, 3.0) [(\"contrast\", 6.0), (\"highlights\", -65.0), (\"shadows\", 55.0), (\"whites\", 6.0), (\"blacks\", -18.0), (\"vibrance\", 20.0), (\"saturation\", 4.0)]";
        assert_eq!((VERSION, now.as_str()), (1, v1), "Auto's constants changed: bump auto::VERSION and put the new fingerprint here");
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
}
