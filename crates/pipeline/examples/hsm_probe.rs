//! Is Adobe Standard's ForwardMatrix deliberately tame, with the HueSatMap
//! supplying the saturation? Dump the saturation scales to find out.
use rawler::formats::tiff::{reader::TiffReader, GenericTiffReader, Value};
use rawler::tags::DngTag;
fn main() -> anyhow::Result<()> {
    let p = std::env::args().nth(1).expect("usage: hsm_probe <dcp>");
    let mut f = std::fs::File::open(&p)?;
    let t = GenericTiffReader::new(&mut f, 0, 0, None, &[]).map_err(|e| anyhow::anyhow!("{e:?}"))?;
    let ifd = t.root_ifd();
    let dims: Vec<u32> = match ifd.get_entry(DngTag::ProfileHueSatMapDims).map(|e| &e.value) {
        Some(Value::Long(v)) => v.clone(), _ => vec![],
    };
    let data: Vec<f32> = match ifd.get_entry(DngTag::ProfileHueSatMapData1).map(|e| &e.value) {
        Some(Value::Float(v)) => v.clone(), _ => vec![],
    };
    println!("dims={dims:?} entries={}", data.len() / 3);
    if data.is_empty() { println!("no hue/sat map"); return Ok(()) }
    let (mut smin, mut smax, mut vmin, mut vmax) = (f32::MAX, f32::MIN, f32::MAX, f32::MIN);
    let (mut hmin, mut hmax) = (f32::MAX, f32::MIN);
    for c in data.chunks_exact(3) {
        hmin = hmin.min(c[0]); hmax = hmax.max(c[0]);
        smin = smin.min(c[1]); smax = smax.max(c[1]);
        vmin = vmin.min(c[2]); vmax = vmax.max(c[2]);
    }
    println!("hue shift  min {hmin:.3} max {hmax:.3}  (degrees)");
    println!("sat scale  min {smin:.3} max {smax:.3}");
    println!("val scale  min {vmin:.3} max {vmax:.3}");
    // The universal invariant per the adversarial check: valScale == 1 at s=0.
    let (h, s) = (dims[0] as usize, dims[1] as usize);
    let mut bad = 0;
    for hi in 0..h { let i = (hi * s) * 3; if (data[i + 2] - 1.0).abs() > 1e-6 { bad += 1 } }
    println!("valScale != 1 at saturation index 0: {bad} of {h} hue slices");
    Ok(())
}
