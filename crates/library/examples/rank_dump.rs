//! Best-of-stack ranking dump for a real shoot — frames listed best-first with
//! their sub-scores, so the composite can be sanity-checked and the weights tuned
//! on real frames (not just synthetic tests). Uses the same thumbnail + sharpness
//! caches the app does, so a second run is fast.
//!
//! Usage:
//!   cargo run -p storylight-library --example rank_dump -- "E:/Photography/2026/Roadside Flowers"

use storylight_library as lib;

type Row = (String, (f32, f32, f32, f32, f32));

fn main() {
    let dir = std::env::args()
        .nth(1)
        .expect("usage: rank_dump <dir-of-frames>");

    let is_media = |p: &std::path::Path| {
        p.is_file()
            && p.extension()
                .and_then(|x| x.to_str())
                .map(|x| {
                    matches!(
                        x.to_ascii_lowercase().as_str(),
                        "cr3" | "cr2" | "nef" | "arw" | "raf" | "rw2" | "dng"
                            | "jpg" | "jpeg" | "png" | "tif" | "tiff"
                    )
                })
                .unwrap_or(false)
    };

    let mut rows: Vec<Row> = std::fs::read_dir(&dir)
        .expect("read_dir")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| is_media(p))
        .map(|p| {
            let name = p.file_name().unwrap().to_string_lossy().into_owned();
            (name, lib::rank_breakdown(&p.to_string_lossy()))
        })
        .collect();

    let rank = |r: &Row| (r.1).4;
    rows.sort_by(|a, b| rank(b).partial_cmp(&rank(a)).unwrap());

    println!(
        "{:<30} {:>6} {:>6} {:>6} {:>6} | {:>6}",
        "file", "sharp", "expo", "cntr", "color", "RANK"
    );
    println!("{}", "-".repeat(72));
    for (i, (name, (s, e, c, col, r))) in rows.iter().enumerate() {
        let mark = if i == 0 { " <- winner" } else { "" };
        println!(
            "{:<30} {:>6.2} {:>6.2} {:>6.2} {:>6.2} | {:>6.2}{}",
            name, s, e, c, col, r, mark
        );
    }
    println!(
        "\n{} frames; winner = {}",
        rows.len(),
        rows.first().map(|r| r.0.as_str()).unwrap_or("-")
    );
}
