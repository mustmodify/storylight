//! One line per raw file under the folders given: path, body, ISO, shutter, aperture, focal length, size. Reads the header only
//! (capture::read_exif), writes nothing, opens no catalog. For choosing a standing test set (#991 step 0).
//!
//! Run it through build.ps1 with `run -p storylight-ingest --example exif_survey -- <dir> [<dir> ...]` and keep stdout as a table.

use std::path::Path;

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.filter_map(|e| e.ok()) {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.is_file() && storylight_ingest::is_media_path(&p) {
            let ext = p.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
            if ["cr2", "cr3", "dng", "nef", "arw", "raf", "rw2", "orf"].contains(&ext.as_str()) {
                out.push(p);
            }
        }
    }
}

fn main() {
    storylight_ingest::install_panic_filter();
    let mut files = Vec::new();
    for d in std::env::args().skip(1) {
        walk(Path::new(&d), &mut files);
    }
    files.sort();
    for p in files {
        let Some(x) = storylight_ingest::capture::read_exif(&p) else { continue };
        println!(
            "{}\t{}\t{}\t{}\t{}\t{}\t{}x{}",
            p.display(),
            x.model.unwrap_or_default(),
            x.iso.map_or(String::new(), |v| v.to_string()),
            x.shutter.unwrap_or_default(),
            x.aperture.map_or(String::new(), |v| format!("{v:.1}")),
            x.focal_mm.map_or(String::new(), |v| format!("{v:.0}")),
            x.width.unwrap_or(0),
            x.height.unwrap_or(0)
        );
    }
}
