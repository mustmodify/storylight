//! #685 measure-first: what `look::solve` costs on a real raw at 512 px, and how close it gets.
//!
//!   cargo run -p storylight-pipeline --release --example look_solve -- <reference raw> [<target raw>]
//!
//! The reference photo gets a made-up look (Exposure, Temp, Contrast, Saturation, Highlights); its developed 512 px
//! picture is measured; the target raw (default: the reference itself, from neutral) is solved against those numbers.
//! Printed: decode, upload, one 512 px render, the renders the solve took, its time, the solved sliders and the
//! residual, per group. Reads the raws only.
use std::time::Instant;

use storylight_pipeline::look::{measure, residual, solve};
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;

fn open(path: &std::path::Path) -> anyhow::Result<Viewport> {
    let t = Instant::now();
    let decoded = Viewport::decode_raw(path, None, &CancelFlag::default(), true)?;
    println!("{}: decode {:.0} ms", path.display(), t.elapsed().as_secs_f64() * 1e3);
    let mut vp = Viewport::new_offscreen(512, 512, wgpu::TextureFormat::Rgba8Unorm)?;
    let t = Instant::now();
    vp.load_decoded(&decoded)?;
    println!("  upload {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    Ok(vp)
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let reference = std::path::PathBuf::from(args.next().expect("usage: look_solve <reference raw> [<target raw>]"));
    let target = args.next().map(std::path::PathBuf::from);

    let mut r = open(&reference)?;
    let mut made = PipelineParams::default();
    made.exposure_ev = 0.4;
    made.temp = 0.2;
    made.contrast = 0.25;
    made.saturation = 0.25;
    made.highlights = -0.3;
    r.params = made;
    let img = r.export_fit_rgb8(EDGE)?;
    let targets = measure(&img.rgb, img.w, img.h, None);
    println!("targets: {targets:?}");

    let mut vp = match &target {
        Some(p) => open(p)?,
        None => r,
    };
    let t = Instant::now();
    vp.params = PipelineParams::default();
    let _ = vp.export_fit_rgb8(EDGE)?;
    println!("first 512 px render: {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    let t = Instant::now();
    for _ in 0..10 {
        let _ = vp.export_fit_rgb8(EDGE)?;
    }
    let per = t.elapsed().as_secs_f64() * 1e2;
    println!("a 512 px render + measure-ready readback: {per:.1} ms");

    let neutral = PipelineParams::default();
    let mut render = |p: &PipelineParams| {
        vp.params = *p;
        let img = vp.export_fit_rgb8(EDGE)?;
        Ok((img.rgb, img.w, img.h))
    };
    let (rgb0, w0, h0) = render(&neutral)?;
    let before = residual(&measure(&rgb0, w0, h0, None), &targets);
    let t = Instant::now();
    let solved = solve(&mut render, &neutral, &targets, None)?;
    let ms = t.elapsed().as_secs_f64() * 1e3;
    println!(
        "solve: {} renders in {ms:.0} ms ({:.1} ms a render with the measure), residual {before:.2} -> {:.2}",
        solved.renders,
        ms / solved.renders as f64,
        solved.residual
    );
    let p = solved.params;
    println!(
        "exposure {:+.2} temp {:+.2} tint {:+.2} contrast {:+.2} highlights {:+.2} shadows {:+.2} whites {:+.2} blacks {:+.2} vibrance {:+.2} saturation {:+.2}",
        p.exposure_ev, p.temp, p.tint, p.contrast, p.highlights, p.shadows, p.whites, p.blacks, p.vibrance, p.saturation
    );
    Ok(())
}
