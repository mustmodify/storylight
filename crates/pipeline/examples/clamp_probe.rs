//! #991 check 1, the mechanism on the raw: what clamping the sensor's noise at black does to dark flat patches, per colour.
//!
//! For each raw given: the dark, flat 32 x 32 photosite tiles of the active area (tile mean within 4 noise sigma of black up to 24 sigma above it,
//! and flat: the spread of its 8 x 8 block means no more than 1.3 times what noise alone gives), the five darkest. Per tile and colour (R, G, B; the two
//! greens together) the mean of the black-subtracted samples as they are ("signed", what noise reduction would see if the clamp came after it) and as
//! today's demosaic stores them (floored at zero), the noise (sd), and the two colour ratios R/G and B/G after white balance, each way.
//! A rectified floor (clamped mean above the signed mean) is the raised, tinted floor of LC #2598.
//!
//! Offline, on the raw only: no GPU, no renders. Usage (through build.ps1): run --release -p storylight-pipeline --example clamp_probe -- <raw>...

use rawler::decoders::RawDecodeParams;
use rawler::rawsource::RawSource;

const T: usize = 32;

fn main() -> anyhow::Result<()> {
    println!("file\ttile\tR_signed\tG_signed\tB_signed\tR_clamped\tG_clamped\tB_clamped\tsdR\tsdG\tsdB\tR/G_signed\tB/G_signed\tR/G_clamped\tB/G_clamped\twhite_minus_black");
    for path in std::env::args().skip(1) {
        let src = RawSource::new(std::path::Path::new(&path))?;
        let dec = rawler::get_decoder(&src)?;
        let raw = dec.raw_image(&src, &RawDecodeParams::default(), false)?;
        let rawler::RawImageData::Integer(px) = &raw.data else { continue };
        let (w, h) = (raw.width, raw.height);
        let (ax, ay, aw, ah) = match raw.active_area.or(raw.crop_area) {
            Some(a) => (a.p.x, a.p.y, a.d.w, a.d.h),
            None => (0, 0, w, h),
        };
        let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0) as f64;
        let white = raw.whitelevel.0.first().copied().unwrap_or(16383) as f64;
        let wbc = raw.wb_coeffs;
        let (wr, wg, wbl) = (wbc[0] as f64, wbc[1].max(1e-3) as f64, wbc[2] as f64);
        let gains = [wr / wg, 1.0, wbl / wg];
        // tiles
        let mut found: Vec<(f64, [f64; 3], [f64; 3], [f64; 3], usize, usize)> = Vec::new();
        let mut by = ay;
        while by + T <= (ay + ah).min(h) {
            let mut bx = ax;
            while bx + T <= (ax + aw).min(w) {
                let mut sum = [0.0f64; 3];
                let mut sumc = [0.0f64; 3];
                let mut sq = [0.0f64; 3];
                let mut n = [0usize; 3];
                let mut blocks = Vec::new();
                for y in by..by + T {
                    for x in bx..bx + T {
                        let c = match raw.camera.cfa.color_at(y % 2, x % 2) {
                            0 => 0,
                            2 => 2,
                            _ => 1,
                        };
                        let v = px[y * w + x] as f64 - black;
                        sum[c] += v;
                        sumc[c] += v.max(0.0);
                        sq[c] += v * v;
                        n[c] += 1;
                    }
                }
                for by8 in (0..T).step_by(8) {
                    for bx8 in (0..T).step_by(8) {
                        let mut s = 0.0;
                        for y in 0..8 {
                            for x in 0..8 {
                                s += px[(by + by8 + y) * w + bx + bx8 + x] as f64 - black;
                            }
                        }
                        blocks.push(s / 64.0);
                    }
                }
                let mean: [f64; 3] = std::array::from_fn(|c| sum[c] / n[c].max(1) as f64);
                let meanc: [f64; 3] = std::array::from_fn(|c| sumc[c] / n[c].max(1) as f64);
                let sd: [f64; 3] = std::array::from_fn(|c| (sq[c] / n[c].max(1) as f64 - mean[c] * mean[c]).max(0.0).sqrt());
                let all = (mean[0] + 2.0 * mean[1] + mean[2]) / 4.0;
                let sdm = (sd[0] + sd[1] + sd[2]) / 3.0;
                let bm = blocks.iter().sum::<f64>() / blocks.len() as f64;
                let bsd = (blocks.iter().map(|b| (b - bm).powi(2)).sum::<f64>() / blocks.len() as f64).sqrt();
                // block of 64 samples: noise alone gives sd / 8
                let flat = bsd <= 1.3 * sdm / 8.0;
                if sdm > 0.3 && all >= -4.0 * sdm / 4.0 && all <= 24.0 * sdm / 4.0 && flat {
                    found.push((all, mean, meanc, sd, bx, by));
                }
                bx += T;
            }
            by += T;
        }
        found.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
        // the five darkest, spread out: skip a tile whose neighbour in the list is adjacent
        let name = std::path::Path::new(&path).file_name().and_then(|n| n.to_str()).unwrap_or("?");
        let mut taken: Vec<(usize, usize)> = Vec::new();
        for (_, m, mc, sd, bx, by) in found {
            if taken.iter().any(|(x, y)| x.abs_diff(bx) < 4 * T && y.abs_diff(by) < 4 * T) {
                continue;
            }
            taken.push((bx, by));
            let ratio = |v: &[f64; 3]| ((v[0] * gains[0]) / (v[1] * gains[1]).max(1e-9), (v[2] * gains[2]) / (v[1] * gains[1]).max(1e-9));
            let (rs, bs) = ratio(&m);
            let (rc, bc) = ratio(&mc);
            println!(
                "{name}\t{bx},{by}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{:.2}\t{rs:.3}\t{bs:.3}\t{rc:.3}\t{bc:.3}\t{:.0}",
                m[0], m[1], m[2], mc[0], mc[1], mc[2], sd[0], sd[1], sd[2], white - black
            );
            if taken.len() == 5 {
                break;
            }
        }
    }
    Ok(())
}
