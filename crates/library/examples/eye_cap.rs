//! Does reading the eyes of only the 6 largest faces hide blinks? (unmeasured.md #11)
//!
//! `MAX_EYE_FACES` is 6, though best-of-stack's group-blink rule is meant to see every face. Each frame of
//! the given folders (no stored record needed: faces are detected live) is measured with the cap at 20
//! and, when more than 6 faces count, again at 6. It reports how many faces the larger cap reads, how many
//! of those show a blink (an eyes score under 4.0, the call `eyes_call` penalises) and what the extra
//! reading costs in milliseconds. Folders are read, never written.
//!
//! Usage: eye_cap [--first N] FOLDER...   (--first N: only the first N media files of each folder)

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

use storylight_library::rubric::face::{self, MIN_FACE_SCORE};
use storylight_library::subjects::{subjects_probe, Face, Subjects, EYE_FACES_PROBE};

fn counting(s: &Subjects) -> usize {
    let min = face::min_height(s);
    let ok: Vec<&Face> = s.faces.iter().filter(|f| f.score >= MIN_FACE_SCORE && f.rect.height() >= min).collect();
    let tallest = ok.iter().map(|f| f.rect.height()).fold(0.0f32, f32::max);
    ok.into_iter().filter(|f| f.rect.height() >= tallest * 0.5).count()
}

fn media_in(dir: &str) -> Vec<String> {
    let mut v: Vec<String> = walkdir::WalkDir::new(dir)
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && storylight_ingest::is_media_path(e.path()))
        .map(|e| e.path().to_string_lossy().into_owned())
        .collect();
    v.sort();
    v
}

/// (faces with eyes read, of those the ones showing a blink) in a measured frame.
fn eyes_read(s: &Subjects) -> (usize, usize) {
    let mut read = 0;
    let mut blinks = 0;
    for f in &s.faces {
        if let Some(score) = face::eyes_score(f) {
            read += 1;
            if score.get() < 4.0 {
                blinks += 1;
            }
        }
    }
    (read, blinks)
}

fn measure(path: &str, cap: usize) -> Option<(Subjects, f64)> {
    EYE_FACES_PROBE.store(cap, Ordering::Relaxed);
    let t = Instant::now();
    let (s, _, _) = subjects_probe(path)?;
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    s.map(|s| (s, ms))
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let mut first = usize::MAX;
    if args.first().map(|a| a == "--first").unwrap_or(false) {
        first = args.get(1).and_then(|n| n.parse().ok()).expect("--first N");
        args.drain(0..2);
    }
    assert!(!args.is_empty(), "usage: eye_cap [--first N] FOLDER...");
    println!("{:<44} {:>6} {:>8} {:>8} {:>8} {:>8} {:>9} {:>9}", "frame", "faces", "read@6", "read@20", "blink@6", "blink@20", "ms@6", "ms@20");
    let (mut examined, mut unmeasured, mut crowds, mut hidden, mut extra_read, mut ms6, mut ms20) = (0usize, 0usize, 0usize, 0usize, 0usize, 0.0f64, 0.0f64);
    for dir in &args {
        for p in media_in(dir).into_iter().take(first) {
            examined += 1;
            let Some((wide, t20)) = measure(&p, 20) else {
                unmeasured += 1;
                continue;
            };
            let n = counting(&wide);
            if n <= 6 {
                continue;
            }
            let Some((narrow, t6)) = measure(&p, 6) else { continue };
            let (r6, b6) = eyes_read(&narrow);
            let (r20, b20) = eyes_read(&wide);
            crowds += 1;
            extra_read += r20.saturating_sub(r6);
            if b20 > b6 {
                hidden += 1;
            }
            ms6 += t6;
            ms20 += t20;
            let name = Path::new(&p).file_name().unwrap().to_string_lossy().into_owned();
            println!("{:<44} {:>6} {:>8} {:>8} {:>8} {:>8} {:>9.0} {:>9.0}", name, n, r6, r20, b6, b20, t6, t20);
        }
    }
    EYE_FACES_PROBE.store(0, Ordering::Relaxed);
    println!("\n{examined} frames looked at ({unmeasured} could not be measured); {crowds} with more than 6 faces that count");
    println!("{hidden} of them show a blink the cap of 6 does not read; the cap of 20 reads {extra_read} more faces");
    if crowds > 0 {
        println!("mean time per crowd frame: {:.0} ms at 6, {:.0} ms at 20 (+{:.0} ms)", ms6 / crowds as f64, ms20 / crowds as f64, (ms20 - ms6) / crowds as f64);
    }
}
