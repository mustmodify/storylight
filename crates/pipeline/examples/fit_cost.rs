//! #1020 step 2 (measurement only, not for main): what a fit-view draw costs at growing sizes. The display pass over the working image at
//! `long_edge` pixels: render + readback (the readback includes the wait for the GPU), median of 15, per size. The marginal cost per megapixel is what
//! the options in the plan are priced with (supersampling = N x the draw; developing at working-image size = the draw at 4096).
//!
//! Usage (through build.ps1): run --release -p storylight-pipeline --example fit_cost -- <raw>...

use storylight_pipeline::{CancelFlag, DemosaicMethod, PipelineParams, Viewport};

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() -> anyhow::Result<()> {
    let mut vp = Viewport::new_offscreen(1600, 1600, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("file\tlong_edge\tpixels_mp\trender_ms\treadback_ms\ttotal_ms\ttotal_ms_per_mp");
    for path in std::env::args().skip(1) {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let d = Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true)?;
        vp.load_decoded(&d)?;
        vp.params = PipelineParams::default();
        vp.demosaic_method = DemosaicMethod::Mhc;
        for long in [800u32, 1600, 2400, 3200, 4096] {
            let _ = vp.export_fit_rgb8(long)?; // warm: the target, the pipelines
            let (mut r, mut b, mut mp) = (Vec::new(), Vec::new(), 0.0);
            for _ in 0..15 {
                let f = vp.export_fit_rgb8(long)?;
                r.push(f.times.render_ms);
                b.push(f.times.readback_ms);
                mp = f.w as f64 * f.h as f64 / 1e6;
            }
            // GPU-only: K draws back to back, then one draw + readback; the slope in K is one draw's GPU time (what a slider move costs the Develop view, which has no readback)
            let time_k = |vp: &mut Viewport, k: usize| -> anyhow::Result<f64> {
                let t = std::time::Instant::now();
                for _ in 0..k {
                    vp.render()?;
                }
                let _ = vp.export_fit_rgb8(long)?;
                Ok(t.elapsed().as_secs_f64() * 1e3)
            };
            let t1 = median((0..7).map(|_| time_k(&mut vp, 1)).collect::<anyhow::Result<Vec<_>>>()?);
            let t41 = median((0..7).map(|_| time_k(&mut vp, 41)).collect::<anyhow::Result<Vec<_>>>()?);
            println!("GPU\t{name}\t{long}\t{mp:.2} MP\tdraw_gpu_ms={:.2}", (t41 - t1) / 40.0);
            let (r, b) = (median(r), median(b));
            println!("{name}\t{long}\t{mp:.2}\t{r:.2}\t{b:.2}\t{:.2}\t{:.2}", r + b, (r + b) / mp);
        }
    }
    Ok(())
}
