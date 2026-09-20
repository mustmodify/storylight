//! HDR WP6: a float raw (a merged DNG) in the GPU Develop path, at fit (the
//! half-size working image) and at 1:1 (the full-resolution window).

use super::*;
use rawler::decoders::Camera;
use rawler::RawImageData;
use rawler::pixarray::PixU16;
use rawler::rawimage::{RawPhotometricInterpretation, WhiteLevel};

const SIDE: usize = 256;
/// What an integer raw of the same scene calls white.
const INT_WHITE: u32 = 16383;

/// A `SIDE` x `SIDE` RGGB raw with the given plane and white level, black 0.
fn mosaic(data: RawImageData, white: u32) -> rawler::RawImage {
    let mut raw = rawler::RawImage::new(
        Camera::default(),
        PixU16::new_with(vec![0; SIDE * SIDE], SIDE, SIDE),
        1,
        [2.0, 1.0, 1.5, f32::NAN],
        RawPhotometricInterpretation::BlackIsZero,
        None,
        Some(WhiteLevel::new(vec![white])),
        false,
    );
    raw.camera.cfa = rawler::CFA::new("RGGB");
    raw.data = data;
    raw
}

/// A smooth scene in units of white: dark at the left, 0.6 at the right, a little
/// lighter towards the bottom.
fn scene(x: usize, y: usize) -> f32 {
    0.02 + 0.5 * x as f32 / SIDE as f32 + 0.08 * y as f32 / SIDE as f32
}

fn decoded(raw: rawler::RawImage) -> DecodedRaw {
    Viewport::finish_raw(raw, 1, None, 0.0, &CancelFlag::default()).expect("decode")
}

/// The scene as an integer raw and as a float raw (white 1), both through the
/// real decode and the GPU, at fit and at 1:1.
fn renders(raw: rawler::RawImage) -> Option<(ExportImage, ExportImage)> {
    renders_at(raw, 0.0)
}

/// [`renders`] with `ev` stops of exposure applied.
fn renders_at(raw: rawler::RawImage, ev: f32) -> Option<(ExportImage, ExportImage)> {
    let Ok(mut vp) = Viewport::new_offscreen(SIDE as u32 / 2, SIDE as u32 / 2, wgpu::TextureFormat::Rgba8Unorm) else {
        eprintln!("skipping: no GPU adapter");
        return None;
    };
    vp.load_decoded(&decoded(raw)).expect("load");
    vp.params.exposure_ev = ev;
    let fit = vp.export_fit_rgb8(SIDE as u32 / 2).expect("fit");
    // 1:1: the whole frame at the sensor's own size, from the full-resolution window.
    let full = vp.export_rgb8(SIDE as u32, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("1:1");
    Some((fit, full))
}

fn worst(a: &ExportImage, b: &ExportImage) -> u8 {
    assert_eq!((a.w, a.h), (b.w, b.h));
    a.rgb.iter().zip(&b.rgb).map(|(x, y)| x.abs_diff(*y)).max().unwrap()
}

fn mean(a: &ExportImage) -> f32 {
    a.rgb.iter().map(|v| *v as f32).sum::<f32>() / a.rgb.len() as f32
}

/// A merged DNG is a float raw. Read as the integer raw of the same scene it must give the
/// same picture, at fit and at 1:1: today the GPU upload truncates every float to a whole
/// number, so a plane of 0..1 reaches the GPU as zeros and Develop shows black.
#[test]
fn a_float_raw_develops_like_the_integer_raw_it_was_made_from_at_fit_and_at_one_to_one() {
    let ints: Vec<u16> = (0..SIDE * SIDE).map(|i| (scene(i % SIDE, i / SIDE) * INT_WHITE as f32).round() as u16).collect();
    let floats: Vec<f32> = ints.iter().map(|v| *v as f32 / INT_WHITE as f32).collect();
    let Some((int_fit, int_full)) = renders(mosaic(RawImageData::Integer(ints), INT_WHITE)) else { return };
    assert!(mean(&int_fit) > 40.0 && mean(&int_full) > 40.0, "the integer scene is not black: {} / {}", mean(&int_fit), mean(&int_full));
    let (float_fit, float_full) = renders(mosaic(RawImageData::Float(floats), 1)).expect("same GPU");
    assert!(mean(&float_fit) > 40.0, "the float raw at fit is black: mean {}", mean(&float_fit));
    assert!(mean(&float_full) > 40.0, "the float raw at 1:1 is black: mean {}", mean(&float_full));
    let (f, o) = (worst(&int_fit, &float_fit), worst(&int_full, &float_full));
    assert!(f <= 2, "at fit the float raw differs from the integer one by {f} levels");
    assert!(o <= 2, "at 1:1 the float raw differs from the integer one by {o} levels");
}

/// A merged DNG's brightest values sit at its white level (the file is scaled to the merge's
/// ceiling), and they are real radiance, not clipped sensor values: the GPU must not
/// "reconstruct" them as it does a blown integer sky. Half the values with a stop more
/// exposure is the same picture, and the values at the white level are the ones at risk.
#[test]
fn a_float_raws_values_at_the_white_level_are_not_treated_as_clipped() {
    let scene_at_white = |x: usize, _y: usize| if x >= SIDE / 2 { 0.98f32 } else { 0.3 };
    let full: Vec<f32> = (0..SIDE * SIDE).map(|i| scene_at_white(i % SIDE, i / SIDE)).collect();
    let half: Vec<f32> = full.iter().map(|v| v * 0.5).collect();
    let Some((fit_a, full_a)) = renders_at(mosaic(RawImageData::Float(full), 1), 0.0) else { return };
    let (fit_b, full_b) = renders_at(mosaic(RawImageData::Float(half), 1), 1.0).expect("same GPU");
    let (f, o) = (worst(&fit_a, &fit_b), worst(&full_a, &full_b));
    assert!(f <= 2, "at fit the values at the white level differ from the half-scale picture by {f} levels");
    assert!(o <= 2, "at 1:1 the values at the white level differ from the half-scale picture by {o} levels");
}

/// `BaselineExposure` as rawler's DNG decode leaves it: +`stops` as a signed rational.
fn tagged(mut raw: rawler::RawImage, stops: i32) -> rawler::RawImage {
    use rawler::formats::tiff::{SRational, Value};
    raw.dng_tags.insert(50730, Value::SRational(vec![SRational::new(stops * 1000, 1000)]));
    raw
}

/// A merged DNG is written divided by the merge's ceiling, and says how much in `BaselineExposure`
/// (E5): a file at half the values with +1 stop is the same picture as the file at full values.
/// Develop must read the tag, or every merge opens a ceiling's worth of stops dark. GPU (fit and
/// 1:1) and CPU path.
#[test]
fn a_merged_dngs_baseline_exposure_brings_back_the_brightness_it_was_scaled_down_by() {
    let full: Vec<f32> = (0..SIDE * SIDE).map(|i| scene(i % SIDE, i / SIDE)).collect();
    let half: Vec<f32> = full.iter().map(|v| v * 0.5).collect();

    let profile = color::camera_neutral(&mosaic(RawImageData::Float(full.clone()), 1));
    let (a, ..) = demosaic_half_with(&mosaic(RawImageData::Float(full.clone()), 1), &profile).unwrap();
    let (b, ..) = demosaic_half_with(&tagged(mosaic(RawImageData::Float(half.clone()), 1), 1), &profile).unwrap();
    let worst_cpu = a.iter().zip(&b).map(|(x, y)| (x - y).abs() / x.abs().max(1e-3)).fold(0.0f32, f32::max);
    assert!(worst_cpu < 1e-4, "the CPU path differs from the full-scale picture by {worst_cpu} (relative)");

    let Some((fit_a, full_a)) = renders(mosaic(RawImageData::Float(full), 1)) else { return };
    let (fit_b, full_b) = renders(tagged(mosaic(RawImageData::Float(half), 1), 1)).expect("same GPU");
    let (f, o) = (worst(&fit_a, &fit_b), worst(&full_a, &full_b));
    assert!(f <= 2, "at fit the tagged half-scale file differs from the full-scale picture by {f} levels");
    assert!(o <= 2, "at 1:1 the tagged half-scale file differs from the full-scale picture by {o} levels");
}
