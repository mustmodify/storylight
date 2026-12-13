//! #604: a lens profile's corrections in the display shader, measured on pictures
//! built to have what the lens would add.

use super::*;
use crate::lens::{undistorted_radius, LensCorrection};
use crate::lensfun::{Correction, DistModel, Distortion};

const W: u32 = 1200;
const H: u32 = 800;
const ASPECT: f32 = 1.5;

/// Normalised radius vector (1 at half the shorter side) of pixel `(x, y)` of the
/// `W`x`H` frame: the same units `LensCorrection` works in on a 1:1 crop.
fn norm(x: f32, y: f32) -> [f32; 2] {
    [(x / W as f32 - 0.5) * 2.0 * ASPECT, (y / H as f32 - 0.5) * 2.0]
}

/// A picture of straight vertical lines at the given undistorted positions
/// (normalised x), as a lens with `lens` distortion would have drawn them: dark
/// 6 px lines on white.
fn bent_lines(lens: &Distortion, lines: &[f32]) -> DecodedImage {
    let mut px = vec![255u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in 0..W {
            let n = norm(x as f32 + 0.5, y as f32 + 0.5);
            let rd = n[0].hypot(n[1]).max(1e-6);
            let k = undistorted_radius(lens, rd) / rd;
            let xu = n[0] * k;
            // 3 px either side, in the units of x
            let half = 3.0 * 2.0 * ASPECT / W as f32;
            let dark = lines.iter().any(|l| (xu - l).abs() < half);
            let i = ((y * W + x) * 4) as usize;
            if dark {
                px[i..i + 3].copy_from_slice(&[0, 0, 0]);
            }
        }
    }
    DecodedImage {
        samples: Samples::Rgba8(px),
        w: W,
        h: H,
        full_w: W,
        full_h: H,
        orientation: 1,
        decode_ms: 0.0,
    }
}

/// How far (px) the line near `x_expected` wanders from straight, over the rows
/// from 5 % to 95 % of the height: the darkness-weighted centre of the line in a
/// `window` px either side, row by row.
fn wander(img: &ExportImage, x_expected: f32, window: i32) -> f32 {
    let mut centres = Vec::new();
    for row in (H / 20..H - H / 20).step_by(10) {
        let (mut sum, mut weight) = (0.0f32, 0.0f32);
        let lo = (x_expected as i32 - window).max(0) as u32;
        let hi = ((x_expected as i32 + window) as u32).min(img.w - 1);
        for x in lo..=hi {
            let i = ((row * img.w + x) * 3) as usize;
            let dark = 255.0 - img.rgb[i + 1] as f32;
            sum += dark * x as f32;
            weight += dark;
        }
        if weight > 0.0 {
            centres.push(sum / weight);
        }
    }
    // A line that leaves the window has wandered further than the window is wide.
    if centres.len() < 40 {
        return f32::INFINITY;
    }
    let (lo, hi) = centres.iter().fold((f32::MAX, f32::MIN), |(l, h), c| (l.min(*c), h.max(*c)));
    hi - lo
}

fn render_lines(lens: Option<LensCorrection>, d: &Distortion, lines: &[f32]) -> Option<ExportImage> {
    let Ok(mut vp) = Viewport::new_offscreen(W, H, wgpu::TextureFormat::Rgba8Unorm) else {
        crate::tests::no_gpu("GPU adapter");
        return None;
    };
    vp.load_decoded_image(&bent_lines(d, lines)).expect("load");
    vp.set_lens_correction(lens);
    Some(vp.export_fit_rgb8(W).expect("render"))
}

/// A barrel lens bows the straight lines near the frame's edge by dozens of
/// pixels; with its profile on they come out straight to within a pixel.
#[test]
fn a_distorted_lines_picture_comes_out_straight_with_the_profile_on() {
    let d = Distortion { focal: 24.0, model: DistModel::Poly5, k: [-0.06, 0.0, 0.0] };
    let lines = [-1.2f32, -0.6, 0.6, 1.2];
    let profile = Correction { distortion: Some(d), ..Correction::default() };
    let lens = LensCorrection::new(&profile, 1.0, 1.0, ASPECT).unwrap();
    assert_eq!(lens.zoom, 1.0, "a barrel correction needs no enlargement");

    let Some(plain) = render_lines(None, &d, &lines) else { return };
    let x_of = |l: f32| (0.5 + l / (2.0 * ASPECT)) * W as f32;
    let outer = wander(&plain, x_of(1.2), 150);
    assert!(outer > 20.0, "without the profile the outer line bows by {outer} px; the measure is blind");

    let fixed = render_lines(Some(lens), &d, &lines).expect("same GPU");
    for l in lines {
        let w = wander(&fixed, x_of(l), 30);
        assert!(w <= 1.0, "the line at {l} wanders {w} px with the profile on");
    }
}

/// A pincushion lens would leave empty corners once corrected; the enlargement
/// that fills them keeps the lines straight.
#[test]
fn a_pincushion_profile_fills_the_frame_and_keeps_the_lines_straight() {
    let d = Distortion { focal: 24.0, model: DistModel::Poly5, k: [0.05, 0.0, 0.0] };
    let lines = [-0.8f32, -0.3, 0.3, 0.8];
    let profile = Correction { distortion: Some(d), ..Correction::default() };
    let lens = LensCorrection::new(&profile, 1.0, 1.0, ASPECT).unwrap();
    assert!(lens.zoom > 1.0, "zoom {}", lens.zoom);
    let Some(fixed) = render_lines(Some(lens), &d, &lines) else { return };
    // The enlargement moves the line at L to z * L.
    let x_of = |l: f32| (0.5 + lens.zoom * l / (2.0 * ASPECT)) * W as f32;
    for l in lines {
        let w = wander(&fixed, x_of(l), 30);
        assert!(w <= 1.0, "the line at {l} wanders {w} px");
    }
    // No empty corner: the corner pixel is the picture's white, not the background.
    let corner = ((H - 2) * fixed.w + (W - 2)) as usize * 3;
    assert!(fixed.rgb[corner..corner + 3].iter().all(|v| *v > 200), "{:?}", &fixed.rgb[corner..corner + 3]);
}

fn srgb8(linear: f32) -> u8 {
    let l = linear.clamp(0.0, 1.0);
    let e = if l <= 0.003_130_8 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (e * 255.0).round() as u8
}

fn level(img: &ExportImage, x: u32, y: u32) -> f32 {
    let i = ((y * img.w + x) * 3) as usize;
    (img.rgb[i] as f32 + img.rgb[i + 1] as f32 + img.rgb[i + 2] as f32) / 3.0
}

/// A flat grey wall as a lens that darkens the corners shoots it, and the
/// correction for that lens.
fn vignetted_wall() -> (DecodedImage, LensCorrection) {
    use crate::lensfun::Vignetting;
    let v = Vignetting { focal: 24.0, aperture: 2.8, distance: 1000.0, k: [-0.5, 0.1, 0.0] };
    let profile = Correction { vignetting: Some(v), ..Correction::default() };
    let lens = LensCorrection::new(&profile, 1.0, 1.0, ASPECT).unwrap();
    let mut px = vec![255u8; (W * H * 4) as usize];
    for y in 0..H {
        for x in 0..W {
            let src = [(x as f32 + 0.5) / W as f32, (y as f32 + 0.5) / H as f32];
            // The wall's true brightness over the gain that undoes the falloff.
            let linear = 0.4 / lens.vignette_gain(src);
            let i = ((y * W + x) * 4) as usize;
            px[i..i + 3].fill(srgb8(linear));
        }
    }
    (DecodedImage { samples: Samples::Rgba8(px), w: W, h: H, full_w: W, full_h: H, orientation: 1, decode_ms: 0.0 }, lens)
}

/// A flat grey wall shot through a lens that darkens the corners comes out flat:
/// corner to centre within 3 display levels.
#[test]
fn a_vignetted_wall_comes_out_flat_with_the_profile_on() {
    let (img, lens) = vignetted_wall();
    let render = |lens: Option<LensCorrection>| {
        let mut vp = Viewport::new_offscreen(W, H, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        vp.load_decoded_image(&img).expect("load");
        vp.set_lens_correction(lens);
        Some(vp.export_fit_rgb8(W).expect("render"))
    };
    let Some(plain) = render(None) else {
        crate::tests::no_gpu("GPU adapter");
        return;
    };
    let gap = |i: &ExportImage| level(i, W / 2, H / 2) - level(i, 4, 4);
    assert!(gap(&plain) > 15.0, "without the profile the corner is {} levels darker; the measure is blind", gap(&plain));
    let fixed = render(Some(lens)).expect("same GPU");
    assert!(gap(&fixed).abs() <= 3.0, "with the profile on the corner is {} levels off the centre", gap(&fixed));
}

/// #688, the pipeline order: the lens's vignetting gain acts on the linear sample BEFORE the tone sliders. A flat
/// wall under a strong contrast and curve still comes out flat, corner to centre; with the gain after the curve the
/// corners would sit well off the centre, because the curve is steep there.
#[test]
fn a_flat_field_stays_flat_under_a_strong_tone_curve() {
    let (img, lens) = vignetted_wall();
    let Some(mut vp) = Viewport::new_offscreen(W, H, wgpu::TextureFormat::Rgba8Unorm).ok() else {
        crate::tests::no_gpu("GPU adapter");
        return;
    };
    vp.load_decoded_image(&img).expect("load");
    vp.set_lens_correction(Some(lens));
    vp.params.contrast = 0.8;
    vp.params.curve_lights = 0.6;
    vp.params.curve_darks = -0.6;
    vp.params.exposure_ev = -0.5;
    let out = vp.export_fit_rgb8(W).expect("render");
    let gap = level(&out, W / 2, H / 2) - level(&out, 4, 4);
    assert!(gap.abs() <= 6.0, "under a strong curve the corner is {gap} levels off the centre");
    // The same picture with the correction off is far from flat, so the measure sees the difference.
    vp.set_lens_correction(None);
    let plain = vp.export_fit_rgb8(W).expect("render");
    assert!((level(&plain, W / 2, H / 2) - level(&plain, 4, 4)) > 15.0, "the measure is blind");
}

/// The histogram counts the lifted corners as the wall's own tone: with the
/// profile on nearly every pixel sits in the wall's luma bucket (or its
/// neighbour), where without it the dark corners spread the histogram.
#[test]
fn the_histogram_reads_the_corrected_tones() {
    let (img, lens) = vignetted_wall();
    let Some(mut vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    vp.load_decoded_image(&img).expect("load");
    let mut near_modal = |lens: Option<LensCorrection>| {
        vp.set_lens_correction(lens);
        let mut tries = 0;
        let h = loop {
            match vp.histogram() {
                Ok(h) => break h,
                Err(e) => {
                    tries += 1;
                    assert!(tries < 200, "the histogram never came ready: {e}");
                    std::thread::sleep(std::time::Duration::from_millis(50));
                }
            }
        };
        let total: u32 = h.luma.iter().sum();
        let modal = (0..256).max_by_key(|i| h.luma[*i]).unwrap();
        let near: u32 = (modal.saturating_sub(1)..=(modal + 1).min(255)).map(|i| h.luma[i]).sum();
        near as f32 / total.max(1) as f32
    };
    let plain = near_modal(None);
    assert!(plain < 0.7, "without the profile {plain:.2} of the pixels sit in the modal bucket; the measure is blind");
    let fixed = near_modal(Some(lens));
    assert!(fixed > 0.97, "with the profile on only {fixed:.2} of the pixels sit in the wall's bucket");
}

/// The red and blue edges of a white band, which a lens with lateral CA draws
/// apart, meet again: their crossings within 0.5 px of green's.
#[test]
fn a_colour_fringe_closes_with_the_profile_on() {
    use crate::lensfun::Tca;
    let tca = Tca { focal: 24.0, red: [1.01, 0.0, 0.0], blue: [0.99, 0.0, 0.0] };
    let scales = [tca.red[0], 1.0, tca.blue[0]];
    let mut px = vec![255u8; (W * H * 4) as usize];
    let half = 10.0 * 2.0 * ASPECT / W as f32;
    for y in 0..H {
        for x in 0..W {
            let n = norm(x as f32 + 0.5, y as f32 + 0.5);
            let i = ((y * W + x) * 4) as usize;
            for (c, s) in scales.iter().enumerate() {
                // Each colour sees the band's scene position through its own scale.
                px[i + c] = if (n[0] / s - 1.0).abs() < half { 255 } else { 0 };
            }
        }
    }
    let img = DecodedImage { samples: Samples::Rgba8(px), w: W, h: H, full_w: W, full_h: H, orientation: 1, decode_ms: 0.0 };
    let render = |lens: Option<LensCorrection>| {
        let mut vp = Viewport::new_offscreen(W, H, wgpu::TextureFormat::Rgba8Unorm).ok()?;
        vp.load_decoded_image(&img).expect("load");
        vp.set_lens_correction(lens);
        Some(vp.export_fit_rgb8(W).expect("render"))
    };
    // Where channel `c` crosses half brightness going up, near the band's left edge.
    let crossing = |i: &ExportImage, c: usize| -> f32 {
        let row = H / 2;
        let at = |x: u32| i.rgb[((row * i.w + x) * 3) as usize + c] as f32;
        let (lo, hi) = (950u32, 1030u32);
        for x in lo..hi {
            if at(x) < 127.5 && at(x + 1) >= 127.5 {
                return x as f32 + (127.5 - at(x)) / (at(x + 1) - at(x));
            }
        }
        f32::NAN
    };
    let Some(plain) = render(None) else {
        crate::tests::no_gpu("GPU adapter");
        return;
    };
    let spread = |i: &ExportImage| (crossing(i, 0) - crossing(i, 1)).abs().max((crossing(i, 2) - crossing(i, 1)).abs());
    assert!(spread(&plain) > 2.0, "without the profile the fringe is {} px; the measure is blind", spread(&plain));
    let profile = Correction { tca: Some(tca), ..Correction::default() };
    let lens = LensCorrection::new(&profile, 1.0, 1.0, ASPECT).unwrap();
    let fixed = render(Some(lens)).expect("same GPU");
    assert!(spread(&fixed) <= 0.5, "with the profile on the fringe is {} px", spread(&fixed));
}

/// #1024: a read started without waiting (`histogram_start`, answered by the worker thread) gives the same 1024 numbers as the blocking
/// `histogram()`, and a second one started after the first answered does too (one staging buffer, one read at a time).
#[test]
fn a_started_histogram_read_gives_the_numbers_of_the_blocking_one() {
    let (img, _lens) = vignetted_wall();
    let Some(mut vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    vp.load_decoded_image(&img).expect("load");
    let mut tries = 0;
    let blocking = loop {
        match vp.histogram() {
            Ok(h) => break h,
            Err(e) => {
                tries += 1;
                assert!(tries < 200, "the histogram never came ready: {e}");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    };
    for round in 0..2 {
        let (tx, rx) = std::sync::mpsc::channel();
        vp.histogram_start(false, false, Box::new(move |r| {
            let _ = tx.send(r);
        }))
        .expect("started");
        let started = rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the worker answered").expect("a histogram");
        assert!(started.r == blocking.r && started.g == blocking.g && started.b == blocking.b && started.luma == blocking.luma, "round {round}: the same numbers");
    }
}

/// A histogram of `img` read the exact way or the sampled way (#1024 cut 2), waiting for the answer.
fn read_histogram_of(vp: &mut Viewport, sampled: bool) -> crate::HistogramData {
    let mut tries = 0;
    loop {
        let (tx, rx) = std::sync::mpsc::channel();
        match vp.histogram_start(sampled, false, Box::new(move |r| {
            let _ = tx.send(r);
        })) {
            Ok(()) => return rx.recv_timeout(std::time::Duration::from_secs(10)).expect("the worker answered").expect("a histogram"),
            Err(e) => {
                tries += 1;
                assert!(tries < 200, "the histogram never came ready: {e}");
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
        }
    }
}

fn rgba_image(w: u32, h: u32, px: impl Fn(u32, u32) -> [u8; 3]) -> DecodedImage {
    let mut out = vec![255u8; (w * h * 4) as usize];
    for y in 0..h {
        for x in 0..w {
            let i = ((y * w + x) * 4) as usize;
            out[i..i + 3].copy_from_slice(&px(x, y));
        }
    }
    DecodedImage { samples: Samples::Rgba8(out), w, h, full_w: w, full_h: h, orientation: 1, decode_ms: 0.0 }
}

/// #1024 cut 2: a sampled read counts the one texel at the middle of each 4 x 4 block (a point sample of the full-size image) and
/// multiplies by the block's area: a texel off that lattice is not seen, one on it counts sixteen times, and the total is the exact one.
#[test]
fn a_sampled_histogram_counts_the_texel_at_the_middle_of_each_block_scaled_by_the_blocks_area() {
    let Some(mut vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    // grey, with a white texel off the lattice (1, 1) and one on it (2, 2): the lattice is 4k + 2
    let img = rgba_image(64, 64, |x, y| if (x, y) == (1, 1) || (x, y) == (2, 2) { [255; 3] } else { [90; 3] });
    vp.load_decoded_image(&img).expect("load");
    let exact = read_histogram_of(&mut vp, false);
    let sampled = read_histogram_of(&mut vp, true);
    let white = (0..256).filter(|i| exact.luma[*i] == 2).count();
    assert_eq!(white, 1, "the exact read sees both white texels in one bucket");
    let b = (0..256).find(|i| exact.luma[*i] == 2).unwrap();
    assert_eq!(sampled.luma[b], 16, "only the white texel on the lattice is seen, and it counts for its 4 x 4 block");
    let total = |h: &crate::HistogramData| h.luma.iter().sum::<u32>();
    assert_eq!((total(&exact), total(&sampled)), (4096, 4096), "the same total");
    // an exact read right after a sampled one, with no params write in between, is exact: the stride is written on every read
    let again = read_histogram_of(&mut vp, false);
    assert!(again.luma == exact.luma && again.r == exact.r, "the exact read after a sampled one is the exact one");
}

/// #1024 cut 2: a picture under 16 blocks wide or high (here 40 texels) is read exactly even when a sample was asked for: it costs
/// nothing, and a sample of a few texels could land on none of them.
#[test]
fn a_picture_too_small_to_sample_is_read_exactly() {
    let Some(mut vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    let img = rgba_image(40, 40, |x, y| if (x, y) == (1, 1) { [255; 3] } else { [90; 3] });
    vp.load_decoded_image(&img).expect("load");
    let exact = read_histogram_of(&mut vp, false);
    let sampled = read_histogram_of(&mut vp, true);
    assert_eq!(sampled.luma.iter().sum::<u32>(), 1600, "every texel counted");
    assert!(sampled.luma == exact.luma, "the same as the exact read, the texel off the lattice included");
}

/// #1024 cut 2: a flat picture reads the same sampled and exact, bucket by bucket.
#[test]
fn a_flat_picture_gives_the_same_buckets_sampled_and_exact() {
    let Some(mut vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    vp.load_decoded_image(&rgba_image(64, 64, |_, _| [120, 60, 200])).expect("load");
    let exact = read_histogram_of(&mut vp, false);
    let sampled = read_histogram_of(&mut vp, true);
    assert!(exact.r == sampled.r && exact.g == sampled.g && exact.b == sampled.b && exact.luma == sampled.luma);
}

/// #1024 cut 2: on a varied picture the sampled curve is the exact one to within a small distance (half the sum of the differences of the
/// two curves normalised to sum 1: 0 identical, 1 disjoint).
#[test]
fn a_sampled_histogram_is_close_to_the_exact_one_on_a_varied_picture() {
    let Some(mut vp) = test_viewport(64, 64) else {
        crate::tests::no_gpu("GPU window");
        return;
    };
    // smooth fields with film-grain-like noise from a hash of the position (a photograph is not a ramp: a pure ramp would put one value
    // in every fourth bucket and no sample of it could look like the whole)
    let img = rgba_image(1024, 768, |x, y| {
        let h = (x.wrapping_mul(73_856_093) ^ y.wrapping_mul(19_349_663)).wrapping_mul(2_654_435_761);
        let grain = |k: u32| ((h >> k) & 63) as f32 - 31.5;
        let wave = (x as f32 * 0.021).sin() * (y as f32 * 0.013).cos();
        let ch = |base: f32, k: u32| (base + 70.0 * wave + grain(k)).clamp(0.0, 255.0) as u8;
        [ch(x as f32 * 0.25, 0), ch(y as f32 * 0.33, 8), ch(128.0 - x as f32 * 0.1 + y as f32 * 0.1, 16)]
    });
    vp.load_decoded_image(&img).expect("load");
    let exact = read_histogram_of(&mut vp, false);
    let sampled = read_histogram_of(&mut vp, true);
    let distance = |a: &[u32; 256], b: &[u32; 256]| {
        let (sa, sb) = (a.iter().sum::<u32>() as f32, b.iter().sum::<u32>() as f32);
        a.iter().zip(b).map(|(x, y)| (*x as f32 / sa - *y as f32 / sb).abs()).sum::<f32>() / 2.0
    };
    let worst = [distance(&exact.r, &sampled.r), distance(&exact.g, &sampled.g), distance(&exact.b, &sampled.b), distance(&exact.luma, &sampled.luma)]
        .into_iter()
        .fold(0.0, f32::max);
    eprintln!("sampled vs exact distance: {worst:.4}");
    assert!(worst < 0.06, "the sampled curve is {worst:.3} from the exact one");
}
