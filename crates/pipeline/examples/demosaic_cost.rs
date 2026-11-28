//! #1001 step 1: what each place that picks a demosaic costs with MHC and with RCD (release, this GPU). Measurement tool, not for main.
//!
//! For each raw given: (a) the 100% window render (demosaic of the window plus the display pass) at 512 x 512, 1024 x 1024 and 1920 x 1080 photosites,
//! the rect shifted by a few photosites every run so each one builds a new window (the median of 15 runs, ms); (b) one full-size export
//! (2048 px tiles, the app's margin, as the app's export draws them) and one export of the same frame as a fit render (half-resolution quads, no MHC at all),
//! (c) the frame's size. Both methods in turn, the order swapped between raws so a warm cache does not favour one.
//!
//! Usage (through build.ps1): run --release -p storylight-pipeline --example demosaic_cost -- <raw>...

use storylight_pipeline::{CancelFlag, DemosaicMethod, PipelineParams, Viewport, EXPORT_TILE_MARGIN};

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() -> anyhow::Result<()> {
    let mut vp = Viewport::new_offscreen(2560, 2560, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("file\tmegapixels\tmethod\twin512_ms\twin1024_ms\twin1920x1080_ms\tfull_export_ms\tfit2560_ms");
    for (k, path) in std::env::args().skip(1).enumerate() {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let d = Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true)?;
        vp.load_decoded(&d)?;
        vp.params = PipelineParams::default();
        let (fw, fh) = vp.export_frame_size().expect("frame");
        let order = if k % 2 == 0 { [DemosaicMethod::Mhc, DemosaicMethod::Rcd] } else { [DemosaicMethod::Rcd, DemosaicMethod::Mhc] };
        for m in order {
            vp.demosaic_method = m;
            let mut win = |w: u32, h: u32, vp: &mut Viewport| -> anyhow::Result<f64> {
                let mut t = Vec::new();
                for i in 0..16u32 {
                    let (x, y) = (0.3 + 0.0001 * i as f32, 0.3 + 0.00007 * i as f32);
                    let s = std::time::Instant::now();
                    vp.export_window_rgb8([x, y, w as f32 / fw as f32, h as f32 / fh as f32])?;
                    if i > 0 {
                        t.push(s.elapsed().as_secs_f64() * 1000.0);
                    }
                }
                Ok(median(t))
            };
            let (a, b, c) = (win(512, 512, &mut vp)?, win(1024, 1024, &mut vp)?, win(1920, 1080, &mut vp)?);
            let s = std::time::Instant::now();
            let _ = vp.export_rgb8(2048, EXPORT_TILE_MARGIN, &mut |_, _| true)?;
            let full = s.elapsed().as_secs_f64() * 1000.0;
            let s = std::time::Instant::now();
            let _ = vp.export_fit_rgb8(2560)?;
            let fit = s.elapsed().as_secs_f64() * 1000.0;
            println!("{name}\t{:.1}\t{m:?}\t{a:.2}\t{b:.2}\t{c:.2}\t{full:.0}\t{fit:.1}", (fw as f64 * fh as f64) / 1e6);
        }
    }
    Ok(())
}
