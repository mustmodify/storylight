//! Scan a directory tree for raw files with blown (clipped) highlights —
//! candidates for the highlight-reconstruction live-tests (#127).
//!
//! For each Bayer raw it decodes the sensor plane and reports the fraction of
//! photosites at/above the white level, broken down by CFA colour. A blown
//! *neutral* sky (all three channels clip — the magenta case the fix targets)
//! is thus distinguishable from a *coloured* specular (mostly one channel).
//!
//!   cargo run -p storylight-pipeline --example find_blown --release -- \
//!       M:\media [--top 60] [--min-clip 0.2]
//!
//! `--min-clip` is the minimum overall clip% to list. Output is ranked by clip%.
//! DNG is skipped (unsupported), as are float raws and non-Bayer files.

use rawler::RawImageData;
use rayon::prelude::*;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use walkdir::WalkDir;

const RAW_EXTS: &[&str] = &[
    "cr3", "cr2", "crw", "nef", "arw", "sr2", "raf", "rw2", "orf", "pef", "srw", "raw", "3fr", "iiq",
];

struct Report {
    path: PathBuf,
    camera: String,
    mp: f32,       // megapixels
    clip: f32,     // % of sites >= 0.995 * white
    rclip: f32,
    gclip: f32,
    bclip: f32,
    neutral: bool, // all three channels clip appreciably -> a blown neutral (sky)
}

/// Cheap pre-decode guard: a real raw starts with a recognizable container
/// magic — a TIFF byte-order mark ("II"/"MM": CR2, NEF, ARW, CRW…) or an
/// ISO-BMFF "ftyp" box (CR3). A corrupt/truncated file (e.g. a zeroed header
/// from a failed copy, like M:\...\_GP_9399.CR2) has neither, and letting rawler
/// parse it makes it read bogus dimensions and attempt a multi-GB allocation
/// that ABORTS the process — uncatchable, so it must be refused up front. This
/// is the guard the app's decode sites need too (#127 poison-file follow-up).
fn looks_like_raw(path: &Path) -> bool {
    let mut hdr = [0u8; 16];
    match std::fs::File::open(path).and_then(|mut f| std::io::Read::read(&mut f, &mut hdr)) {
        Ok(n) if n >= 12 => {
            &hdr[0..2] == b"II" || &hdr[0..2] == b"MM" || &hdr[4..8] == b"ftyp"
        }
        _ => false,
    }
}

fn analyze(path: &Path) -> Option<Report> {
    if !looks_like_raw(path) {
        return None; // corrupt/unrecognizable header — would OOM rawler
    }
    let raw = rawler::decode_file(path).ok()?;
    if raw.cpp != 1 {
        return None; // Bayer mosaics only
    }
    let data = match &raw.data {
        RawImageData::Integer(d) => d,
        RawImageData::Float(_) => return None,
    };
    let (w, h) = (raw.width, raw.height);
    if data.len() < w * h {
        return None;
    }
    let white = raw.whitelevel.0.first().copied().unwrap_or(u16::MAX as u32) as f32;
    let thresh = (white * 0.995) as u32;
    let cfa = &raw.camera.cfa;

    let (mut tot, mut clipped) = (0u64, 0u64);
    let (mut rc, mut gc, mut bc) = (0u64, 0u64, 0u64);
    let (mut rt, mut gt, mut bt) = (0u64, 0u64, 0u64);
    for y in 0..h {
        let row = y * w;
        for x in 0..w {
            let v = data[row + x] as u32;
            tot += 1;
            // rawler colour indices: 0=R, 2=B, 1 (and 3 on some CFAs) = green.
            let ch = match cfa.color_at(y, x) {
                0 => 0,
                2 => 2,
                _ => 1,
            };
            match ch {
                0 => rt += 1,
                2 => bt += 1,
                _ => gt += 1,
            }
            if v >= thresh {
                clipped += 1;
                match ch {
                    0 => rc += 1,
                    2 => bc += 1,
                    _ => gc += 1,
                }
            }
        }
    }
    let pct = |n: u64, d: u64| if d > 0 { n as f32 / d as f32 * 100.0 } else { 0.0 };
    let (rclip, gclip, bclip) = (pct(rc, rt), pct(gc, gt), pct(bc, bt));
    let neutral = rclip > 0.3 && gclip > 0.3 && bclip > 0.3;
    Some(Report {
        path: path.to_path_buf(),
        camera: format!("{} {}", raw.clean_make, raw.clean_model).trim().to_string(),
        mp: (w * h) as f32 / 1.0e6,
        clip: pct(clipped, tot),
        rclip,
        gclip,
        bclip,
        neutral,
    })
}

fn main() {
    // Rawler panics on a few odd files (e.g. an in-camera HDR DNG); we catch it
    // per file, so silence the default panic print to keep the scan output clean.
    std::panic::set_hook(Box::new(|_| {}));

    let mut args = std::env::args().skip(1);
    let root = match args.next() {
        Some(r) => r,
        None => {
            eprintln!("usage: find_blown <root> [--top N] [--min-clip PCT]");
            std::process::exit(2);
        }
    };
    let (mut top, mut min_clip, mut trace) = (60usize, 0.2f32, false);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--top" => top = args.next().and_then(|s| s.parse().ok()).unwrap_or(top),
            "--min-clip" => min_clip = args.next().and_then(|s| s.parse().ok()).unwrap_or(min_clip),
            // Print each path to stderr (flushed) just before decoding it. Run with
            // RAYON_NUM_THREADS=1 and the LAST "TRY" line before an OOM abort names
            // the poison file (rawler tries a huge alloc on a bogus dimension header).
            "--trace" => trace = true,
            other => eprintln!("ignoring unknown arg: {other}"),
        }
    }

    let files: Vec<PathBuf> = WalkDir::new(&root)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| {
            p.extension()
                .and_then(|x| x.to_str())
                .map(|x| RAW_EXTS.contains(&x.to_ascii_lowercase().as_str()))
                .unwrap_or(false)
        })
        .collect();
    let n = files.len();
    eprintln!("scanning {n} raw files under {root} …");

    let _ = top; // streaming prints every candidate; sort/head the output afterwards
    use std::io::Write;
    let out = std::sync::Mutex::new(std::io::stdout());
    {
        let mut w = out.lock().unwrap();
        // A leading marker column so candidate rows are greppable ("^HIT") apart
        // from any stray output, and the file survives a mid-scan OOM abort (one
        // corrupt raw with a bogus dimension header makes rawler try a huge
        // allocation, which aborts — uncatchable — so results are streamed+flushed).
        let _ = writeln!(
            w,
            "{:<4} {:>6}  {:>5} {:>5} {:>5}  {:>6}  {:<8} {:<24} PATH",
            "", "clip%", "R%", "G%", "B%", "MP", "type", "camera"
        );
        let _ = w.flush();
    }

    let done = AtomicUsize::new(0);
    files.par_iter().for_each(|p| {
        if trace {
            eprintln!("TRY {}", p.display());
        }
        if !looks_like_raw(p) {
            eprintln!("CORRUPT {}", p.display());
            done.fetch_add(1, Ordering::Relaxed);
            return;
        }
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| analyze(p)))
            .ok()
            .flatten();
        let d = done.fetch_add(1, Ordering::Relaxed) + 1;
        if d % 500 == 0 {
            eprintln!("  {d}/{n} …");
        }
        if let Some(rep) = r {
            if rep.clip >= min_clip {
                let mut w = out.lock().unwrap();
                let _ = writeln!(
                    w,
                    "HIT  {:6.2}  {:5.1} {:5.1} {:5.1}  {:6.1}  {:<8} {:<24} {}",
                    rep.clip,
                    rep.rclip,
                    rep.gclip,
                    rep.bclip,
                    rep.mp,
                    if rep.neutral { "neutral" } else { "colour" },
                    rep.camera,
                    rep.path.display()
                );
                let _ = w.flush();
            }
        }
    });
    eprintln!("\ndone: scanned {n} files (candidates streamed above, min-clip {min_clip})");
}
