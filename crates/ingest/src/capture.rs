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
