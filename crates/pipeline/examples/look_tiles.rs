//! #791 step 1, measure only: what a look browser would cost. One photo rendered small (a 256 px tile) under every look Storylight already has,
//! and the time of each tile and of the whole grid.
//!
//!   cargo run -p storylight-pipeline --release --example look_tiles -- <raw> [<out dir>]
//!
//! The looks, 12 tiles at most:
//!   Adobe Standard         the default decode, every slider 0
//!   Auto 100% and 50%      `auto::values` on the neutral tile's reading, the sliders at that share (the app's `applied` rule)
//!   three stand-in presets sliders only (a saved preset is the same eight sliders and the app keeps them elsewhere; these are not JW's)
//!   Camera neutral         the camera's own matrix, no profile (a different decode)
//!   the camera's DCP profiles, as many as fit (each a different decode)
//! A slider look is only a new set of parameters on the loaded photo, so its tile is one render. A profile look is baked into the
//! decode (the demosaic reads the profile's matrix and tables), so its tile is a decode + a load + a render. The two costs are
//! reported apart, because a look browser can make the slider tiles at once and the profile tiles are the heavy ones.
//!
//! The grid is timed twice back to back: the first pass has cold caches (file cache, shader pipelines), the second is what a second
//! open of the browser would cost. The renders run on this thread one after another, with the cancel flag looked at between tiles,
//! the way the app's render thread would batch them (this example does not start the app's thread).
//!
//! With an out dir, the first pass's tiles are written as one contact sheet (4 x 3) and as a table, for _pictures (never git).
use std::time::Instant;
use storylight_pipeline::{auto, color, dcp, CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;

enum How {
    /// Sliders only, on the photo that is loaded.
    Sliders(PipelineParams),
    /// A different decode: the profile name for `Viewport::decode_raw` (`None` = the default, Adobe Standard).
    Profile(Option<String>),
}

struct Look {
    name: String,
    how: How,
}

fn sliders(v: &[(&str, f64)], strength: f64) -> PipelineParams {
    let mut p = PipelineParams::default();
    for (k, x) in v {
        // the app's rule (mutations::auto::applied): scaled from neutral, Exposure to the hundredth, the rest whole
        let s = x * strength / 100.0;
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
}

fn main() -> anyhow::Result<()> {
    let mut argv = std::env::args().skip(1);
    let path = argv.next().expect("usage: look_tiles <raw> [<out dir>]");
    let out_dir = argv.next().map(std::path::PathBuf::from);
    let stem = std::path::Path::new(&path).file_stem().unwrap().to_string_lossy().to_string();
    let cancel = CancelFlag::default();
    let ms = |t: Instant| t.elapsed().as_secs_f64() * 1000.0;

    // The camera's profiles (this read is not timed: the app has the list from its picker).
    let raw = rawler::decode_file(std::path::Path::new(&path))?;
    let model = format!("{} {}", raw.clean_make, raw.clean_model);
    drop(raw);
    let mut names: Vec<String> = dcp::for_camera(&model).keys().cloned().filter(|n| n != color::DEFAULT_PROFILE).collect();
    names.sort();
    println!("{model}: {} profiles besides Adobe Standard: {names:?}", names.len());

    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;

    // Adobe Standard: the default decode; its tile also gives Auto its reading.
    let t = Instant::now();
    let d = Viewport::decode_raw(std::path::Path::new(&path), None, &cancel, true)?;
    let first_decode = ms(t);
    let t = Instant::now();
    vp.load_decoded(&d)?;
    let first_load = ms(t);
    vp.params = PipelineParams::default();
    let t = Instant::now();
    let neutral = vp.export_fit_rgb8(EDGE)?;
    let first_render = ms(t);
    println!("the open itself (not a tile): decode {first_decode:.0} ms, load {first_load:.0} ms, first 256 px render {first_render:.0} ms");
    let stat = auto::log_mean(&neutral.rgb).unwrap_or(0.0);
    let proposal = auto::values(stat);
    println!("Auto reads {stat:+.2} stops from middle grey: {proposal:?}");

    let mut looks: Vec<Look> = vec![
        Look { name: "Adobe Standard".into(), how: How::Sliders(PipelineParams::default()) },
        Look { name: "Auto 100%".into(), how: How::Sliders(sliders(&proposal, 100.0)) },
        Look { name: "Auto 50%".into(), how: How::Sliders(sliders(&proposal, 50.0)) },
        Look { name: "preset stand-in: punchy".into(), how: How::Sliders(sliders(&[("contrast", 25.0), ("vibrance", 30.0), ("saturation", 10.0)], 100.0)) },
        Look { name: "preset stand-in: soft".into(), how: How::Sliders(sliders(&[("contrast", -20.0), ("highlights", -30.0), ("shadows", 30.0), ("saturation", -10.0)], 100.0)) },
        Look { name: "preset stand-in: warm lift".into(), how: How::Sliders(sliders(&[("exposure", 0.3), ("shadows", 40.0), ("vibrance", 20.0)], 100.0)) },
        Look { name: color::CAMERA_NEUTRAL.into(), how: How::Profile(Some(color::CAMERA_NEUTRAL.into())) },
    ];
    for n in names.iter().take(12 - looks.len()) {
        looks.push(Look { name: n.clone(), how: How::Profile(Some(n.clone())) });
    }
    looks.truncate(12);

    struct Tile {
        rgb: Vec<u8>,
        w: u32,
        h: u32,
        decode: f64,
        load: f64,
        render: f64,
    }

    let mut passes: Vec<(f64, Vec<(String, f64, f64, f64, f64)>)> = Vec::new();
    let mut first_tiles: Vec<Tile> = Vec::new();
    for pass in 0..2 {
        let grid = Instant::now();
        let mut rows = Vec::new();
        // Every slider tile first (one loaded photo), then the profile tiles (a decode each); the default decode comes back at the end.
        let mut order: Vec<usize> = (0..looks.len()).filter(|&i| matches!(looks[i].how, How::Sliders(_))).collect();
        order.extend((0..looks.len()).filter(|&i| matches!(looks[i].how, How::Profile(_))));
        let mut tiles: Vec<Option<Tile>> = (0..looks.len()).map(|_| None).collect();
        let mut loaded_default = true;
        for &i in &order {
            anyhow::ensure!(!cancel.is_set(), "cancelled between tiles");
            let (mut dec, mut load) = (0.0, 0.0);
            match &looks[i].how {
                How::Sliders(p) => {
                    if !loaded_default {
                        let t = Instant::now();
                        let d = Viewport::decode_raw(std::path::Path::new(&path), None, &cancel, true)?;
                        dec = ms(t);
                        let t = Instant::now();
                        vp.load_decoded(&d)?;
                        load = ms(t);
                        loaded_default = true;
                    }
                    vp.params = *p;
                }
                How::Profile(name) => {
                    let t = Instant::now();
                    let d = Viewport::decode_raw(std::path::Path::new(&path), name.as_deref(), &cancel, true)?;
                    dec = ms(t);
                    let t = Instant::now();
                    vp.load_decoded(&d)?;
                    load = ms(t);
                    loaded_default = false;
                    vp.params = PipelineParams::default();
                }
            }
            let t = Instant::now();
            let img = vp.export_fit_rgb8(EDGE)?;
            let render = ms(t);
            rows.push((looks[i].name.clone(), dec, load, render, dec + load + render));
            tiles[i] = Some(Tile { rgb: img.rgb, w: img.w, h: img.h, decode: dec, load, render });
        }
        passes.push((ms(grid), rows));
        if pass == 0 {
            first_tiles = tiles.into_iter().map(|t| t.unwrap()).collect();
        }
    }

    for (n, (grid, rows)) in passes.iter().enumerate() {
        println!("\npass {} ({}): the grid of {} tiles took {:.0} ms", n + 1, if n == 0 { "cold caches" } else { "warm" }, rows.len(), grid);
        println!("  {:<30} {:>8} {:>8} {:>8} {:>8}", "look", "decode", "load", "render", "tile ms");
        for (name, d, l, r, total) in rows {
            println!("  {name:<30} {d:>8.0} {l:>8.0} {r:>8.0} {total:>8.0}");
        }
        let slider: Vec<f64> = rows.iter().filter(|r| r.1 == 0.0).map(|r| r.4).collect();
        let profile: Vec<f64> = rows.iter().filter(|r| r.1 > 0.0 && r.0 != "Adobe Standard").map(|r| r.4).collect();
        let mean = |v: &[f64]| if v.is_empty() { f64::NAN } else { v.iter().sum::<f64>() / v.len() as f64 };
        println!("  slider tiles: {} at {:.0} ms each; profile tiles: {} at {:.0} ms each", slider.len(), mean(&slider), profile.len(), mean(&profile));
    }

    if let Some(dir) = out_dir {
        std::fs::create_dir_all(&dir)?;
        let (cols, rows_n, pad) = (4u32, 3u32, 6u32);
        let mut sheet = image::RgbImage::from_pixel(cols * (EDGE + pad) + pad, rows_n * (EDGE + pad) + pad, image::Rgb([24, 24, 26]));
        for (i, t) in first_tiles.iter().enumerate() {
            let (cx, cy) = ((i as u32 % cols) * (EDGE + pad) + pad, (i as u32 / cols) * (EDGE + pad) + pad);
            let img = image::RgbImage::from_raw(t.w, t.h, t.rgb.clone()).unwrap();
            image::imageops::replace(&mut sheet, &img, (cx + (EDGE - t.w) / 2) as i64, (cy + (EDGE - t.h) / 2) as i64);
        }
        sheet.save(dir.join(format!("{stem}_contact.jpg")))?;
        let table: String = looks.iter().zip(&first_tiles).enumerate().map(|(i, (l, t))| format!("{:>2}  {:<30} decode {:>5.0}  load {:>5.0}  render {:>5.0}\n", i + 1, l.name, t.decode, t.load, t.render)).collect();
        std::fs::write(dir.join(format!("{stem}_contact.txt")), table)?;
        println!("\nwrote the contact sheet of the first pass to {} (left to right, top to bottom, in the table's order)", dir.display());
    }
    Ok(())
}
