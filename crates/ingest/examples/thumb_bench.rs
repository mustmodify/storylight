//! Time `thumbnail_jpeg(path, 320)` per file over the first N CR3s of a folder
//! (by name), the way a grid tile or the grouping scan makes one on a cache
//! miss. No thumbnail cache is read or written. Prints each file's time, then
//! the median, mean, 90th percentile and max. Run it twice and read the second
//! run when the first was reading the files off disk for the first time.
//!
//! Usage: `cargo run -p storylight-ingest --release --example thumb_bench -- <dir> [n=50]`

use std::time::Instant;

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: thumb_bench <dir> [n]");
    let n: usize = args.next().map(|s| s.parse().expect("n is a number")).unwrap_or(50);

    let mut files: Vec<_> = std::fs::read_dir(&dir)
        .expect("read_dir")
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cr3")))
        .collect();
    files.sort();
    files.truncate(n);

    let mut ms = Vec::new();
    for p in &files {
        let path = p.to_string_lossy();
        let t = Instant::now();
        match storylight_ingest::thumbnail_jpeg(&path, 320) {
            Ok(jpeg) => {
                let took = t.elapsed().as_secs_f64() * 1000.0;
                let (w, h) = image::load_from_memory(&jpeg).map(|i| (i.width(), i.height())).unwrap_or((0, 0));
                println!("{took:8.1} ms  {w}x{h}  {}", p.file_name().unwrap().to_string_lossy());
                ms.push(took);
            }
            Err(e) => println!("  FAILED  {path}: {e}"),
        }
    }
    if ms.is_empty() {
        println!("no CR3 thumbnails made");
        return;
    }
    ms.sort_by(f64::total_cmp);
    let at = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
    println!(
        "{} files: median {:.1} ms, mean {:.1} ms, p90 {:.1} ms, max {:.1} ms",
        ms.len(),
        at(0.5),
        ms.iter().sum::<f64>() / ms.len() as f64,
        at(0.9),
        ms[ms.len() - 1]
    );
}
