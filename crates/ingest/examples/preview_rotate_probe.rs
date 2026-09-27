//! #345: what turning the preview after shrinking or cropping it saves on a portrait frame. Read only.
//!
//!   cargo run -p storylight-ingest --example preview_rotate_probe --release -- <photo>...
//!
//! Per photo, medians of five runs (ms) of the instant preview (`preview_rgba8`) and of the loupe crop
//! (`preview_crop_rgb`) against what they did before: turn the whole frame first (`preview_rgb_full`), then shrink or
//! crop. The decode is in both; the difference is the rotation and its second full-size buffer.

use std::time::Instant;

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn time<T>(runs: usize, mut f: impl FnMut() -> T) -> f64 {
    median((0..runs).map(|_| {
        let t = Instant::now();
        std::hint::black_box(f());
        t.elapsed().as_secs_f64() * 1000.0
    }).collect())
}

fn main() {
    println!("{:<34} {:>5} | {:>9} {:>9} | {:>9} {:>9}", "photo", "orient", "view old", "view new", "crop old", "crop new");
    for p in std::env::args().skip(1) {
        let o = storylight_ingest::orientation_of(std::path::Path::new(&p));
        // warm the file once so none of the runs pays the disk
        let _ = storylight_ingest::preview_rgb_full(&p);
        let view_old = time(5, || {
            let rgb = storylight_ingest::preview_rgb_full(&p).unwrap();
            let d = image::DynamicImage::ImageRgb8(rgb);
            if d.width().max(d.height()) > 2048 { d.thumbnail(2048, 2048).into_rgba8() } else { d.into_rgba8() }
        });
        let view_new = time(5, || storylight_ingest::preview_rgba8(&p).unwrap());
        let crop_old = time(5, || {
            let rgb = storylight_ingest::preview_rgb_full(&p).unwrap();
            storylight_ingest::crop_rgb(&rgb, 0.5, 0.5, 512)
        });
        let crop_new = time(5, || storylight_ingest::preview_crop_rgb(&p, 0.5, 0.5, 512).unwrap());
        let name = std::path::Path::new(&p).file_name().unwrap().to_string_lossy().into_owned();
        println!("{name:<34} {o:>6} | {view_old:>9.0} {view_new:>9.0} | {crop_old:>9.0} {crop_new:>9.0}");
    }
}
