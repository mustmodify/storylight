//! How many faces does the smallest-face bar's move from the frame's height to its short side change? (#374)
//!
//! Reads the stored detections (the analysis cache) of every frame in a folder, read-only, and counts the frames
//! whose judged face, and the faces that count as a group, differ between the old bar (4% of the height) and the new
//! one (4% of the short side). Only a portrait frame can differ.
//!
//! Run: `cargo run --release -p storylight-library --example face_bar_count -- <folder> [<folder>...]`
//! (or `@<file>`, a file with one folder per line, for names with spaces that a wrapper script would split).

use storylight_library::rubric::face::{self, MIN_FACE_HEIGHT, MIN_FACE_SCORE};
use storylight_library::stored_record_probe;

fn main() {
    let first = std::env::args().nth(1).unwrap_or_default();
    let folders: Vec<String> = match first.trim_matches('\'').strip_prefix('@') {
        Some(list) => std::fs::read_to_string(list).expect("the folder list").lines().map(str::trim).filter(|d| !d.is_empty()).map(String::from).collect(),
        None => std::env::args().skip(1).collect(),
    };
    assert!(!folders.is_empty(), "usage: face_bar_count <folder> [<folder>...]");
    for dir in folders {
        let (mut frames, mut with_record, mut portrait, mut with_faces) = (0, 0, 0, 0);
        let (mut judged_now, mut judged_before, mut gain, mut group_gain) = (0, 0, 0, 0);
        for e in walkdir::WalkDir::new(&dir).max_depth(1).into_iter().filter_map(|e| e.ok()) {
            if !e.file_type().is_file() || !storylight_ingest::is_media_path(e.path()) {
                continue;
            }
            frames += 1;
            let Some((Some(s), ..)) = stored_record_probe(&e.path().to_string_lossy()) else { continue };
            with_record += 1;
            let (w, h) = s.preview_px;
            portrait += (h > w) as usize;
            with_faces += (!s.faces.is_empty()) as usize;
            let before = s.faces.iter().any(|f| f.score >= MIN_FACE_SCORE && f.rect.height() >= MIN_FACE_HEIGHT);
            let now = face::judged(&s).is_some();
            judged_before += before as usize;
            judged_now += now as usize;
            gain += (now && !before) as usize;
            let group_before = s.faces.iter().filter(|f| f.score >= MIN_FACE_SCORE && f.rect.height() >= MIN_FACE_HEIGHT).count();
            let group_now = s.faces.iter().filter(|f| f.score >= MIN_FACE_SCORE && f.rect.height() >= face::min_height(&s)).count();
            group_gain += group_now - group_before;
        }
        println!("{dir}");
        println!("  {frames} frames, {with_record} with a stored detection record, {portrait} of those portrait, {with_faces} with a face");
        println!("  frames with a judged face: {judged_before} before, {judged_now} now ({gain} newly judged)");
        println!("  faces newly counted toward a group: {group_gain}");
    }
}
