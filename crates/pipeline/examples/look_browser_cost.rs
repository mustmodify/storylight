//! #791, the cost of a look browser, measured the way the app would make its tiles (a 256 px render of the open photo under each look):
//!
//!   cargo run -p storylight-pipeline --release --example look_browser_cost -- <raw> [<raw> ...]
//!
//! Per photo, the kinds of tile and what each costs, in milliseconds:
//!   slider   a look that is only parameters on the loaded photo (a saved vibe, Auto at 50% and 100%): one render
//!   built-in a built-in vibe is SOLVED to the photo (`look::relative_targets` and `look::solve`, many renders) and then rendered once
//!   profile  a camera profile is baked into the decode: a decode + a load + a render each
//! Also the open itself (decode, load, first render) and Auto's reading, which is one render. Everything runs on this thread, one tile after
//! another, with the cancel flag looked at between tiles, the way the app's render thread would batch them; nothing here starts the app.
use std::time::Instant;
use storylight_pipeline::builtin_vibes::BUILTINS;
use storylight_pipeline::{auto, color, dcp, look, CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn stats(v: &[f64]) -> String {
    if v.is_empty() {
        return "none".into();
    }
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let mean = s.iter().sum::<f64>() / s.len() as f64;
    format!("{} tiles: median {:.0} ms, mean {:.0}, min {:.0}, max {:.0}, all together {:.0} ms", s.len(), s[s.len() / 2], mean, s[0], s[s.len() - 1], s.iter().sum::<f64>())
}

fn main() -> anyhow::Result<()> {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    assert!(!paths.is_empty(), "usage: look_browser_cost <raw> [<raw> ...]");
    let cancel = CancelFlag::default();
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    for path in &paths {
        println!("\n=== {} ===", std::path::Path::new(path).file_name().unwrap().to_string_lossy());
        let t = Instant::now();
        let d = Viewport::decode_raw(std::path::Path::new(path), None, &cancel, true)?;
        let decode = ms(t);
        let t = Instant::now();
        vp.load_decoded(&d)?;
        let load = ms(t);
        vp.params = PipelineParams::default();
        let t = Instant::now();
        let neutral_img = vp.export_fit_rgb8(EDGE)?;
        println!("the open itself (not a tile): decode {decode:.0} ms, load {load:.0} ms, first render {:.0} ms", ms(t));

        // slider tiles: Auto 100% and 50%, and three authored built-ins' own numbers as a stand-in for a saved vibe (a saved vibe is the same sliders)
        let stat = auto::log_mean(&neutral_img.rgb).unwrap_or(0.0);
        let proposal = auto::values(stat);
        let apply = |share: f64| {
            let mut p = PipelineParams::default();
            for (k, x) in &proposal {
                let s = x * share / 100.0;
                let s = if *k == "exposure" { (s * 100.0).round() / 100.0 } else { s.round() };
                match *k {
                    "exposure" => p.exposure_ev = s as f32,
                    "contrast" => p.contrast = s as f32 / 100.0,
                    "highlights" => p.highlights = s as f32 / 100.0,
                    "shadows" => p.shadows = s as f32 / 100.0,
                    "whites" => p.whites = s as f32 / 100.0,
                    "blacks" => p.blacks = s as f32 / 100.0,
                    "vibrance" => p.vibrance = s as f32 / 100.0,
                    "saturation" => p.saturation = s as f32 / 100.0,
                    _ => {}
                }
            }
            p
        };
        let mut slider = Vec::new();
        for p in [apply(100.0), apply(50.0), BUILTINS[0].params_on(PipelineParams::default()), BUILTINS[1].params_on(PipelineParams::default()), BUILTINS[2].params_on(PipelineParams::default())] {
            let t = Instant::now();
            vp.params = p;
            let _ = vp.export_fit_rgb8(EDGE)?;
            slider.push(ms(t));
        }
        println!("slider tiles (Auto 100%, Auto 50%, three authored sets):  {}", stats(&slider));

        // built-in tiles: solved to this photo, one decode and one neutral render for all (as `export::vibe_previews`)
        vp.params = PipelineParams::default();
        let start = vp.params;
        let mut render = |p: &PipelineParams| {
            vp.params = *p;
            let img = vp.export_fit_rgb8(EDGE)?;
            Ok((img.rgb, img.w, img.h))
        };
        let mut flat = start;
        look::reset_matched(&mut flat);
        let (rgb, w, h) = render(&flat)?;
        let neutral = look::measure(&rgb, w, h, None);
        let mut built = Vec::new();
        let mut renders = Vec::new();
        for b in BUILTINS {
            anyhow::ensure!(!cancel.is_set(), "cancelled between tiles");
            let (sn, sd) = b.looks();
            let t = Instant::now();
            let target = look::relative_targets(&neutral, &sn, &sd);
            let solved = look::solve(&mut render, &start, &target, None)?;
            let _ = render(&solved.params)?;
            built.push(ms(t));
            renders.push(solved.renders as f64);
        }
        println!("built-in tiles (solved to the photo):                    {}", stats(&built));
        println!("  renders per solve: median {:.0}, max {:.0}", { let mut r = renders.clone(); r.sort_by(|a, b| a.partial_cmp(b).unwrap()); r[r.len() / 2] }, renders.iter().cloned().fold(0.0, f64::max));

        // profile tiles: the camera's own, a decode each
        let raw = rawler::decode_file(std::path::Path::new(path))?;
        let model = format!("{} {}", raw.clean_make, raw.clean_model);
        drop(raw);
        let mut names: Vec<String> = dcp::for_camera(&model).keys().cloned().filter(|n| n != color::DEFAULT_PROFILE).collect();
        names.sort();
        names.insert(0, color::CAMERA_NEUTRAL.to_string());
        let mut prof = Vec::new();
        for n in names.iter().take(6) {
            anyhow::ensure!(!cancel.is_set(), "cancelled between tiles");
            let t = Instant::now();
            let d = Viewport::decode_raw(std::path::Path::new(path), Some(n), &cancel, true)?;
            vp.load_decoded(&d)?;
            vp.params = PipelineParams::default();
            let _ = vp.export_fit_rgb8(EDGE)?;
            prof.push(ms(t));
        }
        println!("profile tiles ({} profiles of {model}, first 6):         {}", names.len(), stats(&prof));
        let grid = slider.iter().sum::<f64>() + built.iter().sum::<f64>() + prof.iter().sum::<f64>();
        println!("a grid of {} tiles (5 slider + {} built-in + {} profile): {:.0} ms in all; the slider tiles are ready at once, the built-ins one by one", slider.len() + built.len() + prof.len(), built.len(), prof.len(), grid);
    }
    Ok(())
}
