//! Our HDR merge against Lightroom's, measured (TODO #577, JW 2026-09-12: "I'm not
//! convinced what LR does is the best we can do. But it's at least quite good").
//! A measurement tool, no product code. Every input is opened for reading only.
//!
//! Ours is the float CFA DNG `hdr_spike` writes; Lightroom's is its Photo Merge > HDR
//! DNG (DNG 1.7: LinearRaw, 16-bit half float, JPEG XL tiles). Decoding that follows
//! the recipe on the `wt/jxlspike` branch (7186096): jxl-oxide with wide buffers,
//! linear sRGB requested, then the sRGB-to-Rec.2020 matrix undone, which leaves
//! scene-linear camera RGB.
//!
//! Both are brought to half resolution (a 2x2 quad per pixel, camera RGB, no white
//! balance) and compared on the same footing:
//!
//! 1. registration: the integer shift of Lightroom's picture against ours (and that
//!    the frame sizes and crops agree);
//! 2. the transfer: Lightroom's value against ours, per channel, binned by ours, so
//!    a gain, a curve or a clip shows (which is also how Lightroom's units are
//!    found: ours has the Base's white at 1);
//! 3. what each holds above the Base's white, where the Base clipped (the sun);
//! 4. noise on the flattest dark blocks, after the gain;
//! 5. the gain each implies for each input frame (against the Base), measured on
//!    both the same way;
//! 6. where they disagree (a map of log2 of the ratio), and side-by-side renders
//!    through one fixed path (white balance, camera matrix, exposure, one shoulder).
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example hdr_vs_lr -- \
//!     --ours <ours.dng> --lr <lightroom.dng> --out <dir> <base.CR3> <wing.CR3> <wing.CR3>
//! ```

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use jxl_oxide::{JxlImage, JxlThreadPool};
use rayon::prelude::*;
use storylight_pipeline::{color, crop_to_visible_frame, demosaic_half_with};

/// A plane of half-resolution camera RGB, white balance not applied.
struct Plane {
    w: usize,
    h: usize,
    rgb: Vec<f32>,
}

impl Plane {
    fn px(&self, x: usize, y: usize) -> [f32; 3] {
        let i = (y * self.w + x) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }
}

// ------------------------------------------------------------------ the inputs

/// A raw (or our float DNG) as half-resolution camera RGB in units of its own range:
/// black taken off, divided by (white - black), no white balance and no
/// highlight reconstruction beyond what `demosaic_half_with` does at the clip.
fn half_cam_rgb(path: &Path) -> Result<(Plane, rawler::RawImage)> {
    let mut raw = rawler::decode_file(path).map_err(|e| anyhow!("{}: {e}", path.display()))?;
    crop_to_visible_frame(&mut raw);
    let saved = raw.wb_coeffs;
    raw.wb_coeffs = [1.0, 1.0, 1.0, 1.0];
    let identity = color::ColorProfile {
        name: "camera RGB".into(),
        cam_to_srgb: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        look: None,
    };
    let (rgb, w, h) = demosaic_half_with(&raw, &identity)?;
    raw.wb_coeffs = saved;
    Ok((Plane { w: w as usize, h: h as usize, rgb }, raw))
}

/// The file's `BaselineExposure` (DNG tag 50730, stops; 0 without the tag): what a reader
/// adds to the samples to show the picture at its intended brightness.
fn baseline_exposure(path: &Path) -> Result<f64> {
    let mut f = File::open(path)?; // read-only
    let mut h = [0u8; 8];
    f.read_exact(&mut h)?;
    if &h[0..2] != b"II" || rd16(&h[2..]) != 42 {
        bail!("not a little-endian TIFF");
    }
    let ifd0 = read_ifd(&mut f, rd32(&h[4..]) as u64)?;
    Ok(match ifd0.iter().position(|e| e.tag == 50730) {
        Some(i) => rationals(&mut f, &ifd0[i])?.first().copied().unwrap_or(0.0),
        None => 0.0,
    })
}

// ------------------------------------------------------- Lightroom's JPEG XL DNG

fn rd16(b: &[u8]) -> u16 {
    u16::from_le_bytes([b[0], b[1]])
}
fn rd32(b: &[u8]) -> u32 {
    u32::from_le_bytes([b[0], b[1], b[2], b[3]])
}

struct Entry {
    tag: u16,
    typ: u16,
    count: u32,
    field: [u8; 4],
}

fn read_ifd(f: &mut File, off: u64) -> Result<Vec<Entry>> {
    f.seek(SeekFrom::Start(off))?;
    let mut n = [0u8; 2];
    f.read_exact(&mut n)?;
    let n = rd16(&n) as usize;
    let mut raw = vec![0u8; n * 12];
    f.read_exact(&mut raw)?;
    Ok(raw
        .chunks_exact(12)
        .map(|b| Entry { tag: rd16(b), typ: rd16(&b[2..]), count: rd32(&b[4..]), field: [b[8], b[9], b[10], b[11]] })
        .collect())
}

/// The integer values of a SHORT or LONG entry.
fn uints(f: &mut File, e: &Entry) -> Result<Vec<u64>> {
    let size = match e.typ {
        3 => 2,
        4 => 4,
        t => bail!("tag {} has type {t}, not an integer", e.tag),
    };
    let total = size * e.count as usize;
    let bytes = if total <= 4 {
        e.field[..total].to_vec()
    } else {
        f.seek(SeekFrom::Start(rd32(&e.field) as u64))?;
        let mut v = vec![0u8; total];
        f.read_exact(&mut v)?;
        v
    };
    Ok(bytes.chunks_exact(size).map(|c| if size == 2 { rd16(c) as u64 } else { rd32(c) as u64 }).collect())
}

fn rationals(f: &mut File, e: &Entry) -> Result<Vec<f64>> {
    f.seek(SeekFrom::Start(rd32(&e.field) as u64))?;
    let mut v = vec![0u8; 8 * e.count as usize];
    f.read_exact(&mut v)?;
    let signed = e.typ == 10;
    Ok(v.chunks_exact(8)
        .map(|c| {
            let (n, d) = (rd32(c), rd32(&c[4..]).max(1));
            if signed { n as i32 as f64 / d as i32 as f64 } else { n as f64 / d as f64 }
        })
        .collect())
}

/// What a Lightroom HDR DNG says about itself, and its pixels.
struct LrDng {
    plane: Plane,
    facts: Vec<String>,
    white_level: f32,
}

/// Decode Lightroom's LinearRaw JPEG XL DNG to half-resolution camera RGB.
fn read_lr(path: &Path) -> Result<LrDng> {
    let mut f = File::open(path)?; // read-only
    let mut h = [0u8; 8];
    f.read_exact(&mut h)?;
    if &h[0..2] != b"II" || rd16(&h[2..]) != 42 {
        bail!("not a little-endian TIFF");
    }
    let ifd0 = read_ifd(&mut f, rd32(&h[4..]) as u64)?;
    let mut facts = vec![];
    let get = |es: &[Entry], t: u16| es.iter().position(|e| e.tag == t);
    for (tag, name) in [(50730u16, "BaselineExposure"), (50728, "AsShotNeutral"), (50711, "ColorMatrix(?)")] {
        if let Some(i) = get(&ifd0, tag) {
            if let Ok(v) = rationals(&mut f, &ifd0[i]) {
                facts.push(format!("{name}: {v:?}"));
            }
        }
    }
    if let Some(i) = get(&ifd0, 305) {
        f.seek(SeekFrom::Start(rd32(&ifd0[i].field) as u64))?;
        let mut v = vec![0u8; ifd0[i].count as usize];
        f.read_exact(&mut v)?;
        facts.push(format!("Software: {}", String::from_utf8_lossy(&v).trim_end_matches('\0')));
    }
    let subs = match get(&ifd0, 330) {
        Some(i) => uints(&mut f, &ifd0[i])?,
        None => bail!("no SubIFDs"),
    };
    // The full-size LinearRaw JPEG XL IFD.
    let mut main = None;
    for s in subs {
        let es = read_ifd(&mut f, s)?;
        let val = |f: &mut File, t: u16| get(&es, t).and_then(|i| uints(f, &es[i]).ok()).and_then(|v| v.first().copied());
        let (w, h2, comp, photo) = (val(&mut f, 256), val(&mut f, 257), val(&mut f, 259), val(&mut f, 262));
        if comp == Some(52546) && photo == Some(34892) && w.unwrap_or(0) >= 4096 {
            main = Some((es, w.unwrap() as usize, h2.unwrap() as usize));
            break;
        }
    }
    let (es, w, h2) = main.ok_or_else(|| anyhow!("no LinearRaw JPEG XL IFD"))?;
    let one = |f: &mut File, t: u16| -> Result<Vec<u64>> { uints(f, &es[get(&es, t).ok_or_else(|| anyhow!("tag {t} missing"))?]) };
    let (tw, tl) = (one(&mut f, 322)?[0] as usize, one(&mut f, 323)?[0] as usize);
    let (offs, cnts) = (one(&mut f, 324)?, one(&mut f, 325)?);
    let white_level = one(&mut f, 50717)?[0] as f32;
    let (across, down) = (w.div_ceil(tw), h2.div_ceil(tl));
    facts.push(format!(
        "main IFD {w}x{h2}, 3 x 16-bit float (SampleFormat {:?}), JPEG XL tiles {tw}x{tl} ({across}x{down} = {}), WhiteLevel {white_level}, BlackLevel 0",
        one(&mut f, 339)?,
        offs.len()
    ));
    if let Some(i) = get(&es, 50719) {
        facts.push(format!("DefaultCropOrigin {:?}", rationals(&mut f, &es[i])?));
    }
    if let Some(i) = get(&es, 50720) {
        facts.push(format!("DefaultCropSize {:?}", rationals(&mut f, &es[i])?));
    }

    // sRGB-to-Rec.2020 (undone below): scene-linear camera RGB comes back.
    const M: [[f32; 3]; 3] =
        [[0.6274040, 0.3292830, 0.0433131], [0.0690973, 0.9195404, 0.0113623], [0.0163914, 0.0880133, 0.8955953]];
    let (hw, hh) = (w / 2, h2 / 2);
    let tiles: Vec<(usize, Vec<f32>)> = (0..offs.len())
        .into_par_iter()
        .map(|idx| -> Result<(usize, Vec<f32>)> {
            let mut f = File::open(path)?;
            f.seek(SeekFrom::Start(offs[idx]))?;
            let mut bytes = vec![0u8; cnts[idx] as usize];
            f.read_exact(&mut bytes)?;
            let mut img = JxlImage::builder()
                .pool(JxlThreadPool::none())
                .force_wide_buffers(true)
                .read(&bytes[..])
                .map_err(|e| anyhow!("tile {idx}: {e}"))?;
            img.request_color_encoding(jxl_oxide::EnumColourEncoding::srgb_linear(jxl_oxide::RenderingIntent::Relative));
            let render = img.render_frame(0).map_err(|e| anyhow!("tile {idx}: {e}"))?;
            let fb = render.image_all_channels();
            let (dw, dh, ch) = (fb.width(), fb.height(), fb.channels());
            if ch < 3 {
                bail!("tile {idx}: {ch} channels");
            }
            let (col, row) = (idx % across, idx / across);
            let (x0, y0) = (col * tw, row * tl);
            // Half resolution by 2x2 mean, cropped to the visible part of the tile.
            let (vw, vh) = (dw.min(w - x0) / 2, dh.min(h2 - y0) / 2);
            let mut out = Vec::with_capacity(vw * vh * 3);
            let buf = fb.buf();
            for y in 0..vh {
                for x in 0..vw {
                    let mut s = [0f32; 3];
                    for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let p = &buf[((2 * y + dy) * dw + 2 * x + dx) * ch..];
                        for r in 0..3 {
                            s[r] += M[r][0] * p[0] + M[r][1] * p[1] + M[r][2] * p[2];
                        }
                    }
                    out.extend(s.iter().map(|v| v * 0.25));
                }
            }
            Ok((idx, out))
        })
        .collect::<Result<_>>()?;
    let mut rgb = vec![0f32; hw * hh * 3];
    for (idx, t) in tiles {
        let (col, row) = (idx % across, idx / across);
        let (x0, y0) = (col * tw / 2, row * tl / 2);
        let vw = (tw / 2).min(hw - x0);
        let vh = t.len() / 3 / vw;
        for y in 0..vh {
            let dst = ((y0 + y) * hw + x0) * 3;
            rgb[dst..dst + vw * 3].copy_from_slice(&t[y * vw * 3..(y + 1) * vw * 3]);
        }
    }
    Ok(LrDng { plane: Plane { w: hw, h: hh, rgb }, facts, white_level })
}

// ---------------------------------------------------------------- the numbers

fn stops(v: f64) -> f64 {
    v.max(1e-9).log2()
}

fn quantile(v: &mut Vec<f32>, q: f64) -> f32 {
    if v.is_empty() {
        return f32::NAN;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[((v.len() - 1) as f64 * q).round() as usize]
}

fn luma(p: [f32; 3]) -> f32 {
    p[1]
}

/// The integer half-resolution shift of `b` against `a` (so `b` at (x+dx, y+dy)
/// matches `a` at (x, y)) with the least median log-ratio, over mid-range pixels
/// sampled every 8th.
fn registration(a: &Plane, b: &Plane) -> ((i32, i32), Vec<((i32, i32), f64)>) {
    let mut scores = vec![];
    for dy in -6..=6 {
        for dx in -6..=6 {
            let mut diffs: Vec<f32> = vec![];
            for y in (16..a.h - 16).step_by(8) {
                for x in (16..a.w - 16).step_by(8) {
                    let va = luma(a.px(x, y));
                    if !(0.03..0.5).contains(&va) {
                        continue;
                    }
                    let vb = luma(b.px((x as i32 + dx) as usize, (y as i32 + dy) as usize));
                    if vb > 0.0 {
                        diffs.push((vb / va).log2());
                    }
                }
            }
            // Spread, not offset: the gain is not yet known.
            let med = quantile(&mut diffs.clone(), 0.5);
            let mut dev: Vec<f32> = diffs.iter().map(|d| (d - med).abs()).collect();
            scores.push(((dx, dy), quantile(&mut dev, 0.5) as f64));
        }
    }
    let best = scores.iter().cloned().min_by(|x, y| x.1.partial_cmp(&y.1).unwrap()).unwrap();
    (best.0, scores)
}

fn main() -> Result<()> {
    let mut ours = None;
    let mut lr = None;
    let mut out = None;
    let mut frames: Vec<PathBuf> = vec![];
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--ours" => ours = Some(PathBuf::from(args.next().context("--ours needs a file")?)),
            "--lr" => lr = Some(PathBuf::from(args.next().context("--lr needs a file")?)),
            "--out" => out = Some(PathBuf::from(args.next().context("--out needs a folder")?)),
            _ => frames.push(a.into()),
        }
    }
    let (ours, lr, out) = (
        ours.context("--ours <dng>")?,
        lr.context("--lr <dng>")?,
        out.context("--out <folder>")?,
    );
    if frames.len() != 3 {
        bail!("give the three raws: base, then the two wings");
    }
    std::fs::create_dir_all(&out)?;
    let report = |s: String| {
        println!("{s}");
    };
    // Which engine source this was built against, so a stale build shows (#588).
    report(format!("engine id (src/hdr.rs at build time): {:016x}", storylight_pipeline::hdr::ENGINE_ID));

    // ---- inputs
    let t0 = std::time::Instant::now();
    let (mut o, ours_raw) = half_cam_rgb(&ours)?;
    // A reader applies BaselineExposure (E5, #588: the file is scaled to the merge's ceiling);
    // this puts ours back in the Base's units, where its white is 1, as every figure below assumes.
    let ours_exposure = baseline_exposure(&ours)?;
    if ours_exposure != 0.0 {
        let k = 2f64.powf(ours_exposure) as f32;
        o.rgb.iter_mut().for_each(|v| *v *= k);
    }
    report(format!(
        "ours: {} BaselineExposure {ours_exposure:+.3}  {}x{} half-res from a {}x{} float CFA, white {:?}, black {:?}",
        ours.file_name().unwrap().to_string_lossy(),
        o.w,
        o.h,
        ours_raw.width,
        ours_raw.height,
        ours_raw.whitelevel.0.first(),
        ours_raw.blacklevel.levels.first().map(|b| b.as_f32())
    ));
    let lrd = read_lr(&lr)?;
    report(format!("lightroom: {}  {}x{} half-res decoded in {:.1} s", lr.file_name().unwrap().to_string_lossy(), lrd.plane.w, lrd.plane.h, t0.elapsed().as_secs_f64()));
    for f in &lrd.facts {
        report(format!("  {f}"));
    }
    if (lrd.plane.w, lrd.plane.h) != (o.w, o.h) {
        bail!("different sizes: ours {}x{}, Lightroom's {}x{}: register them first", o.w, o.h, lrd.plane.w, lrd.plane.h);
    }
    let mut inputs = vec![];
    for p in &frames {
        let (pl, raw) = half_cam_rgb(p)?;
        inputs.push((p.file_name().unwrap().to_string_lossy().into_owned(), pl, raw));
    }

    // ---- 1. registration
    let (shift, scores) = registration(&o, &lrd.plane);
    let at0 = scores.iter().find(|(s, _)| *s == (0, 0)).unwrap().1;
    report(format!(
        "\n1. registration (half-res px; median absolute spread of log2 ratio, lower is better): best shift {:?} spread {:.4}; at (0,0) {:.4}; {}",
        shift,
        scores.iter().find(|(s, _)| *s == shift).unwrap().1,
        at0,
        if shift == (0, 0) { "no shift needed" } else { "Lightroom's picture is shifted: the shift is applied below" }
    ));
    let l = if shift == (0, 0) {
        Plane { w: lrd.plane.w, h: lrd.plane.h, rgb: lrd.plane.rgb.clone() }
    } else {
        let mut rgb = vec![0f32; o.rgb.len()];
        for y in 0..o.h {
            for x in 0..o.w {
                let (sx, sy) = (x as i32 + shift.0, y as i32 + shift.1);
                if sx >= 0 && sy >= 0 && (sx as usize) < o.w && (sy as usize) < o.h {
                    let p = lrd.plane.px(sx as usize, sy as usize);
                    rgb[(y * o.w + x) * 3..][..3].copy_from_slice(&p);
                }
            }
        }
        Plane { w: o.w, h: o.h, rgb }
    };

    // ---- 2. the transfer: Lightroom against ours, per channel, binned by ours
    report("\n2. transfer: median of (Lightroom / ours) per channel, binned by ours (stops below/above the Base's white = 1.0), and how many pixels".into());
    let mut gain = [1f64; 3];
    {
        let mut mid: [Vec<f32>; 3] = [vec![], vec![], vec![]];
        for i in (0..o.w * o.h).step_by(3) {
            let (po, pl) = ([o.rgb[i * 3], o.rgb[i * 3 + 1], o.rgb[i * 3 + 2]], [l.rgb[i * 3], l.rgb[i * 3 + 1], l.rgb[i * 3 + 2]]);
            for c in 0..3 {
                if (0.05..0.4).contains(&po[c]) && pl[c] > 0.0 {
                    mid[c].push(pl[c] / po[c]);
                }
            }
        }
        for c in 0..3 {
            gain[c] = quantile(&mut mid[c], 0.5) as f64;
        }
    }
    report(format!(
        "   gain (median over ours in 0.05..0.4): R {:.1}  G {:.1}  B {:.1}   (Lightroom's WhiteLevel {}); R/G {:.3}  B/G {:.3} (1.0 each if no white balance was applied)",
        gain[0], gain[1], gain[2], lrd.white_level, gain[0] / gain[1], gain[2] / gain[1]
    ));
    report(format!("   so Lightroom's 1.0 of white is {:.2} stops above the Base's white (G)", stops(lrd.white_level as f64 / gain[1])));
    let mut table = String::new();
    table.push_str("   ours (stops re white)   n pixels   R: LR/ours/gain   G   B\n");
    let edges: Vec<f64> = (-9..=3).map(|s| s as f64).collect();
    for win in edges.windows(2) {
        let (lo, hi) = (2f64.powf(win[0]) as f32, 2f64.powf(win[1]) as f32);
        let mut per: [Vec<f32>; 3] = [vec![], vec![], vec![]];
        let mut n = 0usize;
        for i in (0..o.w * o.h).step_by(5) {
            let g = o.rgb[i * 3 + 1];
            if g >= lo && g < hi {
                n += 1;
                for c in 0..3 {
                    let (vo, vl) = (o.rgb[i * 3 + c], l.rgb[i * 3 + c]);
                    if vo > 0.0 && vl > 0.0 {
                        per[c].push(vl / vo);
                    }
                }
            }
        }
        if n < 200 {
            continue;
        }
        let cells: Vec<String> = (0..3).map(|c| format!("{:>6.3}", quantile(&mut per[c], 0.5) as f64 / gain[c])).collect();
        table.push_str(&format!("   {:>+4.0} .. {:>+4.0}            {:>9}   {}\n", win[0], win[1], n * 5, cells.join("  ")));
    }
    report(table);

    // The Base, for the clipped region, and the wings.
    let base = &inputs[0].1;
    let clipped: Vec<usize> = (0..o.w * o.h).filter(|&i| base.rgb[i * 3..i * 3 + 3].iter().any(|v| *v >= 0.98)).collect();
    report(format!("3. the Base's clipped pixels (any channel >= 0.98 of its range, half-res): {} = {:.3}% of the frame", clipped.len(), 100.0 * clipped.len() as f64 / (o.w * o.h) as f64));
    if !clipped.is_empty() {
        let mut vo: Vec<f32> = clipped.iter().map(|&i| o.rgb[i * 3 + 1]).collect();
        let mut vl: Vec<f32> = clipped.iter().map(|&i| (l.rgb[i * 3 + 1] as f64 / gain[1]) as f32).collect();
        let row = |name: &str, v: &mut Vec<f32>| {
            let q = |v: &mut Vec<f32>, p: f64| stops(quantile(v, p) as f64);
            let ceiling = *v.iter().max_by(|a, b| a.partial_cmp(b).unwrap()).unwrap();
            let at_ceiling = v.iter().filter(|&&x| x >= ceiling * 0.98).count();
            let mut below: Vec<f32> = v.iter().copied().filter(|&x| x < ceiling * 0.98).collect();
            format!(
                "   {name:<10} ceiling {:+.2} stops ({:.1}x white), {:.1}% of the pixels at it (clipped in every frame); below it: p10 {:+.2} p50 {:+.2} p90 {:+.2} p99 {:+.2} (stops re the Base's white; G channel)",
                stops(ceiling as f64),
                ceiling,
                100.0 * at_ceiling as f64 / v.len() as f64,
                q(&mut below, 0.1), q(&mut below, 0.5), q(&mut below, 0.9), q(&mut below, 0.99)
            )
        };
        report(row("ours", &mut vo));
        report(row("Lightroom", &mut vl));
        report(format!("   (Lightroom's WhiteLevel is {:+.2} stops on this scale)", stops(lrd.white_level as f64 / gain[1])));
        let (mut sx, mut sy) = (0f64, 0f64);
        for &i in &clipped {
            sx += (i % o.w) as f64;
            sy += (i / o.w) as f64;
        }
        report(format!("   centre of the clipped region: ({:.0}, {:.0}) half-res", sx / clipped.len() as f64, sy / clipped.len() as f64));
    }

    // ---- 4. noise on flat dark blocks
    report("\n4. noise: standard deviation / mean over flat 32x32 half-res blocks, in the darkest 1% of blocks by mean (ours; the same blocks in Lightroom's, after the gain)".into());
    {
        const B: usize = 32;
        let mut blocks: Vec<(f32, usize, usize)> = vec![];
        for by in (0..o.h - B).step_by(B) {
            for bx in (0..o.w - B).step_by(B) {
                let mut s = 0f32;
                for y in 0..B {
                    for x in 0..B {
                        s += o.rgb[((by + y) * o.w + bx + x) * 3 + 1];
                    }
                }
                blocks.push((s / (B * B) as f32, bx, by));
            }
        }
        blocks.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        let take = (blocks.len() / 100).max(8);
        // (sigma, mean) of a block's green, after taking a plane off it: the block
        // is flat only in the large.
        let stat = |p: &Plane, scale: f64, (bx, by): (usize, usize)| -> (f64, f64) {
            let mut v = vec![];
            for y in 0..B {
                for x in 0..B {
                    v.push(p.rgb[((by + y) * p.w + bx + x) * 3 + 1] as f64 / scale);
                }
            }
            let m = v.iter().sum::<f64>() / v.len() as f64;
            let (mut sx, mut sy, mut sxx, mut syy) = (0f64, 0f64, 0f64, 0f64);
            for (i, val) in v.iter().enumerate() {
                let (x, y) = ((i % B) as f64 - 15.5, (i / B) as f64 - 15.5);
                sx += x * val;
                sy += y * val;
                sxx += x * x;
                syy += y * y;
            }
            let (ax, ay) = (sx / sxx, sy / syy);
            let mut res = 0f64;
            for (i, val) in v.iter().enumerate() {
                let (x, y) = ((i % B) as f64 - 15.5, (i / B) as f64 - 15.5);
                let r = val - m - ax * x - ay * y;
                res += r * r;
            }
            ((res / v.len() as f64).sqrt(), m)
        };
        let (mut so, mut sl, mut mo) = (vec![], vec![], vec![]);
        for &(_, bx, by) in blocks.iter().take(take) {
            let (a, m) = stat(&o, 1.0, (bx, by));
            let (b, _) = stat(&l, gain[1], (bx, by));
            so.push(a);
            sl.push(b);
            mo.push(m);
        }
        let med = |v: &mut Vec<f64>| {
            v.sort_by(|a, b| a.partial_cmp(b).unwrap());
            v[v.len() / 2]
        };
        let (ms, ns_o, ns_l) = (med(&mut mo), med(&mut so), med(&mut sl));
        report(format!(
            "   {take} blocks, mean {ms:.5} of the Base's white: sigma ours {ns_o:.5} ({:.3} of mean), Lightroom {ns_l:.5} ({:.3} of mean): Lightroom is {:+.2} stops noisier (+) / cleaner (-) than ours",
            ns_o / ms,
            ns_l / ms,
            stops(ns_l / ns_o)
        ));
        let (bx, by) = (blocks[0].1, blocks[0].2);
        report(format!("   darkest block at ({bx}, {by}) half-res"));

        // Colour noise: the spread of log2(R/G) and log2(B/G) over the same blocks.
        let chroma = |p: &Plane, g: [f64; 3], (bx, by): (usize, usize)| -> (f64, f64) {
            let (mut rg, mut bg) = (vec![], vec![]);
            for y in 0..B {
                for x in 0..B {
                    let q = p.px(bx + x, by + y);
                    let q = [q[0] as f64 / g[0], q[1] as f64 / g[1], q[2] as f64 / g[2]];
                    if q.iter().all(|v| *v > 0.0) {
                        rg.push((q[0] / q[1]).log2());
                        bg.push((q[2] / q[1]).log2());
                    }
                }
            }
            let sd = |v: &Vec<f64>| {
                let m = v.iter().sum::<f64>() / v.len().max(1) as f64;
                (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len().max(1) as f64).sqrt()
            };
            (sd(&rg), sd(&bg))
        };
        let (mut co, mut cl) = (vec![], vec![]);
        for &(_, bx, by) in blocks.iter().take(take) {
            co.push(chroma(&o, [1.0; 3], (bx, by)));
            cl.push(chroma(&l, gain, (bx, by)));
        }
        let medc = |v: &Vec<(f64, f64)>| {
            let mut a: Vec<f64> = v.iter().map(|x| x.0).collect();
            let mut b: Vec<f64> = v.iter().map(|x| x.1).collect();
            a.sort_by(|x, y| x.partial_cmp(y).unwrap());
            b.sort_by(|x, y| x.partial_cmp(y).unwrap());
            (a[a.len() / 2], b[b.len() / 2])
        };
        let (mo_c, ml_c) = (medc(&co), medc(&cl));
        report(format!(
            "   colour noise (sigma of log2 R/G, log2 B/G, in stops): ours {:.3} / {:.3}, Lightroom {:.3} / {:.3}",
            mo_c.0, mo_c.1, ml_c.0, ml_c.1
        ));
        // E3 (#588): the same spread in each input frame over the same blocks (a ratio of
        // channels needs no gain), so the merge's colour noise can be read against the
        // best frame it was made from.
        for (n, f, _) in &inputs {
            let c: Vec<(f64, f64)> = blocks.iter().take(take).map(|&(_, bx, by)| chroma(f, [1.0; 3], (bx, by))).collect();
            let m = medc(&c);
            report(format!("   colour noise of the input {n}: {:.3} / {:.3}", m.0, m.1));
        }
    }

    // ---- 4b. sharpness where the foliage moves: mean relative gradient of G over
    // the lower third, on pixels the Base holds (0.03..0.6 of its range)
    report("\n4b. sharpness of moving foliage: mean of |gradient| / value of G over the lower 40% of the frame, on pixels where the Base is 0.03..0.6 (each picture on its own scale), ratio to the Base's".into());
    {
        let grad = |p: &Plane| -> f64 {
            let (mut s, mut n) = (0f64, 0usize);
            for y in (o.h * 6 / 10).max(2)..o.h - 2 {
                for x in (2..o.w - 2).step_by(2) {
                    let b = base.rgb[(y * o.w + x) * 3 + 1];
                    if !(0.03..0.6).contains(&b) {
                        continue;
                    }
                    let g = |dx: i32, dy: i32| p.rgb[(((y as i32 + dy) as usize) * o.w + (x as i32 + dx) as usize) * 3 + 1] as f64;
                    let c = g(0, 0).max(1e-6);
                    s += ((g(1, 0) - g(-1, 0)).abs() + (g(0, 1) - g(0, -1)).abs()) / c;
                    n += 1;
                }
            }
            s / n.max(1) as f64
        };
        let gb = grad(base);
        let mut lines = vec![("Base".to_string(), gb)];
        for (n, f, _) in inputs.iter().skip(1) {
            lines.push((n.clone(), grad(f)));
        }
        lines.push(("ours".into(), grad(&o)));
        lines.push(("Lightroom".into(), grad(&l)));
        for (n, g) in lines {
            report(format!("   {n:<16} {g:.4}   ({:.2} x the Base)", g / gb));
        }
        // Does each picture hold the same leaves as the Base? The correlation of
        // the fine detail (G less its 3x3 mean) with the Base's, same pixels.
        let hp = |p: &Plane, x: usize, y: usize| -> f64 {
            let mut s = 0f64;
            for dy in 0..3 {
                for dx in 0..3 {
                    s += p.rgb[((y + dy - 1) * p.w + x + dx - 1) * 3 + 1] as f64;
                }
            }
            p.rgb[(y * p.w + x) * 3 + 1] as f64 - s / 9.0
        };
        let corr = |p: &Plane, r: &Plane| -> f64 {
            let (mut sxy, mut sxx, mut syy) = (0f64, 0f64, 0f64);
            for y in (o.h * 6 / 10).max(2)..o.h - 2 {
                for x in (2..o.w - 2).step_by(2) {
                    let b = base.rgb[(y * o.w + x) * 3 + 1];
                    if !(0.05..0.6).contains(&b) {
                        continue;
                    }
                    // Each on its own scale: divide by the local value.
                    let (a, c) = (
                        hp(p, x, y) / p.rgb[(y * o.w + x) * 3 + 1].max(1e-6) as f64,
                        hp(r, x, y) / r.rgb[(y * o.w + x) * 3 + 1].max(1e-6) as f64,
                    );
                    sxy += a * c;
                    sxx += a * a;
                    syy += c * c;
                }
            }
            sxy / (sxx * syy).sqrt().max(1e-12)
        };
        report("   correlation of the fine detail (G less its 3x3 mean, over the local value) of the row's picture with each input frame, on the same pixels (1 = the same leaves in the same places; lower = moved, smeared, or noisier):".into());
        report(format!("   {:<16} {:>8} {:>8} {:>8}", "", "Base", "wing 1", "wing 2"));
        let wings = (&inputs[1].1, &inputs[2].1);
        for (n, p) in [("the Base", base), ("wing 1", wings.0), ("wing 2", wings.1), ("ours", &o), ("Lightroom", &l)] {
            report(format!("   {n:<16} {:>8.3} {:>8.3} {:>8.3}", corr(p, base), corr(p, wings.0), corr(p, wings.1)));
        }
    }

    // ---- 5. the gain each implies for each input frame
    report("\n5. gain between each input frame and the merge, per merge (median over pixels where the frame is 0.1..0.6 of its range and the merge agrees with the Base within 1 stop), stops relative to the Base's".into());
    {
        let mut line = |name: &str, p: &Plane, scale: [f64; 3], f: &Plane| -> f64 {
            let mut r: Vec<f32> = vec![];
            for i in (0..p.w * p.h).step_by(7) {
                let w = f.rgb[i * 3 + 1];
                if (0.1..0.6).contains(&w) {
                    let m = p.rgb[i * 3 + 1] as f64 / scale[1];
                    let b = base.rgb[i * 3 + 1];
                    if b > 0.02 && b < 0.9 && (m / b as f64).log2().abs() < 1.0 {
                        r.push((m / w as f64) as f32);
                    }
                }
            }
            let g = quantile(&mut r, 0.5) as f64;
            let _ = name;
            g
        };
        let ones = [1.0; 3];
        let go: Vec<f64> = inputs.iter().map(|(n, f, _)| line(n, &o, ones, f)).collect();
        let gl: Vec<f64> = inputs.iter().map(|(n, f, _)| line(n, &l, gain, f)).collect();
        for (k, (n, _, _)) in inputs.iter().enumerate() {
            report(format!(
                "   {n:<16} ours: merge/frame = {:.4}  ({:+.3} stops against the Base's)   Lightroom: {:.4} ({:+.3})   difference {:+.3} stops",
                go[k],
                stops(go[k] / go[0]),
                gl[k],
                stops(gl[k] / gl[0]),
                stops(gl[k] / gl[0]) - stops(go[k] / go[0])
            ));
        }
    }

    // ---- 6. where they disagree, and the renders
    let profile = color::camera_neutral(&inputs[0].2);
    let wb = inputs[0].2.wb_coeffs;
    let wbn = [wb[0] / wb[1], 1.0, wb[2] / wb[1]];
    let render_px = |p: [f32; 3], ev: f32| -> [u8; 3] {
        let cam = [p[0] * wbn[0], p[1], p[2] * wbn[2]];
        let s = profile.apply(cam);
        let k = 2f32.powf(ev);
        let mut o = [0u8; 3];
        for c in 0..3 {
            let x = (s[c] * k).max(0.0);
            let y = x * (1.0 + x / 16.0) / (1.0 + x);
            o[c] = (y.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0 + 0.5) as u8;
        }
        o
    };
    // Disagreement map: log2(LR / ours) in colour, grey where both are dark.
    let mut diff = image::RgbImage::new(o.w as u32, o.h as u32);
    let (mut over1, mut over05, mut counted) = (0usize, 0usize, 0usize);
    let mut cell_sum = vec![0f32; (o.w / 64 + 1) * (o.h / 64 + 1)];
    for y in 0..o.h {
        for x in 0..o.w {
            let i = y * o.w + x;
            let (vo, vl) = (o.rgb[i * 3 + 1], (l.rgb[i * 3 + 1] as f64 / gain[1]) as f32);
            let px = if vo > 0.002 && vl > 0.0 {
                let d = (vl / vo).log2();
                counted += 1;
                if d.abs() > 1.0 {
                    over1 += 1;
                }
                if d.abs() > 0.5 {
                    over05 += 1;
                }
                cell_sum[(y / 64) * (o.w / 64 + 1) + x / 64] += d.abs();
                let t = (d / 2.0).clamp(-1.0, 1.0);
                if t >= 0.0 {
                    [(128.0 + 127.0 * t) as u8, 128, 128]
                } else {
                    [128, 128, (128.0 - 127.0 * t) as u8]
                }
            } else {
                [40, 40, 40]
            };
            diff.put_pixel(x as u32, y as u32, image::Rgb(px));
        }
    }
    diff.save(out.join("disagreement-log2-lr-over-ours.png"))?;
    report(format!(
        "\n6. disagreement (G, Lightroom after its gain over ours, where ours > 0.002 of white): {:.2}% of pixels differ by more than 0.5 stop, {:.2}% by more than 1 stop (map: disagreement-log2-lr-over-ours.png; red = Lightroom brighter, blue = darker, clipped at +-2 stops)",
        100.0 * over05 as f64 / counted.max(1) as f64,
        100.0 * over1 as f64 / counted.max(1) as f64
    ));
    let (best_cell, _) = cell_sum.iter().enumerate().max_by(|a, b| a.1.partial_cmp(b.1).unwrap()).unwrap();
    let ridge = ((best_cell % (o.w / 64 + 1)) * 64 + 32, (best_cell / (o.w / 64 + 1)) * 64 + 32);
    report(format!("   the 64x64 cell where they disagree most is centred at {ridge:?} half-res"));

    // Side-by-side crops: ours | Lightroom, at -2, 0 and +3 EV.
    let mut spots: Vec<(&str, (usize, usize))> = vec![("ridge-most-disagreement", ridge)];
    if !clipped.is_empty() {
        let (mut sx, mut sy) = (0usize, 0usize);
        for &i in &clipped {
            sx += i % o.w;
            sy += i / o.w;
        }
        spots.push(("sun", (sx / clipped.len(), sy / clipped.len())));
    }
    {
        // The darkest 1% block of the foreground.
        let mut best = (f32::MAX, 0usize, 0usize);
        for by in (0..o.h - 32).step_by(32) {
            for bx in (0..o.w - 32).step_by(32) {
                let mut s = 0f32;
                for y in (0..32).step_by(4) {
                    for x in (0..32).step_by(4) {
                        s += o.rgb[((by + y) * o.w + bx + x) * 3 + 1];
                    }
                }
                if s < best.0 {
                    best = (s, bx + 16, by + 16);
                }
            }
        }
        spots.push(("dark-foreground", (best.1, best.2)));
    }
    const CW: usize = 480;
    const CH: usize = 320;
    // Colour at the cloud edge round the sun: on bright pixels (white-balanced G over
    // 0.3 of the Base's white) where the picture changes fast, how green-yellow is
    // each picture? G/R after white balance, so 1.0 is neutral.
    if let Some((_, (cx, cy))) = spots.iter().find(|s| s.0 == "sun") {
        let (x0, y0) = (cx.saturating_sub(CW / 2).min(o.w - CW), cy.saturating_sub(CH / 2).min(o.h - CH));
        let (mut go, mut gl): (Vec<f32>, Vec<f32>) = (vec![], vec![]);
        for y in 1..CH - 1 {
            for x in 1..CW - 1 {
                let (px, py) = (x0 + x, y0 + y);
                let v = |p: &Plane, dx: i32, dy: i32| p.rgb[(((py as i32 + dy) as usize) * p.w + (px as i32 + dx) as usize) * 3 + 1];
                let g = v(&o, 0, 0);
                if g < 0.3 || g > 3.0 {
                    continue;
                }
                let grad = ((v(&o, 1, 0) - v(&o, -1, 0)).abs() + (v(&o, 0, 1) - v(&o, 0, -1)).abs()) / g;
                if grad < 0.25 {
                    continue;
                }
                let po = o.px(px, py);
                let pl = l.px(px, py);
                go.push(po[1] / (po[0] * wbn[0]).max(1e-6));
                gl.push((pl[1] as f64 / gain[1]) as f32 / ((pl[0] as f64 / gain[0]) as f32 * wbn[0]).max(1e-6));
            }
        }
        if !go.is_empty() {
            let q = |v: &mut Vec<f32>, p: f64| quantile(v, p);
            let share = |v: &Vec<f32>| 100.0 * v.iter().filter(|x| **x > 0.8).count() as f64 / v.len() as f64;
            report(format!(
                "   cloud edge round the sun, {} bright fast-changing pixels: G/R (white balanced; ~0.5 is the sun's orange, above 0.8 is green-yellow): ours median {:.2} p90 {:.2} p99 {:.2}, {:.2}% above 0.8; Lightroom median {:.2} p90 {:.2} p99 {:.2}, {:.2}% above 0.8",
                go.len(),
                q(&mut go.clone(), 0.5),
                q(&mut go.clone(), 0.9),
                q(&mut go.clone(), 0.99),
                share(&go),
                q(&mut gl.clone(), 0.5),
                q(&mut gl.clone(), 0.9),
                q(&mut gl.clone(), 0.99),
                share(&gl)
            ));
        }
    }
    for (name, (cx, cy)) in spots {
        let x0 = cx.saturating_sub(CW / 2).min(o.w - CW);
        let y0 = cy.saturating_sub(CH / 2).min(o.h - CH);
        for ev in [-2.0f32, 0.0, 3.0] {
            let mut img = image::RgbImage::new((CW * 2 + 6) as u32, CH as u32);
            for y in 0..CH {
                for x in 0..CW {
                    let po = o.px(x0 + x, y0 + y);
                    let pl = l.px(x0 + x, y0 + y);
                    let pl = [(pl[0] as f64 / gain[0]) as f32, (pl[1] as f64 / gain[1]) as f32, (pl[2] as f64 / gain[2]) as f32];
                    img.put_pixel(x as u32, y as u32, image::Rgb(render_px(po, ev)));
                    img.put_pixel((CW + 6 + x) as u32, y as u32, image::Rgb(render_px(pl, ev)));
                }
            }
            let file = out.join(format!("{name}-{:+}ev-ours-left-lightroom-right.png", ev as i32));
            img.save(&file)?;
        }
        report(format!("   crops of {name} (centred at ({cx}, {cy}) half-res, {CW}x{CH}, ours left | Lightroom right) at -2, 0, +3 EV saved"));
    }
    report(format!("\nall in {:.0} s", t0.elapsed().as_secs_f64()));
    Ok(())
}
