//! HDR E3 end to end (#626): our merged DNG opened in Develop and exported, against
//! Lightroom's export of its own merge of the same bracket. A measurement tool, no
//! product code; every input is opened for reading only.
//!
//! E3's question (docs/design/hdr-merge-spike.md section 10) was whether the colour-noise gap
//! to Lightroom's merge (its colour noise is half ours, in the raw) is closed by Develop's own
//! colour noise reduction, since a merged raw is a master and denoise is an edit. So: the
//! float DNG through the app's real decode and GPU export (`Viewport`), at Develop's default
//! and at Lightroom's Color 25, and the same measures on both pictures.
//!
//! The two pictures are brought onto the same footing without aligning pixels: the integer
//! offset of Lightroom's crop is found on one textured patch, tone is compared by percentiles,
//! and noise on the darkest 1% of 32x32 blocks of Lightroom's picture, the same blocks in both.
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example hdr_e3_check -- \
//!     --ours <ours.dng> --lr <lightroom export.jpg> --out <dir> [--color 0.25]...
//! ```

use std::path::{Path, PathBuf};
use std::time::Instant;

use anyhow::{anyhow, Context, Result};
use storylight_pipeline::{CancelFlag, ExportImage, Viewport};

const BLOCK: usize = 32;
const TILE: u32 = 2048;

struct Pic {
    w: usize,
    h: usize,
    rgb: Vec<u8>,
}

impl Pic {
    fn px(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.w + x) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }
    fn luma(&self, x: usize, y: usize) -> f32 {
        let p = self.px(x, y);
        0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32
    }
}

fn percentiles(p: &Pic, step: usize) -> Vec<f32> {
    let mut v: Vec<f32> = (0..p.h).step_by(step).flat_map(|y| (0..p.w).step_by(step).map(move |x| (x, y))).map(|(x, y)| p.luma(x, y)).collect();
    v.sort_by(|a, b| a.total_cmp(b));
    [0.01, 0.05, 0.25, 0.5, 0.75, 0.95, 0.99].iter().map(|q| v[((v.len() - 1) as f64 * q) as usize]).collect()
}

/// The integer shift (dx, dy) such that `ours(x + dx, y + dy)` is `lr(x, y)`, found around `guess` by
/// normalised cross-correlation of luma on a 512 px patch at the middle of Lightroom's picture
/// (blind to a gain and an offset in tone, which the two pictures do not share). Returns it and
/// the correlation, 1 being a perfect match.
fn registration(ours: &Pic, lr: &Pic, guess: (i32, i32)) -> ((i32, i32), f32) {
    let (px, py, s) = (lr.w / 2 - 256, lr.h / 2 - 256, 512usize);
    let a: Vec<f32> = (0..s).step_by(2).flat_map(|y| (0..s).step_by(2).map(move |x| (x, y))).map(|(x, y)| lr.luma(px + x, py + y)).collect();
    let ma = a.iter().sum::<f32>() / a.len() as f32;
    let va = a.iter().map(|v| (v - ma).powi(2)).sum::<f32>();
    let mut best = ((0, 0), -1.0f32);
    for dy in -16..=16 {
        for dx in -16..=16 {
            let (ox, oy) = (guess.0 + dx, guess.1 + dy);
            let b: Vec<f32> = (0..s)
                .step_by(2)
                .flat_map(|y| (0..s).step_by(2).map(move |x| (x, y)))
                .map(|(x, y)| ours.luma(((px + x) as i32 + ox) as usize, ((py + y) as i32 + oy) as usize))
                .collect();
            let mb = b.iter().sum::<f32>() / b.len() as f32;
            let vb = b.iter().map(|v| (v - mb).powi(2)).sum::<f32>();
            let cov: f32 = a.iter().zip(&b).map(|(x, y)| (x - ma) * (y - mb)).sum();
            let ncc = cov / (va * vb).sqrt().max(1e-9);
            if ncc > best.1 {
                best = ((ox, oy), ncc);
            }
        }
    }
    best
}

fn sigma(v: &[f32]) -> f32 {
    let m = v.iter().sum::<f32>() / v.len() as f32;
    (v.iter().map(|x| (x - m).powi(2)).sum::<f32>() / v.len() as f32).sqrt()
}

/// Per block: sigma of log2 (R/G) and of log2 (B/G) (display codes plus one), and of luma over its
/// mean. The median over the blocks.
fn block_noise(p: &Pic, blocks: &[(usize, usize)], off: (i32, i32)) -> (f32, f32, f32) {
    let (mut rg, mut bg, mut lum) = (Vec::new(), Vec::new(), Vec::new());
    for &(bx, by) in blocks {
        let (mut a, mut b, mut l) = (Vec::new(), Vec::new(), Vec::new());
        for y in 0..BLOCK {
            for x in 0..BLOCK {
                let q = p.px(((bx + x) as i32 + off.0) as usize, ((by + y) as i32 + off.1) as usize);
                let (r, g, bl) = (q[0] as f32 + 1.0, q[1] as f32 + 1.0, q[2] as f32 + 1.0);
                a.push((r / g).log2());
                b.push((bl / g).log2());
                l.push(0.2126 * r + 0.7152 * g + 0.0722 * bl);
            }
        }
        let mean_l = l.iter().sum::<f32>() / l.len() as f32;
        rg.push(sigma(&a));
        bg.push(sigma(&b));
        lum.push(sigma(&l) / mean_l.max(1.0));
    }
    let med = |mut v: Vec<f32>| {
        v.sort_by(|a, b| a.total_cmp(b));
        v[v.len() / 2]
    };
    (med(rg), med(bg), med(lum))
}

fn mean_luma(p: &Pic, blocks: &[(usize, usize)], off: (i32, i32)) -> f32 {
    let mut s = 0.0;
    for &(bx, by) in blocks {
        for y in 0..BLOCK {
            for x in 0..BLOCK {
                s += p.luma(((bx + x) as i32 + off.0) as usize, ((by + y) as i32 + off.1) as usize);
            }
        }
    }
    s / (blocks.len() * BLOCK * BLOCK) as f32
}

fn develop(path: &Path, color: f32, ev: f32) -> Result<(Pic, f64)> {
    let t = Instant::now();
    let decoded = Viewport::decode_raw(path, None, &CancelFlag::default(), true)?;
    let mut vp = Viewport::new_offscreen(TILE, TILE, storylight_pipeline::TextureFormat::Rgba8Unorm)?;
    vp.load_decoded(&decoded)?;
    vp.params.noise_color = color;
    vp.params.exposure_ev = ev;
    let img: ExportImage = vp.export_rgb8(TILE, 0, &mut |_, _| true)?;
    Ok((Pic { w: img.w as usize, h: img.h as usize, rgb: img.rgb }, t.elapsed().as_secs_f64()))
}

fn crop(p: &Pic, x0: usize, y0: usize, w: usize, h: usize) -> image::RgbImage {
    image::RgbImage::from_fn(w as u32, h as u32, |x, y| image::Rgb(p.px(x0 + x as usize, y0 + y as usize)))
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (mut ours, mut lr, mut out, mut base, mut lift, mut colors) = (None, None, None, None::<PathBuf>, 0.0f32, Vec::new());
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--ours" => ours = it.next().map(PathBuf::from),
            "--lr" => lr = it.next().map(PathBuf::from),
            "--out" => out = it.next().map(PathBuf::from),
            "--lift" => lift = it.next().ok_or_else(|| anyhow!("--lift needs stops"))?.parse()?,
            "--base" => base = it.next().map(PathBuf::from),
            "--color" => colors.push(it.next().ok_or_else(|| anyhow!("--color needs a number"))?.parse::<f32>()?),
            other => return Err(anyhow!("unknown argument {other}")),
        }
    }
    let (ours, lr, out) = (ours.context("--ours")?, lr.context("--lr")?, out.context("--out")?);
    if colors.is_empty() {
        colors = vec![0.0, 0.25];
    }
    std::fs::create_dir_all(&out)?;

    let lr_img = image::open(&lr).with_context(|| lr.display().to_string())?.to_rgb8();
    let lr = Pic { w: lr_img.width() as usize, h: lr_img.height() as usize, rgb: lr_img.into_raw() };
    println!("Lightroom's export: {} x {}", lr.w, lr.h);
    let lr_p = percentiles(&lr, 4);

    // The Base frame through Develop at its defaults: where a merge's mid-tones should sit.
    if let Some(base) = &base {
        let (b, secs) = develop(base, 0.0, 0.0)?;
        let bp = percentiles(&b, 4);
        println!("
the Base raw through Develop at its defaults ({secs:.1} s):");
        println!("  Base raw               {}", bp.iter().map(|v| format!("{v:6.1}")).collect::<Vec<_>>().join(" "));
    }

    for color in colors {
        let (mine, secs) = develop(&ours, color, 0.0)?;
        println!("\n=== ours through Develop at Color {color} ({}x{}, {secs:.1} s) ===", mine.w, mine.h);
        let guess = (((mine.w - lr.w) / 2) as i32, ((mine.h - lr.h) / 2) as i32);
        let ((ox, oy), residual) = registration(&mine, &lr, guess);
        println!("offset of Lightroom's crop in ours: ({ox}, {oy}), guessed from the sizes ({}, {}); correlation on the patch {residual:.3}", guess.0, guess.1);
        let off = (ox, oy);

        let my_p = percentiles(&mine, 4);
        println!("luma percentiles (display codes)    p1     p5    p25    p50    p75    p95    p99");
        println!("  Lightroom              {}", lr_p.iter().map(|v| format!("{v:6.1}")).collect::<Vec<_>>().join(" "));
        println!("  ours                   {}", my_p.iter().map(|v| format!("{v:6.1}")).collect::<Vec<_>>().join(" "));

        // darkest 1% of blocks of Lightroom's picture, inside the part ours also covers
        let mut blocks: Vec<((usize, usize), f32)> = Vec::new();
        for by in (0..lr.h - BLOCK).step_by(BLOCK) {
            for bx in (0..lr.w - BLOCK).step_by(BLOCK) {
                let (ex, ey) = ((bx + BLOCK) as i32 + off.0, (by + BLOCK) as i32 + off.1);
                if (bx as i32 + off.0) < 0 || (by as i32 + off.1) < 0 || ex >= mine.w as i32 || ey >= mine.h as i32 {
                    continue;
                }
                let mut s = 0.0;
                for y in (0..BLOCK).step_by(4) {
                    for x in (0..BLOCK).step_by(4) {
                        s += lr.luma(bx + x, by + y);
                    }
                }
                blocks.push(((bx, by), s));
            }
        }
        blocks.sort_by(|a, b| a.1.total_cmp(&b.1));
        let darkest: Vec<(usize, usize)> = blocks.iter().take((blocks.len() / 100).max(8)).map(|b| b.0).collect();
        println!("darkest 1% of 32x32 blocks: {} blocks; mean luma Lightroom {:.1}, ours {:.1}", darkest.len(), mean_luma(&lr, &darkest, (0, 0)), mean_luma(&mine, &darkest, off));
        let (lrg, lbg, ll) = block_noise(&lr, &darkest, (0, 0));
        let (org, obg, ol) = block_noise(&mine, &darkest, off);
        println!("noise on those blocks (median sigma)   log2 R/G   log2 B/G   luma / mean");
        println!("  Lightroom                            {lrg:8.3}   {lbg:8.3}   {ll:8.3}");
        println!("  ours                                 {org:8.3}   {obg:8.3}   {ol:8.3}");
        println!("  ours / Lightroom                     {:8.2}   {:8.2}   {:8.2}", org / lrg, obg / lbg, ol / ll);

        // a 100% crop around the darkest block, side by side
        let (cx, cy) = darkest[0];
        let (x0, y0) = (cx.saturating_sub(384).min(lr.w - 768), cy.saturating_sub(256).min(lr.h - 512));
        let a = crop(&lr, x0, y0, 768, 512);
        let b = crop(&mine, (x0 as i32 + off.0) as usize, (y0 as i32 + off.1) as usize, 768, 512);
        let mut both = image::RgbImage::new(768 * 2 + 8, 512);
        image::imageops::replace(&mut both, &a, 0, 0);
        image::imageops::replace(&mut both, &b, 768 + 8, 0);
        let path = out.join(format!("dark-crop-color-{color}-lightroom-left-ours-right.png"));
        both.save(&path)?;
        println!("crop: {}", path.display());
        if lift > 0.0 {
            // the same place with the exposure raised, to look at the shadows the way Lightroom's lifted ones are seen
            let (lifted, _) = develop(&ours, color, lift)?;
            let c = crop(&lifted, (x0 as i32 + off.0) as usize, (y0 as i32 + off.1) as usize, 768, 512);
            let lp = out.join(format!("ours-color-{color}-plus-{lift}ev.png"));
            c.save(&lp)?;
            println!("lifted crop: {}", lp.display());
        }
    }
    Ok(())
}
