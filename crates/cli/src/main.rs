//! slcli — Storylight command-line tools.
//!
//! `slcli sheets <dir>` groups photos into scenes by capture-time gaps and
//! renders labeled contact sheets per group, sized for AI review.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

// Parallel raw decodes contend in the Windows heap (#575, docs/old/decisions-2026-10.md).
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use ab_glyph::{FontVec, PxScale};
use anyhow::{Context, Result};
use chrono::NaiveDateTime;
use clap::Parser;
use image::{imageops, Rgb, RgbImage};
use imageproc::drawing::{draw_text_mut, text_size};
use serde::Serialize;

use storylight_ingest::{is_raw_path, IMG_EXTS, RAW_EXTS};

#[derive(Parser)]
#[command(name = "slcli", about = "Storylight command-line tools", version)]
enum Cmd {
    /// Group photos by capture time and render labeled contact sheets.
    Sheets(SheetsArgs),
}

/// `--per-sheet`: at least one image a sheet (0 made `chunks` panic, MCP-34).
fn per_sheet_arg(s: &str) -> Result<usize, String> {
    let n: usize = s.parse().map_err(|_| format!("'{s}' is not a number"))?;
    if n >= 1 { Ok(n) } else { Err("must be at least 1".into()) }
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
    /// Grid columns per sheet (at least 1)
    #[arg(long, default_value_t = 3, value_parser = clap::value_parser!(u32).range(1..))]
    cols: u32,
    /// Tile box size in px (images are fitted inside a tile×tile box; at least 200)
    #[arg(long, default_value_t = 800, value_parser = clap::value_parser!(u32).range(200..))]
    tile: u32,
    /// Maximum images per sheet (a group spanning more gets multiple pages; at least 1)
    #[arg(long, default_value_t = 9, value_parser = per_sheet_arg)]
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
    /// Render one tile per detected bracket instead of every frame
    #[arg(long)]
    collapse_brackets: bool,
    /// Frames this far apart (seconds) can belong to the same bracket
    #[arg(long, default_value_t = 2.0)]
    bracket_window: f64,
    /// A bracket must span at least this many stops of metered EV
    #[arg(long, default_value_t = 1.0)]
    bracket_span: f64,
    /// Multiplier on the 1/focal shutter rule: 2.0 demands 1/(2*focal) and so
    /// warns more often, 0.5 tolerates 1/(0.5*focal) and warns less
    #[arg(long, default_value_t = 1.0)]
    shutter_rule: f64,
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
    orientation: u32,
    exposure: String,
    exp: Exposure,
    bracket: Option<Bracket>,
    lr: Option<LrEntry>,
}

/// Numeric exposure settings, kept alongside the display string so grouping
/// and the shutter check have something to compute with.
#[derive(Clone, Copy, Default)]
struct Exposure {
    /// Seconds.
    shutter: Option<f64>,
    fnum: Option<f64>,
    iso: Option<u32>,
    /// Millimetres, as recorded — not corrected for sensor crop.
    focal: Option<f64>,
}

impl Exposure {
    /// Metered EV referred to ISO 100. Higher means a darker rendering, so a
    /// bracket set shows up as a spread of values a stop or more apart while a
    /// burst at fixed settings collapses to a single value.
    fn ev100(&self) -> Option<f64> {
        let (t, n) = (self.shutter?, self.fnum?);
        if t <= 0.0 || n <= 0.0 {
            return None;
        }
        let iso = self.iso.unwrap_or(100).max(1) as f64;
        Some((n * n / t).log2() - (iso / 100.0).log2())
    }

    /// Stops past the reciprocal rule (1/focal), scaled by `rule`. Positive
    /// means slower than the rule allows. None when either half is unknown.
    ///
    /// This is a camera-shake heuristic only: it says nothing about subject
    /// movement, which needs a faster shutter than 1/focal at any focal length.
    fn stops_below_reciprocal(&self, rule: f64) -> Option<f64> {
        let (t, f) = (self.shutter?, self.focal?);
        if t <= 0.0 || f <= 0.0 || rule <= 0.0 {
            return None;
        }
        Some((t * f * rule).log2())
    }
}

/// Where a frame sits inside a detected bracket set.
#[derive(Clone, Copy, PartialEq)]
enum BracketRole {
    /// The raw nearest the middle of the set — the one to merge from.
    Base,
    /// An over- or under-exposed raw.
    Wing,
    /// A non-raw sharing the set's timestamps: the camera's own HDR composite.
    Hdr,
}

#[derive(Clone, Copy)]
struct Bracket {
    id: usize,
    role: BracketRole,
    /// 1-based position in the set, and how many frames it holds.
    index: usize,
    size: usize,
}

struct RawExtra {
    time: Option<NaiveDateTime>,
    orientation: u32,
    exposure: String,
    exp: Exposure,
}

/// Runs a rawler call on `path` the way the app does (#399): a raw whose header is not a raw container is refused
/// before rawler sees it (a zeroed header makes rawler try a multi-GB allocation, which aborts the process), and a
/// panic inside rawler becomes an `Err`, so one bad file is skipped and the run goes on.
fn guarded<T>(path: &Path, f: impl FnOnce() -> Result<T>) -> Result<T> {
    if is_raw_path(path) && !storylight_ingest::looks_like_raw(path) {
        anyhow::bail!("not a raw file (corrupt or truncated header): {}", path.display());
    }
    let _quiet = storylight_ingest::PanicQuiet::new();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(result) => result,
        Err(_) => anyhow::bail!("raw decode panicked (corrupt or unusual raw metadata): {}", path.display()),
    }
}

/// Metadata for raw formats via rawler (kamadak-exif can't parse CR3's
/// ISO-BMFF container). Reads headers only — no pixel decode.
fn raw_extra(path: &Path) -> Option<RawExtra> {
    guarded(path, || Ok(raw_extra_inner(path))).ok().flatten()
}

fn raw_extra_inner(path: &Path) -> Option<RawExtra> {
    let rawfile = rawler::rawsource::RawSource::new(path).ok()?;
    let decoder = rawler::get_decoder(&rawfile).ok()?;
    let md = decoder.raw_metadata(&rawfile, &Default::default()).ok()?;
    let e = &md.exif;
    let time = e
        .date_time_original
        .as_deref()
        .or(e.create_date.as_deref())
        .and_then(|s| NaiveDateTime::parse_from_str(s.trim(), "%Y:%m:%d %H:%M:%S").ok());
    let mut parts = Vec::new();
    let mut exp = Exposure::default();
    if let Some(t) = &e.exposure_time {
        parts.push(if t.n == 1 {
            format!("1/{}", t.d)
        } else if t.d == 1 {
            format!("{}s", t.n)
        } else {
            format!("{}/{}", t.n, t.d)
        });
        exp.shutter = Some(t.n as f64 / t.d.max(1) as f64);
    }
    if let Some(f) = &e.fnumber {
        parts.push(format!("f/{:.1}", f.n as f32 / f.d.max(1) as f32));
        exp.fnum = Some(f.n as f64 / f.d.max(1) as f64);
    }
    if let Some(iso) = e.iso_speed_ratings {
        parts.push(format!("ISO {iso}"));
        exp.iso = Some(iso as u32);
    }
    if let Some(f) = &e.focal_length {
        exp.focal = Some(f.n as f64 / f.d.max(1) as f64);
    }
    Some(RawExtra {
        time,
        orientation: e.orientation.unwrap_or(1) as u32,
        exposure: parts.join("  "),
        exp,
    })
}

#[derive(Serialize)]
struct ManifestFile {
    name: String,
    time: String,
    /// "pick" | "reject" | "none" | null (not in catalog / no catalog given)
    flag: Option<String>,
    rating: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bracket: Option<ManifestBracket>,
    /// Stops slower than the reciprocal rule; absent when within it or unknown.
    #[serde(skip_serializing_if = "Option::is_none")]
    slow_shutter_stops: Option<f64>,
}

#[derive(Serialize)]
struct ManifestBracket {
    id: usize,
    /// "base" | "wing" | "hdr"
    role: String,
    index: usize,
    size: usize,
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

/// Tag exposure brackets in a time-sorted list.
///
/// A bracket is a run of frames each within `window` seconds of the previous
/// one, holding at least two raws whose metered EV spans `min_span` stops or
/// more. The span test is what separates a bracket from a burst: frames fired
/// at fixed settings collapse to a single EV no matter how fast they came.
///
/// Returns (sets, frames covered).
fn detect_brackets(shots: &mut [Shot], window: f64, min_span: f64) -> (usize, usize) {
    /// Beyond this a run is a burst that happened to drift in exposure, not a
    /// bracket — no camera brackets more than nine frames.
    const MAX_LEN: usize = 9;

    let mut sets = 0;
    let mut covered = 0;
    let mut i = 0;
    while i < shots.len() {
        let mut j = i + 1;
        while j < shots.len() && (shots[j].time - shots[j - 1].time).num_seconds() as f64 <= window
        {
            j += 1;
        }
        let len = j - i;
        if (2..=MAX_LEN).contains(&len) && tag_bracket(&mut shots[i..j], min_span, sets + 1) {
            sets += 1;
            covered += len;
        }
        i = j;
    }
    (sets, covered)
}

/// Decide whether one run is a bracket and, if so, label each frame's role.
fn tag_bracket(run: &mut [Shot], min_span: f64, id: usize) -> bool {
    let size = run.len();
    // Only raws are exposures. A non-raw sharing these timestamps was written
    // by the camera alongside them — the in-camera HDR composite.
    let raws: Vec<usize> = (0..size).filter(|&k| is_raw_path(&run[k].path)).collect();
    if raws.len() < 2 {
        return false;
    }
    let Some(evs) = raws.iter().map(|&k| run[k].exp.ev100()).collect::<Option<Vec<f64>>>() else {
        return false;
    };
    let lo = evs.iter().copied().fold(f64::INFINITY, f64::min);
    let hi = evs.iter().copied().fold(f64::NEG_INFINITY, f64::max);
    if hi - lo < min_span {
        return false;
    }

    // Base = the raw nearest the middle of the spread; that is the frame to
    // merge from and the one worth showing when the set is collapsed.
    let median = {
        let mut sorted = evs.clone();
        sorted.sort_by(|a, b| a.partial_cmp(b).unwrap());
        sorted[sorted.len() / 2]
    };
    let base = raws
        .iter()
        .zip(&evs)
        .min_by(|(_, a), (_, b)| {
            (*a - median).abs().partial_cmp(&(*b - median).abs()).unwrap()
        })
        .map(|(&k, _)| k);

    for k in 0..size {
        let role = if !is_raw_path(&run[k].path) {
            BracketRole::Hdr
        } else if Some(k) == base {
            BracketRole::Base
        } else {
            BracketRole::Wing
        };
        run[k].bracket = Some(Bracket { id, role, index: k + 1, size });
    }
    true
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
        let is_raw = RAW_EXTS.contains(&ext.as_str());
        let (time_opt, orientation, exposure, exp) = if is_raw {
            match raw_extra(path) {
                Some(rx) => (rx.time, rx.orientation, rx.exposure, rx.exp),
                None => (None, 1, String::new(), Exposure::default()),
            }
        } else {
            let (summary, exp) = exposure_summary(path);
            (capture_time(path), exif_orientation(path), summary, exp)
        };
        let (time, from_exif) = match time_opt {
            Some(t) => (t, true),
            None => {
                let mtime = entry.metadata()?.modified()?;
                let dt: chrono::DateTime<chrono::Local> = mtime.into();
                (dt.naive_local(), false)
            }
        };
        shots.push(Shot {
            path: path.to_path_buf(),
            time,
            time_from_exif: from_exif,
            orientation,
            exposure,
            exp,
            bracket: None,
            lr: None,
        });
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

    // Exposure brackets.
    let (sets, covered) = detect_brackets(&mut shots, args.bracket_window, args.bracket_span);
    if sets > 0 {
        println!(
            "brackets: {sets} set(s) covering {covered} frames -> {} distinct exposures",
            shots.len() - covered + sets
        );
        if args.collapse_brackets {
            let before = shots.len();
            shots.retain(|s| s.bracket.map_or(true, |b| b.role == BracketRole::Base));
            println!("collapsing brackets: hiding {} frame(s)", before - shots.len());
        } else {
            println!("  --collapse-brackets renders one tile per set");
        }
    }

    // Shutter-speed check against the reciprocal rule.
    let slow: Vec<f64> = shots
        .iter()
        .filter_map(|s| s.exp.stops_below_reciprocal(args.shutter_rule))
        .filter(|&stops| stops > 0.0)
        .collect();
    if !slow.is_empty() {
        let severe = slow.iter().filter(|&&s| s >= 1.0).count();
        println!(
            "shutter: {} shot(s) slower than 1/focal, {severe} of them by a stop or more",
            slow.len()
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
            let slow = group
                .iter()
                .filter(|s| {
                    s.exp
                        .stops_below_reciprocal(args.shutter_rule)
                        .is_some_and(|stops| stops > 0.0)
                })
                .count();
            let note = if slow > 0 { format!("  [{slow} slow]") } else { String::new() };
            println!(
                "  group {gnum:2}: {} shots{note}  {} .. {}  -> {}",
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
                    bracket: s.bracket.map(|b| ManifestBracket {
                        id: b.id,
                        role: match b.role {
                            BracketRole::Base => "base",
                            BracketRole::Wing => "wing",
                            BracketRole::Hdr => "hdr",
                        }
                        .to_string(),
                        index: b.index,
                        size: b.size,
                    }),
                    slow_shutter_stops: s
                        .exp
                        .stops_below_reciprocal(args.shutter_rule)
                        .filter(|&stops| stops > 0.0)
                        .map(|stops| (stops * 100.0).round() / 100.0),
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

fn exposure_summary(path: &Path) -> (String, Exposure) {
    let Ok(file) = fs::File::open(path) else { return (String::new(), Exposure::default()) };
    let mut reader = std::io::BufReader::new(file);
    let Ok(exif) = exif::Reader::new().read_from_container(&mut reader) else {
        return (String::new(), Exposure::default());
    };
    let get = |tag| {
        exif.get_field(tag, exif::In::PRIMARY)
            .map(|f| f.display_value().with_unit(&exif).to_string())
    };
    let rational = |tag| {
        exif.get_field(tag, exif::In::PRIMARY)
            .and_then(|f| match f.value {
                exif::Value::Rational(ref v) => v.first().map(|r| r.to_f64()),
                _ => None,
            })
    };
    let mut parts = Vec::new();
    let mut exp = Exposure::default();
    if let Some(v) = get(exif::Tag::ExposureTime) {
        parts.push(v);
    }
    if let Some(v) = get(exif::Tag::FNumber) {
        parts.push(v);
    }
    if let Some(v) = get(exif::Tag::PhotographicSensitivity) {
        parts.push(format!("ISO {v}"));
    }
    exp.shutter = rational(exif::Tag::ExposureTime);
    exp.fnum = rational(exif::Tag::FNumber);
    exp.focal = rational(exif::Tag::FocalLength);
    exp.iso = exif
        .get_field(exif::Tag::PhotographicSensitivity, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0));
    (parts.join("  "), exp)
}

/// A raw's pixels: the camera's embedded preview, else a full decode and a quick demosaic. Call it through
/// [`guarded`].
fn load_raw_rgb(path: &Path) -> Result<RgbImage> {
    // Fast path: camera-rendered embedded JPEG preview.
    Ok(match rawler::analyze::extract_preview_pixels(path, &Default::default()) {
        Ok(preview) => preview.into_rgb8(),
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
    })
}

fn load_rgb(path: &Path, orientation: u32) -> Result<RgbImage> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    let img = if RAW_EXTS.contains(&ext.as_str()) {
        guarded(path, || load_raw_rgb(path))?
    } else {
        image::open(path)
            .with_context(|| format!("image open failed: {}", path.display()))?
            .to_rgb8()
    };
    // Apply EXIF orientation (neither rawler previews nor image::open do).
    Ok(match orientation {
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

        match load_rgb(&shot.path, shot.orientation) {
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
        let meta = format!("{}   {}", shot.time.format("%H:%M:%S"), shot.exposure);
        let meta_scale = PxScale::from(17.0);
        let meta_y = (cy + tile + 30) as i32;
        let meta = meta.trim();
        draw_text_mut(&mut sheet, text_dim, cx as i32, meta_y, meta_scale, font, meta);

        // Badges run on after the exposure, each measured so they don't overlap.
        let mut bx = cx as i32 + text_size(meta_scale, font, meta).0 as i32 + 14;
        let mut badge = |text: &str, color: Rgb<u8>, sheet: &mut RgbImage| {
            draw_text_mut(sheet, color, bx, meta_y, meta_scale, font, text);
            bx += text_size(meta_scale, font, text).0 as i32 + 12;
        };
        if let Some(b) = shot.bracket {
            let label = match b.role {
                BracketRole::Base => format!("BKT {}/{} base", b.index, b.size),
                BracketRole::Wing => format!("BKT {}/{}", b.index, b.size),
                BracketRole::Hdr => format!("BKT {}/{} hdr", b.index, b.size),
            };
            let color = match b.role {
                BracketRole::Base => accent,
                BracketRole::Wing => text_dim,
                BracketRole::Hdr => Rgb([120u8, 170, 205]),
            };
            badge(&label, color, &mut sheet);
        }
        if let Some(stops) = shot.exp.stops_below_reciprocal(args.shutter_rule) {
            if stops >= 1.0 {
                badge("SHAKE RISK", Rgb([205u8, 90, 85]), &mut sheet);
            } else if stops > 0.0 {
                badge("SLOW", accent, &mut sheet);
            }
        }
    }

    let mut out = fs::File::create(out_path)
        .with_context(|| format!("cannot create {}", out_path.display()))?;
    let encoder = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut out, 88);
    sheet.write_with_encoder(encoder)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// MCP-34: numeric options that would panic or wrap are refused by the parser, with the range in the message.
    #[test]
    fn sheet_options_that_would_panic_are_refused_by_the_parser() {
        let parse = |extra: &[&str]| Cmd::try_parse_from(["slcli", "sheets", "c:/x"].iter().chain(extra));
        assert!(parse(&[]).is_ok());
        assert!(parse(&["--per-sheet", "1", "--cols", "1", "--tile", "200"]).is_ok());
        let e = parse(&["--per-sheet", "0"]).err().expect("per-sheet 0").to_string();
        assert!(e.contains("per-sheet") && e.contains("at least 1"), "{e}");
        assert!(parse(&["--cols", "0"]).is_err());
        assert!(parse(&["--tile", "199"]).is_err());
        assert!(parse(&["--tile", "0"]).is_err());
        assert!(parse(&["--per-sheet", "x"]).is_err());
    }

    fn temp_file(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("slcli-guard-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let p = dir.join(name);
        fs::write(&p, bytes).unwrap();
        p
    }

    /// #399: a raw with a zeroed header (a failed card copy) must never reach rawler, which would try a multi-GB
    /// allocation and abort the whole run.
    #[test]
    fn a_zeroed_header_raw_is_refused_before_rawler_is_called() {
        let p = temp_file("zeroed.CR2", &[0u8; 64]);
        let called = Cell::new(false);
        let r = guarded(&p, || {
            called.set(true);
            Ok(1)
        });
        assert!(r.is_err() && !called.get(), "rawler was called on a zeroed header: {r:?}");
        assert!(raw_extra(&p).is_none());
        assert!(load_rgb(&p, 1).is_err());
    }

    /// #399: a panic inside rawler becomes an error, so the next file is still read.
    #[test]
    fn a_panic_in_a_raw_decode_is_an_error_not_the_end_of_the_run() {
        let mut ok = vec![b'I', b'I', 42, 0, 8, 0, 0, 0];
        ok.resize(64, 0);
        let p = temp_file("looks-ok.CR2", &ok);
        let r: Result<u8> = guarded(&p, || panic!("index out of bounds"));
        assert!(r.is_err());
        let next = guarded(&p, || Ok(7)).unwrap();
        assert_eq!(next, 7);
    }

    /// A file that is not a raw by extension is not held to the raw header check.
    #[test]
    fn a_non_raw_is_not_held_to_the_raw_header_check() {
        let p = temp_file("a.jpg", &[0u8; 16]);
        assert_eq!(guarded(&p, || Ok(3)).unwrap(), 3);
    }
}
