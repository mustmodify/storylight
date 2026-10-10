//! #685 step 4: across JW's own edits, does matching the look land nearer his edit than copying the numbers?
//!
//!   cargo run -p storylight-pipeline --release --example look_scenes -- <set.tsv> [<out dir> <target>:<source> ...]
//!
//! With an out dir and pairs (file stems, e.g. _T1A2661:_T1A2662), 640 px pictures of each pair are written there for a
//! side-by-side page: the source's export, copy-the-numbers, match-the-look (relative), and his export of the target.
//!
//! `set.tsv`: one JW-edited photo per line, tab separated: raw path, his Lightroom export of it (JPEG), capture time,
//! then Exposure Contrast Highlights Shadows Whites Blacks Vibrance Saturation from the export's XMP, then
//! HasCrop (0/1) CropLeft CropTop CropRight CropBottom CropAngle. His white balance is not in the numbers (Lightroom's is
//! in Kelvin, absolute), which is the point: copying the numbers cannot carry it.
//!
//! For each photo (the TARGET) and its two nearest-in-time other photos (the SOURCES), the target raw is rendered at 256 px
//! four ways and held against JW's own export of the target, by the mean per-pixel dE76 (over the crop he made, when it is
//! axis-aligned) and by the look residual (`look::residual`, which needs no alignment, so it also covers his rotated crops):
//!   neutral       every slider 0
//!   copy          the SOURCE's eight slider values on the target, white balance as shot (what copying a preset does)
//!   match         `look::solve` from neutral against the look measured on the SOURCE's export
//!   self          `look::solve` against the look measured on the target's own export: the best match can do
//!   relative      `look::solve` against the target's own neutral look plus what the SOURCE's edit changed (its export's look
//!                 minus its own neutral look): the edit's change carried over, not its absolute picture
//! Photos whose median lightness differs by 8 L* or more from their source's are called "light changed".
//! Reads the raws and the exports only. No lens correction is applied here, while a Lightroom export has it on.
use storylight_pipeline::look::{measure, residual, solve, srgb8_to_lab, LookTargets};
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 256;
const CHANGED: f32 = 8.0;
/// The hybrid's gate: the gap between the two neutral renders' casts (a*, b*) under which the look is carried over.
const HYBRID_CAST: f32 = 1.0;

struct Row {
    raw: String,
    jpg: String,
    time: i64,
    nums: [f32; 8],
    crop: Option<[f32; 5]>, // left top right bottom angle
}

fn parse(tsv: &str) -> Vec<Row> {
    tsv.lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| {
            let f: Vec<&str> = l.split('\t').collect();
            let num = |i: usize| -> f32 { f[i].trim().parse().expect("a number") };
            let mut nums = [0.0f32; 8];
            for (i, n) in nums.iter_mut().enumerate() {
                *n = num(3 + i);
            }
            let crop = if num(11) > 0.5 { Some([num(12), num(13), num(14), num(15), num(16)]) } else { None };
            Row { raw: f[0].to_string(), jpg: f[1].to_string(), time: f[2].trim().parse().expect("a time"), nums, crop }
        })
        .collect()
}

fn params_of(v: &[f32; 8]) -> PipelineParams {
    let mut p = PipelineParams::default();
    p.exposure_ev = v[0];
    p.contrast = v[1] / 100.0;
    p.highlights = v[2] / 100.0;
    p.shadows = v[3] / 100.0;
    p.whites = v[4] / 100.0;
    p.blacks = v[5] / 100.0;
    p.vibrance = v[6] / 100.0;
    p.saturation = v[7] / 100.0;
    p
}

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

fn crop_rgb(rgb: &[u8], w: u32, h: u32, c: &[f32; 5]) -> (Vec<u8>, u32, u32) {
    let (x0, x1) = ((c[0] * w as f32).round() as u32, (c[2] * w as f32).round() as u32);
    let (y0, y1) = ((c[1] * h as f32).round() as u32, (c[3] * h as f32).round() as u32);
    let (cw, ch) = ((x1 - x0).max(1), (y1 - y0).max(1));
    let mut out = Vec::with_capacity((cw * ch * 3) as usize);
    for y in y0..y0 + ch {
        for x in x0..x0 + cw {
            let i = ((y.min(h - 1) * w + x.min(w - 1)) * 3) as usize;
            out.extend_from_slice(&rgb[i..i + 3]);
        }
    }
    (out, cw, ch)
}

/// His export at the size the measure and the comparison use: the long edge `EDGE`, own aspect.
fn export_small(path: &str) -> anyhow::Result<(Vec<u8>, u32, u32)> {
    let jpg = image::open(path)?.to_rgb8();
    let s = EDGE as f32 / jpg.width().max(jpg.height()) as f32;
    let (w, h) = (((jpg.width() as f32 * s).round() as u32).max(1), ((jpg.height() as f32 * s).round() as u32).max(1));
    Ok((image::imageops::resize(&jpg, w, h, image::imageops::FilterType::Lanczos3).into_raw(), w, h))
}

fn stem(r: &Row) -> String {
    std::path::Path::new(&r.raw).file_stem().unwrap().to_string_lossy().to_string()
}

fn save(rgb: Vec<u8>, w: u32, h: u32, path: &std::path::Path) -> anyhow::Result<()> {
    image::RgbImage::from_raw(w, h, rgb).ok_or_else(|| anyhow::anyhow!("bad picture size"))?.save(path)?;
    Ok(())
}

fn median(mut v: Vec<f32>) -> f32 {
    if v.is_empty() {
        return f32::NAN;
    }
    v.sort_by(f32::total_cmp);
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

/// The target's neutral look moved by what the source's edit changed: `neutral_t + (developed_s - neutral_s)`, kept in range.
fn relative(neutral_t: &LookTargets, neutral_s: &LookTargets, developed_s: &LookTargets) -> LookTargets {
    let mut t = *neutral_t;
    t.colour.cast_a += developed_s.colour.cast_a - neutral_s.colour.cast_a;
    t.colour.cast_b += developed_s.colour.cast_b - neutral_s.colour.cast_b;
    t.colour.chroma_mean = (t.colour.chroma_mean + developed_s.colour.chroma_mean - neutral_s.colour.chroma_mean).max(0.0);
    t.colour.chroma_p90 = (t.colour.chroma_p90 + developed_s.colour.chroma_p90 - neutral_s.colour.chroma_p90).max(0.0);
    for k in 0..9 {
        t.light.lstar_p[k] = (t.light.lstar_p[k] + developed_s.light.lstar_p[k] - neutral_s.light.lstar_p[k]).clamp(0.0, 100.0);
    }
    for k in 1..9 {
        t.light.lstar_p[k] = t.light.lstar_p[k].max(t.light.lstar_p[k - 1]);
    }
    t.light.clip_white = (t.light.clip_white + developed_s.light.clip_white - neutral_s.light.clip_white).clamp(0.0, 1.0);
    t.light.face_lstar = None;
    t
}

struct Line {
    changed: bool,
    /// What exists at apply time, from the two neutral renders: the median-lightness gap, and the gap in cast.
    gate_dl: f32,
    gate_dc: f32,
    de: Option<[f32; 5]>, // neutral copy match self colour
    res: [f32; 5],
}

fn main() -> anyhow::Result<()> {
    let mut argv = std::env::args().skip(1);
    let rows = parse(&std::fs::read_to_string(argv.next().expect("usage: look_scenes <set.tsv> [<out dir> <target>:<source> ...]"))?);
    let page_dir = argv.next().map(std::path::PathBuf::from);
    let page_pairs: Vec<(String, String)> = argv.filter_map(|a| a.split_once(':').map(|(t, s)| (t.to_string(), s.to_string()))).collect();
    if let Some(d) = &page_dir {
        std::fs::create_dir_all(d)?;
    }
    println!("{} photos", rows.len());
    // Pass 0: the look of each raw rendered neutral.
    let mut vp0 = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    let mut neutrals: Vec<LookTargets> = Vec::new();
    for r in &rows {
        let d = Viewport::decode_raw(std::path::Path::new(&r.raw), None, &CancelFlag::default(), true)?;
        vp0.load_decoded(&d)?;
        vp0.params = PipelineParams::default();
        let img = vp0.export_fit_rgb8(EDGE)?;
        neutrals.push(measure(&img.rgb, img.w, img.h, None));
    }
    drop(vp0);
    // Pass 1: the look of each of his exports.
    let mut looks: Vec<LookTargets> = Vec::new();
    for r in &rows {
        let (px, w, h) = export_small(&r.jpg)?;
        looks.push(measure(&px, w, h, None));
    }
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    let neutral = PipelineParams::default();
    let mut lines: Vec<Line> = Vec::new();
    println!("{:<14} {:<14} {:>6} {:>8}   {:>28}   {:>28}", "target", "source", "dL*med", "", "mean dE: neutral copy match self relative", "look residual: neutral copy match self relative");
    for (ti, t) in rows.iter().enumerate() {
        let decoded = Viewport::decode_raw(std::path::Path::new(&t.raw), None, &CancelFlag::default(), true)?;
        vp.load_decoded(&decoded)?;
        vp.params = neutral;
        let base = vp.export_fit_rgb8(EDGE)?;
        let (w, h) = (base.w, base.h);
        // His export of this photo, at the size of the region it shows.
        let aligned = t.crop.map_or(true, |c| c[4].abs() < 0.01);
        let region = |rgb: &[u8]| -> (Vec<u8>, u32, u32) { match (&t.crop, aligned) { (Some(c), true) => crop_rgb(rgb, w, h, c), _ => (rgb.to_vec(), w, h) } };
        let (_, rw, rh) = region(&base.rgb);
        let jpg = image::open(&t.jpg)?.to_rgb8();
        let theirs = image::imageops::resize(&jpg, rw, rh, image::imageops::FilterType::Lanczos3).into_raw();
        let edge = std::cell::Cell::new(EDGE);
        let mut render = |p: &PipelineParams| -> anyhow::Result<(Vec<u8>, u32, u32)> {
            vp.params = *p;
            let img = vp.export_fit_rgb8(edge.get())?;
            Ok((img.rgb, img.w, img.h))
        };
        let mut sources: Vec<usize> = (0..rows.len()).filter(|&i| i != ti).collect();
        sources.sort_by_key(|&i| (rows[i].time - t.time).abs());
        sources.truncate(2);
        let own = looks[ti];
        let selfsolve = solve(&mut render, &neutral, &own, None)?.params;
        for &si in &sources {
            let s = &rows[si];
            let matched = solve(&mut render, &neutral, &looks[si], None)?.params;
            let copied = params_of(&s.nums);
            let rel = relative(&neutrals[ti], &neutrals[si], &looks[si]);
            let relative_solve = solve(&mut render, &neutral, &rel, None)?.params;
            if let Some(dir) = &page_dir {
                if page_pairs.iter().any(|(a, b)| *a == stem(t) && *b == stem(s)) {
                    let tag = format!("{}_from_{}", stem(t), stem(s));
                    let aligned_crop = t.crop.filter(|c| c[4].abs() < 0.01);
                    // The hybrid (Tech Lead's ruling): the relative match when the two neutral renders have nearly the same cast
                    // (gap under HYBRID_CAST), else the copied numbers. Fixed on the Camille set, run unchanged on the Pisgah set.
                    let gap = ((neutrals[ti].colour.cast_a - neutrals[si].colour.cast_a).powi(2) + (neutrals[ti].colour.cast_b - neutrals[si].colour.cast_b).powi(2)).sqrt();
                    let way = if gap < HYBRID_CAST { "relative" } else { "copy" };
                    std::fs::write(dir.join(format!("{tag}.how")), format!("{way} (cast gap {gap:.1})"))?;
                    for (label, p) in [("copy", copied), ("match", if gap < HYBRID_CAST { relative_solve } else { copied })] {
                        edge.set(640);
                        let (big, bw, bh) = render(&p)?;
                        edge.set(EDGE);
                        let (rgb, w0, h0) = match &aligned_crop { Some(c) => crop_rgb(&big, bw, bh, c), None => (big, bw, bh) };
                        save(rgb, w0, h0, &dir.join(format!("{tag}_{label}.jpg")))?;
                    }
                    let long = |path: &str, name: &str| -> anyhow::Result<()> {
                        let img = image::open(path)?.to_rgb8();
                        let k = 640.0 / img.width().max(img.height()) as f32;
                        let (w0, h0) = (((img.width() as f32 * k).round() as u32).max(1), ((img.height() as f32 * k).round() as u32).max(1));
                        save(image::imageops::resize(&img, w0, h0, image::imageops::FilterType::Lanczos3).into_raw(), w0, h0, &dir.join(name))
                    };
                    long(&s.jpg, &format!("{tag}_source.jpg"))?;
                    long(&t.jpg, &format!("{tag}_his.jpg"))?;
                }
            }
            let variants = [neutral, copied, matched, selfsolve, relative_solve];
            let mut de = [0.0f32; 5];
            let mut res = [0.0f32; 5];
            for (k, p) in variants.iter().enumerate() {
                let (rgb, rw0, rh0) = render(p)?;
                let (reg, _, _) = if aligned { match &t.crop { Some(c) => crop_rgb(&rgb, rw0, rh0, c), None => (rgb.clone(), rw0, rh0) } } else { (rgb.clone(), rw0, rh0) };
                if aligned {
                    de[k] = mean_de(&reg, &theirs);
                }
                res[k] = residual(&measure(&rgb, rw0, rh0, None), &own);
            }
            let dl = (looks[si].light.lstar_p[4] - own.light.lstar_p[4]).abs();
            let name = stem;
            println!(
                "{:<14} {:<14} {:>6.1} {:>8}   {:>28}   {:>28}",
                name(t),
                name(s),
                dl,
                if dl >= CHANGED { "changed" } else { "" },
                if aligned { format!("{:.1} {:.1} {:.1} {:.1} {:.1}", de[0], de[1], de[2], de[3], de[4]) } else { "(rotated crop)".to_string() },
                format!("{:.2} {:.2} {:.2} {:.2} {:.2}", res[0], res[1], res[2], res[3], res[4])
            );
            let (nt, ns) = (&neutrals[ti], &neutrals[si]);
            let gate_dl = (nt.light.lstar_p[4] - ns.light.lstar_p[4]).abs();
            let gate_dc = ((nt.colour.cast_a - ns.colour.cast_a).powi(2) + (nt.colour.cast_b - ns.colour.cast_b).powi(2)).sqrt();
            lines.push(Line { changed: dl >= CHANGED, gate_dl, gate_dc, de: aligned.then_some(de), res });
        }
    }
    let summary = |name: &str, sel: &dyn Fn(&Line) -> bool| {
        let pick: Vec<&Line> = lines.iter().filter(|l| sel(l)).collect();
        let col = |f: &dyn Fn(&Line) -> Option<f32>| median(pick.iter().filter_map(|l| f(l)).collect());
        let d: Vec<f32> = (0..5).map(|k| col(&|l| l.de.map(|d| d[k]))).collect();
        let r: Vec<f32> = (0..5).map(|k| col(&|l| Some(l.res[k]))).collect();
        let wins = pick.iter().filter(|l| l.res[2] < l.res[1]).count();
        let cwins = pick.iter().filter(|l| l.res[4] < l.res[1]).count();
        let aligned = pick.iter().filter(|l| l.de.is_some()).count();
        println!("{name:<16} n={:<3} ({aligned} aligned for dE)  median dE   neutral {:.1} copy {:.1} match {:.1} self {:.1} relative {:.1}   residual neutral {:.2} copy {:.2} match {:.2} self {:.2} relative {:.2}   match beats copy in {}/{}, relative beats copy in {}/{}", pick.len(), d[0], d[1], d[2], d[3], d[4], r[0], r[1], r[2], r[3], r[4], wins, pick.len(), cwins, pick.len());
    };
    println!();
    summary("all pairs", &|_| true);
    summary("light changed", &|l| l.changed);
    summary("light same", &|l| !l.changed);
    // The hybrid: solve to the relative targets when the two NEUTRAL renders say the light is the source's, else copy the
    // numbers. One threshold per gate; medians against copy-the-numbers.
    let hybrid = |name: &str, gate: &dyn Fn(&Line) -> f32, thresholds: &[f32]| {
        println!("hybrid, gate on {name}: median over pairs (dE where aligned / look residual)    copy {:.1} / {:.2}", median(lines.iter().filter_map(|l| l.de.map(|d| d[1])).collect()), median(lines.iter().map(|l| l.res[1]).collect()));
        for &t in thresholds {
            let pick = |l: &Line| if gate(l) < t { 4 } else { 1 };
            let all_de = median(lines.iter().filter_map(|l| l.de.map(|d| d[pick(l)])).collect());
            let all_res = median(lines.iter().map(|l| l.res[pick(l)]).collect());
            let same_de = median(lines.iter().filter(|l| !l.changed).filter_map(|l| l.de.map(|d| d[pick(l)])).collect());
            let chg_de = median(lines.iter().filter(|l| l.changed).filter_map(|l| l.de.map(|d| d[pick(l)])).collect());
            let relative = lines.iter().filter(|l| gate(l) < t).count();
            let n = |sel: &dyn Fn(&Line) -> bool| lines.iter().filter(|l| sel(l) && l.de.is_some()).count();
            println!(
                "  threshold {t:>5.1}: all {all_de:.1} (n={}) / {all_res:.2} (n={})   light same {same_de:.1} (n={})   light changed {chg_de:.1} (n={})   relative chosen {relative}/{}",
                n(&|_| true), lines.len(), n(&|l| !l.changed), n(&|l| l.changed), lines.len()
            );
        }
    };
    hybrid("median L* gap", &|l| l.gate_dl, &[2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 16.0, 24.0, 100.0]);
    hybrid("cast gap", &|l| l.gate_dc, &[0.5, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 100.0]);
    Ok(())
}
