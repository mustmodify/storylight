//! How RCD and Malvar-He-Cutler (MHC) interact with the noise reduction, on a high-ISO frame (#78, after #711).
//!
//! Renders 100% windows of one raw through the real GPU window path (`export_window_rgb8`, the same maths as Develop's
//! 100% view and a full-size export) with Lightroom's raw defaults for sharpening (40) and colour noise reduction (25),
//! at Luminance 0, 30 and 60, with each demosaic. The windows are 768 x 768 photosites: the three with the most detail
//! (picked on the MHC, Luminance 0 render) and the flattest bright one. Prints per window and Luminance, the ratio RCD / MHC
//! of: sharp (mean luma gradient on the strongest 10% of edges), false colour (high-pass of R-G and B-G on those edges),
//! maze (a 2 x 2 checkerboard response over the window against its gradient energy), and noise (the standard deviation of
//! luma minus its 5 x 5 mean, over the flat window). Also each demosaic's own numbers against its Luminance 0 render, so
//! that "how much does Luminance take away" can be compared between the two.
//!
//! The pictures are the pipeline's 8-bit sRGB: numbers for comparing, not for looking at colour.
//!
//!   cargo run -p storylight-pipeline --release --example nr_rcd -- <raw>

use storylight_pipeline::{CancelFlag, DemosaicMethod, ExportImage, Viewport};

const SIZE: usize = 768;
const LUMINANCE: [f32; 3] = [0.0, 0.3, 0.6];

fn luma(img: &ExportImage) -> Vec<f32> {
    img.rgb.chunks(3).map(|p| (0.2126 * p[0] as f32 + 0.7152 * p[1] as f32 + 0.0722 * p[2] as f32) / 255.0).collect()
}

fn gradient(l: &[f32], w: usize, h: usize) -> Vec<f32> {
    let mut g = vec![0f32; w * h];
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            let i = y * w + x;
            let (gx, gy) = (l[i + 1] - l[i - 1], l[i + w] - l[i - w]);
            g[i] = (gx * gx + gy * gy).sqrt();
        }
    }
    g
}

struct Numbers {
    sharp: f64,
    false_colour: f64,
    maze: f64,
    noise: f64,
}

fn measure(img: &ExportImage, edge: &[bool]) -> Numbers {
    let (w, h) = (img.w as usize, img.h as usize);
    let l = luma(img);
    let g = gradient(&l, w, h);
    let chroma = |c: usize| -> Vec<f32> { img.rgb.chunks(3).map(|p| (p[c] as f32 - p[1] as f32) / 255.0).collect() };
    let (cr, cb) = (chroma(0), chroma(2));
    let (mut g_sum, mut g_n, mut f_sum, mut z_sum, mut e_sum) = (0f64, 0usize, 0f64, 0f64, 0f64);
    let (mut n1, mut n2, mut nn) = (0f64, 0f64, 0f64);
    let m = 8;
    for y in m..h - m {
        for x in m..w - m {
            let i = y * w + x;
            e_sum += (g[i] * g[i]) as f64;
            let chk = (l[i] - l[i + 1] - l[i + w] + l[i + w + 1]) * 0.25;
            z_sum += (chk * chk) as f64;
            // luma minus its 5 x 5 mean: the noise a flat window shows
            let mut mean = 0f32;
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    mean += l[(i as i32 + dy * w as i32 + dx) as usize];
                }
            }
            let d = (l[i] - mean / 25.0) as f64;
            n1 += d;
            n2 += d * d;
            nn += 1.0;
            if edge[i] {
                g_sum += g[i] as f64;
                g_n += 1;
                let hp = |c: &[f32]| -> f32 {
                    let mut s = 0.0;
                    for dy in -1i32..=1 {
                        for dx in -1i32..=1 {
                            s += c[(i as i32 + dy * w as i32 + dx) as usize];
                        }
                    }
                    c[i] - s / 9.0
                };
                f_sum += (hp(&cr).abs() + hp(&cb).abs()) as f64;
            }
        }
    }
    Numbers {
        sharp: g_sum / g_n.max(1) as f64,
        false_colour: f_sum / g_n.max(1) as f64,
        maze: z_sum / e_sum.max(1e-12),
        noise: ((n2 / nn.max(1.0)) - (n1 / nn.max(1.0)).powi(2)).max(0.0).sqrt(),
    }
}

fn window(vp: &mut Viewport, fw: u32, fh: u32, x: usize, y: usize) -> anyhow::Result<ExportImage> {
    let win = [(x as f32 + 0.25) / fw as f32, (y as f32 + 0.25) / fh as f32, (SIZE as f32 - 0.5) / fw as f32, (SIZE as f32 - 0.5) / fh as f32];
    vp.export_window_rgb8(win)
}

fn main() -> anyhow::Result<()> {
    let path = std::path::PathBuf::from(std::env::args().nth(1).expect("usage: nr_rcd <raw>"));
    let decoded = Viewport::decode_raw(&path, None, &CancelFlag::default(), true)?;
    let mut vp = Viewport::new_offscreen(2048, 2048, wgpu::TextureFormat::Rgba8Unorm)?;
    vp.load_decoded(&decoded)?;
    vp.params.sharpen_amount = 0.40;
    vp.params.sharpen_radius = 1.0;
    vp.params.noise_color = 0.25;
    let (fw, fh) = vp.export_frame_size().unwrap();
    println!("{}: frame {fw}x{fh}, 768 px windows, sharpening 40, colour noise reduction 25, {}", path.file_name().unwrap().to_string_lossy(), vp.adapter_info);

    // pick the windows on the MHC, Luminance 0 render
    vp.demosaic_method = DemosaicMethod::Mhc;
    vp.params.noise_luminance = 0.0;
    let mut cells: Vec<(usize, usize, f64, f64)> = Vec::new();
    let mut y = 400;
    while y + SIZE + 400 < fh as usize {
        let mut x = 400;
        while x + SIZE + 400 < fw as usize {
            let img = window(&mut vp, fw, fh, x, y)?;
            let l = luma(&img);
            let g = gradient(&l, SIZE, SIZE);
            cells.push((x, y, g.iter().map(|v| *v as f64).sum::<f64>() / g.len() as f64, l.iter().map(|v| *v as f64).sum::<f64>() / l.len() as f64));
            x += SIZE;
        }
        y += SIZE;
    }
    cells.sort_by(|a, b| b.2.partial_cmp(&a.2).unwrap());
    let mut spots: Vec<(usize, usize, &str)> = cells.iter().take(3).map(|c| (c.0, c.1, "detail")).collect();
    if let Some(c) = cells.iter().rev().find(|c| c.3 > 0.12) {
        spots.push((c.0, c.1, "flat"));
    }

    // `--plain`: no capture sharpening and no colour noise reduction, to see the demosaics alone; `--nomatch`: RCD
    // without its matched sharpening
    if std::env::args().any(|a| a == "--plain") {
        vp.params.sharpen_amount = 0.0;
        vp.params.noise_color = 0.0;
        println!("plain: sharpening 0, colour noise reduction 0");
    }
    println!("\nratios RCD / MHC at each Luminance (sharp: higher is sharper; false colour, maze, noise: lower is cleaner)");
    println!("{:<8} {:>12} {:>5} | {:>7} {:>11} {:>7} {:>7}", "window", "at", "lum", "sharp", "false col.", "maze", "noise");
    for (x, y, kind) in &spots {
        // the edges: the strongest 10% of gradient on the MHC, Luminance 0 render
        vp.demosaic_method = DemosaicMethod::Mhc;
        vp.params.noise_luminance = 0.0;
        let base = window(&mut vp, fw, fh, *x, *y)?;
        let g = gradient(&luma(&base), SIZE, SIZE);
        let mut sorted: Vec<f32> = g.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let cut = sorted[sorted.len() * 9 / 10];
        let edge: Vec<bool> = g.iter().map(|v| *v >= cut && cut > 0.0).collect();
        let mut own: [Vec<Numbers>; 2] = [Vec::new(), Vec::new()];
        for &lum in &LUMINANCE {
            vp.params.noise_luminance = lum;
            let mut both = Vec::new();
            let nomatch = std::env::args().any(|a| a == "--nomatch");
            for (k, (method, amount)) in [(DemosaicMethod::Mhc, 0.5), (DemosaicMethod::Rcd, if nomatch { 0.0 } else { 0.5 })].into_iter().enumerate() {
                vp.demosaic_method = method;
                vp.rcd_match_amount = amount;
                let n = measure(&window(&mut vp, fw, fh, *x, *y)?, &edge);
                both.push(n.sharp);
                both.push(n.false_colour);
                both.push(n.maze);
                both.push(n.noise);
                own[k].push(n);
            }
            println!(
                "{:<8} {:>12} {:>5.0} | {:>7.3} {:>11.3} {:>7.3} {:>7.3}",
                kind,
                format!("({x},{y})"),
                lum * 100.0,
                both[4] / both[0],
                both[5] / both[1].max(1e-12),
                both[6] / both[2].max(1e-12),
                both[7] / both[3].max(1e-12)
            );
        }
        // what Luminance takes away, for each demosaic: the value at 60 over the value at 0
        for (k, name) in ["MHC", "RCD"].iter().enumerate() {
            let (a, b) = (&own[k][0], &own[k][2]);
            println!("         {name}: Luminance 60 leaves {:.2} of the noise, {:.2} of the sharpness, {:.2} of the false colour", b.noise / a.noise.max(1e-12), b.sharp / a.sharp.max(1e-12), b.false_colour / a.false_colour.max(1e-12));
        }
    }
    Ok(())
}
