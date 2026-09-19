//! Sweep every raw/image file in a folder (sidecars and other files are skipped) through `thumbnail_jpeg`, reporting
//! any that error (including a caught panic) instead of decoding cleanly.
//!
//! Usage: `cargo run -p storylight-ingest --example thumb_sweep -- <dir>`

fn main() {
    let dir = std::env::args().nth(1).expect("usage: thumb_sweep <dir>");
    storylight_ingest::install_panic_filter();
    let mut ok = 0;
    let mut bad = Vec::new();
    for entry in std::fs::read_dir(&dir).expect("read_dir").flatten() {
        let p = entry.path();
        if !p.is_file() || !storylight_ingest::is_media_path(&p) {
            continue;
        }
        let path = p.to_string_lossy().into_owned();
        match storylight_ingest::thumbnail_jpeg(&path, 320) {
            Ok(_) => ok += 1,
            Err(e) => bad.push((path, e.to_string())),
        }
    }
    println!("ok: {ok}");
    for (path, err) in &bad {
        println!("FAILED: {path} — {err}");
    }
    if bad.is_empty() {
        println!("no failures");
    }
}
