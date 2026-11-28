//! #991 check 2, step 1: pin today's output before the test-only base switch exists. For each raw given, render the fit picture (1600 px) at default
//! settings, Highlights -100 and Shadows +100, and print an FNV-1a hash of each picture's bytes. Run before the switch is added and after it, with
//! the switch off: the lines must be identical. Reads the raw only. Measurement tool, not for main.
//!
//! Usage (through build.ps1): run --release -p storylight-pipeline --example base_pin -- <raw>...

use storylight_pipeline::{CancelFlag, DecodedImage, PipelineParams, Samples, Viewport};

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn main() -> anyhow::Result<()> {
    let mut vp = Viewport::new_offscreen(1600, 1600, wgpu::TextureFormat::Rgba8Unorm)?;
    for path in std::env::args().skip(1) {
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?").to_string();
        let d = Viewport::decode_raw(std::path::Path::new(&path), None, &CancelFlag::default(), true)?;
        vp.load_decoded(&d)?;
        let mut line = name;
        for (label, hi, sh) in [("default", 0.0, 0.0), ("highlights-100", -1.0, 0.0), ("shadows+100", 0.0, 1.0)] {
            vp.params = PipelineParams { highlights: hi, shadows: sh, ..PipelineParams::default() };
            let img = vp.export_fit_rgb8(1600)?;
            line.push_str(&format!("\t{label}={:016x}", fnv(&img.rgb)));
        }
        // the non-raw path (the one the base acts on): the default fit picture fed back as an 8-bit image
        vp.params = PipelineParams::default();
        let fit = vp.export_fit_rgb8(1600)?;
        let mut rgba = Vec::with_capacity((fit.w * fit.h * 4) as usize);
        for p in fit.rgb.chunks_exact(3) {
            rgba.extend_from_slice(&[p[0], p[1], p[2], 255]);
        }
        let di = DecodedImage { samples: Samples::Rgba8(rgba), w: fit.w, h: fit.h, full_w: fit.w, full_h: fit.h, orientation: 1, decode_ms: 0.0 };
        vp.load_decoded_image(&di)?;
        for (label, hi, sh) in [("jpg-highlights-100", -1.0, 0.0), ("jpg-shadows+100", 0.0, 1.0)] {
            vp.params = PipelineParams { highlights: hi, shadows: sh, ..PipelineParams::default() };
            let img = vp.export_fit_rgb8(1600)?;
            line.push_str(&format!("\t{label}={:016x}", fnv(&img.rgb)));
        }
        println!("{line}");
    }
    Ok(())
}
