//! The share of the judged face's box with ANY channel clipped (#833), per frame, read-only.
//!
//! ```text
//! face_clip_probe <folder> [--every K]            every Kth frame of the folder (default 1: all)
//! face_clip_probe <folder> --files A.CR3 B.CR3    just those frames
//! ```
//!
//! One line per frame with a judged face: `photo,luma,clip_any,face_sharp,face_px_w`. It reads each file's embedded preview (the
//! detectors the app uses, nothing written, no photo touched) and prints what `subjects::measure_face` stores in `Face::clip_any`,
//! so `CLIP_GOOD` / `CLIP_BAD` in `rubric/face.rs` can be fitted on a shoot's distribution and on the frames JW labelled.

use std::path::Path;

use storylight_library::rubric::face;

fn main() {
    let a: Vec<String> = std::env::args().skip(1).collect();
    let Some(folder) = a.first() else {
        eprintln!("usage: face_clip_probe <folder> [--every K | --files A.CR3 B.CR3 ...]");
        std::process::exit(1);
    };
    if let Err(why) = storylight_library::subjects::availability() {
        eprintln!("detectors not available: {why}");
        std::process::exit(2);
    }
    let every = a.iter().position(|x| x == "--every").and_then(|i| a.get(i + 1)).and_then(|v| v.parse::<usize>().ok()).unwrap_or(1).max(1);
    let files: Vec<String> = a.iter().position(|x| x == "--files").map(|i| a[i + 1..].to_vec()).unwrap_or_default();
    let mut names: Vec<String> = std::fs::read_dir(folder)
        .expect("read folder")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.to_lowercase().ends_with(".cr3"))
        .collect();
    names.sort();
    println!("photo,luma,clip_any,face_sharp,face_px_w");
    for (i, n) in names.iter().enumerate() {
        let wanted = if files.is_empty() { i % every == 0 } else { files.iter().any(|f| f.eq_ignore_ascii_case(n)) };
        if !wanted {
            continue;
        }
        let path = Path::new(folder).join(n);
        let Some((Some(s), _, _)) = storylight_library::subjects::subjects_probe(&path.to_string_lossy()) else { continue };
        let Some(f) = face::judged(&s) else { continue };
        let v = |x: Option<f32>| x.map(|v| format!("{v:.4}")).unwrap_or_default();
        println!("{n},{},{},{},{}", v(f.luma), v(f.clip_any), f.sharp.map(|s| format!("{s:.1}")).unwrap_or_default(), f.px.0);
    }
}
