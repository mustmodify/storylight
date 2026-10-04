//! #604, measure-first: does Storylight's lens correction (lensfun) do what Lightroom's does on the same raw?
//!
//!   cargo run -p storylight-pipeline --release --example lens_vs_lr -- <lensfun folder> <set.tsv>
//!
//! `set.tsv`: one raw per line, tab separated: raw path, Lightroom's export with every slider zero and the lens
//! corrections OFF, then its export with the same sliders and the profile and chromatic-aberration corrections ON
//! (check `crs:LensProfileEnable` / `crs:AutoLateralCA` in the exports, not the file names). Each raw is rendered
//! neutral at 1024 px with the correction off and on, and held against the two exports (resized) by:
//!   corner/centre   mean luma of the four corner blocks over the centre block, on over off (a vignette lift):
//!                   Storylight's against Lightroom's
//!   shift           where 12 patches near the frame's edge sit in the correction-on render against Lightroom's
//!                   on export, by block matching, per channel; green is the distortion, red and blue minus green
//!                   the lateral colour fringe, in pixels of the 1024 px render. "off" is the same match with the
//!                   correction-off render, what the correction has to remove
//! Reads the raws and the exports only.
use storylight_ingest::capture::read_exif;
use storylight_pipeline::lensfun::LensDb;
use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

const EDGE: u32 = 1024;
const PATCH: usize = 48;
const SEARCH: i32 = 14;

struct Img {
    w: usize,
    h: usize,
    rgb: Vec<u8>,
}

fn render(raw: &str, profile: Option<storylight_pipeline::lensfun::LensProfile>) -> anyhow::Result<Img> {
    let decoded = Viewport::decode_raw(std::path::Path::new(raw), None, &CancelFlag::default(), true)?;
    let mut vp = Viewport::new_offscreen(EDGE, EDGE, wgpu::TextureFormat::Rgba8Unorm)?;
    vp.load_decoded(&decoded)?;
    vp.params = PipelineParams::default();
    vp.set_lens_profile(profile);
    let e = vp.export_fit_rgb8(EDGE)?;
    Ok(Img { w: e.w as usize, h: e.h as usize, rgb: e.rgb })
}

fn export(path: &str, like: &Img) -> anyhow::Result<Img> {
    let jpg = image::open(path)?.to_rgb8();
    let aspect = (jpg.width() as f32 / jpg.height() as f32) / (like.w as f32 / like.h as f32);
    if !(0.99..1.01).contains(&aspect) {
        println!("  note: {path} has another aspect than the render ({aspect:.3})");
    }
    let small = image::imageops::resize(&jpg, like.w as u32, like.h as u32, image::imageops::FilterType::Lanczos3);
    Ok(Img { w: like.w, h: like.h, rgb: small.into_raw() })
}

fn luma(i: &Img, x: usize, y: usize) -> f32 {
    let p = (y * i.w + x) * 3;
    0.2126 * i.rgb[p] as f32 + 0.7152 * i.rgb[p + 1] as f32 + 0.0722 * i.rgb[p + 2] as f32
}

fn block_mean(i: &Img, x0: usize, y0: usize, x1: usize, y1: usize) -> f32 {
    let mut s = 0.0;
    for y in y0..y1 {
        for x in x0..x1 {
            s += luma(i, x, y);
        }
    }
    s / ((x1 - x0) * (y1 - y0)) as f32
}

/// Mean luma of the four corner blocks (10% of each side) over the centre block (20%).
fn corner_over_centre(i: &Img) -> f32 {
    let (bw, bh) = (i.w / 10, i.h / 10);
    let c = [(0, 0), (i.w - bw, 0), (0, i.h - bh), (i.w - bw, i.h - bh)].map(|(x, y)| block_mean(i, x, y, x + bw, y + bh));
    let centre = block_mean(i, i.w * 4 / 10, i.h * 4 / 10, i.w * 6 / 10, i.h * 6 / 10);
    (c.iter().sum::<f32>() / 4.0) / centre.max(1e-3)
}

fn chan(i: &Img, x: usize, y: usize, c: usize) -> f32 {
    i.rgb[(y * i.w + x) * 3 + c] as f32
}

/// Where the patch of `a` at (x, y) sits in `b`: the (dx, dy) in pixels, sub-pixel by a parabola through the best
/// sum of squared differences and its neighbours. Channel `ca` of `a` against channel `cb` of `b`.
fn shift(a: &Img, b: &Img, x: usize, y: usize, ca: usize, cb: usize) -> (f32, f32) {
    let mut best = (f32::MAX, 0i32, 0i32);
    let mut grid = vec![vec![f32::MAX; (2 * SEARCH + 1) as usize]; (2 * SEARCH + 1) as usize];
    for dy in -SEARCH..=SEARCH {
        for dx in -SEARCH..=SEARCH {
            let (bx, by) = (x as i32 + dx, y as i32 + dy);
            if bx < 0 || by < 0 || bx as usize + PATCH > b.w || by as usize + PATCH > b.h {
                continue;
            }
            let mut s = 0.0f32;
            for py in 0..PATCH {
                for px in 0..PATCH {
                    let d = chan(a, x + px, y + py, ca) - chan(b, bx as usize + px, by as usize + py, cb);
                    s += d * d;
                }
            }
            grid[(dy + SEARCH) as usize][(dx + SEARCH) as usize] = s;
            if s < best.0 {
                best = (s, dx, dy);
            }
        }
    }
    let at = |dx: i32, dy: i32| grid.get((dy + SEARCH) as usize).and_then(|r| r.get((dx + SEARCH) as usize)).copied().unwrap_or(f32::MAX);
    let sub = |m: f32, c: f32, p: f32| {
        if m == f32::MAX || p == f32::MAX {
            0.0
        } else {
            let d = m - 2.0 * c + p;
            if d.abs() < 1e-6 { 0.0 } else { 0.5 * (m - p) / d }
        }
    };
    (best.1 as f32 + sub(at(best.1 - 1, best.2), best.0, at(best.1 + 1, best.2)), best.2 as f32 + sub(at(best.1, best.2 - 1), best.0, at(best.1, best.2 + 1)))
}

/// Twelve patch origins near the frame's edge, where distortion and fringe are largest: the corners and the middle of
/// each side, all at 4% from the edge, and four more at 12% from the corner.
fn spots(i: &Img) -> Vec<(usize, usize)> {
    let all = spots_all(i.w, i.h);
    // A flat patch (sky, a wall) matches anywhere: keep the ones with texture in the green channel.
    all.into_iter()
        .filter(|&(x, y)| {
            let (mut s, mut s2) = (0.0f32, 0.0f32);
            for py in 0..PATCH {
                for px in 0..PATCH {
                    let v = chan(i, x + px, y + py, 1);
                    s += v;
                    s2 += v * v;
                }
            }
            let n = (PATCH * PATCH) as f32;
            (s2 / n - (s / n).powi(2)).max(0.0).sqrt() > 12.0
        })
        .collect()
}

fn spots_all(w: usize, h: usize) -> Vec<(usize, usize)> {
    let (mx, my) = ((w as f32 * 0.04) as usize, (h as f32 * 0.04) as usize);
    let (xs, ys) = ([mx, w / 2 - PATCH / 2, w - mx - PATCH], [my, h / 2 - PATCH / 2, h - my - PATCH]);
    let mut v = Vec::new();
    for &y in &ys {
        for &x in &xs {
            if !(x == xs[1] && y == ys[1]) {
                v.push((x, y));
            }
        }
    }
    let (qx, qy) = ((w as f32 * 0.12) as usize, (h as f32 * 0.12) as usize);
    v.extend([(qx, qy), (w - qx - PATCH, qy), (qx, h - qy - PATCH), (w - qx - PATCH, h - qy - PATCH)]);
    v
}

/// Mean over the spots of the length of (ours - theirs) for channel `ca` of ours against green of theirs, plus the
/// mean (R - G) and (B - G) offsets of ours measured against the same patch of theirs.
fn offsets(ours: &Img, theirs: &Img) -> ([f32; 3], Vec<(usize, usize)>) {
    let sp = spots(theirs);
    let mut m = [0.0f32; 3];
    for c in 0..3 {
        let mut sum = 0.0;
        for &(x, y) in &sp {
            let (dx, dy) = shift(ours, theirs, x, y, c, c);
            sum += (dx * dx + dy * dy).sqrt();
        }
        m[c] = sum / sp.len().max(1) as f32;
    }
    println!("    ({} textured patches)", sp.len());
    (m, sp)
}

/// How far red and blue sit from green in `i` itself, averaged over the spots: the fringe.
fn fringe(i: &Img) -> [f32; 2] {
    let sp = spots(i);
    let mut out = [0.0f32; 2];
    for (k, c) in [0usize, 2].into_iter().enumerate() {
        let mut sum = 0.0;
        for &(x, y) in &sp {
            let (dx, dy) = shift(i, i, x, y, c, 1);
            sum += (dx * dx + dy * dy).sqrt();
        }
        out[k] = sum / sp.len().max(1) as f32;
    }
    out
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let folder = args.next().expect("usage: lens_vs_lr <lensfun folder> <set.tsv>");
    let tsv = std::fs::read_to_string(args.next().expect("usage: lens_vs_lr <lensfun folder> <set.tsv>"))?;
    let (db, skipped) = LensDb::load_dir(std::path::Path::new(&folder))?;
    println!("lensfun: {} lenses ({} files skipped)", db.lens_count(), skipped.len());
    for l in tsv.lines().filter(|l| !l.trim().is_empty()) {
        let f: Vec<&str> = l.split('\t').collect();
        let raw = f[0];
        let name = std::path::Path::new(raw).file_name().unwrap().to_string_lossy().to_string();
        let facts = read_exif(std::path::Path::new(raw)).ok_or_else(|| anyhow::anyhow!("{raw}: no EXIF"))?;
        let profile = db.profile_for(facts.model.as_deref().unwrap_or(""), facts.lens.as_deref().unwrap_or(""), facts.focal_mm.unwrap_or(0.0), facts.aperture.unwrap_or(0.0));
        println!(
            "\n{name}: {} {:?} at {:?} mm f/{:?}: {}",
            facts.model.as_deref().unwrap_or("?"),
            facts.lens.as_deref().unwrap_or("?"),
            facts.focal_mm,
            facts.aperture,
            if profile.is_some() { "profile found" } else { "NO PROFILE" }
        );
        let Some(profile) = profile else { continue };
        let off = render(raw, None)?;
        let on = render(raw, Some(profile))?;
        let lr_off = export(f[1], &off)?;
        let lr_on = export(f[2], &off)?;
        let (ours, theirs) = (corner_over_centre(&on) / corner_over_centre(&off), corner_over_centre(&lr_on) / corner_over_centre(&lr_off));
        println!("  corner/centre, on over off:  Storylight {ours:.3}   Lightroom {theirs:.3}");
        let (m_on, _) = offsets(&on, &lr_on);
        let (m_off, _) = offsets(&off, &lr_on);
        println!("  shift from LR's on export, px (R G B):  correction on {:.2} {:.2} {:.2}   off {:.2} {:.2} {:.2}", m_on[0], m_on[1], m_on[2], m_off[0], m_off[1], m_off[2]);
        let (fo, fl, fx) = (fringe(&off), fringe(&on), fringe(&lr_on));
        println!("  fringe, R and B from G, px:  off {:.2} {:.2}   Storylight on {:.2} {:.2}   Lightroom on {:.2} {:.2}", fo[0], fo[1], fl[0], fl[1], fx[0], fx[1]);
    }
    Ok(())
}
