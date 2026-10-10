//! #545: an HDR DNG through `decode_photo` and the viewport, next to the preview Lightroom embedded in it.
//!
//! Usage: cargo run --release -p storylight-pipeline --example hdr_dng_render -- <file.dng> <out-dir>

use std::path::Path;

use storylight_pipeline::{CancelFlag, Decoded, Viewport};

fn mean(rgb: &[u8]) -> f64 {
    rgb.iter().map(|&v| v as f64).sum::<f64>() / rgb.len() as f64
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = std::path::PathBuf::from(args.next().expect("usage: hdr_dng_render <dng> <out-dir>"));
    let out = std::path::PathBuf::from(args.next().expect("an output directory"));
    std::fs::create_dir_all(&out)?;

    let mut vp = Viewport::new_offscreen(1280, 800, wgpu::TextureFormat::Rgba8Unorm)?;
    let t = std::time::Instant::now();
    let Decoded::Image(d) = Viewport::decode_photo(&path, None, &CancelFlag::default(), true, vp.max_texture_side())? else {
        anyhow::bail!("not decoded as a linear picture");
    };
    println!("decode_photo {} ms, {}x{} (file {}x{})", t.elapsed().as_millis(), d.w, d.h, d.full_w, d.full_h);
    let t = std::time::Instant::now();
    vp.load_decoded_image(&d)?;
    println!("upload {} ms", t.elapsed().as_millis());
    vp.render()?;
    let img = vp.export_fit_rgb8(1024)?;
    println!("rendered {}x{} mean {:.1}", img.w, img.h, mean(&img.rgb));
    image::RgbImage::from_raw(img.w, img.h, img.rgb).unwrap().save(out.join("storylight.png"))?;

    let src = rawler::rawsource::RawSource::new(Path::new(&path))?;
    let dec = rawler::get_decoder(&src)?;
    if let Some(p) = dec.preview_image(&src, &rawler::decoders::RawDecodeParams::default())? {
        let rgb = p.to_rgb8();
        println!("embedded preview {}x{} mean {:.1}", rgb.width(), rgb.height(), mean(rgb.as_raw()));
        rgb.save(out.join("embedded.png"))?;
    }
    Ok(())
}
