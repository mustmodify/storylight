//! #991 check 3: is the file's stated white level where the sensor really clips?
//!
//! For each raw file given: the stated white level, then per colour (R, G, B; the two greens together) the top of the active area's
//! values: the maximum, the 99.9th and 99th percentiles, how many samples sit AT the stated level, how many are ABOVE it, and the pile-up point:
//! the most common value among the top 1% (a sensor that clips piles its samples up at one value, which may be below or above the stated one).
//!
//! Usage: run through build.ps1: run --release -p storylight-pipeline --example white_probe -- <raw>...

use rawler::decoders::RawDecodeParams;
use rawler::rawsource::RawSource;
use std::collections::HashMap;

fn main() -> anyhow::Result<()> {
    for path in std::env::args().skip(1) {
        let src = RawSource::new(std::path::Path::new(&path))?;
        let dec = rawler::get_decoder(&src)?;
        let raw = dec.raw_image(&src, &RawDecodeParams::default(), false)?;
        let rawler::RawImageData::Integer(px) = &raw.data else {
            println!("{path}\ta float raw");
            continue;
        };
        let (w, h) = (raw.width, raw.height);
        let (ax, ay, aw, ah) = match raw.active_area.or(raw.crop_area) {
            Some(a) => (a.p.x, a.p.y, a.d.w, a.d.h),
            None => (0, 0, w, h),
        };
        let stated: Vec<u32> = raw.whitelevel.0.iter().map(|&v| v as u32).collect();
        let mut by_colour: [Vec<u16>; 3] = [Vec::new(), Vec::new(), Vec::new()];
        for y in ay..(ay + ah).min(h) {
            for x in ax..(ax + aw).min(w) {
                let c = raw.camera.cfa.color_at(y % 2, x % 2);
                // rawler: 0 R, 1 G, 2 B (G2 as 3)
                let slot = match c {
                    0 => 0,
                    2 => 2,
                    _ => 1,
                };
                by_colour[slot].push(px[y * w + x]);
            }
        }
        let white = stated.first().copied().unwrap_or(0);
        for (slot, name) in ["R", "G", "B"].iter().enumerate() {
            let v = &mut by_colour[slot];
            v.sort_unstable();
            let n = v.len();
            if n == 0 {
                continue;
            }
            let at = |q: f64| v[((n - 1) as f64 * q).round() as usize];
            let top = &v[n - n / 100..];
            let mut freq: HashMap<u16, usize> = HashMap::new();
            for &s in top {
                *freq.entry(s).or_insert(0) += 1;
            }
            let (mode, mode_n) = freq.iter().max_by_key(|(val, c)| (**c, **val)).map(|(a, b)| (*a, *b)).unwrap_or((0, 0));
            let at_white = v.iter().filter(|&&s| s as u32 == white).count();
            let above = v.iter().filter(|&&s| s as u32 > white).count();
            println!(
                "{path}\t{name}\tstated {white}\tmax {}\tp99.9 {}\tp99 {}\tat_stated {at_white}\tabove_stated {above}\tpileup_value {mode}\tpileup_count {mode_n}\tof_top1% {}",
                v[n - 1],
                at(0.999),
                at(0.99),
                top.len()
            );
        }
    }
    Ok(())
}
