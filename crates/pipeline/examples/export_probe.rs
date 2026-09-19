//! #84 measure-first (docs/design/export.md section 4), the CPU stages: how long a full-size
//! raw decode takes, and how long the `image` crate's JPEG encoder takes for a photo this
//! big, at quality 90, with and without an ICC profile attached. The GPU stages (per-tile
//! demosaic + render, readback) are measured by the exporter's own example once it exists.
//!
//!   cargo run -p storylight-pipeline --release --example export_probe -- <raw file> [reps=3]
//!
//! Reads the raw (read-only). The picture encoded is the camera's own full-size preview JPEG
//! decoded to RGB: photographic content, a little smaller than the sensor (the time is
//! scaled to the raw's pixel count).
use std::time::Instant;

use image::codecs::jpeg::JpegEncoder;
use image::ExtendedColorType;
use image::ImageEncoder;
use storylight_pipeline::{CancelFlag, Viewport};

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = std::path::PathBuf::from(args.next().expect("usage: export_probe <raw> [reps]"));
    let reps: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(3);

    for mapped in [true, false] {
        let t = Instant::now();
        let d = Viewport::decode_raw(&path, None, &CancelFlag::default(), mapped)?;
        let _keep = &d;
        println!("decode_raw (mapped={mapped}): {:.0} ms", t.elapsed().as_secs_f64() * 1e3);
    }

    let t = Instant::now();
    let (rgba, pw, ph) = storylight_ingest::preview_rgba8(&path.to_string_lossy())?;
    println!("preview decode: {:.0} ms, {pw}x{ph}", t.elapsed().as_secs_f64() * 1e3);
    let small: Vec<u8> = rgba.chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]]).collect();
    // The preview is smaller than the sensor: enlarge it (with noise added so the encoder
    // has sensor-like detail to code) to a 45 MP R5 frame, outside the timing.
    let (w, h) = (8280u32, 5520u32);
    let img = image::RgbImage::from_raw(pw, ph, small).unwrap();
    let mut big = image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle);
    let mut seed = 0x9e3779b9u32;
    for v in big.iter_mut() {
        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
        *v = v.saturating_add(((seed >> 24) as u8) % 5).saturating_sub(2);
    }
    let rgb = big.into_raw();
    let icc = vec![0u8; 3144]; // a profile's size; the content does not change the encoder's time
    for (label, with_icc) in [("no ICC", false), ("with a 3 KB ICC profile", true)] {
        let mut ms = Vec::new();
        let mut size = 0;
        for _ in 0..reps {
            let mut out = Vec::with_capacity(rgb.len() / 8);
            let t = Instant::now();
            let mut enc = JpegEncoder::new_with_quality(&mut out, 90);
            if with_icc {
                let _ = enc.set_icc_profile(icc.clone());
            }
            enc.write_image(&rgb, w, h, ExtendedColorType::Rgb8)?;
            ms.push(t.elapsed().as_secs_f64() * 1e3);
            size = out.len();
        }
        ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!(
            "JPEG q90 encode, {label}: median {:.0} ms for {:.1} MP ({:.0} ms per 45 MP), {:.1} MB",
            ms[ms.len() / 2],
            (w * h) as f64 / 1e6,
            ms[ms.len() / 2] * 45.0 / ((w * h) as f64 / 1e6),
            size as f64 / 1e6
        );
    }
    Ok(())
}
