//! #1001 (measurement only, not for main): is the MHC-against-RCD colour difference in a frame real, or the probe's? The same raw, the same
//! default parameters, drawn three ways: the app's fit render (half-resolution quads: no demosaic choice, each 2x2 quad is one pixel), and the
//! whole frame at full size with MHC and with RCD, each shrunk to the fit render's size (Lanczos3). Per picture: the mean R G B of the whole
//! frame, and of the "facade" (the pixels whose fit-render luma is 40..215 of 255 and not near-white). The fit render is the reference for what
//! the colour of an area is, because it interpolates nothing.
//!
//! Usage (through build.ps1): run --release -p storylight-pipeline --example facade_probe -- <raw>...

use storylight_pipeline::{CancelFlag, DemosaicMethod, PipelineParams, Viewport};

const FIT: u32 = 1600;

fn luma(p: &[u8]) -> f64 {
    0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64
}

fn means(rgb: &[u8], mask: Option<&[bool]>) -> ([f64; 3], usize) {
    let (mut s, mut n) = ([0f64; 3], 0usize);
    for (i, p) in rgb.chunks_exact(3).enumerate() {
        if mask.map_or(true, |m| m[i]) {
            for c in 0..3 {
                s[c] += p[c] as f64;
            }
            n += 1;
        }
    }
    ([s[0] / n.max(1) as f64, s[1] / n.max(1) as f64, s[2] / n.max(1) as f64], n)
}

fn main() -> anyhow::Result<()> {
    let mut vp = Viewport::new_offscreen(FIT, FIT, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("file\tpicture\tarea\tpixels\tR\tG\tB\tluma");
    for path in std::env::args().skip(1) {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let d = Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true)?;
        vp.load_decoded(&d)?;
        vp.params = PipelineParams::default();
        vp.demosaic_method = DemosaicMethod::Mhc;
        let fit = vp.export_fit_rgb8(FIT)?;
        let (w, h) = (fit.w, fit.h);
        let facade: Vec<bool> = fit.rgb.chunks_exact(3).map(|p| (40.0..215.0).contains(&luma(p)) && !(p[0] >= 250 && p[1] >= 250 && p[2] >= 250)).collect();
        let mut pics: Vec<(&str, Vec<u8>)> = vec![("fit", fit.rgb.clone())];
        for (label, m) in [("mhc", DemosaicMethod::Mhc), ("rcd", DemosaicMethod::Rcd)] {
            vp.demosaic_method = m;
            let full = vp.export_rgb8(2048, storylight_pipeline::EXPORT_TILE_MARGIN, &mut |_, _| true)?;
            let src = image::RgbImage::from_raw(full.w, full.h, full.rgb).expect("frame");
            let small = image::imageops::resize(&src, w, h, image::imageops::FilterType::Lanczos3);
            pics.push((label, small.into_raw()));
        }
        for (label, rgb) in &pics {
            for (area, mask) in [("whole", None), ("facade", Some(&facade[..]))] {
                let (m, n) = means(rgb, mask);
                println!("{name}\t{label}\t{area}\t{n}\t{:.1}\t{:.1}\t{:.1}\t{:.1}", m[0], m[1], m[2], 0.2126 * m[0] + 0.7152 * m[1] + 0.0722 * m[2]);
            }
        }
    }
    Ok(())
}
