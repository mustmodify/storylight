//! #1000 step 1 (measure only): is a Canon R5 raw still LINEAR between its stated white level and the sensor's real top (16383)?
//!
//! Method. In a smooth highlight (the same scene colour on every side), the ratios R/G and B/G of a pixel quad do not depend on how bright the
//! quad is, as long as all three channels respond linearly. The green channel clips first in daylight (it is the most sensitive), so if the
//! response compresses above the stated white, R/G and B/G, measured in bins of G, change across it. For each frame this takes the quads
//! whose neighbourhood is smooth (3x3 quads within 12% of each other, the two greens within 4%) and whose red and blue are themselves below
//! the stated white (so they are real readings), bins them by G (500 raw steps), and writes each bin's count and median ratios. The analysis
//! then compares, WITHIN a frame, a bin above the stated white with a reference bin below it, so the scene's colour cancels.
//!
//! Env: LINEAR_PROBE_FILES = a text file, one raw path per line; LINEAR_PROBE_OUT = the TSV to write (appended); LINEAR_PROBE_RANGE = "a..b"
//! the lines to do. Without LINEAR_PROBE_OUT the test does nothing, so it costs the normal suite nothing. Reads the raws; never writes them.

use rawler::decoders::RawDecodeParams;
use rawler::rawsource::RawSource;
use std::io::Write;

const BIN: u32 = 500;
const LO: u32 = 6000;
const HI: u32 = 16384;

fn median(v: &mut [f32]) -> f32 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

#[test]
fn linear_probe() {
    let Ok(out) = std::env::var("LINEAR_PROBE_OUT") else { return };
    let files = std::fs::read_to_string(std::env::var("LINEAR_PROBE_FILES").expect("LINEAR_PROBE_FILES")).unwrap();
    let lines: Vec<&str> = files.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    let (a, b) = match std::env::var("LINEAR_PROBE_RANGE") {
        Ok(r) => {
            let (x, y) = r.split_once("..").unwrap();
            (x.parse::<usize>().unwrap(), y.parse::<usize>().unwrap().min(lines.len()))
        }
        Err(_) => (0, lines.len()),
    };
    let mut tsv = std::fs::OpenOptions::new().create(true).append(true).open(&out).unwrap();
    for path in &lines[a..b] {
        let Ok(src) = RawSource::new(std::path::Path::new(path)) else { continue };
        let Ok(dec) = rawler::get_decoder(&src) else { continue };
        let Ok(raw) = dec.raw_image(&src, &RawDecodeParams::default(), false) else { continue };
        let rawler::RawImageData::Integer(px) = &raw.data else { continue };
        let iso = dec.raw_metadata(&src, &RawDecodeParams::default()).ok().and_then(|m| m.exif.iso_speed.or(m.exif.iso_speed_ratings.map(u32::from))).unwrap_or(0);
        let (w, h) = (raw.width, raw.height);
        let (ax, ay, aw, ah) = match raw.active_area.or(raw.crop_area) {
            Some(r) => (r.p.x, r.p.y, r.d.w, r.d.h),
            None => (0, 0, w, h),
        };
        let stated = raw.whitelevel.0.first().copied().unwrap_or(0);
        let black = raw.blacklevel.levels.first().map(|b| b.as_f32()).unwrap_or(0.0);
        // where in a 2x2 block are R, B and the two greens
        let (mut r_at, mut b_at, mut g_at) = ((0, 0), (0, 0), Vec::new());
        for dy in 0..2 {
            for dx in 0..2 {
                match raw.camera.cfa.color_at((ay + dy) % 2, (ax + dx) % 2) {
                    0 => r_at = (dy, dx),
                    2 => b_at = (dy, dx),
                    _ => g_at.push((dy, dx)),
                }
            }
        }
        let (qw, qh) = (aw / 2, ah / 2);
        let at = |qy: usize, qx: usize, (dy, dx): (usize, usize)| px[(ay + qy * 2 + dy) * w + ax + qx * 2 + dx] as f32;
        // the quad grid: G (black taken off) of every quad
        let mut gq = vec![0f32; qw * qh];
        for qy in 0..qh {
            for qx in 0..qw {
                gq[qy * qw + qx] = (at(qy, qx, g_at[0]) + at(qy, qx, g_at[1])) * 0.5 - black;
            }
        }
        let nb = ((HI - LO) / BIN) as usize;
        let mut rg: Vec<Vec<f32>> = vec![Vec::new(); nb];
        let mut bg: Vec<Vec<f32>> = vec![Vec::new(); nb];
        let mut gg: Vec<Vec<f32>> = vec![Vec::new(); nb];
        let valid_max = stated as f32 - 300.0;
        for qy in 1..qh - 1 {
            for qx in 1..qw - 1 {
                let g1 = at(qy, qx, g_at[0]);
                let g2 = at(qy, qx, g_at[1]);
                let gmean = (g1 + g2) * 0.5;
                if gmean < LO as f32 || g1 > 16380.0 || g2 > 16380.0 {
                    continue;
                }
                let (gb1, gb2) = (g1 - black, g2 - black);
                let gm = (gb1 + gb2) * 0.5;
                if gm <= 0.0 || (gb1 - gb2).abs() / gm > 0.04 {
                    continue;
                }
                let (r, bl) = (at(qy, qx, r_at), at(qy, qx, b_at));
                if r > valid_max || bl > valid_max || r <= black + 50.0 || bl <= black + 50.0 {
                    continue;
                }
                let mut lo = f32::MAX;
                let mut hi = 0f32;
                for dy in 0..3 {
                    for dx in 0..3 {
                        let v = gq[(qy + dy - 1) * qw + qx + dx - 1];
                        lo = lo.min(v);
                        hi = hi.max(v);
                    }
                }
                if lo <= 0.0 || hi / lo > 1.12 {
                    continue;
                }
                let bi = ((gmean as u32 - LO) / BIN) as usize;
                if bi >= nb {
                    continue;
                }
                rg[bi].push((r - black) / gm);
                bg[bi].push((bl - black) / gm);
                gg[bi].push(gb1 / gb2);
            }
        }
        for bi in 0..nb {
            if rg[bi].len() >= 50 {
                writeln!(
                    tsv,
                    "{path}\t{iso}\t{stated}\t{black}\t{}\t{}\t{:.5}\t{:.5}\t{:.5}",
                    LO + bi as u32 * BIN,
                    rg[bi].len(),
                    median(&mut rg[bi]),
                    median(&mut bg[bi]),
                    median(&mut gg[bi])
                )
                .unwrap();
            }
        }
        tsv.flush().unwrap();
    }
}
