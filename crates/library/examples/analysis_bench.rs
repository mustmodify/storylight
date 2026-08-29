//! Time one frame's first analysis: the three separate preview decodes the
//! passes used to make (thumbnail, sharpness, stats) against the single shared
//! decode (#165), then the warm read. Caches go to a throwaway folder, never the
//! app's, and the shared decode's numbers are checked against the old ones.
//!
//! Usage:
//!   cargo run --release -p storylight-library --example analysis_bench -- a.CR3 b.CR3

use std::time::Instant;
use storylight_library as lib;

fn main() {
    let files: Vec<String> = std::env::args().skip(1).collect();
    assert!(!files.is_empty(), "usage: analysis_bench <frame>...");
    let scratch = std::env::temp_dir().join(format!("sl-analysis-bench-{}", std::process::id()));
    std::fs::create_dir_all(&scratch).unwrap();
    std::env::set_var("LOCALAPPDATA", &scratch);

    for src in &files {
        // One frame per folder, so the stats pass below measures only this one.
        let dir = scratch.join(format!("f{}", files.iter().position(|x| x == src).unwrap()));
        std::fs::create_dir_all(&dir).unwrap();
        let copy = dir.join(std::path::Path::new(src).file_name().unwrap());
        std::fs::copy(src, &copy).unwrap();
        let f = &copy.to_string_lossy().into_owned();

        let t = Instant::now();
        let _ = storylight_ingest::thumbnail_jpeg(f, 320);
        let t_thumb = t.elapsed();
        let old_sharp = lib::assess_sharpness(f);
        let t_sharp = t.elapsed() - t_thumb;
        let old_stats = lib::analyze_image(f);
        let three = t.elapsed();
        println!(
            "  old: thumbnail {:.0} ms, sharpness {:.0} ms, stats {:.0} ms",
            t_thumb.as_secs_f64() * 1e3,
            t_sharp.as_secs_f64() * 1e3,
            (three - t_thumb - t_sharp).as_secs_f64() * 1e3
        );

        let t = Instant::now();
        let issues = lib::frame_issues(f);
        let stats = lib::image_stats_under(&dir.to_string_lossy(), &Default::default());
        let one = t.elapsed();

        let t = Instant::now();
        let rank = lib::rank_breakdown(f);
        let warm = t.elapsed();

        println!(
            "{src}\n  three decodes {:>6.0} ms | shared decode {:>6.0} ms | warm {:>4.1} ms\n  old sharp {:?}\n  issues {:?}\n  old stats {:?}\n  new stats {:?}\n  rank {:?}",
            three.as_secs_f64() * 1e3,
            one.as_secs_f64() * 1e3,
            warm.as_secs_f64() * 1e3,
            old_sharp,
            issues.iter().map(|i| (&i.kind, i.score)).collect::<Vec<_>>(),
            old_stats,
            stats.first().map(|(_, s)| s),
            rank,
        );
        // The stored record, to compare with "old sharp" exactly.
        for e in std::fs::read_dir(scratch.join("Storylight").join("analysis")).unwrap().flatten() {
            println!("  record {}", std::fs::read_to_string(e.path()).unwrap_or_default());
            let _ = std::fs::remove_file(e.path());
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
