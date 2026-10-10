//! #712: a blended multiple exposure through the viewport, next to Lightroom's export of it: the mean of each channel.
//!
//! Usage: cargo run --release -p storylight-pipeline --example multiexp_render -- <raw> <lightroom.jpg> <out-dir>

use storylight_pipeline::{CancelFlag, Viewport};

fn means(rgb: &[u8]) -> [f64; 3] {
    let mut s = [0f64; 3];
    for p in rgb.chunks_exact(3) {
        for c in 0..3 {
            s[c] += p[c] as f64;
        }
    }
    let n = (rgb.len() / 3) as f64;
    [s[0] / n, s[1] / n, s[2] / n]
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let raw = std::path::PathBuf::from(args.next().expect("usage: multiexp_render <raw> <lr.jpg> <out-dir>"));
    let lr = std::path::PathBuf::from(args.next().expect("the Lightroom export"));
    let out = std::path::PathBuf::from(args.next().expect("an output directory"));
    std::fs::create_dir_all(&out)?;
    let facts = storylight_ingest::capture::read_exif(&raw);
    println!("read_exif multi_exposure: {:?}", facts.map(|f| f.multi_exposure));
    let mut vp = Viewport::new_offscreen(1280, 800, wgpu::TextureFormat::Rgba8Unorm)?;
    vp.load_image(&raw)?;
    vp.render()?;
    let img = vp.export_fit_rgb8(1024)?;
    let m = means(&img.rgb);
    println!("storylight {}x{} mean R {:.1} G {:.1} B {:.1}  (R/G {:.3}, B/G {:.3})", img.w, img.h, m[0], m[1], m[2], m[0] / m[1], m[2] / m[1]);
    image::RgbImage::from_raw(img.w, img.h, img.rgb).unwrap().save(out.join("storylight.png"))?;
    let lrimg = image::open(&lr)?.resize_exact(img.w, img.h, image::imageops::FilterType::Triangle).to_rgb8();
    let l = means(lrimg.as_raw());
    println!("lightroom  {}x{} mean R {:.1} G {:.1} B {:.1}  (R/G {:.3}, B/G {:.3})", lrimg.width(), lrimg.height(), l[0], l[1], l[2], l[0] / l[1], l[2] / l[1]);
    lrimg.save(out.join("lightroom.png"))?;
    let _ = CancelFlag::default();
    Ok(())
}
