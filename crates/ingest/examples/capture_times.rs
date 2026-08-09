//! Compare EXIF capture time against filesystem mtime for one folder.
//!
//!     cargo run -p storylight-ingest --example capture_times -- <dir>
//!
//! Read-only, deliberately. A one-off pass on 2026-08-09 rewrote 7383
//! copy-shifted mtimes across the library and that write path was deleted
//! once it had run: nothing should be rewriting originals routinely, and the
//! real fix is dating a collection from EXIF instead of mtime (TODO.md),
//! which makes repairing anything unnecessary.
//!
//! What it is still good for is answering "why does this collection show the
//! wrong date?" — the drift column says whether mtime was set by the camera,
//! by a copy, or by a camera on another clock.

use std::path::Path;

use chrono::{Local, TimeZone};
use storylight_ingest::capture::{self, Drift};

fn stamp(secs: Option<i64>) -> String {
    match secs.and_then(|s| Local.timestamp_opt(s, 0).single()) {
        Some(t) => t.format("%Y-%m-%d %H:%M:%S").to_string(),
        None => "—".into(),
    }
}

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(dir) = args.iter().find(|a| !a.starts_with("--")) else {
        eprintln!("usage: capture_times <dir>");
        std::process::exit(2);
    };
    let dir = Path::new(dir);

    storylight_ingest::install_panic_filter();

    let mut files: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| p.is_file() && storylight_ingest::is_media_path(p))
        .collect();
    files.sort();

    println!("{} media files in {}", files.len(), dir.display());
    println!(
        "{:<28} {:<21} {:<21} {:<8} {}",
        "file", "captured (EXIF)", "mtime", "offset", "drift"
    );

    let (mut copied, mut offsets, mut unreadable) = (0usize, 0usize, 0usize);
    for (i, p) in files.iter().enumerate() {
        let t = capture::times_of(p);
        let class = match (t.captured, t.mtime) {
            (Some(c), Some(m)) => {
                Some(capture::classify_drift(m - c, capture::AGREE_SECS, capture::NEAR_HOUR_SECS))
            }
            _ => None,
        };
        match class {
            Some(Drift::Copied) => copied += 1,
            Some(Drift::ClockOffset) => offsets += 1,
            Some(Drift::None) => {}
            None => unreadable += 1,
        }
        if i < 5 {
            let drift = match (t.captured, t.mtime, class) {
                (Some(c), Some(m), Some(Drift::Copied)) => format!("{:+} s (copy)", m - c),
                (Some(c), Some(m), Some(Drift::ClockOffset)) => format!("{:+} s (clock)", m - c),
                (Some(_), Some(_), Some(Drift::None)) => "ok".into(),
                _ => "—".into(),
            };
            println!(
                "{:<28} {:<21} {:<21} {:<8} {}",
                p.file_name().unwrap_or_default().to_string_lossy(),
                stamp(t.captured),
                stamp(t.mtime),
                capture::capture_offset(p).unwrap_or_else(|| "—".into()),
                drift
            );
        }
    }
    if files.len() > 5 {
        println!("... and {} more", files.len() - 5);
    }

    println!(
        "\n{} examined · {copied} copy-shaped drift · {offsets} clock-offset · {unreadable} with no readable capture time",
        files.len()
    );
    Ok(())
}
