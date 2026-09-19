//! HDR WP3: the engine spike. One real aligned raw HDR merge of one bracket,
//! written as a float CFA DNG, with the numbers the report needs.
//! Design: docs/design/hdr-wp3-spike-design.md; report: docs/design/hdr-merge-spike.md.
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example hdr_spike -- \
//!     <out_dir> <raw> <raw> <raw> [more raws] [--jpg <camera jpg>]
//! cargo run -p storylight-pipeline --release --example hdr_spike -- --iso-check <raw> <raw>
//! ```
//!
//! Writes `<base stem>-SL-HDR.dng`, `report.json`, PNGs and a row in `runs.tsv`
//! into `out_dir`, which must be outside any collection (#207). Nothing here is
//! product code: no UI, no catalog, no task system.

use std::path::{Path, PathBuf};

use rawler::{RawImage, RawImageData};
use serde_json::json;
use storylight_ingest::capture;
use storylight_library::brackets::{self, Role};
use storylight_library::rawcheck;
use storylight_pipeline::hdr::{
    self, median, percentile, unique_dng_path, write_dng, Src, CLIP_MARGIN, CRUSH_SIGMAS, FLAG_BORDER, FLAG_CLIPPED_EVERYWHERE,
    FLAG_CRUSHED_EVERYWHERE, GHOST_TAU,
};
use storylight_pipeline::{color, demosaic_half_with};

// -------------------------------------------------------------------- inputs

/// What the report says about a frame that the merge itself does not need.
#[derive(Clone)]
struct Info {
    /// ev100 without the ISO term, for the ISO check only.
    ev_no_iso: f64,
    iso: Option<u32>,
    shutter: Option<String>,
    aperture: Option<f32>,
    role: Role,
}

fn load(path: &Path) -> Result<(Src, Info, rawler::decoders::RawMetadata), String> {
    let name = path.file_name().unwrap().to_string_lossy().into_owned();
    let facts = capture::read_exif(path).ok_or_else(|| format!("{name}: no header facts"))?;
    let ev = rawcheck::ev100(&facts).ok_or_else(|| format!("{name}: no exposure in the header"))?;
    let ev_no_iso = ev + (facts.iso.unwrap_or(100).max(1) as f64 / 100.0).log2();
    let raw = rawler::decode_file(path).map_err(|e| format!("{name}: {e}"))?;
    if raw.cpp != 1 {
        return Err(format!("{name}: cpp {} is not a Bayer mosaic", raw.cpp));
    }
    let source = rawler::rawsource::RawSource::new(path).map_err(|e| e.to_string())?;
    let decoder = rawler::get_decoder(&source).map_err(|e| e.to_string())?;
    let meta = decoder.raw_metadata(&source, &Default::default()).map_err(|e| e.to_string())?;
    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    let src = Src { name, raw, ev, black, white };
    let info = Info { ev_no_iso, iso: facts.iso, shutter: facts.shutter.clone(), aperture: facts.aperture, role: Role::Wing };
    Ok((src, info, meta))
}

// ------------------------------------------------------------ small helpers

fn stage<T>(times: &mut Vec<(String, f64)>, name: &str, f: impl FnOnce() -> T) -> T {
    let t = std::time::Instant::now();
    let out = f();
    let secs = t.elapsed().as_secs_f64();
    eprintln!("  {name}: {secs:.2}s");
    times.push((name.to_string(), secs));
    out
}

// ------------------------------------------------------------------- output

/// Half-size sRGB 8-bit from a raw (integer or float) through the pipeline's CPU
/// path, with a simple `x^(1/2.2)` curve, `stops` of exposure applied first.
fn render(raw: &RawImage, stops: f32) -> image::RgbImage {
    let profile = color::camera_neutral(raw);
    let (rgb, w, h) = demosaic_half_with(raw, &profile).expect("demosaic");
    let k = 2f32.powf(stops);
    let mut img = image::RgbImage::new(w, h);
    for (i, px) in img.pixels_mut().enumerate() {
        for c in 0..3 {
            px.0[c] = ((rgb[i * 3 + c] * k).clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
        }
    }
    img
}

/// The same picture with a plain global tone map: `stops` of exposure, then a
/// Reinhard shoulder. Shows what the merge buys over the Base once the shadows
/// are lifted, which the linear renders cannot (they match by construction).
fn render_tm(raw: &RawImage, stops: f32) -> image::RgbImage {
    let profile = color::camera_neutral(raw);
    let (rgb, w, h) = demosaic_half_with(raw, &profile).expect("demosaic");
    let k = 2f32.powf(stops);
    let mut img = image::RgbImage::new(w, h);
    for (i, px) in img.pixels_mut().enumerate() {
        for c in 0..3 {
            let x = (rgb[i * 3 + c] * k).max(0.0);
            let y = x * (1.0 + x / 16.0) / (1.0 + x);
            px.0[c] = (y.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
        }
    }
    img
}

fn weights_image(dominant: &[u8], w: usize, h: usize, base: usize, frames: &[Src]) -> image::RgbImage {
    let (hw, hh) = (w / 2, h / 2);
    let mut img = image::RgbImage::new(hw as u32, hh as u32);
    // Base green; a darker wing (higher EV) blue; a brighter wing red.
    let color_of = |d: u8| -> [u8; 3] {
        if d >= 250 {
            return match d - 250 {
                FLAG_CLIPPED_EVERYWHERE => [255, 255, 255],
                FLAG_CRUSHED_EVERYWHERE => [0, 0, 0],
                FLAG_BORDER => [255, 0, 255],
                _ => [255, 255, 0],
            };
        }
        let i = d as usize;
        if i == base {
            [40, 160, 40]
        } else if frames[i].ev > frames[base].ev {
            [50, 80, 230]
        } else {
            [230, 60, 50]
        }
    };
    for y in 0..hh {
        for x in 0..hw {
            img.put_pixel(x as u32, y as u32, image::Rgb(color_of(dominant[(2 * y) * w + 2 * x])));
        }
    }
    img
}

fn ghost_overlay(base_png: &image::RgbImage, mask: &[f32]) -> image::RgbImage {
    let mut out = base_png.clone();
    for (i, p) in out.pixels_mut().enumerate() {
        let m = mask[i].clamp(0.0, 1.0);
        p.0[0] = (p.0[0] as f32 * (1.0 - m) + 255.0 * m) as u8;
        p.0[1] = (p.0[1] as f32 * (1.0 - 0.6 * m)) as u8;
        p.0[2] = (p.0[2] as f32 * (1.0 - 0.6 * m)) as u8;
    }
    out
}

// --------------------------------------------------------------- the ISO check

/// Two frames of one scene at (probably) different ISO: the median stops by which
/// the second, exposure-normalised, differs from the first, with the ISO term in
/// the normalisation and without it. The right one is near zero.
fn iso_check(a: &Path, b: &Path) -> Result<(), String> {
    let (fa, ia, _) = load(a)?;
    let (fb, ib, _) = load(b)?;
    if (fa.raw.width, fa.raw.height) != (fb.raw.width, fb.raw.height) {
        return Err("the two frames differ in size".into());
    }
    println!("A {}: iso {:?} shutter {:?} f/{:?} ev100 {:.3} (no ISO term {:.3})", fa.name, ia.iso, ia.shutter, ia.aperture, fa.ev, ia.ev_no_iso);
    println!("B {}: iso {:?} shutter {:?} f/{:?} ev100 {:.3} (no ISO term {:.3})", fb.name, ib.iso, ib.shutter, ib.aperture, fb.ev, ib.ev_no_iso);
    let (da, db) = (fa.data(), fb.data());
    let (ra, rb) = (fa.range(), fb.range());
    let mut with_iso = Vec::new();
    let mut without = Vec::new();
    for i in (0..da.len()).step_by(7) {
        let (la, lb) = ((da[i] as f32 - fa.black) / ra, (db[i] as f32 - fb.black) / rb);
        // Each frame within its own usable range (the two are stops apart).
        if !(0.03..0.85).contains(&la) || !(0.03..0.9).contains(&lb) {
            continue;
        }
        let lr = (lb / la).log2();
        with_iso.push(lr + (fb.ev - fa.ev) as f32);
        without.push(lr + (ib.ev_no_iso - ia.ev_no_iso) as f32);
    }
    let (m1, m2) = (median(&mut with_iso), median(&mut without));
    println!("{} mid-grey pixels compared", with_iso.len());
    println!("median stops apart, ISO in the normalisation:  {m1:+.3}  ({})", if m1.abs() <= 0.1 { "PASS" } else { "FAIL" });
    println!("median stops apart, ISO left out:              {m2:+.3}  ({})", if m2.abs() <= 0.1 { "PASS" } else { "FAIL" });
    Ok(())
}

// ----------------------------------------------------------------------- main

fn main() {
    if let Err(e) = run() {
        eprintln!("hdr_spike: {e}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--iso-check") {
        if args.len() != 3 {
            return Err("usage: hdr_spike --iso-check <raw> <raw>".into());
        }
        return iso_check(Path::new(&args[1]), Path::new(&args[2]));
    }
    let mut jpg: Option<PathBuf> = None;
    let mut calibrate = false;
    let mut rest: Vec<&String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        if a == "--jpg" {
            jpg = it.next().map(PathBuf::from);
        } else if a == "--calibrate" {
            calibrate = true;
        } else {
            rest.push(a);
        }
    }
    let first_is_raw = rest.first().is_some_and(|a| storylight_ingest::is_raw_path(Path::new(a)));
    let out_dir = if first_is_raw || rest.is_empty() {
        std::env::temp_dir().join("storylight-hdr-spike")
    } else {
        PathBuf::from(rest.remove(0))
    };
    let inputs: Vec<PathBuf> = rest.iter().map(|a| PathBuf::from(a.as_str())).collect();
    if inputs.len() < 2 {
        return Err("usage: hdr_spike <out_dir> <raw> <raw> [raw...] [--jpg <jpg>]".into());
    }
    std::fs::create_dir_all(&out_dir).map_err(|e| e.to_string())?;
    let mut times: Vec<(String, f64)> = Vec::new();

    // --- decode ---------------------------------------------------------
    let mut loaded: Vec<(Src, Info, rawler::decoders::RawMetadata)> = stage(&mut times, "decode (all frames)", || {
        inputs.iter().map(|p| load(p)).collect::<Result<Vec<_>, _>>()
    })?;

    // --- roles come from bracket detection --------------------------------
    let shots: Vec<brackets::Shot> = inputs
        .iter()
        .zip(&loaded)
        .map(|(p, (s, _, _))| {
            let at = capture::read_exif(p).and_then(|f| f.captured_at).unwrap_or(0);
            brackets::shot_of(&s.name, at, true, Some(s.ev), false)
        })
        .collect();
    let tags = brackets::detect(&shots, brackets::WINDOW_SECS, brackets::MIN_SPAN_EV);
    let mut ids = std::collections::BTreeSet::new();
    for (s, info, _) in loaded.iter_mut() {
        let t = tags.get(&s.name).ok_or_else(|| format!("{}: not in a bracket with the others", s.name))?;
        if !t.mergeable() {
            return Err(format!("{}: role {:?} is not a merge input", s.name, t.role));
        }
        info.role = t.role;
        ids.insert(t.id.clone());
    }
    if ids.len() != 1 {
        return Err(format!("the files are {} brackets, not one", ids.len()));
    }
    let base = loaded.iter().position(|(_, i, _)| i.role == Role::Base).ok_or("no Base in the set")?;

    // --- the merge (the engine: crates/pipeline/src/hdr.rs) ---------------------------
    let metas: Vec<rawler::decoders::RawMetadata> = loaded.iter().map(|(_, _, m)| m.clone()).collect();
    let infos: Vec<Info> = loaded.iter().map(|(_, i, _)| i.clone()).collect();
    let frames: Vec<Src> = loaded.into_iter().map(|(s, _, _)| s).collect();
    let run = hdr::merge_set(frames, base, calibrate, &mut |name, secs| eprintln!("  {name}: {secs:.2}s"))?;
    times.extend(run.times.iter().cloned());
    let hdr::Run { frames, scales, sigma_raw, sigma_how, sigma_lin, shifts, aligned, deltas, fits, ghost_area, gains, ghosts, merged, .. } = run;
    let (w, h) = (frames[base].raw.width, frames[base].raw.height);
    let (hw, hh) = (w / 2, h / 2);
    eprintln!("sensor {w}x{h}; sigma_read {sigma_raw:.2} raw units ({sigma_how}); scales {scales:?}");

    // --- numbers: headroom, shadow gain -------------------------------------------------------
    let (headroom, headroom_n) = {
        let bd = frames[base].data();
        let clip = frames[base].white - CLIP_MARGIN * frames[base].range();
        let mut v: Vec<f32> = (0..w * h)
            .step_by(5)
            .filter(|&i| bd[i] as f32 >= clip && merged.dominant[i] < 250)
            .map(|i| merged.e[i])
            .collect();
        let n = v.len();
        (if n == 0 { f32::NAN } else { median(&mut v).max(1e-6).log2() }, n)
    };
    let shadow_gain = {
        // The 1st-percentile darkest 32x32 block of the Base is the "dark flat patch".
        let bd = frames[base].data();
        let (black, range) = (frames[base].black, frames[base].range());
        let mut blocks: Vec<(f32, usize, usize)> = Vec::new();
        for by in (0..h - 32).step_by(64) {
            for bx in (0..w - 32).step_by(64) {
                let mut s = 0.0;
                for y in (by..by + 32).step_by(4) {
                    for x in (bx..bx + 32).step_by(4) {
                        s += (bd[y * w + x] as f32 - black) / range;
                    }
                }
                blocks.push((s, bx, by));
            }
        }
        blocks.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let (_, bx, by) = blocks[blocks.len() / 100];
        let sd = |f: &dyn Fn(usize) -> f32| {
            let mut v = Vec::new();
            for y in by..by + 32 {
                for x in bx..bx + 32 {
                    v.push(f(y * w + x));
                }
            }
            let m = v.iter().sum::<f32>() / v.len() as f32;
            (v.iter().map(|x| (x - m) * (x - m)).sum::<f32>() / v.len() as f32).sqrt()
        };
        let sb = sd(&|i| (bd[i] as f32 - black) / range);
        let sm = sd(&|i| merged.e[i]);
        (sb, sm, (sb / sm.max(1e-9)).log2(), bx, by)
    };
    let total = (w * h) as f64;
    let flagged: Vec<f64> = merged.flags.iter().map(|n| *n as f64 / total * 100.0).collect();

    // --- renders -------------------------------------------------------------------------------
    let base_png = stage(&mut times, "render base", || render(&frames[base].raw, 0.0));
    base_png.save(out_dir.join("base.png")).map_err(|e| e.to_string())?;
    render(&frames[base].raw, -2.0).save(out_dir.join("base-2ev.png")).map_err(|e| e.to_string())?;
    let max_e = {
        let mut s: Vec<f32> = merged.e.iter().step_by(101).copied().collect();
        percentile(&mut s, 0.9999)
    };
    let mut merged_raw = hdr::merged_raw(&frames[base].raw, merged.e);
    let merge_png = stage(&mut times, "render merge", || render(&merged_raw, 0.0));
    merge_png.save(out_dir.join("merge.png")).map_err(|e| e.to_string())?;
    render(&merged_raw, -2.0).save(out_dir.join("merge-2ev.png")).map_err(|e| e.to_string())?;
    for stops in [2.0f32, 3.0] {
        render_tm(&frames[base].raw, stops).save(out_dir.join(format!("base-tm+{stops}.png"))).map_err(|e| e.to_string())?;
        render_tm(&merged_raw, stops).save(out_dir.join(format!("merge-tm+{stops}.png"))).map_err(|e| e.to_string())?;
    }
    weights_image(&merged.dominant, w, h, base, &frames).save(out_dir.join("weights.png")).map_err(|e| e.to_string())?;
    for i in 0..frames.len() {
        if i != base {
            ghost_overlay(&base_png, &ghosts[i]).save(out_dir.join(format!("ghost-{}.png", frames[i].name))).map_err(|e| e.to_string())?;
        }
    }
    let jpg_path = jpg.or_else(|| {
        // The camera's own JPG: the first .jpg after the last raw in the folder's name order.
        let dir = inputs[0].parent()?;
        let last = inputs.iter().filter_map(|p| p.file_stem()).max()?.to_owned();
        let mut names: Vec<PathBuf> = std::fs::read_dir(dir).ok()?.filter_map(|e| e.ok()).map(|e| e.path()).collect();
        names.sort();
        names.into_iter().find(|p| {
            p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg")) && p.file_stem().is_some_and(|s| s > last.as_os_str())
        })
    });
    if let Some(j) = &jpg_path {
        if let Ok(img) = image::open(j) {
            img.resize_exact(hw as u32, hh as u32, image::imageops::FilterType::Triangle)
                .to_rgb8()
                .save(out_dir.join("camera-jpg-half.png"))
                .map_err(|e| e.to_string())?;
        }
    }

    // --- the DNG, and reading it back -------------------------------------------------------------
    let dng_path = unique_dng_path(&out_dir, &frames[base].name);
    let note = format!(
        "Storylight HDR spike. Sources: {}. tau {GHOST_TAU} stops, clip margin {CLIP_MARGIN}, crush {CRUSH_SIGMAS} sigma, hat 0.02..0.92 ramps 0.10.",
        frames.iter().map(|f| f.name.as_str()).collect::<Vec<_>>().join(", ")
    );
    // E5: the file's white is the merge's ceiling, and BaselineExposure says by how much.
    let RawImageData::Float(samples) = &mut merged_raw.data else { unreachable!("the merge is float") };
    let ceiling = hdr::ceiling(&scales, &gains, samples);
    let baseline = hdr::baseline_exposure(ceiling);
    hdr::scale_to_ceiling(samples, ceiling);
    let note = format!("{note} Scaled to the merge's ceiling ({ceiling:.3}x the Base's white); BaselineExposure {:+.3}.", baseline.0 as f32 / baseline.1 as f32);
    stage(&mut times, "write DNG", || write_dng(&dng_path, &merged_raw, &metas[base], &merge_png, &note, Some(baseline)))?;
    let size = std::fs::metadata(&dng_path).map(|m| m.len()).unwrap_or(0);
    let readback = stage(&mut times, "read back (rawler)", || rawler::decode_file(&dng_path));
    let readback_report = match &readback {
        Ok(r) => {
            let (is_float, max) = match &r.data {
                RawImageData::Float(d) => (true, d.iter().copied().fold(f32::MIN, f32::max)),
                RawImageData::Integer(d) => (false, *d.iter().max().unwrap_or(&0) as f32),
            };
            if let Ok(()) = render(r, baseline.0 as f32 / baseline.1 as f32).save(out_dir.join("readback.png")) {}
            json!({ "ok": true, "float": is_float, "width": r.width, "height": r.height, "cpp": r.cpp,
                    "max": max, "white": r.whitelevel.0, "black": r.blacklevel.levels.iter().map(|b| b.as_f32()).collect::<Vec<_>>(),
                    "same_size_as_base": (r.width, r.height) == (w, h) })
        }
        Err(e) => json!({ "ok": false, "error": e.to_string() }),
    };

    // --- report ----------------------------------------------------------------------------------------
    let frame_rows: Vec<_> = frames
        .iter()
        .enumerate()
        .map(|(i, f)| {
            json!({ "file": f.name, "role": format!("{:?}", infos[i].role), "iso": infos[i].iso, "shutter": infos[i].shutter, "aperture": infos[i].aperture,
                    "ev100": f.ev, "scale": scales[i], "black": f.black, "white": f.white,
                    "shift_half_px": shifts[i], "shift_full_px": [shifts[i].0 * 2, shifts[i].1 * 2],
                    "capped": aligned[i].as_ref().map(|a| a.capped), "xor_before": aligned[i].as_ref().map(|a| a.xor_before),
                    "xor_after": aligned[i].as_ref().map(|a| a.xor_after),
                    "normalisation_delta_stops": deltas[i].map(|d| d.0), "normalisation_pixels": deltas[i].map(|d| d.1),
                    "normalisation_pass": deltas[i].map(|d| d.0.abs() <= 0.1), "ghost_area_pct": ghost_area[i] * 100.0,
                    "fit_gain_stops": fits[i].as_ref().map(|f| f.gain.max(1e-6).log2()), "fit_offset_base_white": fits[i].as_ref().map(|f| f.offset),
                    "fit_offset_base_raw_counts": fits[i].as_ref().map(|f| f.offset * frames[base].range()),
                    "fit_bins": fits[i].as_ref().map(|f| f.bins), "fit_sane": fits[i].as_ref().map(|f| f.sane), "fit_rms": fits[i].as_ref().map(|f| f.rms) })
        })
        .collect();
    let report = json!({
        "engine_id": format!("{:016x}", hdr::ENGINE_ID),
        "set": frames.iter().map(|f| f.name.clone()).collect::<Vec<_>>(),
        "calibrated": calibrate,
        "camera_jpg": jpg_path.as_ref().map(|p| p.display().to_string()),
        "size": [w, h], "sigma_read_raw": sigma_raw, "sigma_read_how": sigma_how,
        "sigma_read_stops_below_white": (sigma_lin.max(1e-9)).log2(),
        "frames": frame_rows,
        "flagged_pct": { "clipped_everywhere": flagged[1], "crushed_everywhere": flagged[2], "border": flagged[3], "other": flagged[4] },
        "headroom_stops_median_where_base_clipped": headroom, "headroom_pixels_sampled": headroom_n,
        "ceiling": ceiling, "baseline_exposure_stops": baseline.0 as f32 / baseline.1 as f32,
        "e_p99_99": max_e, "e_p99_99_stops": max_e.max(1e-6).log2(),
        "shadow_gain": { "sigma_base": shadow_gain.0, "sigma_merged": shadow_gain.1, "stops": shadow_gain.2, "block": [shadow_gain.3, shadow_gain.4] },
        "dng": { "path": dng_path.display().to_string(), "bytes": size }, "readback": readback_report,
        "stage_seconds": times.iter().map(|(n, s)| json!({ "stage": n, "seconds": s })).collect::<Vec<_>>(),
    });
    std::fs::write(out_dir.join("report.json"), serde_json::to_string_pretty(&report).unwrap()).map_err(|e| e.to_string())?;
    {
        use std::io::Write;
        let mut tsv = std::fs::OpenOptions::new().create(true).append(true).open(out_dir.join("runs.tsv")).map_err(|e| e.to_string())?;
        let total_secs: f64 = times.iter().map(|t| t.1).sum();
        writeln!(
            tsv,
            "{}\t{}\tshifts {:?}\tghost% {:?}\tflagged% {:?}\theadroom {:.2}\tshadow {:.2}\t{:.1}s\t{} MB",
            frames[base].name, size / 1_000_000, shifts, ghost_area.iter().map(|g| (g * 1000.0).round() / 10.0).collect::<Vec<_>>(),
            flagged, headroom, shadow_gain.2, total_secs, size / 1_000_000
        )
        .ok();
    }
    println!("{}", serde_json::to_string_pretty(&report).unwrap());
    Ok(())
}
