//! HDR WP6: what a merged float plane costs in each candidate output format.
//! Not product code. Read-only on its input; writes nothing.
//!
//! ```text
//! cargo run -p storylight-pipeline --release --example hdr_format_probe -- <merged.dng>
//! ```
//!
//! Prints the size and the compress time of the plane as 32-bit float and as half float, raw and
//! Deflate (the zlib stream a DNG Deflate strip holds) with and without the TIFF floating-point
//! predictor (predictor 3), and the half float's error: in the values themselves, and in the
//! display codes of the deep shadows lifted by +4 EV in Develop.

use std::io::Write;
use std::path::Path;
use std::time::Instant;

use flate2::write::ZlibEncoder;
use flate2::Compression;
use rawler::RawImageData;
use rayon::prelude::*;

/// Rows per strip: a DNG writes Deflate in strips (or tiles), each compressed on its own.
const STRIP_ROWS: usize = 64;

/// The TIFF floating-point predictor (predictor 3) for one row of `word`-byte samples: the bytes
/// of every sample are regrouped by significance (most significant first), then each byte is
/// replaced by its difference from the one before.
fn predict_row(row: &[u8], word: usize, out: &mut Vec<u8>) {
    let n = row.len() / word;
    let start = out.len();
    out.resize(start + row.len(), 0);
    for x in 0..n {
        for k in 0..word {
            // The samples are little endian in memory; the plane order is big endian.
            out[start + k * n + x] = row[x * word + (word - 1 - k)];
        }
    }
    for i in (start + 1..out.len()).rev() {
        out[i] = out[i].wrapping_sub(out[i - 1]);
    }
}

fn deflate(strip: &[u8]) -> usize {
    let mut z = ZlibEncoder::new(Vec::new(), Compression::default());
    z.write_all(strip).unwrap();
    z.finish().unwrap().len()
}

/// Compressed size and wall time of `bytes` (rows of `row_bytes`), in strips on all cores, and the
/// time one core would take.
fn deflate_plane(bytes: &[u8], row_bytes: usize, word: usize, predictor: bool) -> (usize, f64, f64) {
    let strips: Vec<&[u8]> = bytes.chunks(row_bytes * STRIP_ROWS).collect();
    let prepare = |strip: &[u8]| -> Vec<u8> {
        if !predictor {
            return strip.to_vec();
        }
        let mut out = Vec::with_capacity(strip.len());
        for row in strip.chunks(row_bytes) {
            predict_row(row, word, &mut out);
        }
        out
    };
    let t = Instant::now();
    let size: usize = strips.par_iter().map(|s| deflate(&prepare(s))).sum();
    let wall = t.elapsed().as_secs_f64();
    // One core: the first few strips, scaled up.
    let few = strips.len().min(8);
    let t = Instant::now();
    for s in &strips[..few] {
        let _ = deflate(&prepare(s));
    }
    let one_core = t.elapsed().as_secs_f64() * strips.len() as f64 / few as f64;
    (size, wall, one_core)
}

fn srgb8(linear: f32) -> u8 {
    let l = linear.clamp(0.0, 1.0);
    let e = if l <= 0.003_130_8 { 12.92 * l } else { 1.055 * l.powf(1.0 / 2.4) - 0.055 };
    (e * 255.0).round() as u8
}

fn mb(n: usize) -> f64 {
    n as f64 / 1e6
}

fn main() {
    let path = std::env::args().nth(1).expect("usage: hdr_format_probe <merged.dng>");
    let raw = rawler::decode_file(Path::new(&path)).expect("decode");
    let (w, h) = (raw.width, raw.height);
    let RawImageData::Float(f32s) = &raw.data else { panic!("not a float raw") };
    let n = f32s.len();
    println!(
        "{path}: {w} x {h}, {n} samples, white {:?}, black {:?}",
        raw.whitelevel.0.first(),
        raw.blacklevel.levels.first().map(|b| b.as_f32())
    );

    // ----------------------------------------------------------- the values
    let t = Instant::now();
    let halves: Vec<half::f16> = f32s.par_iter().map(|v| half::f16::from_f32(*v)).collect();
    let to_half_s = t.elapsed().as_secs_f64();
    let f32_bytes: Vec<u8> = f32s.iter().flat_map(|v| v.to_le_bytes()).collect();
    let f16_bytes: Vec<u8> = halves.iter().flat_map(|v| v.to_bits().to_le_bytes()).collect();

    let mut sorted: Vec<f32> = f32s.iter().copied().filter(|v| v.is_finite()).collect();
    sorted.par_sort_unstable_by(|a, b| a.total_cmp(b));
    let pct = |p: f64| sorted[((sorted.len() - 1) as f64 * p) as usize];
    let zeros = sorted.iter().filter(|v| **v == 0.0).count();
    let negatives = sorted.iter().filter(|v| **v < 0.0).count();
    println!(
        "values: min {:e}, p0.01 {:e}, p1 {:e}, median {:e}, p99 {:e}, max {:e}; {negatives} negative, {zeros} zero",
        pct(0.0),
        pct(0.0001),
        pct(0.01),
        pct(0.5),
        pct(0.99),
        pct(1.0)
    );
    let min_normal = 2f32.powi(-14);
    let below_normal = f32s.iter().filter(|v| **v > 0.0 && **v < min_normal).count();
    let flush = f32s.iter().filter(|v| **v > 0.0 && half::f16::from_f32(**v).to_bits() == 0).count();
    println!(
        "half float: {:.1}% of samples sit below 2^-14 (subnormal), {flush} ({:.4}%) round to zero; f32 -> f16 {to_half_s:.2} s on all cores",
        100.0 * below_normal as f64 / n as f64,
        100.0 * flush as f64 / n as f64
    );

    // relative error of the normal range
    let (mut worst_rel, mut sum_rel, mut count) = (0f64, 0f64, 0u64);
    for (v, hv) in f32s.iter().zip(&halves) {
        if *v >= min_normal {
            let e = ((hv.to_f32() - v) / v).abs() as f64;
            worst_rel = worst_rel.max(e);
            sum_rel += e;
            count += 1;
        }
    }
    println!(
        "relative error where f16 is normal (>= 2^-14): worst {worst_rel:.3e}, mean {:.3e} over {count} samples",
        sum_rel / count.max(1) as f64
    );

    // display codes at 0 EV and +4 EV: the error a half-float file costs after Develop
    for ev in [0.0f32, 4.0] {
        let k = 2f32.powf(ev);
        for (label, lo, hi) in [
            ("all samples", 0.0f32, f32::MAX),
            ("deep shadows (< 2^-8)", 0.0, 2f32.powi(-8)),
            ("below f16 normal (< 2^-14)", 0.0, min_normal),
        ] {
            let (mut n_in, mut differ, mut worst, mut sum) = (0u64, 0u64, 0u8, 0u64);
            for (v, hv) in f32s.iter().zip(&halves) {
                if *v < lo || *v >= hi {
                    continue;
                }
                n_in += 1;
                let d = srgb8(v * k).abs_diff(srgb8(hv.to_f32() * k));
                if d > 0 {
                    differ += 1;
                    worst = worst.max(d);
                    sum += d as u64;
                }
            }
            println!(
                "+{ev} EV, {label}: {n_in} samples, {differ} ({:.4}%) differ by a display code, worst {worst}, mean over the differing {:.2}",
                100.0 * differ as f64 / n_in.max(1) as f64,
                sum as f64 / differ.max(1) as f64
            );
        }
    }

    // ------------------------------------------------------ size and time
    println!("\nformat                              size MB   vs f32    wall s (all cores)   one core s (est.)");
    let row = |name: &str, size: usize, wall: f64, one: f64| {
        println!("{name:<34} {:>8.1}  {:>6.0}%  {wall:>12.2}  {one:>18.2}", mb(size), 100.0 * size as f64 / (n * 4) as f64);
    };
    row("f32 uncompressed (today)", n * 4, 0.0, 0.0);
    row("f16 uncompressed", n * 2, to_half_s, 0.0);
    for (name, bytes, word, predictor) in [
        ("f32 Deflate", &f32_bytes, 4usize, false),
        ("f32 Deflate + fp predictor", &f32_bytes, 4, true),
        ("f16 Deflate", &f16_bytes, 2, false),
        ("f16 Deflate + fp predictor", &f16_bytes, 2, true),
    ] {
        let (size, wall, one) = deflate_plane(bytes, w * word, word, predictor);
        row(name, size, wall, one);
    }
}
