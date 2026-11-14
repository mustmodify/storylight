//! #749 stage A (2026-11-08), measure first: can Auto's sliders be PREDICTED per photo, and how far from Lightroom's Auto is each way of choosing them?
//!
//!   auto_predict prep <set.tsv> <out.tsv>     per photo: the neutral render's statistics, ISO, as-shot Kelvin, and the white balance that lands nearest
//!                                             Lightroom's export once Lightroom's eight tone/colour numbers are on (the "oracle" Temp and Tint, found by search
//!                                             in OUR slider units, so no unit conversion is guessed)
//!   auto_predict eval <set.tsv> <cand.tsv>    the four ways, judged by the mean pixel dE76 against Lightroom's Auto export (middle 60 % of the frame, 256 px):
//!                                               as shot | today's Auto (#71 recipe, Exposure line, #739's gated pull) | the candidates | Lightroom's numbers
//!                                             and, per slider, what swapping ONLY that slider of today's Auto for the candidate does.
//!
//! `set.tsv`: raw path, Lightroom Auto export (JPEG), Lightroom's Exposure Contrast Highlights Shadows Whites Blacks Vibrance Saturation, its Temperature,
//! its Tint, its white balance mode. `cand.tsv`: file stem, Exposure .. Saturation, Temp, Tint (Develop units: stops, then -100..100), one photo a line.
//! Reads the raws and the exports only. The exports carry Lightroom's lens correction and Auto white balance; these renders have no lens correction.
use storylight_pipeline::look::srgb8_to_lab;
use storylight_pipeline::{auto, CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;

struct Row {
    raw: String,
    jpg: String,
    lr: [f32; 8],
}

fn stem(p: &str) -> String {
    std::path::Path::new(p).file_stem().unwrap().to_string_lossy().to_string()
}

fn parse(set: &str) -> Vec<Row> {
    set.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let mut lr = [0.0f32; 8];
            for (i, slot) in lr.iter_mut().enumerate() {
                *slot = f[2 + i].trim().parse().expect("a number");
            }
            Row { raw: f[0].to_string(), jpg: f[1].to_string(), lr }
        })
        .collect()
}

/// Develop units to pipeline params: stops for Exposure, a hundredth for the rest; Temp and Tint are in the same hundredths.
fn params_of(v: &[f32; 8], temp: f32, tint: f32) -> PipelineParams {
    let mut p = PipelineParams::default();
    p.exposure_ev = v[0];
    p.contrast = v[1] / 100.0;
    p.highlights = v[2] / 100.0;
    p.shadows = v[3] / 100.0;
    p.whites = v[4] / 100.0;
    p.blacks = v[5] / 100.0;
    p.vibrance = v[6] / 100.0;
    p.saturation = v[7] / 100.0;
    p.temp = temp / 100.0;
    p.tint = tint / 100.0;
    p
}

fn mid_de(a: &[u8], b: &[u8], w: u32, h: u32) -> f32 {
    let (x0, x1, y0, y1) = ((w as f32 * 0.2) as u32, (w as f32 * 0.8) as u32, (h as f32 * 0.2) as u32, (h as f32 * 0.8) as u32);
    let (mut sum, mut n) = (0.0f64, 0u32);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = ((y * w + x) * 3) as usize;
            let p = srgb8_to_lab(a[i], a[i + 1], a[i + 2]);
            let q = srgb8_to_lab(b[i], b[i + 1], b[i + 2]);
            sum += (((p[0] - q[0]).powi(2) + (p[1] - q[1]).powi(2) + (p[2] - q[2]).powi(2)) as f64).sqrt();
            n += 1;
        }
    }
    (sum / n as f64) as f32
}

fn lin(v: u8) -> f32 {
    let c = v as f32 / 255.0;
    if c <= 0.040_45 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// The neutral render's luminance percentiles in stops from middle grey (1, 5, 25, 50, 75, 95, 99, 99.9 %), the share of pixels near white and near
/// black, the mean chroma, the spread of the stops, and the same percentile headroom of the render two stops darker: 16 + 4 numbers as in auto_fit.
fn stats(base: &[u8], dark: &[u8]) -> Vec<f32> {
    let mut stops = Vec::new();
    let (mut hi, mut lo, mut chroma, mut n) = (0u32, 0u32, 0.0f64, 0u32);
    for px in base.chunks_exact(3) {
        if px == [0, 0, 0] {
            continue;
        }
        let (r, g, b) = (lin(px[0]), lin(px[1]), lin(px[2]));
        let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        stops.push((y.max(1e-4) / 0.18).log2());
        hi += (y > 0.9) as u32;
        lo += (y < 0.003) as u32;
        let (mx, mn) = (r.max(g).max(b), r.min(g).min(b));
        chroma += f64::from((mx - mn) / (mx + mn).max(1e-4));
        n += 1;
    }
    stops.sort_by(f32::total_cmp);
    let at = |q: f32| stops[((stops.len() - 1) as f32 * q) as usize];
    let mean = stops.iter().sum::<f32>() / stops.len() as f32;
    let sd = (stops.iter().map(|s| (s - mean).powi(2)).sum::<f32>() / stops.len() as f32).sqrt();
    let mut v = vec![at(0.01), at(0.05), at(0.25), at(0.5), at(0.75), at(0.95), at(0.99), at(0.999), hi as f32 / n.max(1) as f32, lo as f32 / n.max(1) as f32, (chroma / f64::from(n.max(1))) as f32, sd];
    let mut d: Vec<f32> = dark.chunks_exact(3).filter(|px| *px != [0, 0, 0]).map(|px| (0.2126 * lin(px[0]) + 0.7152 * lin(px[1]) + 0.0722 * lin(px[2])).max(1e-4)).map(|y| (y / 0.18).log2() + 2.0).collect();
    d.sort_by(f32::total_cmp);
    let da = |q: f32| d[((d.len() - 1) as f32 * q) as usize];
    let over = d.iter().filter(|x| **x > 2.47).count() as f32 / d.len().max(1) as f32;
    v.extend([da(0.99), da(0.999), da(0.9999), over]);
    v
}

fn open(raw: &str) -> anyhow::Result<Viewport> {
    let decoded = Viewport::decode_raw(std::path::Path::new(raw), None, &CancelFlag::default(), true)?;
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    vp.load_decoded(&decoded)?;
    Ok(vp)
}

/// Lightroom's export at the render's size.
fn theirs(jpg: &str, w: u32, h: u32) -> anyhow::Result<Vec<u8>> {
    let img = image::open(jpg)?.to_rgb8();
    Ok(image::imageops::resize(&img, w, h, image::imageops::FilterType::Lanczos3).into_raw())
}

/// The Temp and Tint (Develop units) that land `tone` nearest the export: a grid, then finer steps around the best.
fn oracle_wb(draw: &mut dyn FnMut(&PipelineParams) -> anyhow::Result<Vec<u8>>, target: &[u8], w: u32, h: u32, lr: &[f32; 8]) -> anyhow::Result<(f32, f32, f32)> {
    let mut cost = |t: f32, n: f32| -> anyhow::Result<f32> { Ok(mid_de(&draw(&params_of(lr, t, n))?, target, w, h)) };
    let (mut best, mut bt, mut bn) = (f32::MAX, 0.0f32, 0.0f32);
    for ti in -4..=4 {
        for ni in -4..=4 {
            let (t, n) = (ti as f32 * 12.0, ni as f32 * 12.0);
            let c = cost(t, n)?;
            if c < best {
                (best, bt, bn) = (c, t, n);
            }
        }
    }
    for step in [6.0f32, 3.0, 1.5] {
        let (ct, cn) = (bt, bn);
        for ti in -2..=2 {
            for ni in -2..=2 {
                let (t, n) = ((ct + ti as f32 * step).clamp(-100.0, 100.0), (cn + ni as f32 * step).clamp(-100.0, 100.0));
                let c = cost(t, n)?;
                if c < best {
                    (best, bt, bn) = (c, t, n);
                }
            }
        }
    }
    Ok((bt, bn, best))
}

fn main() -> anyhow::Result<()> {
    let mut a = std::env::args().skip(1);
    let mode = a.next().expect("usage: auto_predict prep|eval <set.tsv> <out|cand.tsv>");
    let rows = parse(&std::fs::read_to_string(a.next().expect("set.tsv"))?);
    let second = a.next().expect("out.tsv or cand.tsv");
    match mode.as_str() {
        "prep" => prep(&rows, &second),
        "eval" => eval(&rows, &second),
        // evalmix <set> <cand> <slider indices, e.g. 0,2,4>: today's Auto with ONLY those sliders taken from the candidate, against today's, shot and Lightroom's (+ as-shot WB)
        "evalmix" => evalmix(&rows, &second, &a.next().expect("slider indices, e.g. 0,2,4")),
        other => anyhow::bail!("unknown mode {other}"),
    }
}

fn prep(rows: &[Row], out: &str) -> anyhow::Result<()> {
    let mut text = String::new();
    text.push_str("name\tlogmean\tiso\tshot_k\tde_neutral\tde_lr_asshot\toracle_temp\toracle_tint\tde_lr_oracle\tstats...\n");
    let mut sums = [0.0f64; 3];
    for (i, r) in rows.iter().enumerate() {
        let mut vp = open(&r.raw)?;
        vp.params = PipelineParams::default();
        let base = vp.export_fit_rgb8(EDGE)?;
        vp.params.exposure_ev = -2.0;
        let dark = vp.export_fit_rgb8(EDGE)?;
        let (w, h) = (base.w, base.h);
        let target = theirs(&r.jpg, w, h)?;
        let shot_k = vp.as_shot_kelvin().unwrap_or(f32::NAN);
        let mut draw = |p: &PipelineParams| -> anyhow::Result<Vec<u8>> {
            vp.params = *p;
            Ok(vp.export_fit_rgb8(EDGE)?.rgb)
        };
        let de_n = mid_de(&base.rgb, &target, w, h);
        let de_lr = mid_de(&draw(&params_of(&r.lr, 0.0, 0.0))?, &target, w, h);
        let (ot, on, de_o) = oracle_wb(&mut draw, &target, w, h, &r.lr)?;
        let iso = storylight_ingest::capture::read_exif(std::path::Path::new(&r.raw)).and_then(|e| e.iso).map_or(f32::NAN, |v| v as f32);
        let st = stats(&base.rgb, &dark.rgb);
        let logmean = auto::log_mean(&base.rgb).unwrap_or(0.0);
        text.push_str(&format!("{}\t{logmean:.4}\t{iso}\t{shot_k:.0}\t{de_n:.3}\t{de_lr:.3}\t{ot:.2}\t{on:.2}\t{de_o:.3}\t{}\n", stem(&r.raw), st.iter().map(|v| format!("{v:.4}")).collect::<Vec<_>>().join("\t")));
        sums[0] += f64::from(de_n);
        sums[1] += f64::from(de_lr);
        sums[2] += f64::from(de_o);
        if (i + 1) % 25 == 0 {
            println!("{} of {}", i + 1, rows.len());
        }
    }
    let n = rows.len() as f64;
    println!("mean dE: neutral {:.2}, Lightroom's numbers with as-shot white balance {:.2}, with the best white balance {:.2}", sums[0] / n, sums[1] / n, sums[2] / n);
    std::fs::write(out, text)?;
    Ok(())
}

fn evalmix(rows: &[Row], cand_path: &str, mask: &str) -> anyhow::Result<()> {
    let idx: Vec<usize> = mask.split(',').map(|s| s.trim().parse().expect("a slider index")).collect();
    let cands: std::collections::HashMap<String, [f32; 10]> = std::fs::read_to_string(cand_path)?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let mut v = [0.0f32; 10];
            for (i, slot) in v.iter_mut().enumerate() {
                *slot = f[1 + i].trim().parse().expect("a number");
            }
            (f[0].to_string(), v)
        })
        .collect();
    println!("{:<30} {:>8} {:>8} {:>8} {:>8}", "photo", "shot", "today", "mix", "LR+shot");
    let (mut tot, mut wins, mut n) = ([0.0f64; 4], 0u32, 0u32);
    for r in rows {
        let name = stem(&r.raw);
        let Some(c) = cands.get(&name) else { continue };
        let mut vp = open(&r.raw)?;
        vp.params = PipelineParams::default();
        let base = vp.export_fit_rgb8(EDGE)?;
        let (w, h) = (base.w, base.h);
        let target = theirs(&r.jpg, w, h)?;
        let log_mean = auto::log_mean(&base.rgb).unwrap_or(0.0);
        let shot_k = vp.as_shot_kelvin();
        let iso = storylight_ingest::capture::read_exif(std::path::Path::new(&r.raw)).and_then(|e| e.iso);
        let mut today = [0.0f32; 10];
        today[0] = (auto::EXPOSURE_A + auto::EXPOSURE_B * log_mean).clamp(auto::EXPOSURE_RANGE.0, auto::EXPOSURE_RANGE.1);
        for (k, (_, v)) in auto::RECIPE.iter().enumerate() {
            today[1 + k] = *v as f32;
        }
        if auto::wb_gated(iso, log_mean) {
            if let Some(k) = shot_k {
                today[8] = auto::wb_temp(k, 100.0) as f32;
            }
        }
        let mut mix = today;
        for &k in &idx {
            mix[k] = c[k];
        }
        let mut draw = |v: &[f32; 10]| -> anyhow::Result<f32> {
            let mut lr8 = [0.0f32; 8];
            lr8.copy_from_slice(&v[..8]);
            vp.params = params_of(&lr8, v[8], v[9]);
            Ok(mid_de(&vp.export_fit_rgb8(EDGE)?.rgb, &target, w, h))
        };
        let mut lr10 = [0.0f32; 10];
        lr10[..8].copy_from_slice(&r.lr);
        // Lightroom's numbers with the as-shot white balance, as in `eval`
        let d = [draw(&[0.0; 10])?, draw(&today)?, draw(&mix)?, draw(&lr10)?];
        println!("{:<30} {:>8.2} {:>8.2} {:>8.2} {:>8.2}", &name[..name.len().min(30)], d[0], d[1], d[2], d[3]);
        for (t, x) in tot.iter_mut().zip(d) {
            *t += f64::from(x);
        }
        wins += (d[2] < d[1]) as u32;
        n += 1;
    }
    let nf = f64::from(n);
    println!("{:<30} {:>8.2} {:>8.2} {:>8.2} {:>8.2}", "MEAN", tot[0] / nf, tot[1] / nf, tot[2] / nf, tot[3] / nf);
    println!("sliders {mask} from the candidate: beat today's Auto on {wins} of {n} photos ({:.0} %), mean change {:+.3}", 100.0 * f64::from(wins) / nf, (tot[2] - tot[1]) / nf);
    Ok(())
}

fn eval(rows: &[Row], cand_path: &str) -> anyhow::Result<()> {
    let cands: std::collections::HashMap<String, [f32; 10]> = std::fs::read_to_string(cand_path)?
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let mut v = [0.0f32; 10];
            for (i, slot) in v.iter_mut().enumerate() {
                *slot = f[1 + i].trim().parse().expect("a number");
            }
            (f[0].to_string(), v)
        })
        .collect();
    // today's Auto: the Exposure line over the neutral render, the medians of the others (the recipe's constants), WB per #739's gate
    println!("{:<30} {:>8} {:>8} {:>8} {:>8} {:>8}   (mean px dE76 against Lightroom's Auto, middle 60 %)", "photo", "shot", "today", "predict", "LR+shot", "LR+best");
    let names = ["exposure", "contrast", "highlights", "shadows", "whites", "blacks", "vibrance", "saturation", "temp", "tint"];
    let (mut tot, mut swap_sum, mut swap_win) = ([0.0f64; 5], [0.0f64; 10], [0u32; 10]);
    let (mut wins, mut n_used) = (0u32, 0u32);
    for r in rows {
        let name = stem(&r.raw);
        let Some(c) = cands.get(&name) else { continue };
        let mut vp = open(&r.raw)?;
        vp.params = PipelineParams::default();
        let base = vp.export_fit_rgb8(EDGE)?;
        let (w, h) = (base.w, base.h);
        let target = theirs(&r.jpg, w, h)?;
        let log_mean = auto::log_mean(&base.rgb).unwrap_or(0.0);
        let shot_k = vp.as_shot_kelvin();
        let iso = storylight_ingest::capture::read_exif(std::path::Path::new(&r.raw)).and_then(|e| e.iso);
        let mut today = [0.0f32; 10];
        today[0] = (auto::EXPOSURE_A + auto::EXPOSURE_B * log_mean).clamp(auto::EXPOSURE_RANGE.0, auto::EXPOSURE_RANGE.1);
        for (k, (_, v)) in auto::RECIPE.iter().enumerate() {
            today[1 + k] = *v as f32;
        }
        if auto::wb_gated(iso, log_mean) {
            if let Some(k) = shot_k {
                today[8] = auto::wb_temp(k, 100.0) as f32;
            }
        }
        let mut draw = |p: &PipelineParams| -> anyhow::Result<Vec<u8>> {
            vp.params = *p;
            Ok(vp.export_fit_rgb8(EDGE)?.rgb)
        };
        let params_v = |v: &[f32; 10]| {
            let mut lr8 = [0.0f32; 8];
            lr8.copy_from_slice(&v[..8]);
            params_of(&lr8, v[8], v[9])
        };
        let mut lr10 = [0.0f32; 10];
        lr10[..8].copy_from_slice(&r.lr);
        let d_shot = mid_de(&draw(&params_v(&[0.0; 10]))?, &target, w, h);
        let d_today = mid_de(&draw(&params_v(&today))?, &target, w, h);
        let d_pred = mid_de(&draw(&params_v(c))?, &target, w, h);
        let d_lr = mid_de(&draw(&params_v(&lr10))?, &target, w, h);
        let (_, _, d_best) = oracle_wb(&mut draw, &target, w, h, &r.lr)?;
        // swap ONLY slider k of today's Auto for the candidate's
        for k in 0..10 {
            let mut v = today;
            v[k] = c[k];
            let d = mid_de(&draw(&params_v(&v))?, &target, w, h);
            swap_sum[k] += f64::from(d - d_today);
            swap_win[k] += (d < d_today) as u32;
        }
        println!("{:<30} {:>8.2} {:>8.2} {:>8.2} {:>8.2} {:>8.2}", &name[..name.len().min(30)], d_shot, d_today, d_pred, d_lr, d_best);
        for (t, d) in tot.iter_mut().zip([d_shot, d_today, d_pred, d_lr, d_best]) {
            *t += f64::from(d);
        }
        wins += (d_pred < d_today) as u32;
        n_used += 1;
    }
    let n = f64::from(n_used);
    println!("{:<30} {:>8.2} {:>8.2} {:>8.2} {:>8.2} {:>8.2}", "MEAN", tot[0] / n, tot[1] / n, tot[2] / n, tot[3] / n, tot[4] / n);
    println!("the candidates beat today's Auto on {wins} of {n_used} photos");
    println!("swapping only one slider of today's Auto for the candidate's (change in mean dE; negative is better; photos it helped):");
    for k in 0..10 {
        println!("  {:<10} {:>+7.3}   helped {:>3} of {}", names[k], swap_sum[k] / n, swap_win[k], n_used);
    }
    Ok(())
}
