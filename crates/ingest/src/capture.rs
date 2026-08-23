//! Capture time — when the shutter fired, as distinct from when the file
//! landed on this disk.
//!
//! Storylight has always used the filesystem mtime as a stand-in for capture
//! time (`scan` in this crate builds `Shot::captured` from it, and
//! `describe_collection` builds a collection's whole date range from it).
//! On a camera card that is exactly right: the camera stamps mtime at the
//! moment of exposure, and verified import copies it across, so an imported
//! collection reads back with correct times and nothing here is needed.
//!
//! It is wrong for every folder that arrived any other way. A plain file
//! copy, a Lightroom export, or a restore from backup stamps mtime with the
//! *copy* time, and the shoot silently redates itself. Observed 2026-08-09:
//! "Sunset April 24, 2026" (shot 19:07–19:09 on the 24th, per its own EXIF)
//! displayed as "April 27, 4:49pm – 4:52pm", which is when it was written to
//! E: — and the neighbouring Courthouse Falls collection displayed the same
//! range, because it was copied in the same three minutes.
//!
//! There is no way to tell the two cases apart from the outside, so mtime
//! cannot be trusted even as a heuristic. This module reads the authority
//! instead.

use std::fs;
use std::path::Path;

use chrono::{Local, NaiveDateTime, TimeZone};

use crate::{ext_of, PanicQuiet, RAW_EXTS};

/// What the two clocks say about one file.
#[derive(Debug, Clone, serde::Serialize)]
pub struct FileTimes {
    pub path: String,
    /// EXIF `DateTimeOriginal` as unix seconds, or `None` if the file has no
    /// readable capture time (no EXIF, an unsupported raw, a truncated file).
    pub captured: Option<i64>,
    /// Filesystem mtime as unix seconds.
    pub mtime: Option<i64>,
}

impl FileTimes {
    /// Whether mtime disagrees with capture time by more than `tolerance`
    /// seconds. `false` when there is no capture time to compare against —
    /// an unreadable file is not evidence of a wrong mtime.
    pub fn drifted(&self, tolerance: i64) -> bool {
        match (self.captured, self.mtime) {
            (Some(c), Some(m)) => (c - m).abs() > tolerance,
            _ => false,
        }
    }
}

/// Read both clocks for one file.
pub fn times_of(p: &Path) -> FileTimes {
    FileTimes {
        path: crate::pathkey::from_path(p),
        captured: capture_time(p),
        mtime: mtime_of(p),
    }
}

/// The filesystem mtime, in unix seconds.
pub fn mtime_of(p: &Path) -> Option<i64> {
    let md = fs::metadata(p).ok()?;
    let t: chrono::DateTime<Local> = md.modified().ok()?.into();
    Some(t.timestamp())
}

/// EXIF `DateTimeOriginal`, in unix seconds.
///
/// Two readers, because neither covers the library on its own:
/// `kamadak-exif` handles JPEG/TIFF/HEIF but not Canon's CR3 container, and
/// `rawler` handles raw files but nothing else. Raw extensions go to rawler
/// first and fall back, everything else the other way around.
///
/// EXIF timestamps carry no zone, so the string is read as **local time** —
/// the same assumption the rest of the app makes about mtime, which keeps
/// the two comparable. A photo imported across a timezone change will be off
/// by the offset; that is a known limit of the format, not of this code.
pub fn capture_time(p: &Path) -> Option<i64> {
    let is_raw = ext_of(p).map(|e| RAW_EXTS.contains(&e.as_str())).unwrap_or(false);
    if is_raw {
        capture_time_rawler(p).or_else(|| capture_time_exif(p))
    } else {
        capture_time_exif(p).or_else(|| capture_time_rawler(p))
    }
}

/// `kamadak-exif`: JPEG, TIFF, HEIF, PNG, WebP.
fn capture_time_exif(p: &Path) -> Option<i64> {
    let file = fs::File::open(p).ok()?;
    let mut r = std::io::BufReader::new(file);
    let ex = exif::Reader::new().read_from_container(&mut r).ok()?;
    // DateTimeOriginal is the shutter; DateTime is "file changed" and is the
    // fallback only because some converters drop the former.
    for tag in [exif::Tag::DateTimeOriginal, exif::Tag::DateTimeDigitized, exif::Tag::DateTime] {
        if let Some(f) = ex.get_field(tag, exif::In::PRIMARY) {
            let s = f.display_value().to_string();
            if let Some(t) = parse_exif_datetime(&s) {
                return Some(t);
            }
        }
    }
    None
}

/// The EXIF `OffsetTimeOriginal` a file carries, if any (`"-05:00"`).
///
/// Diagnostic: it is what tells a timezone difference apart from a genuinely
/// wrong mtime, and the two need very different treatment.
pub fn capture_offset(p: &Path) -> Option<String> {
    let _quiet = PanicQuiet::new();
    let owned = p.to_path_buf();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let file = fs::File::open(&owned).ok()?;
        let mut rawfile = rawler::RawFile::new(&owned, std::io::BufReader::new(file));
        let decoder = rawler::get_decoder(&mut rawfile).ok()?;
        let meta = decoder.raw_metadata(&mut rawfile, Default::default()).ok()?;
        meta.exif
            .offset_time_original
            .clone()
            .or_else(|| meta.exif.offset_time.clone())
            .map(|s| s.trim().trim_matches('"').to_string())
    }))
    .ok()
    .flatten()
}

/// `rawler`: CR3 and the other raw containers.
///
/// Wrapped in `catch_unwind` for the reason documented on `thumbnail_jpeg` —
/// rawler 0.6 *panics* rather than returning `Err` on some real files (an
/// in-camera HDR-merged DNG), and a panic here would take down whatever
/// background pass is walking the library.
fn capture_time_rawler(p: &Path) -> Option<i64> {
    let _quiet = PanicQuiet::new();
    let owned = p.to_path_buf();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let file = fs::File::open(&owned).ok()?;
        let mut rawfile = rawler::RawFile::new(&owned, std::io::BufReader::new(file));
        let decoder = rawler::get_decoder(&mut rawfile).ok()?;
        let meta = decoder.raw_metadata(&mut rawfile, Default::default()).ok()?;
        meta.exif.date_time_original.as_deref().and_then(parse_exif_datetime)
    }))
    .ok()
    .flatten()
}

/// The camera facts we lift out of a file's metadata once, during indexing, and
/// store in the catalog so nothing downstream has to re-decode to know them
/// (the DCP model, #60 capture time, #120 camera-fact tags, the info readout).
/// All optional — a file may carry any subset. Serialized to the `photos.exif`
/// JSON blob; `model` and `captured_at` are also promoted to columns.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct ExifFacts {
    pub make: Option<String>,
    /// Camera body, e.g. "Canon EOS R5". Promoted to the `camera_model` column.
    pub model: Option<String>,
    pub serial: Option<String>,
    pub lens: Option<String>,
    pub iso: Option<u32>,
    /// Shutter as it's spoken: "1/200", "0.5s".
    pub shutter: Option<String>,
    /// F-number, e.g. 2.8.
    pub aperture: Option<f32>,
    /// Focal length in mm.
    pub focal_mm: Option<f32>,
    pub orientation: Option<u16>,
    /// EXIF DateTimeOriginal as unix seconds — the real capture time (#60).
    pub captured_at: Option<i64>,
    /// Display-oriented pixel dimensions: the EXIF orientation is already applied
    /// (a quarter-turn portrait reports height > width), so `height > width`
    /// means portrait and the aspect is ready to use without re-consulting
    /// `orientation`. rawler's EXIF struct doesn't carry dimensions, so these come
    /// from a `dummy` header decode (no pixel decode). Promoted to the
    /// `photos.width`/`height` columns (v12).
    pub width: Option<u32>,
    pub height: Option<u32>,
}

/// Read a raw's camera facts from its metadata alone — no pixel decode, so it's
/// cheap enough for a background index pass. Raws only for now (the library is
/// raws); a non-raw returns `None`. `catch_unwind`-guarded for the same reason
/// as the other rawler calls here: rawler 0.6 can *panic* on an unusual file.
pub fn read_exif(p: &Path) -> Option<ExifFacts> {
    let ext = ext_of(p).unwrap_or_default();
    if !RAW_EXTS.contains(&ext.as_str()) {
        return None;
    }
    let _quiet = PanicQuiet::new();
    let owned = p.to_path_buf();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let file = fs::File::open(&owned).ok()?;
        let mut rawfile = rawler::RawFile::new(&owned, std::io::BufReader::new(file));
        let decoder = rawler::get_decoder(&mut rawfile).ok()?;
        let meta = decoder.raw_metadata(&mut rawfile, Default::default()).ok()?;
        let ex = &meta.exif;
        // rawler's EXIF struct carries no dimensions, so read them from a `dummy`
        // header decode — it builds the image geometry (width/height from the IFD)
        // without decoding pixels, so it's cheap enough for this metadata pass.
        // These are the raw sensor dimensions (always landscape); apply the EXIF
        // orientation below so a portrait frame reports height > width.
        let sensor = decoder
            .raw_image(&mut rawfile, Default::default(), true)
            .ok()
            .map(|r| (r.width as u32, r.height as u32))
            .filter(|&(w, h)| w > 0 && h > 0);
        let (width, height) = match sensor {
            Some((w, h)) if matches!(ex.orientation, Some(5 | 6 | 7 | 8)) => (Some(h), Some(w)),
            Some((w, h)) => (Some(w), Some(h)),
            None => (None, None),
        };
        Some(ExifFacts {
            make: clean_str(&meta.make),
            model: clean_str(&meta.model),
            serial: ex.serial_number.as_deref().and_then(clean_str),
            lens: ex.lens_model.as_deref().and_then(clean_str),
            iso: ex.iso_speed_ratings.map(|v| v as u32).or(ex.iso_speed),
            shutter: ex.exposure_time.as_ref().map(rational_shutter),
            aperture: ex.fnumber.as_ref().and_then(rational_f32),
            focal_mm: ex.focal_length.as_ref().and_then(rational_f32),
            orientation: ex.orientation,
            captured_at: ex.date_time_original.as_deref().and_then(parse_exif_datetime),
            width,
            height,
        })
    }))
    .ok()
    .flatten()
}

/// The camera-fact tags derivable from EXIF alone — no model, no pixels (#120).
/// All from fields already in the stored blob, so adding one here re-tags every
/// already-indexed photo on the next read (no re-index). The scene tags (face,
/// landscape, silhouette, …) need the model (#81) and are not here.
///
/// - `wide`/`tall`     — orientation (aspect).
/// - `wide-angle`/`telephoto` — focal length (≤24 mm / ≥135 mm).
/// - `low-light`       — ISO ≥ 3200.
/// - `long-exposure`/`action` — shutter (≥1 s / ≤1/1000 s).
/// - `daylight`/`night` — local capture hour (06–18 / 21–05).
///
/// Lowercase, stable order.
pub fn tags_from_exif(f: &ExifFacts) -> Vec<String> {
    let mut tags: Vec<&'static str> = Vec::new();

    // Shape from the stored, display-oriented dimensions when we have them
    // (schema v12): they already have the EXIF rotation applied, and they are
    // the truth for a file whose orientation tag is missing or lying — which
    // includes every non-raw, and CR3, whose `RawImage.orientation` reads
    // Normal (see `exif_orientation` in the pipeline crate).
    //
    // Orientation is only the fallback now, for rows indexed before v12
    // backfilled dimensions. A square frame counts as "wide": it is not tall,
    // and something has to break the tie.
    match (f.width, f.height) {
        (Some(w), Some(h)) if w > 0 && h > 0 => tags.push(if h > w { "tall" } else { "wide" }),
        _ => match f.orientation {
            Some(5) | Some(6) | Some(7) | Some(8) => tags.push("tall"),
            _ => tags.push("wide"),
        },
    }

    // Angle of view from focal length (full-frame). Normal-ish lengths get no tag.
    if let Some(mm) = f.focal_mm {
        if mm <= 24.0 {
            tags.push("wide-angle");
        } else if mm >= 135.0 {
            tags.push("telephoto");
        }
    }

    if f.iso.is_some_and(|iso| iso >= 3200) {
        tags.push("low-light");
    }

    // Motion from shutter. `shutter` is formatted "1/N" under a second and "Ns"
    // at or over one second, so its shape is the test.
    if let Some(s) = f.shutter.as_deref() {
        if is_long_exposure(s) {
            tags.push("long-exposure");
        } else if is_fast_shutter(s) {
            tags.push("action");
        }
    }

    // The EXIF capture time is parsed as local (see parse_exif_datetime), so its
    // hour is the wall-clock hour the shutter fired. Dawn/dusk (05–06, 18–21)
    // are deliberately left untagged — neither daylight nor night.
    if let Some(ts) = f.captured_at {
        use chrono::Timelike;
        if let chrono::LocalResult::Single(dt) = Local.timestamp_opt(ts, 0) {
            let h = dt.hour();
            if h >= 21 || h < 5 {
                tags.push("night");
            } else if (6..=18).contains(&h) {
                tags.push("daylight");
            }
        }
    }

    tags.into_iter().map(str::to_string).collect()
}

/// A shutter at or over a second — waterfalls, light trails, night. The `>=1 s`
/// branch of `rational_shutter` formats as "Ns" (no slash); the sub-second one
/// as "1/N", so the absence of a slash is the test.
fn is_long_exposure(shutter: &str) -> bool {
    shutter.ends_with('s') && !shutter.contains('/')
}

/// A shutter at or under 1/1000 s — frozen motion (derby, wildlife, a band).
fn is_fast_shutter(shutter: &str) -> bool {
    shutter
        .strip_prefix("1/")
        .and_then(|d| d.parse::<u32>().ok())
        .is_some_and(|d| d >= 1000)
}

fn clean_str(s: &str) -> Option<String> {
    let t = s.trim().trim_matches('"').trim();
    (!t.is_empty()).then(|| t.to_string())
}

fn rational_f32(r: &rawler::formats::tiff::Rational) -> Option<f32> {
    (r.d != 0).then(|| r.n as f32 / r.d as f32)
}

/// A shutter speed the way a photographer reads it: "1/200" when under a second,
/// otherwise "0.5s".
fn rational_shutter(r: &rawler::formats::tiff::Rational) -> String {
    if r.d == 0 {
        return "—".into();
    }
    let secs = r.n as f32 / r.d as f32;
    if secs < 1.0 && r.n != 0 {
        format!("1/{}", (r.d as f32 / r.n as f32).round() as u32)
    } else {
        format!("{}s", (secs * 10.0).round() / 10.0)
    }
}

/// EXIF's own format, `YYYY:MM:DD HH:MM:SS`, read as local time.
fn parse_exif_datetime(s: &str) -> Option<i64> {
    let s = s.trim().trim_matches('"');
    let naive = NaiveDateTime::parse_from_str(s, "%Y:%m:%d %H:%M:%S")
        .or_else(|_| NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S"))
        .ok()?;
    // A DST-ambiguous local time resolves to the earlier of the two; a
    // nonexistent one (spring-forward gap) has no answer and is dropped.
    Local.from_local_datetime(&naive).earliest().map(|t| t.timestamp())
}

/// Whether a drift between mtime and EXIF looks like a clock offset or like a
/// file that was copied.
///
/// Kept because it is what makes a drift *readable* — "this folder was
/// copied" and "this camera was on another clock" look identical until you
/// classify them. It was also the safety guard for the one-off repair pass on
/// 2026-08-09, which rewrote 7383 copy-shifted mtimes across the library; that
/// write path was deleted immediately afterwards rather than kept, since
/// nothing should be rewriting originals routinely and the real fix is to
/// date a collection from EXIF rather than mtime (TODO.md).
///
/// Observed 2026-08-09 across the real library:
///
/// - **Safari**: 1547 of 4097 frames "drifted" — by 3599–3601 seconds, every
///   one of them. That is one hour, and it is an artifact of how a naive
///   local timestamp on an exFAT card is read back across a DST boundary
///   (the camera's own `OffsetTimeOriginal` says `-08:00`, the machine reads
///   at `-04:00`). Those mtimes are *correct*; rewriting them from EXIF would
///   have silently shifted 1481 originals by an hour, and this classifier is
///   what stopped it.
/// - **Sunset April 24, 2026**: all 16 frames drifted by ~250,900 seconds —
///   2.9 days, not hour-aligned. That is a copy: the files were written to E:
///   on the 27th and mtime records the copy, not the shutter.
///
/// So a drift within a couple of seconds of a whole number of hours is
/// treated as a clock offset and left alone by default. Nothing else
/// distinguishes the two cases from the outside: `OffsetTimeOriginal` records
/// the zone the *camera* was set to, which is routinely stale on a trip, so
/// it cannot be trusted as the authority either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum Drift {
    /// mtime and EXIF agree (within tolerance).
    None,
    /// Off by a whole number of hours — a zone or DST reading difference.
    ClockOffset,
    /// Off by something that is not a whole number of hours — a copy.
    Copied,
}

/// Drift smaller than this is agreement, not drift. A minute, because a
/// camera writes the file a few seconds after the shutter and an in-camera
/// HDR merge takes longer still (`BH1A2594-HDR.dng`, 3 s).
pub const AGREE_SECS: i64 = 60;

/// How far from an exact hour still reads as a clock offset. Two *minutes*,
/// not two seconds: Safari's hour-shifted frames land anywhere from 3599 to
/// 3674 seconds out, because the shift is an hour plus however long the
/// camera took to finish writing. A tight window classified 82 of them as
/// copies and would have rewritten them.
///
/// The bias is deliberate. Too wide and a real copy that happens to land near
/// an hour boundary is skipped — the file keeps a wrong date until someone
/// looks again. Too narrow and a correct file is silently rewritten. Only one
/// of those is recoverable.
pub const NEAR_HOUR_SECS: i64 = 120;

/// Classify a drift of `secs` (mtime − capture).
///
/// `hours_within` is how close to an exact hour boundary still counts as a
/// clock offset; see [`NEAR_HOUR_SECS`] for why it is minutes, not seconds.
pub fn classify_drift(secs: i64, tolerance: i64, hours_within: i64) -> Drift {
    if secs.abs() <= tolerance {
        return Drift::None;
    }
    // How far this drift sits from the nearest whole hour.
    let from_hour = (secs.abs() % 3600).min(3600 - (secs.abs() % 3600));
    // Beyond about a day, "a whole number of hours" stops being evidence of a
    // zone difference and starts being a coincidence.
    if from_hour <= hours_within && secs.abs() <= 26 * 3600 {
        return Drift::ClockOffset;
    }
    Drift::Copied
}
