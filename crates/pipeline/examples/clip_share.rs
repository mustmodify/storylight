//! #1020 E (measurement only, not for main): per raw, how much of a small fit draw is at white, to choose the "can clip" test. The draw is
//! `export_fit_rgb8(EDGE)` (default 1024) with the default edit. A = share of pixels with any channel >= 250. M = share of pixels at white that have
//! a pixel not at white within RADIUS (default 2): a clipped area's edge, where the fit view's averaging and 100%'s clipping differ.
//! Usage (through build.ps1): run --release -p storylight-pipeline --example clip_share -- <raw>...   (env EDGE=1024 RADIUS=2)

use storylight_pipeline::{CancelFlag, PipelineParams, Viewport};

fn main() -> anyhow::Result<()> {
    let edge: u32 = std::env::var("EDGE").ok().and_then(|v| v.parse().ok()).unwrap_or(1024);
    let radius: i64 = std::env::var("RADIUS").ok().and_then(|v| v.parse().ok()).unwrap_or(2);
    let mut vp = Viewport::new_offscreen(1600, 1600, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("file\tw\th\tshare_white\tshare_edge\tdraw_ms");
    for path in std::env::args().skip(1) {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let d = Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true)?;
        vp.load_decoded(&d)?;
        vp.params = PipelineParams::default();
        let _ = vp.export_fit_rgb8(edge)?; // once to settle, then timed
        let t = std::time::Instant::now();
        let img = vp.export_fit_rgb8(edge)?;
        let ms = t.elapsed().as_secs_f64() * 1e3;
        let (w, h) = (img.w as i64, img.h as i64);
        let white: Vec<bool> = img.rgb.chunks_exact(3).map(|p| p[0] >= 250 || p[1] >= 250 || p[2] >= 250).collect();
        let n_white = white.iter().filter(|&&b| b).count();
        let mut n_edge = 0usize;
        for y in 0..h {
            for x in 0..w {
                if !white[(y * w + x) as usize] {
                    continue;
                }
                let mut found = false;
                'o: for dy in -radius..=radius {
                    for dx in -radius..=radius {
                        let (xx, yy) = (x + dx, y + dy);
                        if xx >= 0 && yy >= 0 && xx < w && yy < h && !white[(yy * w + xx) as usize] {
                            found = true;
                            break 'o;
                        }
                    }
                }
                n_edge += found as usize;
            }
        }
        let total = (w * h) as f64;
        println!("{name}\t{w}\t{h}\t{:.5}\t{:.5}\t{ms:.1}", n_white as f64 / total, n_edge as f64 / total);
    }
    Ok(())
}
