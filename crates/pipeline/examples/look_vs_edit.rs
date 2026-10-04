//! #685 step 4: does matching the look land nearer a real edit than copying the sliders?
//!
//!   cargo run -p storylight-pipeline --release --example look_vs_edit -- <raw> <edit.jpg> [key=value ...]
//!
//! `edit.jpg` is the raw developed by someone else (here, JW's Lightroom export of his own edit); `key=value` are the
//! slider values of that edit in Develop's units (exposure=0.3 contrast=7 highlights=-100 ...), which is what a
//! copy-the-numbers preset would put on the photo. Three renders of the raw at 256 px are held against the edit
//! (resized to the same size), by the mean per-pixel dE76 and by the look residual (`look::residual`):
//!   neutral          every slider 0
//!   copy the numbers the edit's own slider values
//!   match the look   `look::solve` against the look measured on the edit
//! Printed too: the solved sliders beside the edit's. The raw is read only; no lens correction is applied here,
//! while a Lightroom export has it on (its corners are brighter).
use storylight_pipeline::look::{measure, residual, solve, srgb8_to_lab};
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;

fn mean_de(a: &[u8], b: &[u8]) -> f32 {
    let n = a.len() / 3;
    let mut sum = 0.0f64;
    for i in 0..n {
        let x = srgb8_to_lab(a[i * 3], a[i * 3 + 1], a[i * 3 + 2]);
        let y = srgb8_to_lab(b[i * 3], b[i * 3 + 1], b[i * 3 + 2]);
        sum += (((x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2) + (x[2] - y[2]).powi(2)) as f64).sqrt();
    }
    (sum / n as f64) as f32
}

/// Central part only (the middle 60%), where a Lightroom export's lens correction matters least.
fn central(rgb: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (x0, x1, y0, y1) = ((w as f32 * 0.2) as u32, (w as f32 * 0.8) as u32, (h as f32 * 0.2) as u32, (h as f32 * 0.8) as u32);
    let mut out = Vec::new();
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * w + x) * 3) as usize;
            out.extend_from_slice(&rgb[i..i + 3]);
        }
    }
    out
}

fn from_numbers(pairs: &[(String, f32)]) -> PipelineParams {
    let mut p = PipelineParams::default();
    for (k, v) in pairs {
        let n = v / 100.0;
        match k.as_str() {
            "exposure" => p.exposure_ev = *v,
            "contrast" => p.contrast = n,
            "highlights" => p.highlights = n,
            "shadows" => p.shadows = n,
            "whites" => p.whites = n,
            "blacks" => p.blacks = n,
            "temp" => p.temp = n,
            "tint" => p.tint = n,
            "vibrance" => p.vibrance = n,
            "saturation" => p.saturation = n,
            other => panic!("unknown slider {other}"),
        }
    }
    p
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let raw = std::path::PathBuf::from(args.next().expect("usage: look_vs_edit <raw> <edit.jpg> [key=value ...]"));
    let edit = std::path::PathBuf::from(args.next().expect("usage: look_vs_edit <raw> <edit.jpg> [key=value ...]"));
    let numbers: Vec<(String, f32)> = args.filter_map(|a| a.split_once('=').map(|(k, v)| (k.to_string(), v.parse().expect("a number")))).collect();

    let decoded = Viewport::decode_raw(&raw, None, &CancelFlag::default(), true)?;
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    vp.load_decoded(&decoded)?;
    vp.params = PipelineParams::default();
    let base = vp.export_fit_rgb8(EDGE)?;
    let (w, h) = (base.w, base.h);

    let jpg = image::open(&edit)?.to_rgb8();
    let small = image::imageops::resize(&jpg, w, h, image::imageops::FilterType::Lanczos3).into_raw();
    let target = measure(&small, w, h, None);
    println!("raw {w}x{h}; edit {}x{} resized to match", jpg.width(), jpg.height());
    println!("the edit's look: cast ({:.1}, {:.1}) chroma {:.1}/{:.1} L* p5 {:.0} p50 {:.0} p95 {:.0} clipped {:.3}", target.colour.cast_a, target.colour.cast_b, target.colour.chroma_mean, target.colour.chroma_p90, target.light.lstar_p[1], target.light.lstar_p[4], target.light.lstar_p[7], target.light.clip_white);

    let mut render = |p: &PipelineParams| {
        vp.params = *p;
        let img = vp.export_fit_rgb8(EDGE)?;
        Ok((img.rgb, img.w, img.h))
    };
    let neutral = PipelineParams::default();
    let copied = from_numbers(&numbers);
    let t = std::time::Instant::now();
    let solved = solve(&mut render, &neutral, &target, None)?;
    println!("solve: {} renders, {:.0} ms", solved.renders, t.elapsed().as_secs_f64() * 1e3);

    println!("{:<16} {:>12} {:>12} {:>14}", "", "px dE (all)", "px dE (mid)", "look residual");
    for (name, p) in [("neutral", neutral), ("copy the numbers", copied), ("match the look", solved.params)] {
        let (rgb, rw, rh) = render(&p)?;
        let look = measure(&rgb, rw, rh, None);
        println!("{name:<16} {:>12.2} {:>12.2} {:>14.2}", mean_de(&rgb, &small), mean_de(&central(&rgb, rw, rh), &central(&small, w, h)), residual(&look, &target));
    }
    let s = solved.params;
    println!("solved:  exposure {:+.2} contrast {:+.0} highlights {:+.0} shadows {:+.0} whites {:+.0} blacks {:+.0} temp {:+.0} tint {:+.0} vibrance {:+.0} saturation {:+.0}", s.exposure_ev, s.contrast * 100.0, s.highlights * 100.0, s.shadows * 100.0, s.whites * 100.0, s.blacks * 100.0, s.temp * 100.0, s.tint * 100.0, s.vibrance * 100.0, s.saturation * 100.0);
    println!("the edit: {}", numbers.iter().map(|(k, v)| format!("{k} {v:+}")).collect::<Vec<_>>().join(" "));
    Ok(())
}
