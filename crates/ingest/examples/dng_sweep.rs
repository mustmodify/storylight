//! Sweep every .dng under a root: does its thumbnail extract? if not, does a
//! full decode still work (i.e. is a decode-based thumbnail fallback viable)?
use std::path::{Path, PathBuf};
fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.filter_map(|e| e.ok()) {
        let p = e.path();
        if p.is_dir() { walk(&p, out); }
        else if p.extension().and_then(|x| x.to_str()).map(|x| x.eq_ignore_ascii_case("dng")).unwrap_or(false) {
            out.push(p);
        }
    }
}
fn main() {
    let root = std::env::args().nth(1).expect("usage: dng_sweep <root>");
    let mut files = Vec::new();
    walk(Path::new(&root), &mut files);
    files.sort();
    let (mut ok, mut recoverable, mut dead) = (0, 0, 0);
    for f in &files {
        let s = f.to_string_lossy().to_string();
        if storylight_ingest::thumbnail_jpeg(&s, 320).is_ok() { ok += 1; continue; }
        let decodes = matches!(std::panic::catch_unwind(|| rawler::decode_file(f)), Ok(Ok(_)));
        if decodes { recoverable += 1; println!("RECOVERABLE {s}"); }
        else { dead += 1; println!("DEAD        {s}"); }
    }
    eprintln!("\n=== {} dng files: {ok} thumbnail ok, {recoverable} recoverable via full decode, {dead} unreadable", files.len());
}
