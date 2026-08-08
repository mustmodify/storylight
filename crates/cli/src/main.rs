//! slcli — Storylight command-line tools.
//!
//! `slcli sheets <dir>` groups photos into scenes by capture-time gaps and
//! renders labeled contact sheets per group, sized for AI review.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use ab_glyph::{FontVec, PxScale};
use anyhow::{Context, Result};
use chrono::NaiveDateTime;
use clap::Parser;
use image::{imageops, Rgb, RgbImage};
use imageproc::drawing::draw_text_mut;
use serde::Serialize;

const RAW_EXTS: &[&str] = &[
    "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "dng", "pef", "srw",
    "3fr", "iiq",
];
const IMG_EXTS: &[&str] = &["jpg", "jpeg", "png", "tif", "tiff"];

#[derive(Parser)]
#[command(name = "slcli", about = "Storylight command-line tools", version)]
enum Cmd {
    /// Group photos by capture time and render labeled contact sheets.
    Sheets(SheetsArgs),
}

#[derive(clap::Args)]
struct SheetsArgs {
    /// Directory containing photos
    dir: PathBuf,
    /// Output directory (default: <dir>\_contact-sheets)
    #[arg(long)]
    out: Option<PathBuf>,
    /// New group when the gap between shots exceeds this many seconds
    #[arg(long, default_value_t = 90.0)]
    gap: f64,
    /// Grid columns per sheet
    #[arg(long, default_value_t = 3)]
    cols: u32,
    /// Tile box size in px (images are fitted inside a tile×tile box)
    #[arg(long, default_value_t = 800)]
    tile: u32,
    /// Maximum images per sheet (a group spanning more gets multiple pages)
    #[arg(long, default_value_t = 9)]
    per_sheet: usize,
    /// Recurse into subdirectories
    #[arg(long)]
    recurse: bool,
    /// Lightroom catalog (.lrcat) to read pick/reject flags and ratings from
    #[arg(long)]
    lr_catalog: Option<PathBuf>,
    /// Include shots flagged as rejected in Lightroom (default: skipped)
    #[arg(long)]
    include_rejects: bool,
}

#[derive(Clone, Copy)]
struct LrEntry {
    /// 1 = pick, -1 = reject, 0 = unflagged
    pick: i64,
    rating: Option<i64>,
}

struct Shot {
    path: PathBuf,
    time: NaiveDateTime,
    time_from_exif: bool,
    lr: Option<LrEntry>,
}

#[derive(Serialize)]
struct ManifestFile {
    name: String,
    time: String,
    /// "pick" | "reject" | "none" | null (not in catalog / no catalog given)
    flag: Option<String>,
    rating: Option<i64>,
}

#[derive(Serialize)]
struct ManifestGroup {
    group: usize,
    start: String,
    end: String,
    files: Vec<ManifestFile>,
    sheets: Vec<String>,
}

/// Read pick flags and ratings from a Lightroom catalog. Returns a map keyed
/// by normalized (lowercase, forward-slash) absolute file path. The catalog
/// is copied to a temp file first so an open Lightroom session can't block us.
fn read_lr_catalog(catalog: &Path) -> Result<HashMap<String, LrEntry>> {
    let tmp = std::env::temp_dir().join("slcli-lrcat-snapshot.lrcat");
    fs::copy(catalog, &tmp)
        .with_context(|| format!("cannot copy catalog {}", catalog.display()))?;
    // Best effort: a -wal file holds recent commits if Lightroom is open.
    let wal = catalog.with_extension("lrcat-wal");
    let tmp_wal = tmp.with_extension("lrcat-wal");
    if wal.exists() {
        let _ = fs::copy(&wal, &tmp_wal);
    } else {
        let _ = fs::remove_file(&tmp_wal);
    }

    let conn = rusqlite::Connection::open(&tmp)
        .with_context(|| format!("cannot open catalog copy {}", tmp.display()))?;
    let mut stmt = conn.prepare(
        "SELECT rf.absolutePath || fo.pathFromRoot || fi.idx_filename, i.pick, i.rating
         FROM Adobe_images i
         JOIN AgLibraryFile fi ON i.rootFile = fi.id_local
         JOIN AgLibraryFolder fo ON fi.folder = fo.id_local
         JOIN AgLibraryRootFolder rf ON fo.rootFolder = rf.id_local",
    )?;
    let mut map = HashMap::new();
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, f64>(1)?,
            row.get::<_, Option<f64>>(2)?,
        ))
    })?;
    for row in rows {
        let (path, pick, rating) = row?;
        map.insert(
            normalize_path(&path),
            LrEntry { pick: pick as i64, rating: rating.map(|r| r as i64) },
        );
    }
    Ok(map)
}

fn normalize_path(p: &str) -> String {
    p.replace('\\', "/").to_ascii_lowercase()
}

fn main() -> Result<()> {
    match Cmd::parse() {
        Cmd::Sheets(args) => sheets(args),
    }
}

fn sheets(args: SheetsArgs) -> Result<()> {
    let out_dir = args
        .out
        .clone()
        .unwrap_or_else(|| args.dir.join("_contact-sheets"));
    fs::create_dir_all(&out_dir)?;

    // Collect files.
    let mut shots: Vec<Shot> = Vec::new();
    let walker = walkdir::WalkDir::new(&args.dir)
        .max_depth(if args.recurse { usize::MAX } else { 1 })
        .into_iter()
        .filter_map(|e| e.ok());
    for entry in walker {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        // Skip our own output.
        if path.starts_with(&out_dir) {
            continue;
        }
        let ext = match path.extension().and_then(|e| e.to_str()) {
            Some(e) => e.to_ascii_lowercase(),
            None => continue,
        };
        if !RAW_EXTS.contains(&ext.as_str()) && !IMG_EXTS.contains(&ext.as_str()) {
            continue;
        }
        let (time, from_exif) = match capture_time(path) {
            Some(t) => (t, true),
            None => {
                let mtime = entry.metadata()?.modified()?;
                let dt: chrono::DateTime<chrono::Local> = mtime.into();
                (dt.naive_local(), false)
            }
        };
        shots.push(Shot { path: path.to_path_buf(), time, time_from_exif: from_exif, lr: None });
    }

    if shots.is_empty() {
        anyhow::bail!("no photos found in {}", args.dir.display());
    }

    // Lightroom flags.
    if let Some(catalog) = &args.lr_catalog {
        let lr = read_lr_catalog(catalog)?;
        let mut picks = 0;
        let mut rejects = 0;
        let mut missing = 0;
        for shot in &mut shots {
            let key = normalize_path(&shot.path.to_string_lossy());
            shot.lr = lr.get(&key).copied();
            match shot.lr {
                Some(e) if e.pick == 1 => picks += 1,
                Some(e) if e.pick == -1 => rejects += 1,
                Some(_) => {}
                None => missing += 1,
            }
        }
        println!(
            "lightroom: {picks} picked, {rejects} rejected, {} unflagged, {missing} not in catalog",
            shots.len() - picks - rejects - missing
        );
        if !args.include_rejects {
            let before = shots.len();
            shots.retain(|s| s.lr.map(|e| e.pick != -1).unwrap_or(true));
            println!("skipping {} rejected shot(s); --include-rejects to keep them", before - shots.len());
        }
    }
    shots.sort_by_key(|s| s.time);
    let no_exif = shots.iter().filter(|s| !s.time_from_exif).count();
    if no_exif > 0 {
        eprintln!(
            "note: {no_exif} file(s) had no EXIF capture time; used file modified time instead"
        );
    }

    // Time-gap grouping.
    let mut groups: Vec<Vec<&Shot>> = Vec::new();
    for shot in &shots {
        let start_new = match groups.last().and_then(|g| g.last()) {
            Some(prev) => (shot.time - prev.time).num_seconds() as f64 > args.gap,
            None => true,
        };
        if start_new {
            groups.push(Vec::new());
        }
        groups.last_mut().unwrap().push(shot);
    }

    println!(
        "{} photos -> {} groups (gap > {}s starts a new group)",
        shots.len(),
        groups.len(),
        args.gap
    );

    let font = load_font()?;
    let mut manifest: Vec<ManifestGroup> = Vec::new();

    for (gi, group) in groups.iter().enumerate() {
        let gnum = gi + 1;
        let mut sheet_files = Vec::new();
        let pages: Vec<&[&Shot]> = group.chunks(args.per_sheet).collect();
        for (pi, page) in pages.iter().enumerate() {
            let name = if pages.len() > 1 {
                format!("group-{gnum:02}-p{}.jpg", pi + 1)
            } else {
                format!("group-{gnum:02}.jpg")
            };
            let sheet_path = out_dir.join(&name);
            render_sheet(page, &sheet_path, &args, &font, gnum)?;
            println!(
                "  group {gnum:2}: {} shots  {} .. {}  -> {}",
                group.len(),
                group.first().unwrap().time.format("%H:%M:%S"),
                group.last().unwrap().time.format("%H:%M:%S"),
                sheet_path.display()
            );
            sheet_files.push(name);
        }
        manifest.push(ManifestGroup {
            group: gnum,
            start: group.first().unwrap().time.to_string(),
            end: group.last().unwrap().time.to_string(),
            files: group
                .iter()
                .map(|s| ManifestFile {
                    name: s.path.file_name().unwrap().to_string_lossy().into_owned(),
                    time: s.time.to_string(),
                    flag: s.lr.map(|e| {
                        match e.pick {
                            1 => "pick",
                            -1 => "reject",
                            _ => "none",
                        }
                        .to_string()
                    }),
                    rating: s.lr.and_then(|e| e.rating),
                })
                .collect(),
            sheets: sheet_files,
        });
    }

    let manifest_path = out_dir.join("manifest.json");
    fs::write(&manifest_path, serde_json::to_string_pretty(&manifest)?)?;
    println!("manifest: {}", manifest_path.display());
    Ok(())
}

fn capture_time(path: &Path) -> Option<NaiveDateTime> {
    let file = fs::File::open(path).ok()?;
    let mut reader = std::io::BufReader::new(file);
    let exif = exif::Reader::new().read_from_container(&mut reader).ok()?;
    for tag in [exif::Tag::DateTimeOriginal, exif::Tag::DateTime] {
        if let Some(field) = exif.get_field(tag, exif::In::PRIMARY) {
            if let exif::Value::Ascii(ref vs) = field.value {
                if let Some(bytes) = vs.first() {
                    let s = String::from_utf8_lossy(bytes);
                    if let Ok(t) = NaiveDateTime::parse_from_str(s.trim(), "%Y:%m:%d %H:%M:%S") {
                        return Some(t);
                    }
                }
            }
        }
    }
    None
}

fn exposure_summary(path: &Path) -> String {
    let Ok(file) = fs::File::open(path) else { return String::new() };
    let mut reader = std::io::BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) else {
        return String::new();
    };
    let get = |tag| {
        exif.get_field(tag, exif::In::PRIMARY)
            .map(|f| f.display_value().with_unit(&exif).to_string())
    };
    let mut parts = Vec::new();
    if let Some(v) = get(exif::Tag::ExposureTime) {
        parts.push(v);
    }
    if let Some(v) = get(exif::Tag::FNumber) {
        parts.push(v);
    }
    if let Some(v) = get(exif::Tag::PhotographicSensitivity) {
        parts.push(format!("ISO {v}"));
    }
    parts.join("  ")
}

fn load_rgb(path: &Path) -> Result<RgbImage> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let img = if RAW_EXTS.contains(&ext.as_str()) {
        // Fast path: camera-rendered embedded JPEG preview.
        match rawler::analyze::extract_preview_pixels(path, Default::default()) {
            Ok(preview) => {
                // rawler re-exports an older `image`; rebuild via raw bytes.
                let rgb = preview.to_rgb8();
                let (w, h) = (rgb.width(), rgb.height());
                RgbImage::from_raw(w, h, rgb.into_raw())
                    .context("preview buffer size mismatch")?
            }
            Err(_) => {
                // Fallback: full raw decode + quick demosaic.
                let raw = rawler::decode_file(path)
                    .with_context(|| format!("raw decode failed: {}", path.display()))?;
                let (rgb, w, h) = storylight_pipeline::demosaic_half(&raw)?;
                let mut img = RgbImage::new(w, h);
                for (i, px) in img.pixels_mut().enumerate() {
                    let encode =
                        |v: f32| (v.clamp(0.0, 1.0).powf(1.0 / 2.2) * 255.0).round() as u8;
                    *px = Rgb([
                        encode(rgb[i * 3]),
                        encode(rgb[i * 3 + 1]),
                        encode(rgb[i * 3 + 2]),
                    ]);
                }
                img
            }
        }
    } else {
        image::open(path)
            .with_context(|| format!("image open failed: {}", path.display()))?
            .to_rgb8()
    };
    // Apply EXIF orientation (neither rawler previews nor image::open do).
    Ok(match exif_orientation(path) {
        3 => imageops::rotate180(&img),
        6 => imageops::rotate90(&img),
        8 => imageops::rotate270(&img),
        _ => img,
    })
}

fn exif_orientation(path: &Path) -> u32 {
    let Ok(file) = fs::File::open(path) else { return 1 };
    let mut reader = std::io::BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) else { return 1 };
    exif.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .unwrap_or(1)
}

fn load_font() -> Result<FontVec> {
    for candidate in [
        "C:\\Windows\\Fonts\\segoeui.ttf",
        "C:\\Windows\\Fonts\\arial.ttf",
    ] {
        if let Ok(bytes) = fs::read(candidate) {
            if let Ok(font) = FontVec::try_from_vec(bytes) {
                return Ok(font);
            }
        }
    }
    anyhow::bail!("no usable system font found");
}

fn render_sheet(
    shots: &[&Shot],
    out_path: &Path,
    args: &SheetsArgs,
    font: &FontVec,
    group_num: usize,
) -> Result<()> {
    const PAD: u32 = 16;
    const LABEL_H: u32 = 52;
    const HEADER_H: u32 = 40;

    let tile = args.tile;
    let cols = args.cols.min(shots.len() as u32).max(1);
    let rows = (shots.len() as u32).div_ceil(cols);
    let cell_h = tile + LABEL_H;
    let sheet_w = PAD + cols * (tile + PAD);
    let sheet_h = HEADER_H + PAD + rows * (cell_h + PAD);

    let bg = Rgb([28u8, 28, 31]);
    let text_main = Rgb([222u8, 220, 216]);
    let text_dim = Rgb([150u8, 148, 144]);
    let accent = Rgb([217u8, 164, 65]);

    let mut sheet = RgbImage::from_pixel(sheet_w, sheet_h, bg);

    // Header: group number + time range.
    let first = shots.first().unwrap();
    let last = shots.last().unwrap();
    let header = format!(
        "GROUP {group_num}   {}  ({} shots)",
        first.time.format("%Y-%m-%d %H:%M"),
        shots.len()
    );
    draw_text_mut(&mut sheet, accent, PAD as i32, 10, PxScale::from(24.0), font, &header);
    let _ = last;

    for (i, shot) in shots.iter().enumerate() {
        let col = i as u32 % cols;
        let row = i as u32 / cols;
        let cx = PAD + col * (tile + PAD);
        let cy = HEADER_H + PAD + row * (cell_h + PAD);

        match load_rgb(&shot.path) {
            Ok(img) => {
                let (w, h) = (img.width() as f32, img.height() as f32);
                let s = (tile as f32 / w).min(tile as f32 / h);
                let (rw, rh) = ((w * s) as u32, (h * s) as u32);
                let resized =
                    imageops::resize(&img, rw.max(1), rh.max(1), imageops::FilterType::Triangle);
                let ox = cx + (tile - resized.width()) / 2;
                let oy = cy + (tile - resized.height()) / 2;
                imageops::replace(&mut sheet, &resized, ox as i64, oy as i64);
            }
            Err(e) => {
                eprintln!("  skip {}: {e:#}", shot.path.display());
                draw_text_mut(
                    &mut sheet,
                    text_dim,
                    (cx + 12) as i32,
                    (cy + tile / 2) as i32,
                    PxScale::from(18.0),
                    font,
                    "(decode failed)",
                );
            }
        }

        let filename = shot.path.file_name().unwrap().to_string_lossy();
        draw_text_mut(
            &mut sheet,
            text_main,
            cx as i32,
            (cy + tile + 6) as i32,
            PxScale::from(22.0),
            font,
            &filename,
        );
        // Flag badge to the right of the filename.
        if let Some(e) = shot.lr {
            let (badge, color) = match e.pick {
                1 => (Some("PICK"), accent),
                -1 => (Some("REJECT"), Rgb([205u8, 90, 85])),
                _ => (None, text_dim),
            };
            let mut bx = cx + tile - 110;
            if let Some(b) = badge {
                draw_text_mut(&mut sheet, color, bx as i32, (cy + tile + 6) as i32, PxScale::from(22.0), font, b);
            }
            if let Some(r) = e.rating.filter(|r| *r > 0) {
                bx = cx + tile - 190;
                let stars = "*".repeat(r as usize);
                draw_text_mut(&mut sheet, accent, bx as i32, (cy + tile + 6) as i32, PxScale::from(22.0), font, &stars);
            }
        }
        let meta = format!(
            "{}   {}",
            shot.time.format("%H:%M:%S"),
            exposure_summary(&shot.path)
        );
        draw_text_mut(
            &mut sheet,
            text_dim,
            cx as i32,
            (cy + tile + 30) as i32,
            PxScale::from(17.0),
            font,
            meta.trim(),
        );
    }

    let mut out = fs::File::create(out_path)
        .with_context(|| format!("cannot create {}", out_path.display()))?;
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
    sheet.write_with_encoder(encoder)?;
    Ok(())
}
