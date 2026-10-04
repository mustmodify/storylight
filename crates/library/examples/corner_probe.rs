//! How dark the corners of each frame are (`ImageStats::corner_dark`, #689), over the CR3s found under the folders
//! given, every `stride`th one by path order. Prints one line per frame at or over the `show` level, then how many frames
//! fall in each band, so a threshold for the `dark-corners` tag can be picked from a real catalog. Reads the files
//! only; no cache is written.
//!
//! Usage: `cargo run -p storylight-library --example corner_probe -- <stride> <show> <dir>...`

use std::path::{Path, PathBuf};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("cr3")) {
            out.push(p);
        }
    }
}

/// The four corner patches then the four edge middles (top, bottom, left, right), mean luma of 12% patches, as text.
fn patches(path: &str) -> String {
    let Some(img) = storylight_ingest::thumbnail_jpeg(path, 320).ok().and_then(|t| image::load_from_memory(&t).ok()) else { return String::new() };
    let rgb = img.to_rgb8();
    let (w, h) = (rgb.width() as f64, rgb.height() as f64);
    let (pw, ph) = ((w * 0.12).round(), (h * 0.12).round());
    let mean = |x0: f64, y0: f64| {
        let (mut sum, mut n) = (0f64, 0f64);
        for y in (y0 as u32)..((y0 + ph) as u32).min(rgb.height()) {
            for x in (x0 as u32)..((x0 + pw) as u32).min(rgb.width()) {
                let p = rgb.get_pixel(x, y).0;
                sum += 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                n += 1.0;
            }
        }
        sum / n.max(1.0)
    };
    // the diagonal from each corner toward the centre, 3x3 means at 1, 3, 6, 10, 15, 25 and 40% of the way in
    let diag = |cx: f64, cy: f64| -> String {
        [0.01, 0.03, 0.06, 0.10, 0.15, 0.25, 0.40]
            .iter()
            .map(|t| {
                let (x, y) = (cx + (w / 2.0 - cx) * t * 2.0, cy + (h / 2.0 - cy) * t * 2.0);
                let (mut sum, mut n) = (0f64, 0f64);
                for yy in (y as i64 - 1)..=(y as i64 + 1) {
                    for xx in (x as i64 - 1)..=(x as i64 + 1) {
                        if xx >= 0 && yy >= 0 && (xx as u32) < rgb.width() && (yy as u32) < rgb.height() {
                            let p = rgb.get_pixel(xx as u32, yy as u32).0;
                            sum += 0.2126 * p[0] as f64 + 0.7152 * p[1] as f64 + 0.0722 * p[2] as f64;
                            n += 1.0;
                        }
                    }
                }
                format!("{:.0}", sum / n.max(1.0))
            })
            .collect::<Vec<_>>()
            .join(",")
    };
    let diags = format!("TL[{}] TR[{}]", diag(0.0, 0.0), diag(w - 1.0, 0.0));
    let (mx, my) = ((w - pw) / 2.0, (h - ph) / 2.0);
    format!(
        "{diags} corners {:.0} {:.0} {:.0} {:.0} edges {:.0} {:.0} {:.0} {:.0} ({}x{})",
        mean(0.0, 0.0), mean(w - pw, 0.0), mean(0.0, h - ph), mean(w - pw, h - ph),
        mean(mx, 0.0), mean(mx, h - ph), mean(0.0, my), mean(w - pw, my), rgb.width(), rgb.height()
    )
}

fn main() {
    let mut args = std::env::args().skip(1);
    let stride: usize = args.next().and_then(|s| s.parse().ok()).expect("usage: corner_probe <stride> <show> <dir>...");
    let show: f64 = args.next().and_then(|s| s.parse().ok()).expect("usage: corner_probe <stride> <show> <dir>...");
    let mut files = Vec::new();
    for d in args {
        walk(Path::new(&d), &mut files);
    }
    files.sort();
    let mut bands = [0usize; 10];
    let mut measured = 0;
    for p in files.iter().step_by(stride.max(1)) {
        let path = p.to_string_lossy();
        let Some(s) = storylight_ingest::thumbnail_jpeg(&path, 320).ok().and_then(|t| storylight_library::tone::measure(&t)) else {
            println!("SKIP {path}");
            continue;
        };
        measured += 1;
        bands[((s.corner_dark * 10.0) as usize).min(9)] += 1;
        if s.corner_dark >= show {
            println!("{:.2}\t{}\t{path}", s.corner_dark, patches(&path));
            if let (Ok(dir), Ok(t)) = (std::env::var("CORNER_DUMP"), storylight_ingest::thumbnail_jpeg(&path, 320)) {
                let name = p.file_stem().unwrap().to_string_lossy();
                let _ = std::fs::write(Path::new(&dir).join(format!("{:.0}_{name}.jpg", s.corner_dark * 100.0)), t);
            }
        }
    }
    println!("{measured} frames measured; corner_dark by tenth:");
    for (i, n) in bands.iter().enumerate() {
        println!("  {:.1}-{:.1}: {n}", i as f64 / 10.0, (i + 1) as f64 / 10.0);
    }
}
