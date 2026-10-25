//! What the region model (ADE20K, the one behind the AI masks) says real frames are made of (#789): per scene family (sky, mountain,
//! water, waterfall, flower, beach sand, trees, grass, field, rock) the distribution of its share of the picture over a shoot, and
//! contact sheets of the frames that carry the most and a middle band of it, so a threshold for each scene tag can be set by eye.
//!
//! Usage:
//!   scripts\test.ps1 example scene_probe -p storylight-library -- --out <dir> [--every K] [--max N] <folder> [<folder> ...]
//!
//! Cut mode (no model run): `--cut-from a/shares.csv[,b/shares.csv] --roots <dir>[,<dir>] --cut sky=0.2,mountain=0.2 [--per-side 10]`
//! reads earlier `shares.csv` files and writes `cut/<family>_above.jpg` and `cut/<family>_under.jpg` (+ `.txt`): the frames just
//! above and just under each candidate threshold, across every shoot in the CSVs (`--roots` are the folders that hold the shoots'
//! folders), to judge by eye whether the threshold calls the scene right (the 16-of-20 check).
//!
//! Reads every Kth frame of each folder (the originals are only read; nothing is stored anywhere), decodes the preview as the masks
//! do, runs the region model once per frame and writes under `--out`: `shares.csv` (one line per frame: folder, file, the family
//! shares, the model's run ms), `summary.txt` (per folder and family: how many frames are above 1 / 5 / 10 / 20 / 40 % and the
//! 50th / 90th percentile) and `sheets/<family>_<folder>.jpg` + `.txt` (a contact sheet of the 12 frames with the largest share
//! and 12 around the 5% mark, and which file is where). `STORYLIGHT_MODELS` finds the models as the app does.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use storylight_library as lib;

use lib::scene::FAMILIES;

struct Row {
    folder: String,
    file: String,
    shares: Vec<f32>,
    run_ms: f32,
}

fn main() {
    let mut args = std::env::args().skip(1);
    let (mut every, mut max, mut out) = (1usize, usize::MAX, PathBuf::from("scene-probe-out"));
    let mut folders = Vec::new();
    let (mut cut_from, mut roots, mut cuts, mut per_side) = (Vec::<PathBuf>::new(), Vec::<PathBuf>::new(), Vec::<(String, f32)>::new(), 10usize);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--cut-from" => cut_from = args.next().unwrap().split(',').map(PathBuf::from).collect(),
            "--roots" => roots = args.next().unwrap().split(',').map(PathBuf::from).collect(),
            "--per-side" => per_side = args.next().unwrap().parse().unwrap(),
            "--cut" => {
                cuts = args
                    .next()
                    .unwrap()
                    .split(',')
                    .filter_map(|kv| kv.split_once('=').map(|(k, v)| (k.to_string(), v.parse().unwrap())))
                    .collect()
            }
            "--every" => every = args.next().unwrap().parse().unwrap(),
            "--max" => max = args.next().unwrap().parse().unwrap(),
            "--out" => out = args.next().unwrap().into(),
            _ => folders.push(PathBuf::from(a)),
        }
    }
    if !cut_from.is_empty() {
        cut_mode(&out, &cut_from, &roots, &cuts, per_side);
        return;
    }
    if folders.is_empty() {
        eprintln!("usage: scene_probe --out DIR [--every K] [--max N] <folder> [<folder> ...]");
        std::process::exit(2);
    }
    std::fs::create_dir_all(out.join("sheets")).unwrap();
    let mut rows: Vec<Row> = Vec::new();
    for dir in &folders {
        let folder = dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
            .map(|d| d.filter_map(|e| e.ok()).map(|e| e.path()).filter(|p| p.is_file() && lib::is_media_path(p) && !is_video(p)).collect())
            .unwrap_or_default();
        files.sort();
        let take: Vec<&PathBuf> = files.iter().step_by(every.max(1)).take(max).collect();
        eprintln!("{folder}: {} files, reading {}", files.len(), take.len());
        for (i, p) in take.iter().enumerate() {
            let path = p.to_string_lossy().into_owned();
            let t = std::time::Instant::now();
            let shares = match lib::ai_mask::picture(&path).and_then(|pic| lib::ai_mask::class_shares_of(&pic)) {
                Ok(s) => s,
                Err(e) => {
                    eprintln!("  {path}: {e}");
                    continue;
                }
            };
            if i % 10 == 0 {
                eprintln!("  {}/{} {:.0} ms in all, the model {:.0} ms", i + 1, take.len(), t.elapsed().as_secs_f64() * 1000.0, shares.run_ms);
            }
            rows.push(Row { folder: folder.clone(), file: p.file_name().unwrap().to_string_lossy().into_owned(), shares: shares.shares, run_ms: shares.run_ms });
        }
    }
    let family = |r: &Row, f: usize| FAMILIES[f].1.iter().map(|&c| r.shares.get(c).copied().unwrap_or(0.0)).sum::<f32>();

    let mut csv = String::from("folder,file");
    for (n, _) in FAMILIES {
        write!(csv, ",{n}").unwrap();
    }
    csv.push_str(",run_ms\n");
    for r in &rows {
        write!(csv, "{},{}", r.folder, r.file).unwrap();
        for f in 0..FAMILIES.len() {
            write!(csv, ",{:.4}", family(r, f)).unwrap();
        }
        writeln!(csv, ",{:.1}", r.run_ms).unwrap();
    }
    std::fs::write(out.join("shares.csv"), csv).unwrap();

    let mut summary = String::new();
    let mut names: Vec<String> = rows.iter().map(|r| r.folder.clone()).collect();
    names.dedup();
    for folder in &names {
        let mine: Vec<&Row> = rows.iter().filter(|r| &r.folder == folder).collect();
        let ms: Vec<f32> = mine.iter().map(|r| r.run_ms).collect();
        writeln!(summary, "== {folder}: {} frames, the model {:.0} ms a frame on average", mine.len(), ms.iter().sum::<f32>() / ms.len().max(1) as f32).unwrap();
        for (f, (name, _)) in FAMILIES.iter().enumerate() {
            let mut v: Vec<f32> = mine.iter().map(|r| family(r, f)).collect();
            v.sort_by(f32::total_cmp);
            let above = |t: f32| v.iter().filter(|&&x| x >= t).count();
            let pct = |q: f32| v.get(((v.len() as f32 - 1.0) * q).round() as usize).copied().unwrap_or(0.0);
            writeln!(
                summary,
                "  {name:<9} >=1%:{:>4}  >=5%:{:>4}  >=10%:{:>4}  >=20%:{:>4}  >=40%:{:>4}   p50 {:>5.1}%  p90 {:>5.1}%  max {:>5.1}%",
                above(0.01), above(0.05), above(0.10), above(0.20), above(0.40), pct(0.5) * 100.0, pct(0.9) * 100.0, pct(1.0) * 100.0
            )
            .unwrap();
        }
    }
    std::fs::write(out.join("summary.txt"), &summary).unwrap();
    println!("{summary}");

    // Contact sheets: per family and folder, the 12 frames with the most of it and the 12 nearest 5%.
    for folder in &names {
        let mine: Vec<&Row> = rows.iter().filter(|r| &r.folder == folder).collect();
        let dir = folders.iter().find(|d| d.file_name().map(|n| n.to_string_lossy() == folder.as_str()).unwrap_or(false)).unwrap();
        for (f, (name, _)) in FAMILIES.iter().enumerate() {
            let mut top: Vec<&&Row> = mine.iter().collect();
            top.sort_by(|a, b| family(b, f).total_cmp(&family(a, f)));
            if family(top[0], f) < 0.01 {
                continue;
            }
            let mut mid: Vec<&&Row> = mine.iter().filter(|r| family(r, f) >= 0.005).collect();
            mid.sort_by(|a, b| (family(a, f) - 0.05).abs().total_cmp(&(family(b, f) - 0.05).abs()));
            let picks: Vec<&&Row> = top.iter().take(12).copied().chain(mid.iter().take(12).copied()).collect();
            sheet(&out.join("sheets").join(format!("{name}_{folder}")), dir, &picks, |r| family(r, f));
        }
    }
}

/// Cut mode: for each `family=threshold`, the frames just above and just under it, from the earlier CSVs' rows.
fn cut_mode(out: &Path, csvs: &[PathBuf], roots: &[PathBuf], cuts: &[(String, f32)], per_side: usize) {
    std::fs::create_dir_all(out.join("cut")).unwrap();
    // (folder, file, shares by family column)
    let mut rows: Vec<(String, String, Vec<f32>)> = Vec::new();
    for csv in csvs {
        let text = std::fs::read_to_string(csv).unwrap();
        let mut lines = text.lines();
        lines.next(); // the header: folder,file,<the families in FAMILIES order>,run_ms
        for l in lines {
            // A folder's name may hold commas ("Meadow Rally 55, 2026"), so read the fixed fields from the RIGHT:
            // run_ms, the families, then the file; the rest is the folder.
            let c: Vec<&str> = l.split(',').collect();
            let n = FAMILIES.len();
            if c.len() < n + 3 {
                continue;
            }
            let file = c[c.len() - n - 2];
            let folder = c[..c.len() - n - 2].join(",");
            let shares: Vec<f32> = c[c.len() - n - 1..c.len() - 1].iter().map(|v| v.parse().unwrap_or(0.0)).collect();
            rows.push((folder, file.to_string(), shares));
        }
    }
    let find = |folder: &str, file: &str| roots.iter().map(|r| r.join(folder).join(file)).find(|p| p.is_file());
    for (name, t) in cuts {
        let f = FAMILIES.iter().position(|(n, _)| n == name).unwrap_or_else(|| panic!("no family {name}"));
        let mut above: Vec<&(String, String, Vec<f32>)> = rows.iter().filter(|r| r.2[f] >= *t).collect();
        let mut under: Vec<&(String, String, Vec<f32>)> = rows.iter().filter(|r| r.2[f] < *t).collect();
        above.sort_by(|a, b| a.2[f].total_cmp(&b.2[f]));
        under.sort_by(|a, b| b.2[f].total_cmp(&a.2[f]));
        eprintln!("{name} >= {:.0}%: {} frames above, {} under", t * 100.0, above.len(), under.len());
        for (side, list) in [("above", above), ("under", under)] {
            let picks: Vec<&(String, String, Vec<f32>)> = list.into_iter().take(per_side).collect();
            let tiles: Vec<(String, f32, image::RgbImage)> = picks
                .iter()
                .filter_map(|r| {
                    let p = find(&r.0, &r.1)?;
                    let img = lib::ai_mask::picture(&p.to_string_lossy()).ok()?;
                    Some((format!("{}/{}", r.0, r.1), r.2[f], img))
                })
                .collect();
            cut_sheet(&out.join("cut").join(format!("{name}_{side}")), &tiles);
        }
    }
}

fn cut_sheet(base: &Path, tiles: &[(String, f32, image::RgbImage)]) {
    const W: u32 = 300;
    const COLS: u32 = 5;
    let thumbs: Vec<image::RgbImage> = tiles
        .iter()
        .map(|(_, _, img)| {
            let h = ((img.height() as f32 / img.width().max(1) as f32) * W as f32).round().max(1.0) as u32;
            image::imageops::resize(img, W, h.min(W * 3 / 2), image::imageops::FilterType::Triangle)
        })
        .collect();
    let cell_h = thumbs.iter().map(|t| t.height()).max().unwrap_or(W);
    let rows = (thumbs.len() as u32).div_ceil(COLS).max(1);
    let mut sheet = image::RgbImage::from_pixel(COLS * (W + 4), rows * (cell_h + 4), image::Rgb([24, 24, 26]));
    let mut index = String::new();
    for (i, (t, (name, share, _))) in thumbs.iter().zip(tiles).enumerate() {
        image::imageops::overlay(&mut sheet, t, ((i as u32 % COLS) * (W + 4)) as i64, ((i as u32 / COLS) * (cell_h + 4)) as i64);
        writeln!(index, "{:>2} (row {}, col {}): {:<58} {:>5.1}%", i + 1, i as u32 / COLS + 1, i as u32 % COLS + 1, name, share * 100.0).unwrap();
    }
    let _ = sheet.save(base.with_extension("jpg"));
    let _ = std::fs::write(base.with_extension("txt"), index);
}

fn is_video(p: &Path) -> bool {
    p.extension().and_then(|e| e.to_str()).is_some_and(|e| ["mp4", "mov", "mts", "avi", "mkv"].contains(&e.to_ascii_lowercase().as_str()))
}

/// A contact sheet of the picked frames (6 across, the first 12 the most, the next 12 the middle band) and its index.
fn sheet(base: &Path, dir: &Path, picks: &[&&Row], share: impl Fn(&Row) -> f32) {
    const W: u32 = 260;
    const COLS: u32 = 6;
    let tiles: Vec<image::RgbImage> = picks
        .iter()
        .map(|r| {
            let path = dir.join(&r.file).to_string_lossy().into_owned();
            let img = lib::ai_mask::picture(&path).unwrap_or_else(|_| image::RgbImage::new(W, W * 2 / 3));
            let h = ((img.height() as f32 / img.width().max(1) as f32) * W as f32).round().max(1.0) as u32;
            image::imageops::resize(&img, W, h.min(W * 3 / 2), image::imageops::FilterType::Triangle)
        })
        .collect();
    let cell_h = tiles.iter().map(|t| t.height()).max().unwrap_or(W);
    let rows = (tiles.len() as u32).div_ceil(COLS);
    let mut sheet = image::RgbImage::from_pixel(COLS * (W + 4), rows * (cell_h + 4), image::Rgb([24, 24, 26]));
    let mut index = String::new();
    for (i, (t, r)) in tiles.iter().zip(picks).enumerate() {
        let (cx, cy) = ((i as u32 % COLS) * (W + 4), (i as u32 / COLS) * (cell_h + 4));
        image::imageops::overlay(&mut sheet, t, cx as i64, cy as i64);
        writeln!(index, "{:>2} (row {}, col {}): {:<16} {:>5.1}%", i + 1, i as u32 / COLS + 1, i as u32 % COLS + 1, r.file, share(r) * 100.0).unwrap();
    }
    let _ = sheet.save(base.with_extension("jpg"));
    let _ = std::fs::write(base.with_extension("txt"), format!("tiles 1-12 are the largest shares; 13-24 the frames nearest 5%\n{index}"));
}
