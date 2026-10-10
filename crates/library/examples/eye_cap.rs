//! Does reading the eyes of only the 6 largest faces hide blinks? (unmeasured.md #11)
//!
//! `MAX_EYE_FACES` is 6, though best-of-stack's group-blink rule is meant to see every face. For each
//! frame of the given folders whose stored record has more than 6 faces that count, this measures the
//! frame again with the cap at 6 and at 20 and reports how many faces the larger cap reads, how many
//! of those show a blink (an eyes score under 4.0, the call `eyes_call` penalises), and what the extra
//! reading costs in milliseconds. Folders are read, never written.
//!
//! Usage: cargo run --release -p storylight-library --example eye_cap -- FOLDER...

use std::path::Path;
use std::sync::atomic::Ordering;
use std::time::Instant;

use storylight_library::rubric::face::{self, MIN_FACE_HEIGHT, MIN_FACE_SCORE};
use storylight_library::stored_record_probe;
use storylight_library::subjects::{subjects_probe, Face, Subjects, EYE_FACES_PROBE};

fn counting(s: &Subjects) -> usize {
    let ok: Vec<&Face> = s.faces.iter().filter(|f| f.score >= MIN_FACE_SCORE && f.rect.height() >= MIN_FACE_HEIGHT).collect();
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
    let folders: Vec<String> = std::env::args().skip(1).collect();
    assert!(!folders.is_empty(), "usage: eye_cap FOLDER...");
    println!("{:<44} {:>6} {:>8} {:>8} {:>8} {:>8} {:>9} {:>9}", "frame", "faces", "read@6", "read@20", "blink@6", "blink@20", "ms@6", "ms@20");
    let (mut frames, mut hidden, mut extra_read, mut ms6, mut ms20) = (0usize, 0usize, 0usize, 0.0f64, 0.0f64);
    for dir in &folders {
        for p in media_in(dir) {
            let Some((Some(stored), ..)) = stored_record_probe(&p) else { continue };
            if counting(&stored) <= 6 {
                continue;
            }
            let (Some((a, t6)), Some((b, t20))) = (measure(&p, 6), measure(&p, 20)) else { continue };
            let (r6, b6) = eyes_read(&a);
            let (r20, b20) = eyes_read(&b);
            frames += 1;
            extra_read += r20.saturating_sub(r6);
            if b20 > b6 {
                hidden += 1;
            }
            ms6 += t6;
            ms20 += t20;
            let name = Path::new(&p).file_name().unwrap().to_string_lossy().into_owned();
            println!("{:<44} {:>6} {:>8} {:>8} {:>8} {:>8} {:>9.0} {:>9.0}", name, counting(&stored), r6, r20, b6, b20, t6, t20);
        }
    }
    EYE_FACES_PROBE.store(0, Ordering::Relaxed);
    println!("\n{frames} frames with more than 6 faces that count; {hidden} show a blink the cap of 6 does not read; the cap of 20 reads {extra_read} more faces");
    if frames > 0 {
        println!("mean time per frame: {:.0} ms at 6, {:.0} ms at 20 (+{:.0} ms)", ms6 / frames as f64, ms20 / frames as f64, (ms20 - ms6) / frames as f64);
    }
}
