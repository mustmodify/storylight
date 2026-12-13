// #1069 step 1 (scratch, NOT for landing): measure white-balance estimators against Lightroom's Auto WB. One #[ignore] test, CPU only (no GPU, no
// window): per raw, the 2x2-binned camera RGB gives each estimator's neutral, converted to Kelvin and Duv the way `color::daylight_weight` does for the
// as-shot neutral. Reads only the raws named in STORYLIGHT_WB_LIST (a CSV: id,group,path); writes STORYLIGHT_WB_OUT. Never writes a raw.
use crate::{cancel::CancelFlag, color, rawread, Viewport};
use rawler::imgop::matrix::pseudo_inverse;
use rawler::imgop::xyz::Illuminant;
use std::fmt::Write as _;

/// Kim et al.'s Planckian locus chromaticity at `k` kelvin.
fn locus_xy(k: f32) -> (f32, f32) {
    let k = k.clamp(1667.0, 25000.0);
    let (t1, t2, t3) = (1.0 / k, 1.0 / (k * k), 1.0 / (k * k * k));
    let x = if k < 4000.0 { -0.2661239e9 * t3 - 0.2343589e6 * t2 + 0.8776956e3 * t1 + 0.179910 } else { -3.0258469e9 * t3 + 2.1070379e6 * t2 + 0.2226347e3 * t1 + 0.240390 };
    let y = if k < 2222.0 {
        -1.1063814 * x * x * x - 1.34811020 * x * x + 2.18555832 * x - 0.20219683
    } else if k < 4000.0 {
        -0.9549476 * x * x * x - 1.37418593 * x * x + 2.09137015 * x - 0.16748867
    } else {
        3.0817580 * x * x * x - 5.87338670 * x * x + 3.75112997 * x - 0.37001483
    };
    (x, y)
}

fn uv(x: f32, y: f32) -> (f32, f32) {
    let d = -2.0 * x + 12.0 * y + 3.0;
    (4.0 * x / d, 6.0 * y / d)
}

/// The Kelvin and Duv (above the locus positive) of a camera-space neutral, the matrix blended between the camera's A and D65 matrices by the
/// same fixed-point iteration as `color::scene_weight` (so an as-shot neutral gives `auto::shot_kelvin`'s answer).
fn kelvin_duv(raw: &rawler::RawImage, neutral: [f32; 3]) -> Option<(f32, f32)> {
    let d = color::matrix_for(raw, Illuminant::D65).or_else(|| color::matrix_for(raw, Illuminant::Daylight))?;
    let a = color::matrix_for(raw, Illuminant::A).or_else(|| color::matrix_for(raw, Illuminant::Tungsten));
    let mut t = 1.0f32;
    let mut cct = 6504.0;
    let mut xy = (0.3127, 0.3290);
    for _ in 0..8 {
        let m = match a {
            Some(a) => color::blend(a, d, t),
            None => d,
        };
        let c2x = pseudo_inverse(m);
        let xyz: Vec<f32> = (0..3).map(|i| (0..3).map(|j| c2x[i][j] * neutral[j]).sum()).collect();
        let s = xyz[0] + xyz[1] + xyz[2];
        if !s.is_finite() || s.abs() < 1e-6 {
            return None;
        }
        xy = (xyz[0] / s, xyz[1] / s);
        cct = color::cct_from_xy(xy.0, xy.1);
        let next = color::weight_for_cct(cct);
        let done = (next - t).abs() < 1e-3;
        t = next;
        if done {
            break;
        }
    }
    let (u, v) = uv(xy.0, xy.1);
    let (lx, ly) = locus_xy(cct);
    let (lu, lv) = uv(lx, ly);
    let duv = ((u - lu).powi(2) + (v - lv).powi(2)).sqrt() * if v >= lv { 1.0 } else { -1.0 };
    Some((cct, duv))
}

struct Px {
    r: f32,
    g: f32,
    b: f32,
}

fn mean_neutral(p: &[&Px], w: &[f32]) -> Option<[f32; 3]> {
    let (mut r, mut g, mut b, mut s) = (0.0f64, 0.0f64, 0.0f64, 0.0f64);
    for (px, w) in p.iter().zip(w) {
        r += (px.r * w) as f64;
        g += (px.g * w) as f64;
        b += (px.b * w) as f64;
        s += *w as f64;
    }
    (s > 0.0 && g > 0.0).then(|| [(r / g) as f32, 1.0, (b / g) as f32])
}

fn quantile(v: &mut Vec<f32>, q: f32) -> f32 {
    if v.is_empty() {
        return f32::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f32 * q) as usize]
}

#[test]
#[ignore = "a measurement for #1069: needs STORYLIGHT_WB_LIST and STORYLIGHT_WB_OUT, reads raws, writes only the output file"]
fn wb_estimators_against_lightroom() {
    let list = std::env::var("STORYLIGHT_WB_LIST").expect("STORYLIGHT_WB_LIST");
    let out = std::env::var("STORYLIGHT_WB_OUT").expect("STORYLIGHT_WB_OUT");
    let rows: Vec<(String, String, String)> = std::fs::read_to_string(&list)
        .unwrap()
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut p = l.splitn(3, ',');
            Some((p.next()?.to_string(), p.next()?.to_string(), p.next()?.to_string()))
        })
        .collect();
    let skip = std::env::var("STORYLIGHT_WB_SKIP").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(0);
    let only = std::env::var("STORYLIGHT_WB_LIMIT").ok().and_then(|v| v.parse::<usize>().ok()).unwrap_or(usize::MAX);
    let mut csv = String::from("id,group,model,iso_note,shot_r,shot_b,shot_k,shot_duv,clip_share,p50,p95,p99,logmean");
    for e in ["gw", "wp", "wgw", "it", "med"] {
        let _ = write!(csv, ",{e}_r,{e}_b,{e}_k,{e}_duv");
    }
    csv.push('\n');
    let t0 = std::time::Instant::now();
    for (n, (id, group, path)) in rows.iter().enumerate().skip(skip).take(only) {
        let res = std::panic::catch_unwind(|| measure(id, group, path));
        match res {
            Ok(Some(line)) => csv.push_str(&line),
            Ok(None) => eprintln!("{id}: skipped"),
            Err(_) => eprintln!("{id}: panicked"),
        }
        if n % 20 == 0 {
            eprintln!("{n}/{} {:.0}s", rows.len().min(only), t0.elapsed().as_secs_f32());
            std::fs::write(&out, &csv).unwrap();
        }
    }
    std::fs::write(&out, &csv).unwrap();
}

fn measure(id: &str, group: &str, path: &str) -> Option<String> {
    let (mut raw, _orientation, _ms) = Viewport::read_raw(std::path::Path::new(path), &CancelFlag::default(), true).ok()?;
    crate::check_supported_sensor(raw.cpp, &raw.camera.cfa).ok()?;
    crate::crop_to_visible_frame(&mut raw);
    let rawler::RawImageData::Integer(plane) = &raw.data else { return None };
    let (w, h) = (raw.width, raw.height);
    let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    let top = rawread::top_in_units(&raw.camera.make, &raw.camera.model, white, black).max(1.0);
    let range = (white - black).max(1.0);
    let ((rx, ry), (bx, by)) = crate::cfa_quad_offsets(&raw.camera.cfa);
    let (rx, ry, bx, by) = (rx as usize, ry as usize, bx as usize, by as usize);
    let shot = color::as_shot_neutral(&raw); // camera-space neutral as shot (r, g, b)
    let (wr, wb) = (1.0 / shot[0] * shot[1], 1.0 / shot[2] * shot[1]); // the as-shot gains with green 1
    let clip = 0.92 * (top * range) / range; // 92% of the real top, in 0..1 of (white-black)
    let _ = clip;
    let limit = 0.92 * top; // in units of range
    let mut px: Vec<Px> = Vec::with_capacity((w / 2) * (h / 2));
    let mut clipped = 0usize;
    let mut lum_all: Vec<f32> = Vec::new();
    let step = 2usize; // every block: 2 x 2 binning
    for y in (0..h - 1).step_by(step) {
        for x in (0..w - 1).step_by(step) {
            let at = |dx: usize, dy: usize| ((plane[(y + dy) * w + x + dx] as f32 - black).max(0.0)) / range;
            let r = at(rx, ry);
            let b = at(bx, by);
            // the two greens are the other two sites
            let mut g = 0.0;
            for dy in 0..2 {
                for dx in 0..2 {
                    if (dx, dy) != (rx, ry) && (dx, dy) != (bx, by) {
                        g += at(dx, dy) * 0.5;
                    }
                }
            }
            let gmax = (0..2).flat_map(|dy| (0..2).map(move |dx| (dx, dy))).map(|(dx, dy)| at(dx, dy)).fold(0.0f32, f32::max);
            let lum = r * wr * 0.25 + g * 0.6 + b * wb * 0.15; // as-shot-balanced brightness, a proxy
            if gmax >= limit || r >= limit || b >= limit {
                clipped += 1;
                continue;
            }
            lum_all.push(lum);
            px.push(Px { r, g, b });
        }
    }
    if px.len() < 1000 {
        return None;
    }
    let total = px.len() + clipped;
    let bal = |p: &Px| (p.r * wr, p.g, p.b * wb);
    let lumv = |p: &Px| {
        let (r, g, b) = bal(p);
        r * 0.25 + g * 0.6 + b * 0.15
    };
    let valid: Vec<&Px> = px.iter().filter(|p| p.g > 0.02 && p.r > 0.01 && p.b > 0.01).collect();
    if valid.len() < 500 {
        return None;
    }
    let ones = vec![1.0f32; valid.len()];
    // grey world
    let gw = mean_neutral(&valid, &ones);
    // white patch: the brightest 2% of what is not clipped
    let mut by_lum: Vec<(f32, &Px)> = valid.iter().map(|p| (lumv(p), *p)).collect();
    by_lum.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap());
    let top_n = (by_lum.len() / 50).max(50).min(by_lum.len());
    let wp_px: Vec<&Px> = by_lum[..top_n].iter().map(|(_, p)| *p).collect();
    let wp = mean_neutral(&wp_px, &vec![1.0; wp_px.len()]);
    // weighted grey world: mid-tones whose as-shot-balanced chroma is low, weighted by how grey they are
    let chroma = |p: &Px, n: [f32; 3]| {
        let (r, g, b) = (p.r / n[0], p.g / n[1], p.b / n[2]);
        let mx = r.max(g).max(b);
        let mn = r.min(g).min(b);
        if mx > 0.0 { (mx - mn) / mx } else { 1.0 }
    };
    let mid = |p: &Px| {
        let l = lumv(p);
        l > 0.04 && l < 0.7 * top
    };
    let (mut wsel, mut ww) = (Vec::new(), Vec::new());
    for p in valid.iter().filter(|p| mid(p)) {
        let c = chroma(p, shot);
        if c < 0.25 {
            wsel.push(*p);
            ww.push((1.0 - c / 0.25).powi(2));
        }
    }
    let wgw = mean_neutral(&wsel, &ww);
    // iterate: start from as shot, keep the pixels near the current neutral, re-estimate
    let mut it = shot;
    for _ in 0..4 {
        let sel: Vec<&Px> = valid.iter().filter(|p| mid(p)).filter(|p| chroma(p, it) < 0.12).copied().collect();
        if sel.len() < valid.len() / 100 {
            break;
        }
        if let Some(n) = mean_neutral(&sel, &vec![1.0; sel.len()]) {
            it = n;
        }
    }
    let it = Some([it[0] / it[1], 1.0, it[2] / it[1]]);
    // median of the ratios over mid-tones
    let (mut rr, mut bb): (Vec<f32>, Vec<f32>) = valid.iter().filter(|p| mid(p)).map(|p| (p.r / p.g, p.b / p.g)).unzip();
    let med = (rr.len() > 100).then(|| [quantile(&mut rr, 0.5), 1.0, quantile(&mut bb, 0.5)]);
    let mut lum_sorted = lum_all;
    let (p50, p95, p99) = (quantile(&mut lum_sorted.clone(), 0.5), quantile(&mut lum_sorted.clone(), 0.95), quantile(&mut lum_sorted, 0.99));
    let logmean = valid.iter().map(|p| (lumv(p).max(1e-4) / 0.18).log2()).sum::<f32>() / valid.len() as f32;
    let shot_n = [shot[0] / shot[1], 1.0, shot[2] / shot[1]];
    let (sk, sd) = kelvin_duv(&raw, shot_n)?;
    let mut line = format!(
        "{id},{group},{} {},,{:.4},{:.4},{sk:.0},{sd:.4},{:.4},{p50:.4},{p95:.4},{p99:.4},{logmean:.3}",
        raw.clean_make.replace(',', " "),
        raw.clean_model.replace(',', " "),
        shot_n[0],
        shot_n[2],
        clipped as f32 / total as f32
    );
    for est in [gw, wp, wgw, it, med] {
        match est.and_then(|n| kelvin_duv(&raw, n).map(|(k, d)| (n, k, d))) {
            Some((n, k, d)) => {
                let _ = write!(line, ",{:.4},{:.4},{k:.0},{d:.4}", n[0], n[2]);
            }
            None => line.push_str(",,,,"),
        }
    }
    line.push('\n');
    Some(line)
}
