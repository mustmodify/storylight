//! Dumps the embedded full-size previews of raw files as 2048 px (long side) PNGs, for the
//! masking trial's held-out sky study (#176): the keys and the matting are prototyped in
//! Python on these. Read-only on the photos.
//!
//! cargo run --release -p storylight-vision --example dump_frames -- OUT_DIR LIST_FILE
//! cargo run --release -p storylight-vision --example dump_frames -- OUT_DIR --dir DIR [--stride N]
//!
//! The list file has one path per line (`#` comments). `--dir` takes every Nth raw file of a
//! folder (sorted by name), default 1. Output name: `<folder>__<file stem>.png`.

use std::path::{Path, PathBuf};

use anyhow::{anyhow, Result};
use image::imageops;

fn is_raw(p: &Path) -> bool {
    matches!(p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(), Some("cr3" | "cr2" | "dng" | "arw" | "nef" | "raf"))
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().ok_or_else(|| anyhow!("usage: dump_frames OUT_DIR LIST | --dir DIR [--stride N]"))?);
    std::fs::create_dir_all(&out)?;
    let mut paths: Vec<PathBuf> = Vec::new();
    match args.get(1).map(String::as_str) {
        Some("--dir") => {
            let dir = PathBuf::from(args.get(2).ok_or_else(|| anyhow!("--dir needs a folder"))?);
            let stride: usize = match args.get(3).map(String::as_str) {
                Some("--stride") => args.get(4).ok_or_else(|| anyhow!("--stride needs a number"))?.parse()?,
                _ => 1,
            };
            let mut all: Vec<PathBuf> = std::fs::read_dir(&dir)?.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| is_raw(p)).collect();
            all.sort();
            paths = all.into_iter().step_by(stride.max(1)).collect();
        }
        Some(list) => {
            for line in std::fs::read_to_string(list)?.lines() {
                let line = line.trim();
                if !line.is_empty() && !line.starts_with('#') {
                    paths.push(PathBuf::from(line));
                }
            }
        }
        None => return Err(anyhow!("a list file or --dir is needed")),
    }
    for p in paths {
        let folder = p.parent().and_then(|d| d.file_name()).map(|s| s.to_string_lossy().replace(' ', "_")).unwrap_or_default();
        let stem = p.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
        let name = out.join(format!("{folder}__{stem}.png"));
        if name.exists() {
            continue;
        }
        match storylight_ingest::preview_rgb_full(&p.to_string_lossy()) {
            Ok(full) => {
                let (w, h) = (full.width(), full.height());
                let s = (2048.0 / w.max(h) as f32).min(1.0);
                let small = if s < 1.0 { imageops::resize(&full, (w as f32 * s).round() as u32, (h as f32 * s).round() as u32, imageops::FilterType::Triangle) } else { full };
                small.save(&name)?;
                println!("{}", name.display());
            }
            Err(e) => eprintln!("{}: {e}", p.display()),
        }
    }
    Ok(())
}
