//! #545: what the pinned rawler returns for a Lightroom HDR DNG (cpp 3, float, scene-linear).
//!
//! Usage: cargo run --release -p storylight-pipeline --example hdr_dng_probe -- <file.dng>

use rawler::decoders::RawDecodeParams;
use rawler::rawsource::RawSource;

fn main() -> anyhow::Result<()> {
    let path = std::env::args().nth(1).expect("usage: hdr_dng_probe <dng>");
    let src = RawSource::new(std::path::Path::new(&path))?;
    let dec = rawler::get_decoder(&src)?;
    let t = std::time::Instant::now();
    let raw = dec.raw_image(&src, &RawDecodeParams::default(), false)?;
    println!("decoded in {:.0} ms", t.elapsed().as_secs_f64() * 1000.0);
    println!("{}x{} cpp {} bps {} whitelevel {:?} blacklevel {:?}", raw.width, raw.height, raw.cpp, raw.bps, raw.whitelevel, raw.blacklevel);
    println!("camera {} {} cfa {:?} wb {:?}", raw.clean_make, raw.clean_model, raw.camera.cfa, raw.wb_coeffs);
    println!("orientation {:?} active_area {:?} crop_area {:?}", raw.orientation, raw.active_area, raw.crop_area);
    match &raw.data {
        rawler::RawImageData::Float(d) => {
            let n = d.len();
            let (mut lo, mut hi, mut neg) = (f32::MAX, f32::MIN, 0usize);
            for &v in d {
                lo = lo.min(v);
                hi = hi.max(v);
                neg += (v < 0.0) as usize;
            }
            println!("float, {n} samples, min {lo} max {hi}, negatives {neg}");
        }
        rawler::RawImageData::Integer(d) => println!("integer, {} samples", d.len()),
    }
    let tags: Vec<_> = raw.dng_tags.keys().collect();
    println!("dng tags {tags:?}");
    Ok(())
}
