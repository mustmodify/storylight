//! #712 step 0: is a blended multiple-exposure frame's black level higher than its metadata says?
//!
//! For each raw file given: the metadata black and white levels, then per CFA site (the four positions of the 2x2
//! quad, named by the colour there) the mean and spread of the masked optical-black border (the left and top strips
//! outside the active area, kept a few pixels away from its edge) and the 0.1% / 99.9% percentiles of the active area.
//!
//! Usage: cargo run --release -p storylight-pipeline --example black_probe -- <raw>...

use rawler::decoders::RawDecodeParams;
use rawler::rawsource::RawSource;

/// Pixels kept clear of the active area's edge and of the sensor's own edge: both bleed.
const MARGIN: usize = 8;

fn mean_sd(v: &[u16]) -> (f64, f64) {
    if v.is_empty() {
        return (f64::NAN, f64::NAN);
    }
    let n = v.len() as f64;
    let m = v.iter().map(|&x| x as f64).sum::<f64>() / n;
    let var = v.iter().map(|&x| (x as f64 - m).powi(2)).sum::<f64>() / n;
    (m, var.sqrt())
}

fn percentile(sorted: &[u16], q: f64) -> u16 {
    if sorted.is_empty() {
        return 0;
    }
    sorted[((sorted.len() - 1) as f64 * q).round() as usize]
}

fn main() -> anyhow::Result<()> {
    for path in std::env::args().skip(1) {
        println!("== {path}");
        let src = RawSource::new(std::path::Path::new(&path))?;
        let dec = rawler::get_decoder(&src)?;
        let raw = dec.raw_image(&src, &RawDecodeParams::default(), false)?;
        let rawler::RawImageData::Integer(px) = &raw.data else {
            println!("  a float raw");
            continue;
        };
        let (w, h) = (raw.width, raw.height);
        let active = raw.active_area.or(raw.crop_area);
        println!("  plane {w}x{h} cpp {} active {:?} crop {:?}", raw.cpp, raw.active_area, raw.crop_area);
        println!("  metadata black {:?} white {:?}", raw.blacklevel.levels.iter().map(|b| b.as_f32()).collect::<Vec<_>>(), raw.whitelevel.0);
        let Some(a) = active else {
            println!("  no active area: no masked border to measure");
            continue;
        };
        let (ax, ay, aw, ah) = (a.p.x, a.p.y, a.d.w, a.d.h);
        println!("  active area x {ax} y {ay} {aw}x{ah}");
        for site in 0..4 {
            let (sy, sx) = (site / 2, site % 2);
            let colour = raw.camera.cfa.color_at(sy, sx);
            let mut masked: Vec<u16> = Vec::new();
            // The left strip beside the active rows, and the top strip above the active columns.
            for y in ay..(ay + ah).min(h) {
                if y % 2 != sy {
                    continue;
                }
                for x in (MARGIN..ax.saturating_sub(MARGIN)).filter(|x| x % 2 == sx) {
                    masked.push(px[y * w + x]);
                }
            }
            for y in (MARGIN..ay.saturating_sub(MARGIN)).filter(|y| y % 2 == sy) {
                for x in (ax..(ax + aw).min(w)).filter(|x| x % 2 == sx) {
                    masked.push(px[y * w + x]);
                }
            }
            let mut act: Vec<u16> = Vec::with_capacity(aw * ah / 4);
            for y in (ay..(ay + ah).min(h)).filter(|y| y % 2 == sy) {
                for x in (ax..(ax + aw).min(w)).filter(|x| x % 2 == sx) {
                    act.push(px[y * w + x]);
                }
            }
            act.sort_unstable();
            let (m, sd) = mean_sd(&masked);
            println!(
                "  site ({sy},{sx}) colour {colour}: masked n={:<8} mean {m:>8.2} sd {sd:>6.2} | active p0.1 {:>5} p50 {:>5} p99.9 {:>5} max {:>5}",
                masked.len(),
                percentile(&act, 0.001),
                percentile(&act, 0.5),
                percentile(&act, 0.999),
                act.last().copied().unwrap_or(0),
            );
        }
    }
    Ok(())
}
