//! The look fingerprint of the raw path (#1038): synthetic mosaics, made in code, drawn through the real decode (`finish_raw`), the GPU and the fit
//! and full-size exports; each picture is hashed (8-bit) and compared with the table beside `RENDER_VERSION` in `crates/ingest/src/rendered.rs`.
//! A picture that differs means the look changed: the cache of rendered pictures must be told (raise `RENDER_VERSION`), or tiles and stills of
//! photos whose edit did not change stay the old build's picture, as they did from 09-20 to 12-13.
//!
//! The app's own test (`app/src-tauri/src/rendered.rs`) does the same for the whole cache path (a stored edit, a crop, a mask) on synthetic
//! pictures that are not raws. The camera-keyed tables the render path reads are hashed by DATA (`table:` rows), not source text.
//!
//! Which camera-keyed tables the cache's render path reads (the fit and the full-size draw alike): the real-top rule `rawwhite::real_top`
//! (the Canon R5's stated whites 14008 and 14888, through `rawread::top_in_units`, in highlight reconstruction); the camera's matrix, here pinned to
//! the camera's own by asking for `CAMERA_NEUTRAL` (the default profile is Adobe Standard from a file installed on the machine, so a hash made
//! with it would be one machine's); the lens correction default, which is in the cache key (`lens=`). Nothing else is chosen by make or model.

use super::*;
use rawler::decoders::Camera;
use rawler::pixarray::PixU16;
use rawler::rawimage::{RawPhotometricInterpretation, WhiteLevel};
use storylight_ingest::rendered::look_hash;

const SIDE: usize = 256;

/// A `SIDE` x `SIDE` RGGB raw of `make` `model`, white `white`, black 0, with the plane `at(x, y)` gives (photosite values).
fn mosaic(make: &str, model: &str, white: u32, at: &dyn Fn(usize, usize) -> u16) -> rawler::RawImage {
    let mut cam = Camera::default();
    cam.make = make.into();
    cam.model = model.into();
    cam.clean_make = make.into();
    cam.clean_model = model.into();
    cam.cfa = rawler::CFA::new("RGGB");
    let mut raw = rawler::RawImage::new(
        cam,
        PixU16::new_with(vec![0; SIDE * SIDE], SIDE, SIDE),
        1,
        [2.0, 1.0, 1.5, f32::NAN],
        RawPhotometricInterpretation::BlackIsZero,
        None,
        Some(WhiteLevel::new(vec![white])),
        false,
    );
    raw.data = rawler::RawImageData::Integer((0..SIDE * SIDE).map(|i| at(i % SIDE, i / SIDE)).collect());
    raw
}

fn decoded(raw: rawler::RawImage) -> DecodedRaw {
    // the camera's own matrix, never a profile file of the machine
    Viewport::finish_raw(raw, 1, Some(color::CAMERA_NEUTRAL), 0.0, &CancelFlag::default()).expect("decode")
}

/// Colour patches: a 8 x 8 grid, each patch a different mix of the three photosite colours (a chart).
fn chart(white: u32) -> impl Fn(usize, usize) -> u16 {
    move |x, y| {
        let (px, py) = (x * 8 / SIDE, y * 8 / SIDE);
        let (r, g, b) = ((px * 37 + py * 11) % 8, (px * 5 + py * 29) % 8, (px * 13 + py * 3) % 8);
        let level = [r, g, b][(x % 2) + (y % 2)].max(1) as f32 / 8.0;
        (level * 0.8 * white as f32) as u16
    }
}

/// A ramp from black to `top` across, a little darker towards the bottom.
fn ramp(top: u32) -> impl Fn(usize, usize) -> u16 {
    move |x, y| ((x as f32 / (SIDE - 1) as f32) * top as f32 * (1.0 - 0.15 * y as f32 / SIDE as f32)) as u16
}

struct Look {
    name: &'static str,
    edit: &'static dyn Fn(&mut PipelineParams),
}

const LOOKS: &[Look] = &[
    Look { name: "defaults", edit: &|_| {} },
    // #1146: Saturation -100 on pictures dark enough to be under the level where a raw's colour is otherwise left alone
    Look { name: "grey-dark", edit: &|p| {
        p.saturation = -1.0;
        p.exposure_ev = -4.0;
    } },
    Look { name: "exposure+1", edit: &|p| p.exposure_ev = 1.0 },
    Look { name: "hsl", edit: &|p| {
        p.hsl_hue[0] = 0.5;
        p.hsl_sat[3] = 0.4;
        p.hsl_lum[5] = -0.3;
    } },
    Look { name: "tone", edit: &|p| {
        p.highlights = -0.6;
        p.shadows = 0.5;
        p.contrast = 0.3;
    } },
];

/// Every row this file makes: `(name, picture hash)`.
fn rows() -> Option<Vec<(String, String)>> {
    let Ok(mut vp) = Viewport::new_offscreen(SIDE as u32 / 2, SIDE as u32 / 2, wgpu::TextureFormat::Rgba8Unorm) else {
        crate::tests::no_gpu("GPU adapter");
        return None;
    };
    let frames: Vec<(&str, rawler::RawImage)> = vec![
        ("chart", mosaic("TestCo", "T1", 4000, &chart(4000))),
        ("ramp", mosaic("TestCo", "T1", 4000, &ramp(4000))),
        // a Canon EOS R5 declaring its stated white 14888 (ISO 125 and up), a highlight ramp from black through the stated white to 16000
        // (the real top, #1000 step 2): the picture above the stated white differs when the real-top table does
        ("r5-14888-highlights", mosaic("Canon", "EOS R5", 14888, &ramp(16000))),
        // the same for the ISO 100 band: stated 14008, real top 15000
        ("r5-14008-highlights", mosaic("Canon", "EOS R5", 14008, &ramp(15000))),
        // the same ramp from a body that has no entry: clipped at its stated white
        ("other-14888-highlights", mosaic("Canon", "EOS 5D Mark III", 14888, &ramp(16000))),
    ];
    let mut out = Vec::new();
    for (frame, raw) in frames {
        vp.load_decoded(&decoded(raw)).expect("load");
        for look in LOOKS {
            vp.params = PipelineParams::default();
            (look.edit)(&mut vp.params);
            let fit = vp.export_fit_rgb8(SIDE as u32 / 2).expect("fit");
            out.push((format!("raw/{frame}/{}/fit", look.name), look_hash(fit.w, fit.h, &fit.rgb)));
        }
        // a CROPPED fit draw magnifies the working image, so it reaches the full-size demosaic window and takes the demosaic setting (#1040 e): the quarter
        // of the frame at the middle, drawn at the fit size with each method. These are the only fit rows the setting moves; the uncropped fit rows above
        // never read it.
        for (m, label) in [(DemosaicMethod::Mhc, "mhc"), (DemosaicMethod::Rcd, "rcd")] {
            vp.params = PipelineParams::default();
            (vp.params.crop_x, vp.params.crop_y, vp.params.crop_w, vp.params.crop_h) = (0.375, 0.375, 0.25, 0.25);
            vp.demosaic_method = m;
            let fit = vp.export_fit_rgb8(SIDE as u32 / 2).expect("cropped fit");
            out.push((format!("raw/{frame}/crop25-{label}/fit"), look_hash(fit.w, fit.h, &fit.rgb)));
        }
        // the full-size draw with each demosaic (the setting in force past the fit branch): MHC and RCD
        for (m, label) in [(DemosaicMethod::Mhc, "mhc"), (DemosaicMethod::Rcd, "rcd")] {
            vp.params = PipelineParams::default();
            vp.demosaic_method = m;
            let full = vp.export_rgb8(SIDE as u32, EXPORT_TILE_MARGIN, &mut |_, _| true).expect("full");
            out.push((format!("raw/{frame}/defaults/full-{label}"), look_hash(full.w, full.h, &full.rgb)));
        }
        vp.demosaic_method = DemosaicMethod::Mhc;
    }
    out.push(("table:rawwhite".to_string(), storylight_ingest::rawwhite::table_digest()));
    Some(out)
}

/// The look changed: a row differs from `LOOK_TABLE`. Says which, and prints the new table to paste.
fn check(rows: &[(String, String)], what: &str) {
    if let Some(why) = storylight_ingest::rendered::look_mismatch(crate::dxc::choice().id, rows, what) {
        panic!("{why}");
    }
}

#[test]
fn the_raw_look_matches_the_fingerprint_table() {
    // The table is this GPU's own pixels, bit for bit; the software adapter (STORYLIGHT_GPU=warp, #1087) draws others, so it is run to run only there.
    if crate::tests::on_software_adapter() {
        eprintln!("skipping: the fingerprint table is the reference GPU's; the software adapter is checked run to run (ten_runs_draw_the_same_pictures)");
        return;
    }
    let Some(rows) = rows() else { return };
    let mine: Vec<(String, String)> = rows.into_iter().filter(|(n, _)| n.starts_with("raw/") || n.starts_with("table:")).collect();
    check(&mine, "raw path");
}

/// The GPU draws the same pixels every run on this machine (proved with 10 runs before any tolerance, #1038): the hashes of ten runs are one.
#[test]
fn ten_runs_draw_the_same_pictures() {
    let Some(first) = rows() else { return };
    for run in 1..10 {
        let again = rows().expect("same GPU");
        assert_eq!(again, first, "run {run} drew a different picture: the fingerprint would need a tolerance");
    }
}
