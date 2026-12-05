//! Storylight library — reading an imported collection and grouping its frames
//! by visual similarity.
//!
//! Hierarchy: **catalog → collection → grouping → image**. A *collection* is one
//! imported event on disk; a *grouping* is a run of visually similar frames
//! inside it (a burst, a pose, a setup), which the UI draws as a stack of prints
//! and the user may optionally name.

mod analysis;
pub use analysis::Measured;

/// Whether the image-text embedding (#790) still has to be made for `path`: the model's file is installed and the frame's stored record lacks a
/// current embedding (and has not failed on this model). A frame with no record needs it too: its analysis pass measures it with the rest. False
/// everywhere while the model is not installed. The backfill after the Words model is downloaded queues exactly these photos.
pub fn clip_embedding_needed(path: &std::path::Path) -> bool {
    analysis::clip_needed_for(path, describe::model_present())
}

/// [`clip_embedding_needed`]'s reason, one word (see `analysis::clip_state_of`): for the log.
pub fn clip_embedding_state(path: &std::path::Path) -> &'static str {
    analysis::clip_state_of(path, describe::model_present())
}

/// The faces stored in a frame's analysis record, each as `[x1, y1, x2, y2]` fractions of
/// the upright frame, largest first; `None` when the frame has no record or none with
/// detections. Reads the record only: no decode, no waiting for a pass (Winnow's matching
/// point, #579).
pub fn stored_face_boxes(path: &std::path::Path) -> Option<Vec<[f32; 4]>> {
    let m = analysis::stored(path)?;
    let s = m.subjects?;
    Some(s.faces.iter().map(|f| [f.rect.x1, f.rect.y1, f.rect.x2, f.rect.y2]).collect())
}
/// The people stored in a frame's analysis record, each as `[x1, y1, x2, y2]` fractions of the upright frame,
/// in the order found; `None` when the frame has no record or none with detections.
pub fn stored_person_boxes(path: &std::path::Path) -> Option<Vec<[f32; 4]>> {
    let m = analysis::stored(path)?;
    let s = m.subjects?;
    Some(s.persons.iter().map(|p| [p.rect.x1, p.rect.y1, p.rect.x2, p.rect.y2]).collect())
}
/// The subjects stored in a frame's analysis record that a Texture amount can follow (#749): people and animals the detector was at least
/// `min_score` sure of, each as `[x1, y1, x2, y2]` fractions of the upright frame, most confident first; `None` when the frame has no record or none
/// with detections.
pub fn stored_subject_boxes(path: &std::path::Path, min_score: f32) -> Option<Vec<[f32; 4]>> {
    let m = analysis::stored(path)?;
    let s = m.subjects?;
    let mut found: Vec<(f32, [f32; 4])> = s.persons.iter().map(|p| (p.score, [p.rect.x1, p.rect.y1, p.rect.x2, p.rect.y2])).chain(s.objects.iter().filter(|o| o.animal).map(|o| (o.score, [o.rect.x1, o.rect.y1, o.rect.x2, o.rect.y2]))).filter(|(score, _)| *score >= min_score).collect();
    found.sort_by(|a, b| b.0.total_cmp(&a.0));
    Some(found.into_iter().map(|(_, r)| r).collect())
}
pub mod subjects;
pub mod describe;
pub mod describe_words;
pub mod expression;
pub mod face_rating;
pub mod ai_mask;
pub mod face_parts;
pub mod scene;
mod blown;
pub use blown::{blown_probe, BlownArea};
mod rawclip;
pub use rawclip::{channel_whites, count_clipped, count_clipped_by_channel, raw_clip_probe, RawClip};
pub mod brackets;
pub mod work;
pub mod histogram;
pub mod rawcheck;
pub use rawcheck::{raw_check_collection, raw_check_collection_with, raw_clip_job, store_raw_clip, PlanFrame, RawCheckReport};
pub mod rubric;
pub mod presenter;
pub mod sheet;
pub mod tags;
pub mod winner;
pub mod tone;
pub mod spotmap;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Local};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Frame {
    pub path: String,
    pub filename: String,
    /// Capture time as text (local): EXIF DateTimeOriginal, the mtime when absent.
    pub captured: String,
    /// Capture time, unix seconds (EXIF; the mtime when absent). Clustering sorts
    /// and measures gaps on this (HDR WP2: it was the mtime).
    pub epoch: i64,
    /// The file's mtime, unix seconds: what the UI versions thumbnail URLs by
    /// (#99). A scan fills it and the catalog keeps it (`photos.mtime`); 0 only
    /// for a photo no scan has seen yet, where the UI falls back to `epoch`.
    #[serde(default)]
    pub mtime: i64,
    pub size: u64,
    /// 64-bit difference hash of the thumbnail, as a hex string for the UI.
    pub phash: String,
    /// A raw file (CR3, DNG, ...) as opposed to a camera JPG and the like.
    #[serde(default)]
    pub raw: bool,
    /// Metered EV at ISO 100 ([`rawcheck::ev100`]); None when the header lacks
    /// shutter, aperture or ISO. Clustering input, not sent to the UI.
    #[serde(skip)]
    pub ev: Option<f64>,
    /// The ISO from the header (raws only); with the EV it tells a bracket (one ISO) from an auto-ISO burst (#748).
    /// Clustering input, not sent to the UI.
    #[serde(skip)]
    pub iso: Option<u32>,
    /// A Lightroom-style merged DNG whose pixels Storylight cannot read (see
    /// [`brackets::Shot::unreadable`]). Clustering input, not sent to the UI.
    #[serde(skip)]
    pub unreadable: bool,
}

#[derive(Serialize, Clone, Debug)]
pub struct Grouping {
    /// Stable id: collection path + the first frame's filename. Survives a
    /// changed similarity threshold as long as the run still starts there, so a
    /// name the user typed is not casually lost.
    pub key: String,
    pub anchor_file: String,
    pub start: String,
    pub end: String,
    pub count: usize,
    pub name: Option<String>,
    /// Deterministic seed for the stack's scatter angles, so a grouping looks
    /// the same every time it is drawn instead of reshuffling on each render.
    pub seed: u32,
    /// True when this grouping is a user-made manual stack (so the UI can offer
    /// to dissolve it back into automatic clustering).
    #[serde(default)]
    pub is_stack: bool,
    /// The persisted stack's stable id, when this grouping was read back from the
    /// catalog (the handle `update_stack_images` addresses). `None` for a
    /// grouping produced fresh by a clustering pass, before it is persisted.
    #[serde(default)]
    pub uuid: Option<String>,
    pub frames: Vec<Frame>,
}

#[derive(Serialize, Clone, Debug)]
pub struct Collection {
    pub path: String,
    pub name: String,
    pub count: usize,
    pub total_bytes: u64,
    pub start: String,
    pub end: String,
    /// False when the collection's folder is no longer there AND its drive is (#870: an offline collection is present, it can be opened).
    pub present: bool,
    /// True when the collection's root (its drive) is not there right now: everything shown is what the catalog kept.
    pub offline: bool,
    /// A frame to show as the cover tile.
    pub cover: Option<String>,
    /// Answered from the catalog alone and the catalog holds no photo of it: never opened, so not read yet (#59). What is shown (0 photos, no cover, no dates)
    /// is "nothing known", not "nothing there"; a collection described from its folder is never marked.
    pub unread: bool,
}

/// How aggressively to merge neighbouring frames into one grouping.
#[derive(Serialize, Deserialize, Clone, Copy, Debug)]
pub struct StackingParams {
    /// Frames further apart in time than this always start a new grouping.
    pub gap_secs: i64,
    /// How far (0..64, [`distance`]) a frame may be from a stack as a whole, its
    /// centroid, to join it. Higher = looser. [`NEIGHBOUR`] is the other way in.
    pub max_distance: u32,
}

impl Default for StackingParams {
    fn default() -> Self {
        Self { gap_secs: 120, max_distance: 12 }
    }
}

/// How far a frame may be from the frame just before it to join its stack when it
/// is not close to the stack as a whole (a burst: each frame next to the last, the
/// stack drifting). Much smaller than [`StackingParams::max_distance`]: with both
/// at 22 a slowly drifting sequence kept joining until a cap cut it (gone since #1026), and stacks
/// came out as runs of 12 with different compositions in them (#580, JW
/// 2026-09-12: stacks are to be VERY similar).
const NEIGHBOUR: f32 = 6.0;

/// How many times [`StackingParams::max_distance`] a frame joined by the neighbour rule may be from its stack as a whole (#1026:
/// with no cap on a stack's size this is what keeps a slow drift, each step small, from chaining into one stack; the tech lead's
/// starting value, to be moved only by what the stack_stats run on real collections shows).
const DRIFT_REACH: f32 = 2.0;

/// Is this a media file we group? Re-exported from `storylight_ingest`, which
/// owns the one definition — this predicate had five copies across the
/// workspace (CODE-REVIEW-FINDINGS.md #33).
pub use storylight_ingest::is_media_path;

fn is_media(p: &Path) -> bool {
    is_media_path(p)
}

/// One media file of a folder, as one directory enumeration gives it (#299).
#[derive(Clone, Debug)]
pub struct MediaEntry {
    pub path: PathBuf,
    /// Modification time, unix seconds; `None` when the file system gave none.
    pub mtime: Option<i64>,
    pub size: u64,
}

/// A folder's own media files (not its subfolders'), from ONE enumeration: the entry's own file type and
/// metadata, which the directory read already carries on Windows, so there is no stat per file. Home used to
/// read each recent folder three times, with a stat or two per file each time (`is_file`, `metadata`), and
/// every collection's folder again for its count. A symlink is not followed (it is not a file here).
pub fn media_listing(dir: &str) -> Vec<MediaEntry> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.filter_map(|e| e.ok())
        .filter_map(|e| {
            if !e.file_type().ok()?.is_file() {
                return None;
            }
            let path = e.path();
            if !is_media(&path) {
                return None;
            }
            let md = e.metadata().ok();
            let mtime = md.as_ref().and_then(|m| m.modified().ok()).map(|t| DateTime::<Local>::from(t).timestamp());
            Some(MediaEntry { path, mtime, size: md.map_or(0, |m| m.len()) })
        })
        .collect()
}

/// Whether a path is an Adobe DNG (#792: the automatic cover choices avoid one while anything else can be drawn).
pub fn is_dng(path: &std::path::Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dng"))
}

/// How many media files a folder holds directly: the entry's file type only, nothing statted.
pub fn count_media(dir: &str) -> usize {
    std::fs::read_dir(dir)
        .map(|rd| rd.filter_map(|e| e.ok()).filter(|e| e.file_type().is_ok_and(|t| t.is_file()) && is_media(&e.path())).count())
        .unwrap_or(0)
}

/// Summarise a folder as a collection without hashing anything. `cover_override`
/// wins over the auto-picked (earliest-modified) frame when set.
pub fn describe_collection(dir: &str, name: &str, cover_override: Option<&str>) -> Collection {
    describe_collection_from(dir, name, cover_override, &media_listing(dir))
}

/// [`describe_collection`] over a listing the caller already has (Home shares one between the description
/// and the samples).
pub fn describe_collection_from(dir: &str, name: &str, cover_override: Option<&str>, files: &[MediaEntry]) -> Collection {
    let p = PathBuf::from(dir);
    let mut bytes = 0u64;
    let mut first: Option<i64> = None;
    let mut last: Option<i64> = None;
    let mut cover: Option<(i64, String)> = None;
    // The earliest DNG, used only when the folder holds nothing else (#792).
    let mut dng_cover: Option<(i64, String)> = None;
    for f in files {
        bytes += f.size;
        if let Some(s) = f.mtime {
            first = Some(first.map_or(s, |a: i64| a.min(s)));
            last = Some(last.map_or(s, |b: i64| b.max(s)));
            // Cover = the earliest frame (the one before the shoot got going), never a DNG while another kind is there.
            let slot = if is_dng(&f.path) { &mut dng_cover } else { &mut cover };
            if slot.as_ref().map_or(true, |(t, _)| s < *t) {
                *slot = Some((s, storylight_ingest::pathkey::from_path(&f.path)));
            }
        }
    }
    let cover = cover.or(dng_cover);
    let count = files.len();
    let fmt = |e: Option<i64>| {
        e.and_then(|s| DateTime::from_timestamp(s, 0))
            .map(|t| {
                t.with_timezone(&Local)
                    .naive_local()
                    .format("%Y-%m-%d %H:%M:%S")
                    .to_string()
            })
            .unwrap_or_default()
    };
    Collection {
        present: p.is_dir(),
        offline: false,
        path: dir.to_string(),
        name: name.to_string(),
        count,
        total_bytes: bytes,
        start: fmt(first),
        end: fmt(last),
        cover: cover_override.map(String::from).or(cover.map(|(_, p)| p)),
        unread: false,
    }
}

#[cfg(test)]
mod media_listing_tests {
    use super::*;

    /// #299: one listing says what the three old reads said: the folder's own media files (not its subfolders'
    /// or other kinds), counted, sized and dated, and the count alone agrees.
    /// #792: the automatic cover of a collection is never a DNG while it holds another kind of photo; a folder of DNGs only still
    /// has a DNG cover, and a cover the user set stands.
    #[test]
    fn a_collections_automatic_cover_skips_dngs_unless_they_are_all_there_is() {
        let entry = |name: &str, mtime: i64| MediaEntry { path: PathBuf::from(format!("C:/shoot/{name}")), size: 1, mtime: Some(mtime) };
        let mixed = [entry("a.dng", 1), entry("b.CR3", 5), entry("c.jpg", 9)];
        let c = describe_collection_from("C:/shoot", "Shoot", None, &mixed);
        assert!(c.cover.as_deref().is_some_and(|p| p.ends_with("b.CR3")), "the earliest non-DNG, not the earlier DNG: {:?}", c.cover);
        let only = [entry("x.DNG", 7), entry("y.dng", 3)];
        let c = describe_collection_from("C:/shoot", "Shoot", None, &only);
        assert!(c.cover.as_deref().is_some_and(|p| p.ends_with("y.dng")), "all DNGs: the earliest DNG: {:?}", c.cover);
        let c = describe_collection_from("C:/shoot", "Shoot", Some("C:/shoot/a.dng"), &mixed);
        assert_eq!(c.cover.as_deref(), Some("C:/shoot/a.dng"), "a cover the user set is never overridden");
        assert!(is_dng(Path::new("x/y.DnG")) && !is_dng(Path::new("x/y.cr3")) && !is_dng(Path::new("dng")));
    }

    #[test]
    fn a_listing_is_the_folders_own_media_files_and_describes_the_collection() {
        let d = std::env::temp_dir().join(format!("sl-listing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        for (name, bytes) in [("a.cr3", 10usize), ("b.JPG", 20), ("notes.txt", 5), ("c.mp4", 7)] {
            std::fs::write(d.join(name), vec![0u8; bytes]).unwrap();
        }
        std::fs::write(d.join("sub").join("deep.cr3"), b"x").unwrap();
        let dir = d.to_string_lossy().into_owned();

        let files = media_listing(&dir);
        let mut names: Vec<String> = files.iter().map(|f| f.path.file_name().unwrap().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, ["a.cr3", "b.JPG"], "raws and pictures of the folder itself, nothing deeper, no text or video");
        assert_eq!(count_media(&dir), 2);
        assert_eq!(files.iter().map(|f| f.size).sum::<u64>(), 30);
        assert!(files.iter().all(|f| f.mtime.is_some()));

        let c = describe_collection_from(&dir, "Shoot", None, &files);
        let again = describe_collection(&dir, "Shoot", None);
        assert_eq!((c.count, c.total_bytes), (2, 30));
        assert_eq!((c.count, c.total_bytes, c.start.clone(), c.end.clone(), c.cover.clone()), (again.count, again.total_bytes, again.start, again.end, again.cover));
        assert!(c.present && c.cover.is_some());
        assert!(media_listing(&format!("{dir}/nowhere")).is_empty() && count_media(&format!("{dir}/nowhere")) == 0);
        let _ = std::fs::remove_dir_all(&d);
    }
}

/// What a frame looks like, compactly: structure plus colour layout.
///
/// A difference hash alone proved too twitchy on a dim stage — small movement
/// or a lighting shift flips many bits — so it is paired with a coarse colour
/// grid, which stays stable while the camera points at the same thing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Signature {
    /// 64-bit difference hash of the luma image.
    pub dhash: u64,
    /// Mean RGB of a 4x4 grid, as 48 channel values.
    pub color: [u8; 48],
}

impl Default for Signature {
    fn default() -> Self {
        // Arrays above 32 elements have no derived Default.
        Self { dhash: 0, color: [0u8; 48] }
    }
}

fn signature(thumb_jpeg: &[u8]) -> Option<Signature> {
    let img = image::load_from_memory(thumb_jpeg).ok()?;

    let small = img.resize_exact(9, 8, image::imageops::FilterType::Triangle).to_luma8();
    let mut dhash = 0u64;
    let mut i = 0;
    for y in 0..8u32 {
        for x in 0..8u32 {
            if small.get_pixel(x, y).0[0] > small.get_pixel(x + 1, y).0[0] {
                dhash |= 1 << i;
            }
            i += 1;
        }
    }

    let grid = img.resize_exact(4, 4, image::imageops::FilterType::Triangle).to_rgb8();
    let mut color = [0u8; 48];
    for y in 0..4u32 {
        for x in 0..4u32 {
            let px = grid.get_pixel(x, y).0;
            let base = ((y * 4 + x) * 3) as usize;
            color[base] = px[0];
            color[base + 1] = px[1];
            color[base + 2] = px[2];
        }
    }

    Some(Signature { dhash, color })
}

/// Distance between two frames on a 0..64 scale, so it reads in the same units
/// as the old pure-Hamming threshold. Structure and colour both get a say.
fn distance(a: &Signature, b: &Signature) -> f32 {
    let structure = (a.dhash ^ b.dhash).count_ones() as f32 / 64.0;
    let sum: u32 = a
        .color
        .iter()
        .zip(b.color.iter())
        .map(|(x, y)| x.abs_diff(*y) as u32)
        .sum();
    // ~40 levels of mean channel difference counts as completely unalike.
    let colour = ((sum as f32 / 48.0) / 40.0).min(1.0);
    64.0 * (0.6 * structure + 0.4 * colour)
}

/// Running mean of a set of signatures, used as a grouping's representative so
/// membership is judged against the whole stack rather than the last frame.
fn centroid(sigs: &[Signature]) -> Signature {
    if sigs.is_empty() {
        return Signature::default();
    }
    let mut color = [0u8; 48];
    for c in 0..48 {
        let sum: u32 = sigs.iter().map(|s| s.color[c] as u32).sum();
        color[c] = (sum / sigs.len() as u32) as u8;
    }
    // Majority bit vote for the structural half.
    let mut dhash = 0u64;
    for bit in 0..64 {
        let ones = sigs.iter().filter(|s| s.dhash & (1 << bit) != 0).count();
        if ones * 2 > sigs.len() {
            dhash |= 1 << bit;
        }
    }
    Signature { dhash, color }
}

/// Register the library's half of the background chore that adopts older cache entries once a file's content key exists (the analysis
/// record and the signature record). The app calls it once at startup.
pub fn register_cache_adopters() {
    storylight_ingest::contentkey::register_adopter(analysis::adopt);
    storylight_ingest::contentkey::register_adopter(|p| {
        if let Ok(md) = fs::metadata(p) {
            let secs = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            let _ = record_file(&sig_cache_dir(), &storylight_ingest::pathkey::from_path(p), secs, md.len());
        }
    });
}

/// How large the analysis and signature record folders may grow (#50, XC-15): the records are a few hundred bytes to a few KB each,
/// so these hold the working set many times over; they only stop the records of changed and deleted files from piling up.
pub const RECORD_CACHES_MAX_BYTES: (u64, u64) = (1024 * 1024 * 1024, 256 * 1024 * 1024);

/// Trim the analysis and signature record folders to their caps (oldest written first; see [`RECORD_CACHES_MAX_BYTES`]). Once per
/// launch, on a chore thread. Returns `(files removed, bytes freed)`.
pub fn sweep_record_caches() -> (usize, u64) {
    let (a, b) = (
        storylight_ingest::sweep_cache_dir(&analysis::cache_dir(), RECORD_CACHES_MAX_BYTES.0),
        storylight_ingest::sweep_cache_dir(&sig_cache_dir(), RECORD_CACHES_MAX_BYTES.1),
    );
    (a.0 + b.0, a.1 + b.1)
}

fn sig_cache_dir() -> PathBuf {
    storylight_ingest::localdata::local_data_dir().join("signatures")
}

/// What the fingerprint reads from a file's header besides its look: the capture
/// time and the metered exposure bracket detection needs (HDR WP2).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct CaptureFacts {
    /// EXIF DateTimeOriginal, unix seconds (local time, like the mtime).
    captured_at: Option<i64>,
    /// [`rawcheck::ev100`] of the header; raws only.
    ev: Option<f64>,
    /// The header's ISO; raws only (#748).
    iso: Option<u32>,
}

/// One signature-cache record: a frame's look and its header facts.
struct CachedRecord {
    sig: Signature,
    facts: CaptureFacts,
}

/// A raw's capture time and EV from its header (no pixel decode); a JPG's
/// capture time (it has no EV: it is a result, never a bracket's input).
fn read_facts(p: &Path) -> CaptureFacts {
    if storylight_ingest::is_raw_path(p) {
        let exif = storylight_ingest::capture::read_exif(p);
        let captured_at = exif
            .as_ref()
            .and_then(|e| e.captured_at)
            .or_else(|| storylight_ingest::capture::capture_time(p));
        CaptureFacts { captured_at, ev: exif.as_ref().and_then(rawcheck::ev100), iso: exif.as_ref().and_then(|e| e.iso) }
    } else {
        CaptureFacts { captured_at: storylight_ingest::capture::capture_time(p), ev: None, iso: None }
    }
}

/// Record layout, by length. Both are keyed by blake3(canon path, mtime, size);
/// the key did not change when v2 arrived.
/// - 56 bytes, v1: dhash (8) + colour (48).
/// - 73 bytes, v2: the 56, then captured_at i64 LE (0 = none), ev f64 LE (NaN =
///   none), raw u8.
/// - 77 bytes, v3: the 73, then the ISO u32 LE (0 = none) (#748). A v2 record keeps its signature and reads the
///   header once more, like a v1 one.
const RECORD_V1: usize = 56;
const RECORD_V2: usize = 73;
const RECORD_V3: usize = 77;

/// Where a frame's signature record lives (#50): by the file's content key, so a copy finds its original's signature; a record that
/// exists only under the older path+mtime+size key ([`stamped_record_file`]) is linked under it on first ask (never deleted).
fn record_file(dir: &Path, path: &str, mtime_secs: u64, size: u64) -> PathBuf {
    let stamped = stamped_record_file(dir, path, mtime_secs, size);
    // The foreground never waits for a hash while the older record is valid (see analysis::record_file).
    let content = match storylight_ingest::contentkey::peek(Path::new(path)) {
        Some(c) => c,
        None if stamped.exists() => {
            storylight_ingest::contentkey::queue(Path::new(path));
            return stamped;
        }
        None => match storylight_ingest::contentkey::resolve(Path::new(path)) {
            Some(c) => c,
            None => return stamped,
        },
    };
    let mut h = blake3::Hasher::new();
    h.update(b"signature-content-1");
    h.update(content.as_bytes());
    let file = dir.join(format!("{}.sig", h.finalize().to_hex()));
    analysis::link_or_copy(&stamped, &file);
    file
}

/// The record's file before #50: the canonical path, the modified time and the size.
fn stamped_record_file(dir: &Path, path: &str, mtime_secs: u64, size: u64) -> PathBuf {
    let mut h = blake3::Hasher::new();
    // Canonical, so any spelling of the path finds the same signature. For the
    // canonical spelling the one caller passes, this is the same bytes as a
    // plain lowercase, so no stored signature is lost.
    h.update(storylight_ingest::pathkey::canon(path).as_bytes());
    h.update(&mtime_secs.to_le_bytes());
    h.update(&size.to_le_bytes());
    dir.join(format!("{}.sig", h.finalize().to_hex()))
}

/// `to` is `from` moved: give it the thumbnails, the analysis record and the
/// signature `from` has cached, so a move out of a collection (#315) does not
/// make the photos decode and measure all over again. Everything is keyed by
/// path, mtime and size and a move keeps the last two; the old entries stay.
pub fn carry_caches(from: &Path, to: &Path) {
    storylight_ingest::thumbnail_cache_carry(from, to);
    analysis::carry(from, to);
    carry_signature_in(&sig_cache_dir(), from, to);
}

fn carry_signature_in(dir: &Path, from: &Path, to: &Path) {
    let (Ok(old), Ok(new)) = (fs::metadata(from), fs::metadata(to)) else { return };
    let secs = |m: &fs::Metadata| m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
    let (Some(old_secs), Some(new_secs)) = (secs(&old), secs(&new)) else { return };
    let spell = |p: &Path| storylight_ingest::pathkey::from_path(p);
    analysis::link_or_copy(
        &record_file(dir, &spell(from), old_secs, old.len()),
        &record_file(dir, &spell(to), new_secs, new.len()),
    );
}

fn encode_record(r: &CachedRecord, raw: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(RECORD_V3);
    out.extend_from_slice(&r.sig.dhash.to_le_bytes());
    out.extend_from_slice(&r.sig.color);
    out.extend_from_slice(&r.facts.captured_at.unwrap_or(0).to_le_bytes());
    out.extend_from_slice(&r.facts.ev.unwrap_or(f64::NAN).to_le_bytes());
    out.push(raw as u8);
    out.extend_from_slice(&r.facts.iso.unwrap_or(0).to_le_bytes());
    out
}

/// A frame's signature and header facts, from an on-disk cache keyed by
/// path+mtime+size. The first visit to a collection still decodes every preview
/// (to build the shared thumbnail cache and the signature); after that, grouping
/// is 73 bytes/frame off disk with no image work at all. A v1 record (every
/// existing one) costs one header read the first time and is rewritten as v2.
/// `dir` is the cache folder (tests use a throwaway one).
fn cached_record_in(dir: &Path, p: &Path, path: &str, mtime_secs: u64, size: u64) -> CachedRecord {
    let f = record_file(dir, path, mtime_secs, size);
    let raw = storylight_ingest::is_raw_path(p);

    let mut known: Option<Signature> = None;
    if let Ok(bytes) = fs::read(&f) {
        if bytes.len() == RECORD_V1 || bytes.len() == RECORD_V2 || bytes.len() == RECORD_V3 {
            let dhash = u64::from_le_bytes(bytes[..8].try_into().unwrap());
            let mut color = [0u8; 48];
            color.copy_from_slice(&bytes[8..56]);
            let sig = Signature { dhash, color };
            if bytes.len() == RECORD_V3 {
                let at = i64::from_le_bytes(bytes[56..64].try_into().unwrap());
                let ev = f64::from_le_bytes(bytes[64..72].try_into().unwrap());
                let iso = u32::from_le_bytes(bytes[73..77].try_into().unwrap());
                let facts = CaptureFacts { captured_at: (at != 0).then_some(at), ev: (!ev.is_nan()).then_some(ev), iso: (iso != 0).then_some(iso) };
                return CachedRecord { sig, facts };
            }
            known = Some(sig);
        }
    }
    let mut decoded = true;
    let sig = known.unwrap_or_else(|| {
        // Thumbnail only, not the full analysis::measure: the user is waiting for
        // these stacks, and measuring everything doubles a cold frame's decode time
        // (443 -> 884 ms on a CR3, #165). Sharpness and stats share one later decode.
        match storylight_ingest::thumbnail_cached(path, analysis::THUMB_PX).ok().and_then(|b| signature(&b)) {
            Some(s) => s,
            None => {
                decoded = false;
                Signature::default()
            }
        }
    });
    let rec = CachedRecord { sig, facts: read_facts(p) };
    // The all-zero signature of a frame that could not be decoded is cached only
    // when the failure is the file's own: it opens and is as the scan stamped it
    // (analysis::measure's rule for "undecodable"). A file another program holds,
    // or one still being written, would otherwise keep a zero for good (the key is
    // path+mtime+size, so nothing retries it) and group with every other failed
    // frame; this scan still gets the zero, the next one tries again (#302).
    if !decoded && !still_as_stamped(p, mtime_secs, size) {
        return rec;
    }
    let _ = fs::create_dir_all(dir);
    let _ = fs::write(&f, encode_record(&rec, raw));
    rec
}

/// Does `p` open, and carry the mtime (whole seconds) and size the scan stamped it with?
fn still_as_stamped(p: &Path, mtime_secs: u64, size: u64) -> bool {
    let Ok(md) = fs::File::open(p).and_then(|f| f.metadata()) else { return false };
    let secs = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs());
    md.len() == size && secs == Some(mtime_secs)
}

/// Read a collection folder and cluster its frames into groupings.
///
/// Two passes, because chaining each frame to the one before it fragments badly:
/// a single twitchy frame severs a run permanently, which on a dim stage with
/// moving people happens constantly. So frames are first grown into runs judged
/// against the run's *centroid*, then runs that look alike and sit near each
/// other in time are merged even when they are not adjacent.
pub fn scan_collection(dir: &str, params: StackingParams) -> Result<Vec<Grouping>> {
    scan_collection_progress(dir, params, &std::sync::atomic::AtomicUsize::new(0))
}

/// The dedicated thread pool for background index passes (fingerprinting,
/// sharpness). Isolating them here — instead of rayon's global pool — means the
/// foreground raw decode and visible-thumbnail batches never queue behind
/// hundreds of index tasks: they keep the global pool entirely to themselves.
/// Sized to roughly half the machine AND run at **below-normal OS priority**.
///
/// The core cap alone proved insufficient: on 2026-08-16 a sharpness pass (5 of
/// 12 cores, but at equal priority) still starved an interactive photo-open for
/// ~70 s on a loaded machine — a principle-4 violation (a chore must yield to an
/// action) and principle-2 (a chore must not use up the machine). Lowering the
/// pool's OS priority is exactly the seam the previous author foresaw here: an
/// action thread (normal priority) now always preempts these, and the chore
/// still runs to completion whenever cores are free.
fn index_pool() -> &'static rayon::ThreadPool {
    use std::sync::OnceLock;
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let n = (cores / 2).saturating_sub(1).max(1);
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .thread_name(|i| format!("sl-index-{i}"))
            .start_handler(|_| lower_current_thread_priority())
            .build()
            .expect("index pool")
    })
}

/// The pool for the analysis chores (sharpness, stats, the post-import pass),
/// apart from [`index_pool`] so they can't hold up a grouping scan: rayon
/// workers finish their own queue before taking a new job, so a long chore on
/// the shared pool would keep a just-opened collection on "Grouping 0/N"
/// until the chore was nearly done. These threads run at the lowest OS
/// priority, in background mode. (The app's chores run on the work queue, which holds a
/// collection's jobs back while a scan of it runs; this pool serves the library's own
/// passes, the examples' and the tests'.)
fn chore_pool() -> &'static rayon::ThreadPool {
    use std::sync::OnceLock;
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let n = (cores / 2).saturating_sub(1).max(1);
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .thread_name(|i| format!("sl-chore-{i}"))
            .start_handler(|_| {
                lowest_current_thread_priority();
                background_current_thread();
            })
            .build()
            .expect("chore pool")
    })
}

/// The pool for the work done while a frame's analysis claim is held (#208):
/// the preview decode (a CR3's jpeg-decoder uses rayon) and what is measured from
/// it. Apart from [`chore_pool`] so a worker waiting inside that rayon work can
/// only take jobs of this pool, never a chore job for the frame it holds. The
/// same size and the same lowest OS priority as the chore pool.
fn decode_pool() -> &'static rayon::ThreadPool {
    use std::sync::OnceLock;
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        let n = (cores / 2).saturating_sub(1).max(1);
        rayon::ThreadPoolBuilder::new()
            .num_threads(n)
            .thread_name(|i| format!("sl-decode-{i}"))
            .start_handler(|_| lowest_current_thread_priority())
            .build()
            .expect("decode pool")
    })
}

/// Run `f`, the body of an analysis measure that holds a frame's claim, so that
/// the claim's holder can never end up waiting on its own claim (#208). A worker
/// that waits inside rayon work (the decoder's join) takes other queued jobs from
/// its own pool, and on [`chore_pool`] those include a job for the very frame it
/// holds: it would wait on itself for ever. So `f` runs on a plain thread, which
/// blocks without taking jobs. Called from a pool worker (a chore) that thread is
/// lowered to the lowest OS priority and `f`'s rayon work goes to [`decode_pool`]
/// (entered from the plain thread, never from a chore worker: a cross-pool
/// `install` from a worker would steal again); called from anywhere else (an
/// action) it keeps the caller's priority and rayon's global pool.
pub(crate) fn off_pool_for_claim<T: Send>(f: impl FnOnce() -> T + Send) -> T {
    let background = rayon::current_thread_index().is_some() || work::on_worker();
    // The decode reads the file: in background mode when no user waits on this frame (a
    // chore-pool thread, or a worker on a background-lane job; MSG-48).
    let background_io = rayon::current_thread_index().is_some() || work::on_background_job();
    std::thread::scope(|s| {
        s.spawn(move || {
            if background {
                lowest_current_thread_priority();
                decode_pool().install(move || {
                    let _mode = background_io.then(BackgroundMode::begin);
                    f()
                })
            } else {
                f()
            }
        })
        .join()
    })
    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
}

/// The raw check's pool ([`rawcheck`]): one thread at the lowest OS priority.
/// rawler decodes a CR3's tiles in parallel on the calling pool, and on this
/// machine (6 cores, 12 threads) several raw decodes at once were slower in
/// total than one at a time: 20 cold R5 frames took 1.64 s each on one
/// thread, 1.20 s on two and 3.14 s on five (2026-08-30, the `raw_clip_probe`
/// example). One thread is also the gentlest neighbour.
fn raw_check_pool() -> &'static rayon::ThreadPool {
    use std::sync::OnceLock;
    static POOL: OnceLock<rayon::ThreadPool> = OnceLock::new();
    POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(1)
            .thread_name(|_| "sl-raw-check".into())
            .start_handler(|_| {
                lowest_current_thread_priority();
                background_current_thread();
            })
            .build()
            .expect("raw check pool")
    })
}

/// What the app hands an analysis pass to run around each frame: `total` is
/// called once with how many frames the pass will visit (the denominator, #223;
/// the pass counts them itself, so the caller never walks the folder), `before`
/// ahead of every frame (the health throttle, #381: a pass admitted at green
/// parks when the machine goes red) and `after` with the number of frames done
/// so far (task progress, #223). The library knows nothing of any of them.
///
/// `before` runs on a worker thread of the pass's pool and may sleep.
/// [`chore_pool`] workers are safe to park (nothing waits on them but the chore
/// itself); the EXIF pass runs on [`index_pool`], which a grouping scan also
/// uses, so it is given no throttle.
#[derive(Clone, Copy)]
pub struct FrameHooks<'a> {
    pub total: &'a (dyn Fn(usize) + Sync),
    pub before: &'a (dyn Fn() + Sync),
    pub after: &'a (dyn Fn(usize) + Sync),
}

impl FrameHooks<'static> {
    /// No throttle, no progress.
    pub const NONE: FrameHooks<'static> = FrameHooks { total: &|_| {}, before: &|| {}, after: &|_| {} };
}

/// The media files directly under `dir`, minus those whose canonical path is in
/// `skip`: what an incremental pass has left to do.
/// The files under `dir` whose camera data is still to be read (#1004: the work queue makes one job of each).
pub fn exif_todo(dir: &str, skip: &std::collections::HashSet<String>) -> Vec<PathBuf> {
    media_under(dir, skip)
}

/// Read the camera facts of exactly these files on the index pool, as the folder pass does (the #1004 measurement's "today" side).
pub fn exif_read_files(todo: &[PathBuf], after: &(dyn Fn(usize) + Sync)) -> usize {
    read_exif_paths(todo, &|p: &Path| storylight_ingest::capture::read_exif(p), &|| false, after).0.len()
}

fn media_under(dir: &str, skip: &std::collections::HashSet<String>) -> Vec<PathBuf> {
    walkdir::WalkDir::new(PathBuf::from(dir))
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && is_media(e.path()))
        .map(|e| e.into_path())
        .filter(|p| !skip.contains(&storylight_ingest::pathkey::key_from_path(p)))
        .collect()
}

#[cfg(test)]
fn media_count_under(dir: &str, skip: &std::collections::HashSet<String>) -> usize {
    media_under(dir, skip).len()
}

/// The media files directly under `dir` not in `skip` (canonical paths), in
/// directory-walk order: what a pass on the work queue is given to queue.
pub fn media_files_under(dir: &str, skip: &std::collections::HashSet<String>) -> Vec<PathBuf> {
    media_under(dir, skip)
}

/// The thread priority functions: the one copy is in `storylight-threads` (#983 D2b); pipeline had its own `lower`.
pub use storylight_threads::{lower_current_thread_priority, lowest_current_thread_priority};

/// Background mode on the calling thread for as long as the guard lives: the lowest CPU
/// priority as `lowest_current_thread_priority` gives, and also low I/O and memory
/// priority, so the thread's disk reads wait behind a user's (MSG-48: a foreground read of
/// a preview took 61-88 ms instead of 25-30 beside four chore threads at the lowest CPU
/// priority, 28-30 ms with them in background mode; `examples/chore_io_priority.rs`).
/// Non-fatal if it fails. Not for work a user waits on.
pub struct BackgroundMode {
    on: bool,
}

impl BackgroundMode {
    pub fn begin() -> BackgroundMode {
        BackgroundMode { on: begin_background_mode() }
    }

    /// Whether the thread really is in the mode.
    pub fn is_on(&self) -> bool {
        self.on
    }
}

impl Drop for BackgroundMode {
    fn drop(&mut self) {
        if self.on {
            end_background_mode();
        }
    }
}

/// Put the calling thread in background mode for the rest of its life: a chore thread.
pub fn background_current_thread() {
    std::mem::forget(BackgroundMode::begin());
}

#[cfg(windows)]
fn begin_background_mode() -> bool {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN};
    // SAFETY: GetCurrentThread is a pseudo-handle to the calling thread.
    unsafe { SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN).is_ok() }
}

#[cfg(windows)]
fn end_background_mode() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_END};
    // SAFETY: as in begin_background_mode.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
    }
}

/// Whether the calling thread is in background mode (its I/O priority is lowered): read from the OS, as its memory priority below the
/// normal one (5; background mode makes it 1, and its I/O priority 0). Not from the thread's CPU priority: that reading is relative to the
/// process's class, so in an Idle-class process (a test run at low priority, #1007) background mode reads 0 there, and the memory and I/O
/// priorities are the same at every class (measured at Normal, BelowNormal, Idle).
#[cfg(windows)]
#[doc(hidden)]
pub fn in_background_mode() -> bool {
    use windows::Win32::System::Threading::{GetCurrentThread, GetThreadInformation, ThreadMemoryPriority, MEMORY_PRIORITY_INFORMATION, MEMORY_PRIORITY_NORMAL};
    let mut info = MEMORY_PRIORITY_INFORMATION::default();
    // SAFETY: GetCurrentThread is a pseudo-handle to the calling thread; `info` is the size the class asks for.
    let read = unsafe {
        GetThreadInformation(GetCurrentThread(), ThreadMemoryPriority, &mut info as *mut _ as *mut core::ffi::c_void, std::mem::size_of::<MEMORY_PRIORITY_INFORMATION>() as u32)
    };
    read.is_ok() && info.MemoryPriority.0 < MEMORY_PRIORITY_NORMAL.0
}

#[cfg(not(windows))]
fn begin_background_mode() -> bool {
    false
}

#[cfg(not(windows))]
fn end_background_mode() {}

#[cfg(not(windows))]
#[doc(hidden)]
pub fn in_background_mode() -> bool {
    false
}


/// A live, thread-safe accumulation of fingerprinted frames. The scan pushes
/// each frame in as it completes; a caller on another thread can snapshot and
/// cluster it at any moment to show partial groupings while the scan runs.
#[derive(Default)]
pub struct ScanBuffer {
    inner: std::sync::Mutex<Vec<(Frame, Signature)>>,
}

impl ScanBuffer {
    pub fn len(&self) -> usize {
        self.inner.lock().map(|v| v.len()).unwrap_or(0)
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// Cluster whatever has been fingerprinted so far. Cheap (pure distance
    /// math on tiny signatures), so it can run every second or two during a
    /// scan without noticeable cost.
    pub fn cluster(&self, dir: &str, params: &StackingParams) -> Vec<Grouping> {
        let items = self.inner.lock().map(|v| v.clone()).unwrap_or_default();
        cluster_items(dir, items, params)
    }
    /// Add one fingerprinted frame (what a scan does as each completes).
    pub fn push(&self, item: (Frame, Signature)) {
        if let Ok(mut v) = self.inner.lock() {
            v.push(item);
        }
    }
    fn take(&self) -> Vec<(Frame, Signature)> {
        self.inner.lock().map(|mut v| std::mem::take(&mut *v)).unwrap_or_default()
    }
}

/// The media files a grouping scan of `dir` handles: those directly under it whose
/// lowercased filename is not in `skip` (the ones grouping has already handled).
/// What the work queue is given a job for (#45 Phase C).
pub fn scan_files(dir: &str, skip: &std::collections::HashSet<String>) -> Vec<PathBuf> {
    walkdir::WalkDir::new(PathBuf::from(dir))
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && is_media(e.path()))
        .filter(|e| e.path().file_name().map(|f| !skip.contains(&f.to_string_lossy().to_ascii_lowercase())).unwrap_or(false))
        .map(|e| e.into_path())
        .collect()
}

/// Fingerprint one frame as the grouping scan does: its look from the signature
/// cache (decoding the preview on a miss), its identity and capture time. `None` for
/// a frame that cannot be read (a decoder panic is caught, as in a scan). One job of
/// the scan on the work queue.
pub fn fingerprint_frame(path: &Path) -> Option<(Frame, Signature)> {
    fingerprint_one(&path.to_path_buf())
}

/// As `scan_collection`, but bumps `progress` once per frame fingerprinted so a
/// caller can show a determinate progress bar while the slow first pass runs.
pub fn scan_collection_progress(
    dir: &str,
    params: StackingParams,
    progress: &std::sync::atomic::AtomicUsize,
) -> Result<Vec<Grouping>> {
    scan_collection_into(
        dir,
        params,
        progress,
        &ScanBuffer::default(),
        &std::collections::HashSet::new(),
    )
}

/// The full scan: fingerprint every frame (on the dedicated index pool, so the
/// foreground stays snappy), streaming each completed frame into `buf` so the
/// caller can cluster-and-show partial results, then cluster the lot.
pub fn scan_collection_into(
    dir: &str,
    params: StackingParams,
    progress: &std::sync::atomic::AtomicUsize,
    buf: &ScanBuffer,
    skip: &std::collections::HashSet<String>,
) -> Result<Vec<Grouping>> {
    use std::sync::atomic::Ordering::Relaxed;
    let root = PathBuf::from(dir);
    if !root.is_dir() {
        anyhow::bail!("collection folder is missing: {dir}");
    }

    // Incremental cluster: skip images grouping has already handled (`skip`
    // holds lowercased filenames), so only the ungrouped ones are fingerprinted
    // and clustered. An empty `skip` is a full scan.
    let paths = scan_files(dir, skip);

    // Fingerprints come from an on-disk cache, so a second visit to a collection
    // costs a few disk reads rather than hundreds of raw decodes. The par_iter
    // runs inside the dedicated index pool: install() binds the parallelism (and
    // any nested decode work) to that pool instead of the global one.
    index_pool().install(|| {
        paths.par_iter().for_each(|p| {
            let Some(item) = fingerprint_one(p) else { return };
            progress.fetch_add(1, Relaxed);
            buf.push(item);
        });
    });

    let items = buf.take();
    Ok(cluster_items(dir, items, &params))
}

/// Read camera facts (EXIF) for the media files directly under `dir`, skipping
/// canonical paths in `skip` (already done — the incremental skip list). Runs on the
/// isolated index pool (below-normal priority — a chore), metadata only (no pixel
/// decode), so it's cheap enough to run in the background when a collection
/// opens. Returns `(canonical key path, facts)`. Backs #60 (real capture time)
/// and #120 (camera-fact tags), and lets `open_image` skip its 2nd-pass
/// orientation read once callers consume it.
pub fn read_exif_under(
    dir: &str,
    skip: &std::collections::HashSet<String>,
) -> Vec<(String, storylight_ingest::capture::ExifFacts)> {
    read_exif_under_with(dir, skip, &|_| {}, &|_| {})
}

/// As [`read_exif_under`], calling `total` once with how many frames it will
/// read and `after` with the number read so far. No health throttle: this pass
/// runs on [`index_pool`] (see [`FrameHooks`]).
pub fn read_exif_under_with(
    dir: &str,
    skip: &std::collections::HashSet<String>,
    total: &(dyn Fn(usize) + Sync),
    after: &(dyn Fn(usize) + Sync),
) -> Vec<(String, storylight_ingest::capture::ExifFacts)> {
    read_exif_under_stoppable(dir, skip, total, after, &|| false).0
}

/// As [`read_exif_under_with`], and `stop` is asked before each file: once it says yes no further file is read and
/// what was read so far comes back, with `false` for "not all of them" (#692). A stopped pass loses nothing: the caller
/// stores what came back, and the next pass skips those files (they have dimensions by then) and reads the rest.
pub fn read_exif_under_stoppable(
    dir: &str,
    skip: &std::collections::HashSet<String>,
    total: &(dyn Fn(usize) + Sync),
    after: &(dyn Fn(usize) + Sync),
    stop: &(dyn Fn() -> bool + Sync),
) -> (Vec<(String, storylight_ingest::capture::ExifFacts)>, bool) {
    let todo = media_under(dir, skip);
    total(todo.len());
    read_exif_paths(&todo, &|p: &Path| storylight_ingest::capture::read_exif(p), stop, after)
}

/// The reading loop of [`read_exif_under_stoppable`], with the reader passed in so a test can make it slow.
fn read_exif_paths(
    todo: &[PathBuf],
    read: &(dyn Fn(&Path) -> Option<storylight_ingest::capture::ExifFacts> + Sync),
    stop: &(dyn Fn() -> bool + Sync),
    after: &(dyn Fn(usize) + Sync),
) -> (Vec<(String, storylight_ingest::capture::ExifFacts)>, bool) {
    if todo.is_empty() {
        return (Vec::new(), true);
    }
    let done = std::sync::atomic::AtomicUsize::new(0);
    let rows = index_pool().install(|| {
        todo.par_iter()
            .filter_map(|p| {
                if stop() {
                    return None;
                }
                let facts = read(p);
                after(done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
                Some((storylight_ingest::pathkey::key_from_path(p), facts?))
            })
            .collect()
    });
    (rows, done.load(std::sync::atomic::Ordering::Relaxed) == todo.len())
}

/// Fingerprint a single frame: identity from fs metadata, signature from the
/// on-disk cache (decoding the preview only on a cache miss).
///
/// The signature path decodes the file through `rawler`/`image` — third-party
/// decoders that have been seen to panic (not just return `Err`) on a raw
/// file with unusual embedded-thumbnail metadata. A panic unwinds straight
/// through `Result`/`Option` handling, so without `catch_unwind` here one bad
/// file in a collection kills the whole scan task for every other file in it.
/// Caught here and treated the same as any other per-file decode failure:
/// skip this frame, keep going.
fn fingerprint_one(p: &PathBuf) -> Option<(Frame, Signature)> {
    let _quiet = storylight_ingest::PanicQuiet::new();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| fingerprint_one_inner(p))) {
        Ok(result) => result,
        Err(_) => None,
    }
}

fn fingerprint_one_inner(p: &PathBuf) -> Option<(Frame, Signature)> {
    fingerprint_in(&sig_cache_dir(), p)
}

/// [`fingerprint_one_inner`] against a given signature-cache folder. `epoch` is
/// the EXIF capture time when the header has one, the mtime otherwise; the mtime
/// is kept as `mtime`.
fn fingerprint_in(cache: &Path, p: &Path) -> Option<(Frame, Signature)> {
    let md = fs::metadata(p).ok()?;
    let mtime: DateTime<Local> = md.modified().ok()?.into();
    let mtime_secs = md
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let path = storylight_ingest::pathkey::from_path(p);
    let rec = cached_record_in(cache, p, &path, mtime_secs, md.len());
    let epoch = rec.facts.captured_at.unwrap_or(mtime.timestamp());
    let captured: DateTime<Local> = DateTime::from_timestamp(epoch, 0)?.with_timezone(&Local);
    let filename = p.file_name()?.to_string_lossy().into_owned();
    // A Lightroom merged DNG is checked by its header (a few bytes), not cached:
    // there are only ever a handful of them.
    let unreadable = brackets::is_derived_dng(&filename)
        && !storylight_ingest::capture::dng_pixels_readable(p).unwrap_or(false);
    Some((
        Frame {
            captured: captured.naive_local().format("%Y-%m-%d %H:%M:%S").to_string(),
            epoch,
            mtime: mtime.timestamp(),
            size: md.len(),
            phash: format!("{:016x}", rec.sig.dhash),
            raw: storylight_ingest::is_raw_path(p),
            ev: rec.facts.ev,
            iso: rec.facts.iso,
            unreadable,
            filename,
            path,
        },
        rec.sig,
    ))
}

/// One thing the clustering places: a loose frame, or a whole exposure bracket
/// (HDR WP2). A bracket is one picture, so it is placed as one: by its Base
/// frame's look, never split across stacks, counting as one picture.
struct Unit {
    /// In capture order; one member for a loose frame.
    members: Vec<(Frame, Signature)>,
    /// What the unit looks like: the Base frame's signature for a bracket.
    rep: Signature,
    /// Capture times of the first and last member.
    first: i64,
    last: i64,
}

/// Detect the brackets among `items` and collapse each into one [`Unit`]. Frames
/// in no bracket, and the unreadable ones detection ignores, stay single units.
/// Returns the units in capture order.
fn collapse_brackets(mut items: Vec<(Frame, Signature)>) -> Vec<Unit> {
    items.sort_by(|a, b| a.0.epoch.cmp(&b.0.epoch).then(a.0.filename.cmp(&b.0.filename)));
    let frames: Vec<Frame> = items.iter().map(|(f, _)| f.clone()).collect();
    let tags = brackets::detect(&brackets::shots_of_frames(&frames), brackets::WINDOW_SECS, brackets::MIN_SPAN_EV);
    let mut units: Vec<Unit> = Vec::new();
    let mut open: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for item in items {
        let tag = tags.get(&item.0.filename).filter(|t| t.role != brackets::Role::Ignored && !t.id.is_empty());
        let at = match tag {
            Some(t) => *open.entry(t.id.clone()).or_insert_with(|| {
                units.push(Unit { members: Vec::new(), rep: item.1, first: item.0.epoch, last: item.0.epoch });
                units.len() - 1
            }),
            None => {
                units.push(Unit { members: Vec::new(), rep: item.1, first: item.0.epoch, last: item.0.epoch });
                units.len() - 1
            }
        };
        let u = &mut units[at];
        if tag.is_some_and(|t| t.role == brackets::Role::Base) {
            u.rep = item.1;
        }
        u.last = item.0.epoch;
        u.members.push(item);
    }
    units.sort_by(|a, b| a.first.cmp(&b.first).then_with(|| a.members[0].0.filename.cmp(&b.members[0].0.filename)));
    units
}

/// The two clustering passes, as a pure function of fingerprinted frames — so
/// partial snapshots can be clustered live during a scan, and the final result
/// is just the same function over the complete set. Brackets are found first and
/// placed as units (see [`Unit`]), then expanded back into their frames.
pub fn cluster_items(dir: &str, items: Vec<(Frame, Signature)>, params: &StackingParams) -> Vec<Grouping> {
    cluster_with_reps(dir, items, params).into_iter().map(|(g, _)| g).collect()
}

/// One picture of a stack: a loose frame or a whole exposure bracket, with the
/// signature it is judged by (the Base frame's, for a bracket) and the path of
/// the frame that has it (the first member's when none does).
#[derive(Clone, Debug)]
struct PictureRep {
    sig: Signature,
    path: String,
}

/// [`cluster_items`], and with each grouping its pictures in capture order. For
/// measuring how alike a stack's pictures are and drawing them
/// (examples/stack_stats.rs); nothing else needs it.
fn cluster_with_reps(dir: &str, items: Vec<(Frame, Signature)>, params: &StackingParams) -> Vec<(Grouping, Vec<PictureRep>)> {
    cluster_with_reps_at(dir, items, params, NEIGHBOUR)
}

/// [`cluster_with_reps`] with the neighbour reach given, to compare settings
/// (a threshold of 22 with a reach of 22 is how stacks were grouped before #580).
fn cluster_with_reps_at(
    dir: &str,
    items: Vec<(Frame, Signature)>,
    params: &StackingParams,
    neighbour: f32,
) -> Vec<(Grouping, Vec<PictureRep>)> {
    cluster_traced(dir, items, params, neighbour, None)
}

/// [`cluster_with_reps_at`], and with `trace` given each decision of the two passes is written to it as a line (which frame, the
/// distances it was judged by, and what was decided): for `examples/stack_trace.rs`, to say why a frame is or is not in a stack.
fn cluster_traced(
    dir: &str,
    items: Vec<(Frame, Signature)>,
    params: &StackingParams,
    neighbour: f32,
    mut trace: Option<&mut Vec<String>>,
) -> Vec<(Grouping, Vec<PictureRep>)> {
    let units = collapse_brackets(items);

    let threshold = params.max_distance as f32;

    // --- pass 1: grow runs, comparing against the run so far -------------
    let mut runs: Vec<Vec<Unit>> = Vec::new();
    let mut run_sigs: Vec<Vec<Signature>> = Vec::new();
    for unit in units {
        let joins = match (runs.last(), run_sigs.last()) {
            (Some(run), Some(sigs)) => {
                let prev: &Unit = run.last().unwrap();
                let apart = unit.first - prev.last;
                if apart > params.gap_secs {
                    false
                } else {
                    // Close to the stack as a whole, or very close to the frame
                    // just before it (a burst) and still within twice that of the
                    // stack as a whole: either is enough, so one odd frame cannot
                    // split a run. There is no cap on how many pictures a stack
                    // holds (#1026), so the second bound is what stops a drift:
                    // each step is small, but the stack's look has to stay put.
                    let from_stack = distance(&centroid(sigs), &unit.rep);
                    let from_prev = distance(&prev.rep, &unit.rep);
                    let join = from_stack <= threshold || (from_prev <= neighbour && from_stack <= threshold * DRIFT_REACH);
                    if let Some(t) = trace.as_deref_mut() {
                        let why = if join {
                            "joins the run"
                        } else if from_prev <= neighbour {
                            "starts a run: close to the frame before but over twice the centroid reach from the run"
                        } else {
                            "starts a run: over the centroid reach from the run and over the neighbour reach from the frame before"
                        };
                        t.push(format!("pass1 {} {} to-frame-before {:.1} to-run-centroid {:.1} ({} in the run): {}", unit.members[0].0.filename, unit.members[0].0.captured, from_prev, from_stack, sigs.len(), why));
                    }
                    join
                }
            }
            _ => {
                if let Some(t) = trace.as_deref_mut() {
                    t.push(format!("pass1 {} {} starts a run (first, or after a gap in time)", unit.members[0].0.filename, unit.members[0].0.captured));
                }
                false
            }
        };
        if !joins {
            runs.push(Vec::new());
            run_sigs.push(Vec::new());
        }
        run_sigs.last_mut().unwrap().push(unit.rep);
        runs.last_mut().unwrap().push(unit);
    }

    // --- pass 2: merge lookalike runs that are near each other in time ----
    // This is what lets a stack hold non-consecutive frames: you turn away and
    // come back to the same subject, and both runs land in one stack.
    let cents: Vec<Signature> = run_sigs.iter().map(|s| centroid(s)).collect();
    let mut parent: Vec<usize> = (0..runs.len()).collect();
    // Every picture's signature in each group (by root): a run joins a group by the look of the whole group, not of one of its runs,
    // so a chain of runs each near the next cannot become one stack (#1026: there is no cap to stop it).
    let mut group_sigs: Vec<Vec<Signature>> = run_sigs.clone();
    fn find(parent: &mut Vec<usize>, i: usize) -> usize {
        if parent[i] != i {
            let r = find(parent, parent[i]);
            parent[i] = r;
        }
        parent[i]
    }
    // Runs may be separated by other subjects, so look a few gaps out in time.
    let reach = params.gap_secs * 4;
    for i in 0..runs.len() {
        for j in (i + 1)..runs.len() {
            let a_end = runs[i].last().unwrap().last;
            let b_start = runs[j].first().unwrap().first;
            if b_start - a_end > reach {
                break;
            }
            let d = distance(&cents[i], &cents[j]);
            if d <= threshold {
                let (ri, rj) = (find(&mut parent, i), find(&mut parent, j));
                let group_d = if ri != rj { distance(&centroid(&group_sigs[ri]), &centroid(&group_sigs[rj])) } else { 0.0 };
                if let Some(t) = trace.as_deref_mut() {
                    let what = if ri == rj { "already one group" } else if group_d <= threshold { "merged" } else { "kept apart: the groups' centroids are over the reach" };
                    t.push(format!(
                        "pass2 run of {} ({}) and run of {} ({}): run centroids {:.1} apart, groups' centroids {:.1}: {}",
                        runs[i][0].members[0].0.filename, runs[i].len(), runs[j][0].members[0].0.filename, runs[j].len(), d, group_d, what
                    ));
                }
                if ri != rj && group_d <= threshold {
                    parent[ri] = rj;
                    let moved = std::mem::take(&mut group_sigs[ri]);
                    group_sigs[rj].extend(moved);
                }
            } else if d <= threshold * DRIFT_REACH {
                if let Some(t) = trace.as_deref_mut() {
                    t.push(format!(
                        "pass2 run of {} ({}) and run of {} ({}): run centroids {:.1} apart: over the reach, not joined",
                        runs[i][0].members[0].0.filename, runs[i].len(), runs[j][0].members[0].0.filename, runs[j].len(), d
                    ));
                }
            }
        }
    }

    let mut merged: BTreeMap<usize, (Vec<(Frame, Signature)>, Vec<PictureRep>)> = BTreeMap::new();
    for (i, run) in runs.into_iter().enumerate() {
        let root_i = find(&mut parent, i);
        let entry = merged.entry(root_i).or_default();
        entry.1.extend(run.iter().map(|u| {
            let shown = u.members.iter().find(|(_, s)| *s == u.rep).unwrap_or(&u.members[0]);
            PictureRep { sig: u.rep, path: shown.0.path.clone() }
        }));
        entry.0.extend(run.into_iter().flat_map(|u| u.members));
    }

    let mut out: Vec<(Grouping, Vec<PictureRep>)> = merged
        .into_values()
        .map(|(mut g, reps)| {
            g.sort_by(|a, b| a.0.epoch.cmp(&b.0.epoch).then(a.0.filename.cmp(&b.0.filename)));
            (build_grouping(dir, g.into_iter().map(|(f, _)| (f, 0u64)).collect()), reps)
        })
        .collect();
    out.sort_by_key(|(g, _)| g.frames.first().map(|f| f.epoch).unwrap_or(0));
    out
}

/// Rebuild a `Grouping` for display from frames read back out of the catalog
/// (the Open path — no clustering). Uses the same key/seed/start/end derivation
/// as a fresh clustering pass, so a stack's identity, name-matching, and scatter
/// are identical whether it was just clustered or read from storage. `frames`
/// are sorted by capture time here. Returns `None` for an empty set.
pub fn grouping_from_stored(
    dir: &str,
    mut frames: Vec<Frame>,
    name: Option<String>,
    is_stack: bool,
    uuid: Option<String>,
) -> Option<Grouping> {
    if frames.is_empty() {
        return None;
    }
    frames.sort_by(|a, b| a.epoch.cmp(&b.epoch).then(a.filename.cmp(&b.filename)));
    let mut g = build_grouping(dir, frames.into_iter().map(|f| (f, 0u64)).collect());
    g.name = name;
    g.is_stack = is_stack;
    g.uuid = uuid;
    Some(g)
}

fn build_grouping(dir: &str, items: Vec<(Frame, u64)>) -> Grouping {
    let frames: Vec<Frame> = items.into_iter().map(|(f, _)| f).collect();
    let first = frames.first().expect("non-empty grouping");
    let last = frames.last().unwrap();
    let key = grouping_key(dir, &first.filename);
    // Seed the scatter from the key so the stack looks identical every render.
    let seed = u32::from_le_bytes(blake3::hash(key.as_bytes()).as_bytes()[..4].try_into().unwrap());
    Grouping {
        anchor_file: first.filename.clone(),
        start: first.captured.clone(),
        end: last.captured.clone(),
        count: frames.len(),
        name: None,
        seed,
        is_stack: false,
        uuid: None,
        key,
        frames,
    }
}

/// A grouping's key: its collection's canonical dir and its anchor file. The
/// dir is canonical so one folder has one key whichever way the scan was handed
/// its path (slashes either way, any ASCII case, a trailing separator).
pub fn grouping_key(dir: &str, anchor_file: &str) -> String {
    format!("{}|{}", storylight_ingest::pathkey::canon(dir), anchor_file)
}

/// Merge groupings (by key) into the earliest of them, which keeps its anchor
/// so a name already given to it survives.
pub fn merge_groupings(groupings: Vec<Grouping>, keys: &[String], dir: &str) -> Vec<Grouping> {
    let (mut chosen, rest): (Vec<Grouping>, Vec<Grouping>) =
        groupings.into_iter().partition(|g| keys.contains(&g.key));
    if chosen.len() < 2 {
        let mut all = chosen;
        all.extend(rest);
        all.sort_by_key(|g| g.frames.first().map(|f| f.epoch).unwrap_or(0));
        return all;
    }
    chosen.sort_by_key(|g| g.frames.first().map(|f| f.epoch).unwrap_or(0));
    let name = chosen.iter().find_map(|g| g.name.clone());
    let mut frames: Vec<Frame> = chosen.into_iter().flat_map(|g| g.frames).collect();
    frames.sort_by_key(|f| f.epoch);
    let items: Vec<(Frame, u64)> = frames.into_iter().map(|f| (f, 0)).collect();
    let mut merged = build_grouping(dir, items);
    merged.name = name;
    let mut all = rest;
    all.push(merged);
    all.sort_by_key(|g| g.frames.first().map(|f| f.epoch).unwrap_or(0));
    all
}

/// Where a split asked for before `frames[idx]` really goes: a cut between two
/// members of one exposure bracket would divide a picture, so it moves to the
/// bracket's edge on the side its Base is on (before the bracket when the Base is
/// at or after the cut, after it otherwise). Any other cut is returned as is.
pub fn bracket_snap(frames: &[Frame], idx: usize) -> usize {
    if idx == 0 || idx >= frames.len() {
        return idx;
    }
    let tags = brackets::detect(&brackets::shots_of_frames(frames), brackets::WINDOW_SECS, brackets::MIN_SPAN_EV);
    let id_of = |f: &Frame| tags.get(&f.filename).filter(|t| t.role != brackets::Role::Ignored && !t.id.is_empty());
    let (Some(a), Some(b)) = (id_of(&frames[idx - 1]), id_of(&frames[idx])) else { return idx };
    if a.id != b.id {
        return idx;
    }
    let members: Vec<usize> = (0..frames.len()).filter(|&k| id_of(&frames[k]).is_some_and(|t| t.id == a.id)).collect();
    let base = members.iter().copied().find(|&k| id_of(&frames[k]).is_some_and(|t| t.role == brackets::Role::Base));
    if base.is_some_and(|k| k >= idx) {
        *members.first().unwrap()
    } else {
        *members.last().unwrap() + 1
    }
}

/// Split a grouping immediately before `filename`, producing two groupings. A
/// cut inside an exposure bracket moves to its edge (see [`bracket_snap`]).
pub fn split_grouping(groupings: Vec<Grouping>, key: &str, filename: &str, dir: &str) -> Vec<Grouping> {
    let mut out: Vec<Grouping> = Vec::new();
    for g in groupings {
        if g.key != key {
            out.push(g);
            continue;
        }
        let idx = g.frames.iter().position(|f| f.filename == filename).map(|i| bracket_snap(&g.frames, i));
        match idx {
            Some(i) if i > 0 && i < g.frames.len() => {
                let (a, b) = g.frames.split_at(i);
                let mut first = build_grouping(dir, a.to_vec().into_iter().map(|f| (f, 0)).collect());
                first.name = g.name.clone();
                out.push(first);
                out.push(build_grouping(dir, b.to_vec().into_iter().map(|f| (f, 0)).collect()));
            }
            _ => out.push(g),
        }
    }
    out.sort_by_key(|g| g.frames.first().map(|f| f.epoch).unwrap_or(0));
    out
}

/// Pull a set of files out of whatever groupings currently hold them and form
/// them into one new grouping — the mechanism behind "create new stack" and
/// dragging frames together. Files not present are ignored; a grouping emptied
/// by the extraction is dropped, and one left with a hole simply keeps its
/// remaining frames (a grouping may already be non-contiguous).
pub fn extract_stack(
    groupings: Vec<Grouping>,
    files: &[String],
    name: Option<String>,
    dir: &str,
) -> Vec<Grouping> {
    let want: std::collections::HashSet<&str> = files.iter().map(|s| s.as_str()).collect();
    let mut pulled: Vec<Frame> = Vec::new();
    let mut rest: Vec<Grouping> = Vec::new();

    for g in groupings {
        let (mine, keep): (Vec<Frame>, Vec<Frame>) = g
            .frames
            .into_iter()
            .partition(|f| want.contains(f.filename.as_str()));
        pulled.extend(mine);
        if !keep.is_empty() {
            // Rebuild so key/anchor/times reflect the remaining frames. If the
            // grouping had a name and still starts where it did, decorate() will
            // re-apply it; otherwise a carved remainder becomes unnamed.
            let was_stack = g.is_stack;
            let mut r = build_grouping(dir, keep.into_iter().map(|f| (f, 0)).collect());
            r.name = g.name;
            // A stack untouched by this extraction stays a stack across later
            // passes; only the freshly pulled set below is newly a stack.
            r.is_stack = was_stack;
            rest.push(r);
        }
    }

    if !pulled.is_empty() {
        pulled.sort_by_key(|f| f.epoch);
        pulled.dedup_by(|a, b| a.filename == b.filename);
        let mut stack = build_grouping(dir, pulled.into_iter().map(|f| (f, 0)).collect());
        stack.name = name;
        stack.is_stack = true;
        rest.push(stack);
    }

    rest.sort_by_key(|g| g.frames.first().map(|f| f.epoch).unwrap_or(0));
    rest
}

/// Apply stored grouping names. Only overrides when a name is stored, so a name
/// already set on a manual stack is preserved.
pub fn decorate(groupings: &mut [Grouping], names: &std::collections::BTreeMap<String, String>) {
    for g in groupings.iter_mut() {
        if let Some(n) = names.get(&g.key) {
            g.name = Some(n.clone());
        }
    }
}

/// Describe registered collections given as (path, display name, pinned
/// cover) triples, deduped case-insensitively, newest shoot first.
pub fn collections_from_registry(entries: &[(String, String, Option<String>)]) -> Vec<Collection> {
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<Collection> = Vec::new();
    for (path, name, cover) in entries {
        if seen.insert(path.to_ascii_lowercase()) {
            out.push(describe_collection(path, name, cover.as_deref()));
        }
    }
    out.sort_by(|a, b| b.start.cmp(&a.start));
    out
}

/// Scan any folder as an ad-hoc collection.
pub fn describe_folder(dir: &str) -> Result<Collection> {
    let name = PathBuf::from(dir)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .context("folder has no name")?;
    Ok(describe_collection(dir, &name, None))
}

// ----------------------------------------------------------------- sharpness

/// A relative sharpness score for a frame, computed as the variance of the
/// Laplacian over a mid-resolution grayscale of the camera's embedded preview.
///
/// Judged from the *preview*, not the 320px grid thumbnail — a frame can look
/// crisp small yet be soft enlarged (JW's 7569/7570), and the thumbnail throws
/// away exactly the detail that tells them apart. Absolute values are content-
/// dependent, so this is only meaningful compared within a grouping of the same
/// subject.
/// Sharpness assessed both overall and by region. `best_region` is the sharpest
/// tile of a grid, which is what tells "subject in focus, motion blur elsewhere"
/// (recoverable) apart from a uniformly soft frame (not). `overall` is the whole-
/// frame variance of Laplacian.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sharpness {
    pub overall: f64,
    pub best_region: f64,
}

pub fn assess_sharpness(path: &str) -> Option<Sharpness> {
    let rgb = guarded_decode(path, preview_full_rgb_inner)?;
    sharpness_shrunk(&luma_for_sharpness(&small_luma(path, &analysis_small(&rgb))))
}

/// [`Sharpness`] of a preview already shrunk to the 1000 x 1000 luma the
/// thresholds were fitted on ([`luma_for_sharpness`]).
fn sharpness_of(g: &image::GrayImage) -> Option<Sharpness> {
    let (w, h) = (g.width() as i64, g.height() as i64);
    if w < 6 || h < 6 {
        return None;
    }
    let at = |x: i64, y: i64| g.get_pixel(x as u32, y as u32).0[0] as f64;

    // A 6x4 grid of tiles; VoL within each. best_region = the second-highest
    // tile (a high percentile, so a single hot edge doesn't dominate).
    const GX: i64 = 6;
    const GY: i64 = 4;
    let mut tiles: Vec<(f64, f64, f64)> = vec![(0.0, 0.0, 0.0); (GX * GY) as usize]; // n, mean, m2
    let (mut on, mut omean, mut om2) = (0f64, 0f64, 0f64);
    for y in 1..h - 1 {
        let ty = (y * GY / h).min(GY - 1);
        for x in 1..w - 1 {
            let lap = 4.0 * at(x, y) - at(x - 1, y) - at(x + 1, y) - at(x, y - 1) - at(x, y + 1);
            // overall
            on += 1.0;
            let d = lap - omean;
            omean += d / on;
            om2 += d * (lap - omean);
            // tile
            let tx = (x * GX / w).min(GX - 1);
            let t = &mut tiles[(ty * GX + tx) as usize];
            t.0 += 1.0;
            let td = lap - t.1;
            t.1 += td / t.0;
            t.2 += td * (lap - t.1);
        }
    }
    let overall = if on > 0.0 { om2 / on } else { 0.0 };
    let mut tile_vols: Vec<f64> = tiles
        .iter()
        .filter(|t| t.0 > 4.0)
        .map(|t| t.2 / t.0)
        .collect();
    tile_vols.sort_by(|a, b| b.partial_cmp(a).unwrap());
    let best_region = tile_vols.get(1).or_else(|| tile_vols.first()).copied().unwrap_or(overall);
    Some(Sharpness { overall, best_region })
}

/// Run a third-party decode of `path` with the poison-file guards
/// (#165(a), README "Lessons learned"): skip a raw whose header isn't
/// recognisable before rawler sees it (the #127 file made it allocate until the
/// process aborted, which no `catch_unwind` can stop), and catch a decoder
/// panic so one bad file fails only itself, not the whole pass.
fn guarded_decode<T>(path: &str, decode: impl FnOnce(&Path) -> Option<T>) -> Option<T> {
    let _span = storylight_flight::span("decode.preview", "decode"); // the flight recorder (#763)
    let p = Path::new(path);
    let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    if storylight_ingest::RAW_EXTS.contains(&ext.as_str()) && !storylight_ingest::looks_like_raw(p) {
        return None;
    }
    let _quiet = storylight_ingest::PanicQuiet::new();
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| decode(p))).ok().flatten()
}

/// The full-size luma squeezed to the fixed 1000 x 1000 grid that
/// [`sharpness_score`]'s thresholds were fitted on. Changing this changes every
/// score.
fn luma_for_sharpness(gray: &image::GrayImage) -> image::GrayImage {
    image::imageops::resize(gray, 1000, 1000, image::imageops::FilterType::Triangle)
}

/// The long side the shared downscale of a measure aims at: a whole-number box average (`subjects::box_down`) of the
/// decoded preview to between this and twice this, once, from which sharpness (to its 1000 x 1000 grid), blown area (to
/// its 512 x 512 grid) and the thumbnail's neighbours are made (#369). The two Triangle resizes from the full 45 MP
/// frame cost ~680 and ~780 ms of a frame's ~2.1 s measure (dev profile, a portrait R5); from this they cost ~100 and
/// ~50, with the box average ~160. The values move a little (the filters are not the same), so this came with a
/// `ANALYSIS_VERSION` bump and a before/after on real shoots (docs/design/analysis-shrink.md).
const ANALYSIS_LONG: u32 = 2048;

/// What the shared downscale costs the sharpness reading, put back: read from the box-averaged picture the variance
/// of the Laplacian comes out about 10% lower than from the full-size picture (a median ratio of 0.88 on Witchy
/// and 0.91 on Pisgah, 0.92 at the soft end and 0.87 at the sharp end; 588 frames, docs/design/analysis-shrink.md),
/// because the average takes a little more of the fine detail out before the 1000 px grid. The thresholds were
/// fitted on the old numbers, so the reading is multiplied by this gain: with it 7 of 349 Pisgah frames and 1 of 239
/// Witchy frames change grade (65 and 4 without it), and the order of frames, which a gain cannot change, stays.
const SHRINK_GAIN: f64 = 1.11;

/// [`sharpness_of`] of the 1000 x 1000 luma made from the shared downscale, in the units the thresholds were fitted in.
fn sharpness_shrunk(grid: &image::GrayImage) -> Option<Sharpness> {
    sharpness_of(grid).map(|s| Sharpness { overall: s.overall * SHRINK_GAIN, best_region: s.best_region * SHRINK_GAIN })
}

/// `rgb` as the measures read it: the picture itself when it is under twice [`ANALYSIS_LONG`] on its long side, else
/// its whole-number box average down to about [`ANALYSIS_LONG`].
fn analysis_small(rgb: &image::RgbImage) -> std::borrow::Cow<'_, image::RgbImage> {
    let k = (rgb.width().max(rgb.height()) / ANALYSIS_LONG).max(1);
    if k > 1 {
        std::borrow::Cow::Owned(subjects::box_down(rgb, k))
    } else {
        std::borrow::Cow::Borrowed(rgb)
    }
}

/// The luma of a (shrunk) decoded preview as the sharpness thresholds read it. A raw's preview is made luma with plain
/// Rec. 709 weights (`imageops::grayscale`); `image` 0.25's `to_luma8` converts through the colour space and comes out
/// slightly different, so only a non-raw goes through it, as it always has.
fn small_luma(path: &str, small: &image::RgbImage) -> image::GrayImage {
    let ext = Path::new(path).extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    if storylight_ingest::RAW_EXTS.contains(&ext.as_str()) {
        image::imageops::grayscale(small)
    } else {
        image::DynamicImage::ImageRgb8(small.clone()).to_luma8()
    }
}

/// Sharpness and blown area of `rgb` the way the measure made them before the shared downscale (#369): each from the
/// full-size picture with its own Triangle resize. Kept for the before/after comparison only.
#[doc(hidden)]
pub fn measure_full_size(path: &str, rgb: &image::RgbImage) -> (Option<Sharpness>, Option<blown::BlownArea>) {
    let ext = Path::new(path).extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    let luma = if storylight_ingest::RAW_EXTS.contains(&ext.as_str()) {
        image::imageops::grayscale(rgb)
    } else {
        image::DynamicImage::ImageRgb8(rgb.clone()).to_luma8()
    };
    (sharpness_of(&luma_for_sharpness(&luma)), blown::blown_of(&rgb_for_blown(rgb)))
}

/// The same two measures as the analysis makes them now: from the shared downscale.
#[doc(hidden)]
pub fn measure_shrunk(path: &str, rgb: &image::RgbImage) -> (Option<Sharpness>, Option<blown::BlownArea>) {
    let small = analysis_small(rgb);
    (sharpness_shrunk(&luma_for_sharpness(&small_luma(path, &small))), blown::blown_of(&rgb_for_blown(&small)))
}

/// The decoded preview a measure reads, for the comparison probe.
#[doc(hidden)]
pub fn measure_decode(path: &str) -> Option<image::RgbImage> {
    guarded_decode(path, preview_full_rgb_inner)
}

/// The sharpness score's bucket of a `best_region` (0..4), for the probe's counts.
#[doc(hidden)]
pub fn sharpness_bucket(best_region: f64) -> u8 {
    sharpness_score(best_region) as u8
}

/// Whether a blown area is penalised (an issue below a clean 4.0), for the probe's counts.
#[doc(hidden)]
pub fn blown_is_issue(a: &blown::BlownArea) -> bool {
    rubric::blown::score_area(a).get() < 4.0
}

/// Convenience for the eval harness / callers that just want one number.
pub fn sharpness(path: &str) -> Option<f64> {
    assess_sharpness(path).map(|s| s.best_region)
}

// ------------------------------------------------------- image-state analysis

pub use tone::{stats_json_is_current, ImageStats, STATS_VERSION};

/// Measure [`ImageStats`] of a frame the way the analysis record does, from its
/// 320 px thumbnail, made here from the file (no cache read or write). `None`
/// if no thumbnail can be made. For tools and tests; the app reads the stored
/// measurement.
pub fn analyze_image(path: &str) -> Option<ImageStats> {
    tone::measure(&storylight_ingest::thumbnail_jpeg(path, analysis::THUMB_PX).ok()?)
}

/// `flat` is tagged below this brightness spread (95th minus 5th percentile, of 255), `high-contrast` above the other (#193).
pub const FLAT_SPREAD: f64 = 123.0;
pub const HIGH_CONTRAST_SPREAD: f64 = 226.0;

/// Develop-relevant tags from [`ImageStats`] (the one tone measurement, which
/// the rank's exposure, contrast and colour grades read too), each a coarse
/// read of a slider's starting point (#120). Thresholds are first-pass and meant to be tuned. Every
/// one names the *current look* so the answer to "which way, how much?" is a
/// search, not a guess. Derived on read (no storage of the tags themselves).
pub fn tags_from_stats(s: &ImageStats) -> Vec<String> {
    /// A corner more than this much darker than its edges (#689): well beyond a lens's own vignetting (70% of the picture inside it, so 0.30).
    const DARK_CORNERS: f64 = 0.75;
    let mut t: Vec<&'static str> = Vec::new();
    if s.luma_mean < 60.0 {
        t.push("underexposed");
    } else if s.luma_mean > 195.0 {
        t.push("overexposed");
    }
    if s.clip_high > 0.05 {
        t.push("blown-highlights");
    }
    if s.clip_low > 0.05 {
        t.push("crushed-blacks");
    }
    if s.corner_dark > DARK_CORNERS {
        t.push("dark-corners");
    }
    // One contrast number (#193): the same 5-to-95 percent brightness spread the contrast grade reads, so a frame cannot be tagged flat and grade well.
    // Cuts that keep the tagged share what the old ones (the standard deviation, below 40 and above 75) had: 1.3% flat and 5.5% high-contrast over
    // Juniper Picnic 91 and Witchy (1959 frames).
    if s.luma_spread < crate::FLAT_SPREAD {
        t.push("flat");
    } else if s.luma_spread > crate::HIGH_CONTRAST_SPREAD {
        t.push("high-contrast");
    }
    if s.dark_frac > 0.60 {
        t.push("low-key");
    } else if s.bright_frac > 0.60 {
        t.push("high-key");
    }
    if s.chroma_mean < 0.10 {
        t.push("muted");
    } else if s.chroma_mean > 0.35 {
        t.push("vivid");
    }
    if s.r_mean - s.b_mean > 25.0 {
        t.push("warm-cast");
    } else if s.b_mean - s.r_mean > 25.0 {
        t.push("cool-cast");
    }
    t.into_iter().map(str::to_string).collect()
}

/// The 512 x 512 copy of the preview the blown-area measure reads
/// ([`blown::blown_of`]).
fn rgb_for_blown(rgb: &image::RgbImage) -> image::RgbImage {
    image::imageops::resize(rgb, 512, 512, image::imageops::FilterType::Triangle)
}

/// The embedded preview (or the image itself) at full size, unrotated: the one
/// decode [`analysis::measure`] shares between the thumbnail (which the tone
/// measurement reads), sharpness, blown area and subjects. Unguarded; callers go through [`guarded_decode`].
fn preview_full_rgb_inner(p: &Path) -> Option<image::RgbImage> {
    let ext = p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).unwrap_or_default();
    if storylight_ingest::RAW_EXTS.contains(&ext.as_str()) {
        Some(rawler::analyze::extract_preview_pixels(p, &Default::default()).ok()?.into_rgb8())
    } else {
        Some(image::open(p).ok()?.into_rgb8())
    }
}

/// Read image stats for the media files directly under `dir` not in `skip`
/// (canonical paths whose stored stats are current), on the lowest-priority chore
/// pool ([`chore_pool`]; the app queues the same work on the work queue). Mirrors [`read_exif_under`]. A frame already measured is read from its
/// analysis record; one whose stats aren't current is measured from its cached
/// thumbnail; only a frame with neither is decoded (once, measuring the rest
/// too). Returns `(canonical, stats)`.
pub fn image_stats_under(
    dir: &str,
    skip: &std::collections::HashSet<String>,
) -> Vec<(String, ImageStats)> {
    image_stats_under_with(dir, skip, &FrameHooks::NONE)
}

/// As [`image_stats_under`], running `hooks` around each frame.
pub fn image_stats_under_with(
    dir: &str,
    skip: &std::collections::HashSet<String>,
    hooks: &FrameHooks,
) -> Vec<(String, ImageStats)> {
    let todo = media_under(dir, skip);
    (hooks.total)(todo.len());
    if todo.is_empty() {
        return Vec::new();
    }
    let done = std::sync::atomic::AtomicUsize::new(0);
    chore_pool().install(|| {
        todo.par_iter()
            .filter_map(|p| {
                (hooks.before)();
                let key = storylight_ingest::pathkey::key_from_path(p);
                let want = analysis::Want { stats: true, blown: true, subjects: true, ..Default::default() };
                let stats = analysis::measure(p, want).stats.map(|s| (key, s));
                (hooks.after)(done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
                stats
            })
            .collect()
    })
}

/// Measure every media file directly under `dir` with one preview decode each
/// (thumbnail, sharpness, stats, rank inputs; #165), skipping frames already
/// measured. Run right after an import, while the copied bytes are still in the
/// OS file cache, so opening the collection afterwards finds everything stored.
/// On the chore pool. Returns how many frames it looked at.
pub fn analyse_folder(dir: &str) -> usize {
    analyse_folder_with(dir, &FrameHooks::NONE)
}

/// As [`analyse_folder`], running `hooks` around each frame.
pub fn analyse_folder_with(dir: &str, hooks: &FrameHooks) -> usize {
    let paths = media_under(dir, &Default::default());
    (hooks.total)(paths.len());
    let want = analysis::Want { sharp: true, stats: true, blown: true, subjects: true };
    let done = std::sync::atomic::AtomicUsize::new(0);
    chore_pool().install(|| {
        paths.par_iter().for_each(|p| {
            (hooks.before)();
            analysis::measure(p, want);
            (hooks.after)(done.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1);
        })
    });
    paths.len()
}

// ------------------------------------------------------------- sharpness score

/// What the quality pass and the MCP metrics read for a frame: its sharpness
/// and the rank's tone inputs, from the analysis record (decoding only a frame
/// nothing has measured yet). The person and face detectors run in the quality
/// pass (`detect`), the image-stats chore, the post-import `analyse_folder`, and
/// the Analysis view and MCP `frame_analysis_get` (through
/// `presenter::FrameFacts::gather`, which asks for them): the last two are
/// actions, so they can wait ~0.35 s a frame for them, or for a chore holding the
/// detectors. `stack_rank_get`, `frame_metrics_get` and the `frame_render`
/// minimum-score check (the callers of this function with `detect` false) read
/// the detections already stored and never wait.
fn quality_inputs(path: &Path, detect: bool) -> analysis::Measured {
    analysis::measure(path, analysis::Want { sharp: true, stats: true, blown: true, subjects: detect })
}

/// One thing that might be wrong with a frame. Quality is the umbrella;
/// sharpness is only the first issue. Adding exposure, closed eyes, composition,
/// etc. later means pushing another `Issue` in `frame_issues` — the overall
/// score and the UI badge fold them in automatically.
#[derive(Clone, Debug, Serialize)]
pub struct Issue {
    /// Stable slug: "soft", "underexposed", "eyes-closed", …
    pub kind: String,
    /// This issue's score, a decimal 0.0 (severe) .. <4.0, on the same 0.0
    /// (worst) .. 4.0 (best) scale as the overall frame score and the
    /// system-health metrics (`crates/metrics`). It is a float because scores
    /// are routinely computed continuously ("4.0 less 0.1 per…"). An issue is
    /// only recorded when it drags a frame below a clean 4.0.
    pub score: f32,
    /// Short human phrase for a tooltip.
    pub detail: String,
}

/// A frame's overall quality, a decimal 0.0 (worst) .. 4.0 (best), with the
/// issues behind it. The score is the **lowest** issue score — the weakest
/// link, the same aggregation the health metrics use — or 4.0 when the frame
/// has no issues.
#[derive(Clone, Debug, Serialize)]
pub struct FrameQuality {
    pub score: f32,
    /// Best-of-stack ranking score, a decimal 0.0..4.0 — a *weighted composite*
    /// of signals (sharpness, exposure, contrast, colourfulness) used to order a
    /// burst and pick its winner. Distinct from `score`: `score` is the weakest
    /// link ("is this frame acceptable?"); `rank_score` separates two acceptable
    /// frames ("which is best?"). See docs/design/best-of-stack.md.
    pub rank_score: f32,
    pub issues: Vec<Issue>,
}

/// Bucket a best-region sharpness (variance of Laplacian on the 1000px preview)
/// into a 0 (probably useless) .. 4 (tack sharp) score — the same 0-worst ..
/// 4-best scale the frame score and the health metrics use. Returns a decimal
/// (today at whole-point steps, but the type is a float so a finer curve can
/// replace these buckets without touching callers). Absolute thresholds fitted
/// to JW's hand-labelled frames — 7569/7570 = 0, 7670/7671 = 2, 7673/7674 = 4 —
/// rather than to the collection's distribution, so "useless" means genuinely
/// soft, not merely worst-in-batch. Caveat: absolute VoL rises with sensor
/// noise, so high-ISO frames can read too sharp; recalibrate with more labels.
pub fn sharpness_score(best_region: f64) -> f32 {
    use rubric::Rubric;
    rubric::sharpness::SharpnessBuckets.judge(best_region).get()
}

// ------------------------------------------------------------ best-of-stack rank
//
// A separate *ranking* score (0..4) that orders a burst best-first and picks its
// winner. It is a weighted composite — unlike `FrameQuality.score`, which is the
// weakest link (acceptability). The sharpness slot takes the judged face's
// sharpness (capped by closed eyes) when the person/face passes found one, and the
// exposure slot is capped by the blown area and the person's and face's light
// (`rank_parts_in`). Full
// rationale, weights, and open questions: docs/design/best-of-stack.md.

// Weights — one place to retune. Sharpness dominates on purpose (JW: "if three
// sharp and one soft, the soft has to be REALLY great to top — not just nicer
// colour"): a rank_dump on real frames showed 0.45 let a soft-but-colourful frame
// (sharp 0.18, colour 1.0) nearly tie genuinely sharp ones, so sharpness went to
// 0.60 and colour dropped to 0.08. Sum stays 1.0 (unit-tested).
const RANK_W_SHARP: f32 = 0.60;
const RANK_W_EXPOSURE: f32 = 0.20;
const RANK_W_CONTRAST: f32 = 0.12;
const RANK_W_COLOR: f32 = 0.08;

/// The ranking sub-scores (sharp, exposure, contrast, colour — each 0..1) and
/// the combined best-of-stack `rank_score` (0.0..4.0). Missing signals fall
/// back to a neutral value so a frame is never unfairly zeroed by a decode miss.
/// Exposure, contrast and colour are judged from the stored tone measurement
/// ([`analysis::Measured::tone_scores`]). The frame is judged alone: lowered
/// lids are weighed with the head's tilt only ([`rank_parts_in`]).
fn rank_parts(m: &analysis::Measured) -> (f32, f32, f32, f32, f32) {
    rank_parts_in(m, rubric::face::Burst::Alone)
}

/// [`rank_parts`] for a frame whose place in its burst is `burst`
/// ([`rubric::face::burst_at`]), which decides whether lowered lids are a
/// blink or a held pose.
fn rank_parts_in(m: &analysis::Measured, burst: rubric::face::Burst) -> (f32, f32, f32, f32, f32) {
    use rubric::Rubric;
    // Nothing measured: no neutral guesses to average into a middling rank (#373).
    if m.is_unmeasured() {
        return (0.0, 0.0, 0.0, 0.0, 0.0);
    }
    let face = m.subjects.as_ref().and_then(rubric::face::judged);
    // With a judged face, the sharpness that ranks the frame is the face's
    // (`FaceSharpnessRank`): in a burst of a person, the frame to keep is the
    // one with the face in focus, not the one with the sharpest background. It
    // replaces the whole-frame value rather than adding a term, so no weight
    // changes. A frame without a judged face, or whose face sharpness wasn't
    // measured, ranks on the whole frame as before.
    let sharp = face
        .and_then(|f| f.sharp)
        .map(|v| rubric::face::FaceSharpnessRank.judge(v).unit_interval())
        .or_else(|| m.sharp.map(|s| rubric::sharpness::SharpnessRamp.judge(s.best_region).unit_interval()))
        .unwrap_or(0.5);
    // Closed eyes spoil the face the way blown highlights spoil the exposure,
    // so the eyes' grade caps the sharpness sub-score (on the same 0..1 scale)
    // as blown caps exposure: never raised, and a face without a trusted eye
    // reading (no eye models, a face the mesh couldn't follow) is unchanged.
    // Lowered lids held across the burst, or on a bowed head with no burst to
    // ask, are a pose and cost nothing (`rubric::face::eyes_call`).
    // In a group every face counts (JW, 2026-09-12, #174): "if there are four
    // faces, any blink is bad", and less per blink as the group grows
    // (`rubric::face::group_eyes`). With one face read this is that face's grade.
    let sharp = match m.subjects.as_ref().map(|s| rubric::face::group_eyes(s, burst)).and_then(|g| g.cap()) {
        Some(cap) => sharp.min(cap),
        None => sharp,
    };
    let (exposure, contrast, color) = m.tone_scores().unwrap_or((0.6, 0.5, 0.4));
    // A blown area is an exposure failure, so the exposure sub-score can't be
    // better than the blown-area score on the same 0..1 scale. It never raises
    // the sub-score, and a frame whose blown area isn't measured is unchanged.
    // The raw's blown area when there is one, else the preview's
    // (`rawcheck::blown_for_scoring`).
    let exposure = match rawcheck::blown_for_scoring(m).map(|(a, _)| rubric::blown::score_area(&a)) {
        Some(s) => exposure.min(s.get() / 4.0),
        None => exposure,
    };
    // The same for the light on the main person and face (blown on the
    // person, a face too dark or bright, darker than the background, unevenly
    // lit): each is an exposure failure. A frame with no person, or not yet
    // measured for them, is unchanged.
    let exposure = match m.subjects.as_ref().and_then(subject_light_score) {
        Some(s) => exposure.min(s.get() / 4.0),
        None => exposure,
    };
    let rank = ((RANK_W_SHARP * sharp
        + RANK_W_EXPOSURE * exposure
        + RANK_W_CONTRAST * contrast
        + RANK_W_COLOR * color)
        * 4.0)
        .clamp(0.0, 4.0);
    (sharp, exposure, contrast, color, rank)
}

/// Debug/tuning: [`rank_parts`] for one frame. Powers the MCP metrics and the
/// `rank_dump` example so the composite can be eyeballed and the weights tuned
/// on a real shoot. A frame no pass has reached is measured now, detectors included, as an action (#535).
pub fn rank_breakdown(path: &str) -> (f32, f32, f32, f32, f32) {
    rank_parts(&quality_inputs(Path::new(path), true))
}

#[cfg(test)]
mod rank_tests {
    use super::*;

    #[test]
    fn rank_weights_sum_to_one() {
        // rank_score is (weighted sum of 0..1 sub-scores) * 4, so the weights must
        // sum to 1 for the score to span exactly 0.0..4.0.
        let sum = RANK_W_SHARP + RANK_W_EXPOSURE + RANK_W_CONTRAST + RANK_W_COLOR;
        assert!((sum - 1.0).abs() < 1e-6, "weights must sum to 1; got {sum}");
    }

    fn frame(best_region: f64) -> analysis::Measured {
        analysis::Measured { sharp: Some(Sharpness { overall: best_region / 2.0, best_region }), tone: Some((0.8, 0.6, 0.5)), ..Default::default() }
    }

    /// #373: a frame that could not be measured (a truncated file from a failed card copy) is not a clean
    /// 4.0 with a middling rank: it says so, scores nothing and ranks below every measured frame, so
    /// in a burst of soft frames and one broken file the broken one never wins.
    #[test]
    fn an_unmeasured_frame_scores_zero_ranks_last_and_says_so() {
        let measured: std::collections::BTreeMap<String, analysis::Measured> = [
            ("soft1.cr3", frame(30.0)),
            ("soft2.cr3", frame(35.0)),
            ("soft3.cr3", frame(25.0)),
            ("broken.cr3", analysis::Measured { undecodable: true, ..Default::default() }),
            ("never.cr3", analysis::Measured::default()),
        ]
        .into_iter()
        .map(|(n, m)| (n.to_string(), m))
        .collect();
        let q = quality_in_stacks(&measured, &[]);
        let best_soft = ["soft1.cr3", "soft2.cr3", "soft3.cr3"].iter().map(|n| q[*n].rank_score).fold(f32::MIN, f32::max);
        for n in ["broken.cr3", "never.cr3"] {
            assert_eq!(q[n].score, 0.0, "{n}: not a clean 4.0");
            assert!(q[n].issues.iter().any(|i| i.kind == "unmeasured"), "{n}: the issue is listed: {:?}", q[n].issues);
            assert_eq!(q[n].rank_score, 0.0, "{n}");
            assert!(q[n].rank_score < best_soft, "{n} must rank below even the softest measured frame ({best_soft})");
        }
        assert!(q["soft1.cr3"].issues.iter().all(|i| i.kind != "unmeasured"), "a measured frame is never called unmeasured");
        // the same through the single-frame path the metrics tool uses
        assert!(issues_of(&measured["broken.cr3"]).iter().any(|i| i.kind == "unmeasured"));
        assert_eq!(rank_parts(&measured["broken.cr3"]).4, 0.0);
    }

    fn face(sharp: f64, eyes: Option<subjects::Eyes>) -> subjects::Face {
        subjects::Face {
            rect: subjects::Rect { x1: 0.4, y1: 0.2, x2: 0.5, y2: 0.35 },
            score: 0.9,
            landmarks: None,
            tiled: false,
            px: (800, 800),
            luma: Some(140.0),
            vs_rest_ev: Some(0.0),
            spread_ev: Some(2.0),
            left_right_ev: Some(0.0),
            top_bottom_ev: Some(0.0),
            clip_any: None,
            sharp: Some(sharp),
            eyes,
        }
    }

    fn with_face(mut m: analysis::Measured, f: subjects::Face, persons_searched: bool) -> analysis::Measured {
        m.subjects = Some(subjects::Subjects {
            models: "test".into(),
            provider: "cpu".into(),
            preview_px: (8192, 5464),
            persons: vec![],
            faces: vec![f],
            tiled: false,
            persons_searched,
            objects: vec![],
            eye_cap: 20,
        });
        m
    }

    /// #833: on a portrait "soft" comes from the FACE. JW's _T1A9636: a sharp face (variance 1234, grade 4) in a frame whose sharpest region
    /// reads 390 (grade 2) was called "a little soft". The face is the verdict now; the region value speaks when no face is judged, or a
    /// judged face has no sharpness measured; a soft face is still found, once (its own "face-soft", not also "soft").
    #[test]
    fn a_sharp_face_in_a_frame_with_a_soft_region_is_not_called_soft() {
        let kinds = |m: &analysis::Measured| issues_of(m).into_iter().map(|i| i.kind).collect::<Vec<_>>();
        assert!(sharpness_score(389.8) < 4.0, "the region value alone would be called soft");
        assert!(kinds(&frame(389.8)).contains(&"soft".to_string()), "no face: the region value, as before");
        let sharp_face = with_face(frame(389.8), face(1234.0, None), true);
        assert!(!kinds(&sharp_face).contains(&"soft".to_string()), "a sharp face: {:?}", kinds(&sharp_face));
        assert!(!kinds(&sharp_face).contains(&"face-soft".to_string()));
        let mut unmeasured = face(0.0, None);
        unmeasured.sharp = None;
        assert!(kinds(&with_face(frame(389.8), unmeasured, true)).contains(&"soft".to_string()), "a judged face with no sharpness measured leaves the region to speak");
        let soft_face = with_face(frame(900.0), face(6.0, None), true);
        let k = kinds(&soft_face);
        assert!(k.contains(&"face-soft".to_string()) && !k.contains(&"soft".to_string()), "a soft face is found once: {k:?}");
        // a face too small to judge does not take the verdict from the frame
        let mut tiny = face(1234.0, None);
        tiny.rect = subjects::Rect { x1: 0.4, y1: 0.2, x2: 0.41, y2: 0.21 };
        assert!(kinds(&with_face(frame(389.8), tiny, true)).contains(&"soft".to_string()), "an unjudged face: the region speaks");
    }

    /// #833: a face with any channel clipped over much of its box is flagged and caps the exposure grade. JW's _T1A9541 (54% of the face
    /// box clipped, mean brightness 198 so face-brightness passes) fails; his tack-sharp _T1A0186 (10%) does not; no measurement, no issue.
    #[test]
    fn a_burnt_out_face_is_flagged_and_a_well_lit_one_is_not() {
        let kinds = |c: Option<f32>| {
            let mut f = face(1000.0, None);
            f.luma = Some(198.0);
            f.clip_any = c;
            let m = with_face(frame(500.0), f, true);
            (issues_of(&m).into_iter().map(|i| i.kind).collect::<Vec<_>>(), rank_parts(&m).1)
        };
        let (burnt, burnt_exposure) = kinds(Some(0.54));
        assert!(burnt.contains(&"face-clipped".to_string()) && !burnt.contains(&"face-bright".to_string()), "{burnt:?}");
        let (lit, lit_exposure) = kinds(Some(0.10));
        assert!(!lit.contains(&"face-clipped".to_string()), "{lit:?}");
        assert!(kinds(None).0.iter().all(|k| k != "face-clipped"), "an old record with no measure is not flagged");
        assert!(burnt_exposure < lit_exposure, "the burnt face caps the exposure sub-score: {burnt_exposure} vs {lit_exposure}");
    }

    fn eyes(blink: f32) -> Option<subjects::Eyes> {
        Some(subjects::Eyes { mesh_face: 1.0, blink: [blink, blink], look_down: [0.0; 2], aspect: [0.3; 2], pitch: None, expression: None, look: None, eye_sharp: None })
    }

    /// The burst JW described: frame A has the sharper background, frame B the
    /// face in focus. On the whole frame A wins; with the face judged, B does.
    #[test]
    fn face_sharpness_changes_the_burst_winner() {
        let (a, b) = (frame(900.0), frame(400.0));
        assert!(rank_parts(&a).4 > rank_parts(&b).4, "whole frame: A's background wins");
        let (a, b) = (with_face(a, face(20.0, None), true), with_face(b, face(500.0, None), true));
        assert!(rank_parts(&b).4 > rank_parts(&a).4, "face judged: B's sharp face wins ({} vs {})", rank_parts(&b).4, rank_parts(&a).4);
    }

    #[test]
    fn closed_eyes_sink_a_frame_below_its_open_eyed_twin() {
        let open = with_face(frame(500.0), face(500.0, eyes(0.1)), true);
        let shut = with_face(frame(500.0), face(500.0, eyes(0.9)), true);
        let unread = with_face(frame(500.0), face(500.0, None), true);
        assert_eq!(rank_parts(&open).4, rank_parts(&unread).4, "open eyes cost nothing");
        assert!(rank_parts(&shut).4 < rank_parts(&open).4 - 1.0, "{} vs {}", rank_parts(&shut).4, rank_parts(&open).4);
        assert_eq!(rank_parts(&shut).0, 0.0, "the face sub-score is capped at the eyes' grade");
        assert!(issues_of(&shut).iter().any(|i| i.kind == "eyes-closed"));
        assert!(!issues_of(&open).iter().any(|i| i.kind == "eyes-closed"));
    }

    /// #788: one rule for "eyes closed". A one-eye blink on a level head gives the word, the tag and the issue together.
    #[test]
    fn a_one_eye_blink_gives_the_word_the_tag_and_the_issue() {
        let mut e = eyes_pitched(0.05, 0.0).unwrap();
        e.blink = [0.9, 0.05];
        e.expression = Some(expression::Expression { smile: [0.0; 2], mouth_open: 0.0, squint: [0.0; 2], brows: [0.0; 3] });
        let m = with_face(frame(500.0), face(500.0, Some(e.clone())), true);
        assert!(issues_of(&m).iter().any(|i| i.kind == "eyes-closed"), "the issue");
        assert_eq!(expression::expression_words(&e), ["eyes closed"], "the word");
        let s = m.subjects.as_ref().unwrap();
        assert!(subjects::expression_tags_of(s).contains(&"eyes-closed".to_string()), "the tag");
        // Both eyes open: none of the three.
        let open = with_face(frame(500.0), face(500.0, eyes_pitched(0.05, 0.0).map(|mut o| { o.expression = e.expression.clone(); o })), true);
        assert!(!issues_of(&open).iter().any(|i| i.kind == "eyes-closed"));
        assert!(!subjects::expression_tags_of(open.subjects.as_ref().unwrap()).contains(&"eyes-closed".to_string()));
    }

    /// Without a judged face the rank is exactly the old whole-frame one.
    #[test]
    fn no_face_ranks_as_before() {
        use rubric::Rubric;
        let m = frame(500.0);
        let old = (RANK_W_SHARP * rubric::sharpness::SharpnessRamp.judge(500.0).unit_interval() + RANK_W_EXPOSURE * 0.8 + RANK_W_CONTRAST * 0.6 + RANK_W_COLOR * 0.5) * 4.0;
        assert_eq!(rank_parts(&m).4, old);
        // A face too small to judge changes nothing either.
        let mut tiny = face(5.0, eyes(0.9));
        tiny.rect = subjects::Rect { x1: 0.4, y1: 0.2, x2: 0.41, y2: 0.21 };
        assert_eq!(rank_parts(&with_face(frame(500.0), tiny, true)).4, old);
    }

    fn eyes_pitched(blink: f32, pitch: f32) -> Option<subjects::Eyes> {
        Some(subjects::Eyes { mesh_face: 1.0, blink: [blink, blink], look_down: [0.8; 2], aspect: [0.05; 2], pitch: Some(pitch), expression: None, look: None, eye_sharp: None })
    }

    /// In a stack, lowered lids held across the burst are a pose (no cost);
    /// lowered lids on one frame between open-eyed ones are a blink. Out of
    /// any stack, a bowed head with lowered lids looks down and a level one is
    /// closed.
    #[test]
    fn a_stack_tells_a_blink_from_a_held_look_and_a_lone_frame_uses_the_head_tilt() {
        let open = || with_face(frame(500.0), face(500.0, eyes(0.1)), true);
        let shut = |pitch: f32| with_face(frame(500.0), face(500.0, eyes_pitched(0.8, pitch)), true);
        let mut measured = std::collections::BTreeMap::new();
        // Stack A: a blink at a3, open eyes either side.
        for (n, m) in [("a1", open()), ("a2", open()), ("a3", shut(0.0)), ("a4", open()), ("a5", open())] {
            measured.insert(n.to_string(), m);
        }
        // Stack B: lids lowered on every frame for three seconds, head level.
        for n in ["b1", "b2", "b3", "b4"] {
            measured.insert(n.to_string(), shut(0.0));
        }
        // In no stack: one bowed head, one level.
        measured.insert("c_down".into(), shut(HEAD_DOWN));
        measured.insert("c_level".into(), shut(0.0));
        let t = |n: &str, s: i64| (n.to_string(), Some(1000 + s));
        let stacks = vec![vec![t("a1", 0), t("a2", 0), t("a3", 1), t("a4", 1), t("a5", 2)], vec![t("b1", 0), t("b2", 1), t("b3", 2), t("b4", 3)]];
        let q = quality_in_stacks(&measured, &stacks);
        let closed = |n: &str| q[n].issues.iter().any(|i| i.kind == "eyes-closed");
        let open_rank = q["a1"].rank_score;
        assert!(closed("a3") && q["a3"].rank_score < open_rank - 1.0, "a blink costs: {:?}", q["a3"]);
        for n in ["b1", "b2", "b3", "b4"] {
            assert!(!closed(n), "{n}: a held look is a pose");
            assert_eq!(q[n].rank_score, open_rank, "{n}");
        }
        assert!(!closed("c_down") && q["c_down"].rank_score == open_rank, "alone, a bowed head looks down");
        assert!(closed("c_level"), "alone, a level head with lowered lids has closed eyes");
        // Without the stacks every lowered-lid frame on a level head is closed.
        let alone = quality_in_stacks(&measured, &[]);
        assert!(["a3", "b1", "b2", "b3", "b4", "c_level"].iter().all(|n| alone[*n].issues.iter().any(|i| i.kind == "eyes-closed")));
    }

    /// A frame of `n` equally big faces side by side (the first is the judged
    /// one), each with the given blink coefficient (`None`: no eye reading).
    fn group(blinks: &[Option<f32>]) -> analysis::Measured {
        let mut m = frame(500.0);
        let faces: Vec<subjects::Face> = blinks
            .iter()
            .enumerate()
            .map(|(i, b)| {
                let mut f = face(500.0, b.and_then(eyes));
                f.rect = subjects::Rect { x1: 0.02 + 0.045 * i as f32, y1: 0.2, x2: 0.02 + 0.045 * i as f32 + 0.04, y2: 0.35 };
                f
            })
            .collect();
        m.subjects = Some(subjects::Subjects {
            models: "test".into(),
            provider: "cpu".into(),
            preview_px: (8192, 5464),
            persons: vec![],
            faces,
            tiled: false,
            persons_searched: true,
            objects: vec![],
            eye_cap: 20,
        });
        m
    }

    /// The sharpness sub-score with no eyes cap: the face's own, `FaceSharpnessRank` of 500.
    fn uncapped() -> f32 {
        use rubric::Rubric;
        rubric::face::FaceSharpnessRank.judge(500.0).unit_interval()
    }

    /// #174, JW 2026-09-12: "if there are four faces, any blink is bad. As we
    /// grow from that, we have to subtract less per blink because large crowds
    /// often have blinking." Up to four faces one blink is the whole penalty,
    /// whichever face blinks; with more it is `4 / n` of it per blink.
    #[test]
    fn a_blink_on_any_face_of_a_small_group_costs_the_whole_penalty() {
        let open = Some(0.1);
        let shut = Some(0.9);
        let none = group(&[open; 4]);
        assert_eq!(rank_parts(&none).0, uncapped(), "no blink, no cap");
        // The blink is on the third face, not the judged (largest) one.
        let third = group(&[open, open, shut, open]);
        assert_eq!(rank_parts(&third).0, 0.0, "four faces, one blink: the full penalty (the eyes' grade is 0)");
        assert!(rank_parts(&third).4 < rank_parts(&none).4 - 1.0);
        // One face is as before: its own blink.
        assert_eq!(rank_parts(&group(&[shut])).0, 0.0);
        assert_eq!(rank_parts(&group(&[open])).0, uncapped());
        // Two faces too.
        assert_eq!(rank_parts(&group(&[open, shut])).0, 0.0);
    }

    #[test]
    fn in_a_crowd_each_blink_costs_less() {
        let open = Some(0.1);
        let shut = Some(0.9);
        let crowd = |n: usize, blinks: usize| {
            let mut v = vec![open; n];
            for b in v.iter_mut().skip(1).take(blinks) {
                *b = shut;
            }
            rank_parts(&group(&v)).0
        };
        // 8 faces: one blink half, two the whole.
        assert!((crowd(8, 1) - 0.5).abs() < 1e-6, "{}", crowd(8, 1));
        assert_eq!(crowd(8, 2), 0.0);
        // 20 faces: one blink a fifth, five the whole.
        assert!((crowd(20, 1) - 0.8).abs() < 1e-6, "{}", crowd(20, 1));
        assert!((crowd(20, 2) - 0.6).abs() < 1e-6);
        assert_eq!(crowd(20, 5), 0.0);
        // The cap never raises a sub-score the face's sharpness already has lower.
        assert_eq!(crowd(20, 0), uncapped());
    }

    /// The penalty is on the 0..1 scale of the eyes' grade: a half-closed face
    /// (blink 0.6 grades 2 of 4) in a group of eight is 1 - 0.5 * (1 - 0.5).
    #[test]
    fn the_weight_scales_the_worst_blinks_own_penalty() {
        let mut v = vec![Some(0.1); 8];
        v[3] = Some(0.6);
        let half = rank_parts(&group(&v)).0;
        assert!((half - 0.75).abs() < 1e-6, "{half}");
    }

    /// The Code Reviewer's call on the plan's point 1 (2026-09-13): the faces
    /// counted are the ones with a trusted eye reading. An unread face is no
    /// evidence either way, and JW's rule is about how many of the faces we can
    /// judge blinked: 8 faces, 6 read, 1 blink is w = 4 / 6, not 4 / 8.
    #[test]
    fn the_weight_counts_only_the_faces_whose_eyes_could_be_read() {
        let mut v = vec![None, None];
        v.extend(vec![Some(0.1); 5]);
        v.push(Some(0.9));
        let capped = rank_parts(&group(&v)).0;
        assert!((capped - (1.0 - 4.0 / 6.0)).abs() < 1e-6, "{capped}");
        // Unread faces beside a single read one: that one is the group.
        let mut one = vec![None; 7];
        one.insert(0, Some(0.9));
        assert_eq!(rank_parts(&group(&one)).0, 0.0);
    }

    /// A held look is a pose for every face, and a face that cannot be read
    /// cannot blink.
    #[test]
    fn a_held_pose_costs_nothing_in_a_group_and_an_unread_face_cannot_blink() {
        let m = group(&[Some(0.1), Some(0.9), Some(0.1), Some(0.1)]);
        assert_eq!(rank_parts_in(&m, rubric::face::Burst::Held).0, uncapped(), "held: a pose");
        assert_eq!(rank_parts_in(&m, rubric::face::Burst::Brief).0, 0.0, "in a burst with open eyes beside: a blink");
        let unread = group(&[Some(0.1), None, None, None]);
        assert_eq!(rank_parts(&unread).0, uncapped());
    }

    /// Faces under half the height of the largest are the background (a crowd
    /// behind the group): a blink there is not the group's.
    #[test]
    fn a_small_face_behind_the_group_does_not_count() {
        let mut m = group(&[Some(0.1), Some(0.1), Some(0.1), Some(0.1), Some(0.9)]);
        // The fifth face is under half the height of the others (still big enough to be a face).
        m.subjects.as_mut().unwrap().faces[4].rect = subjects::Rect { x1: 0.8, y1: 0.2, x2: 0.82, y2: 0.2 + 0.15 * 0.4 };
        assert_eq!(rank_parts(&m).0, uncapped());
        // Made as big as the others it counts.
        m.subjects.as_mut().unwrap().faces[4].rect = subjects::Rect { x1: 0.8, y1: 0.2, x2: 0.84, y2: 0.35 };
        assert!(rank_parts(&m).0 < uncapped());
    }

    /// The issue the app shows says how many of the faces blinked, and goes
    /// with the rank: a crowd's one blink is a small issue.
    #[test]
    fn the_eyes_closed_issue_counts_the_faces() {
        let kinds = |m: &analysis::Measured| issues_of(m).into_iter().filter(|i| i.kind == "eyes-closed").collect::<Vec<_>>();
        let mut v = vec![Some(0.1); 20];
        v[7] = Some(0.9);
        let issues = kinds(&group(&v));
        assert_eq!(issues.len(), 1);
        assert!(issues[0].detail.contains("1 of 20 faces"), "{}", issues[0].detail);
        assert!((issues[0].score - 4.0 * 0.8).abs() < 1e-5, "{}", issues[0].score);
        let small = kinds(&group(&[Some(0.1), Some(0.9)]));
        assert_eq!((small.len(), small[0].score), (1, 0.0));
        assert!(small[0].detail.contains("1 of 2 faces"), "{}", small[0].detail);
        assert!(kinds(&group(&[Some(0.1), Some(0.1)])).is_empty());
    }

    const HEAD_DOWN: f32 = rubric::face::HEAD_DOWN_DEG + 4.0;

    /// A record made without the person model (no persons, not searched) ranks
    /// and is judged on its face exactly like one made with it that found no
    /// person: absent person data costs nothing.
    #[test]
    fn no_person_model_costs_nothing() {
        let with = with_face(frame(500.0), face(300.0, eyes(0.1)), true);
        let without = with_face(frame(500.0), face(300.0, eyes(0.1)), false);
        assert_eq!(rank_parts(&with).4, rank_parts(&without).4);
        let kinds = |m: &analysis::Measured| issues_of(m).into_iter().map(|i| i.kind).collect::<Vec<_>>();
        assert_eq!(kinds(&with), kinds(&without));
    }
}

/// All issues detected for one frame: softness, blown area, and the light and
/// sharpness of the main person and face. A frame no pass has reached is measured now, detectors included, as an action (#535).
pub fn frame_issues(path: &str) -> Vec<Issue> {
    issues_of(&quality_inputs(Path::new(path), true))
}

fn issues_of(m: &analysis::Measured) -> Vec<Issue> {
    issues_in(m, rubric::face::Burst::Alone)
}

/// [`issues_of`] for a frame whose place in its burst is `burst`.
fn issues_in(m: &analysis::Measured, burst: rubric::face::Burst) -> Vec<Issue> {
    // A frame that could not be measured has no other issue to find, and is not clean (#373).
    if m.is_unmeasured() {
        return vec![Issue {
            kind: "unmeasured".into(),
            score: 0.0,
            detail: if m.undecodable { "could not be read, so it was not measured".into() } else { "not measured yet".into() },
        }];
    }
    let mut issues = Vec::new();
    // On a portrait "soft" comes from the FACE (#833): JW's _T1A9636 has a sharp face (grade 4) and a soft background, and the frame's
    // sharpest REGION called it "a little soft". A judged face with a measured sharpness is the verdict (its own "face-soft" issue,
    // below); the frame's region value speaks only when there is no such face. The face's own variance is the interim reading: #187's
    // face reading (the near eye with an inter-ocular floor, clip-free cheek MLV) replaces it when that lands. Every consumer of "soft"
    // (acceptability, rank, the tag and the row, the filters) reads this one place.
    let face_judges_sharpness = m.subjects.as_ref().and_then(rubric::face::judged).is_some_and(|f| f.sharp.is_some());
    if let (Some(s), false) = (m.sharp, face_judges_sharpness) {
        let score = sharpness_score(s.best_region);
        // An issue is recorded only when it pulls the frame below a clean 4.0.
        if score < 4.0 {
            issues.push(Issue {
                kind: "soft".into(),
                score,
                detail: if score < 0.5 {
                    "probably too soft to use".into()
                } else if score < 1.5 {
                    "soft — a challenge to recover".into()
                } else if score < 2.5 {
                    "a little soft — usable with work".into()
                } else {
                    "slightly soft".into()
                },
            });
        }
    }
    // Blown highlights: only when the area was measured; a frame without the
    // measurement is not penalised. The raw's area when there is one, else
    // the preview's, and the detail says which.
    if let Some((a, source)) = rawcheck::blown_for_scoring(m) {
        let score = rubric::blown::score_area(&a).get();
        if score < 4.0 {
            issues.push(Issue {
                kind: "blown".into(),
                score,
                detail: format!(
                    "{:.1}% of the frame is blown, the largest patch {:.1}%; measured on the {}",
                    a.blown * 100.0,
                    a.largest_blown * 100.0,
                    source.short()
                ),
            });
        }
    }
    if let Some(s) = m.subjects.as_ref() {
        issues.extend(subject_issues(s, burst));
    }
    // Future: closed eyes, composition …
    issues
}

/// The worst light grade on the judged person and face (subject blown, face
/// brightness, face against the rest, uneven light), or `None` when there is
/// nothing to judge.
fn subject_light_score(s: &subjects::Subjects) -> Option<rubric::Score> {
    let person = rubric::subject::judged(s).and_then(rubric::subject::score_person);
    let face = rubric::face::judged(s).map(rubric::face::score_face).and_then(|f| f.light_min());
    [person, face].into_iter().flatten().reduce(|a, b| if b < a { b } else { a })
}

/// The issues on the judged person and face (`rubric::subject::judged`,
/// `rubric::face::judged`). A frame without a person, or with a person and no
/// face big enough to judge, gets none for what it lacks.
fn subject_issues(s: &subjects::Subjects, burst: rubric::face::Burst) -> Vec<Issue> {
    let mut out = Vec::new();
    let mut push = |kind: &str, score: rubric::Score, detail: String| {
        if score.get() < 4.0 {
            out.push(Issue { kind: kind.into(), score: score.get(), detail });
        }
    };
    if let Some(p) = rubric::subject::judged(s) {
        if let (Some(score), Some(b)) = (rubric::subject::score_person(p), p.blown) {
            push(
                "subject-blown",
                score,
                format!("{:.1}% of the person is blown, the largest patch {:.1}% of them", b.blown * 100.0, b.largest_blown * 100.0),
            );
        }
    }
    if let Some(f) = rubric::face::judged(s) {
        let g = rubric::face::score_face(f);
        if let (Some(score), Some(l)) = (g.brightness, f.luma) {
            let dark = (l as f64) < rubric::face::DARK_GOOD;
            push(if dark { "face-dark" } else { "face-bright" }, score, format!("the face's brightness is {l:.0} of 255"));
        }
        if let (Some(score), Some(c)) = (g.clipped, f.clip_any) {
            push("face-clipped", score, format!("{:.0}% of the face has a channel at its maximum (burnt out)", c * 100.0));
        }
        if let (Some(score), Some(ev)) = (g.against_rest, f.vs_rest_ev) {
            push("face-darker-than-background", score, format!("the face is {:.1} stops darker than the rest of the frame", -ev));
        }
        if let Some(score) = g.uneven {
            push(
                "face-uneven-light",
                score,
                format!(
                    "light across the face spans {:.1} stops; left vs right {:+.1}",
                    f.spread_ev.unwrap_or(0.0),
                    f.left_right_ev.unwrap_or(0.0)
                ),
            );
        }
        if let (Some(score), Some(v)) = (g.sharp, f.sharp) {
            push("face-soft", score, format!("the face's sharpness is {v:.0} (variance of Laplacian)"));
        }
        // The group's blinks, weighted as the rank has them: one face's own grade,
        // or, with more faces read, less per blink (`rubric::face::group_eyes`).
        let g = rubric::face::group_eyes(s, burst);
        if let (Some(cap), Some(b)) = (g.cap(), g.worst_blink) {
            let why = match burst {
                rubric::face::Burst::Brief => "a blink: the eyes are open in the frames beside it",
                _ => "no burst to compare with, and the head isn't bowed, so not a look down",
            };
            let what = if g.read == 1 {
                format!("the eyes look closed (blink {b:.2} of 1)")
            } else {
                format!("the eyes look closed on {} of {} faces (the worst blink {b:.2} of 1)", g.blinks, g.read)
            };
            push("eyes-closed", rubric::Score::new(4.0 * cap), format!("{what}; {why}"));
        }
    }
    out
}

/// Where in a photo the eyes, faces and heads are, from the detections already stored (#758): what a crop of its thumbnail
/// keeps inside. Fractions of the upright frame, 0..1.
#[derive(serde::Serialize, Clone, Debug, PartialEq, Default)]
pub struct CropHints {
    /// The eye landmarks of the faces, largest face first (x, y).
    pub eyes: Vec<[f32; 2]>,
    /// The faces, largest first (x1, y1, x2, y2).
    pub faces: Vec<[f32; 4]>,
    /// The person boxes, most confident first (x1, y1, x2, y2): their tops are where the heads are.
    pub persons: Vec<[f32; 4]>,
}

/// The crop hints of one frame's stored detections; `None` when it has no eye, face or person at all.
pub fn crop_hints_of(s: &subjects::Subjects) -> Option<CropHints> {
    let r = |b: &subjects::Rect| [b.x1, b.y1, b.x2, b.y2];
    let hints = CropHints {
        eyes: s.faces.iter().filter_map(|f| f.landmarks).flat_map(|lm| [[lm[0].0, lm[0].1], [lm[1].0, lm[1].1]]).collect(),
        faces: s.faces.iter().map(|f| r(&f.rect)).collect(),
        persons: s.persons.iter().map(|p| r(&p.rect)).collect(),
    };
    (!hints.faces.is_empty() || !hints.persons.is_empty()).then_some(hints)
}

/// [`crop_hints_of`] for the photo at `path`, read from its stored analysis record: no decode, no detector run. `None`
/// when nothing is stored yet (the thumbnail is cropped as before, and again when the detections arrive).
pub fn crop_hints(path: &str) -> Option<CropHints> {
    crop_hints_of(analysis::stored(Path::new(path))?.subjects.as_ref()?)
}

/// For the `first_pass_bench` example: a frame's stored record (no decode),
/// as (subjects, sharpness, whole-frame blown area, issues, rank score). Not
/// used by the app.
#[doc(hidden)]
pub fn stored_record_probe(path: &str) -> Option<(Option<subjects::Subjects>, Option<Sharpness>, Option<BlownArea>, Vec<Issue>, f32)> {
    let m = analysis::stored(Path::new(path))?;
    let issues = issues_of(&m);
    let rank = rank_parts(&m).4;
    Some((m.subjects, m.sharp, m.blown, issues, rank))
}

/// For tests outside this crate: a measurement holding `stats`, as a pass that
/// measured the frame would hand over. Not used by the app.
#[doc(hidden)]
pub fn measured_with_stats_probe(stats: ImageStats) -> Measured {
    Measured { stats: Some(stats), ..Measured::default() }
}

/// For the `queue_bench` example: measure one frame as the quality pass does
/// (sharpness, tone, blown area; no detectors), storing the record. Not used by
/// the app.
#[doc(hidden)]
pub fn measure_probe(path: &Path) {
    analysis::measure(path, analysis::Want { sharp: true, stats: true, blown: true, subjects: false });
}

/// For the `stack_stats` example (#580): fingerprint the media files directly
/// under `dir` (from the signature cache when there), cluster them with join reach
/// `max_distance` from the centroid and `neighbour` from the frame before (the
/// default when `None`), and return each stack as (its file count, its first file's
/// name, its pictures in capture order as (path of the frame shown, distance to the
/// stack's centroid, distance to the picture before)). A picture is a loose frame or
/// a whole bracket, judged by its Base frame. Not used by the app.
#[doc(hidden)]
pub fn stack_stats_probe(dir: &str, max_distance: u32, neighbour: Option<f32>) -> Vec<(usize, String, Vec<(String, f32, f32)>)> {
    let paths: Vec<PathBuf> = walkdir::WalkDir::new(dir)
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && is_media(e.path()))
        .map(|e| e.into_path())
        .collect();
    let items: Vec<(Frame, Signature)> = index_pool().install(|| paths.par_iter().filter_map(fingerprint_one).collect());
    let params = StackingParams { max_distance, ..StackingParams::default() };
    cluster_with_reps_at(dir, items, &params, neighbour.unwrap_or(NEIGHBOUR))
        .into_iter()
        .map(|(g, reps)| {
            let sigs: Vec<Signature> = reps.iter().map(|r| r.sig).collect();
            let c = centroid(&sigs);
            let pictures = reps
                .iter()
                .enumerate()
                .map(|(i, r)| (r.path.clone(), distance(&c, &r.sig), if i == 0 { 0.0 } else { distance(&sigs[i - 1], &r.sig) }))
                .collect();
            (g.frames.len(), g.frames[0].filename.clone(), pictures)
        })
        .collect()
}

/// For the `stack_trace` example (#1026): the folder clustered as [`stack_stats_probe`] does, and the decisions of both passes as lines of
/// text (which frame, the distances it was judged by, what was decided). Not used by the app.
#[doc(hidden)]
pub fn stack_trace_probe(dir: &str) -> Vec<String> {
    let paths: Vec<PathBuf> = walkdir::WalkDir::new(dir)
        .max_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file() && is_media(e.path()))
        .map(|e| e.into_path())
        .collect();
    let items: Vec<(Frame, Signature)> = index_pool().install(|| paths.par_iter().filter_map(fingerprint_one).collect());
    let mut lines = Vec::new();
    let out = cluster_traced(dir, items, &StackingParams::default(), NEIGHBOUR, Some(&mut lines));
    for (g, reps) in out {
        lines.push(format!("stack of {} pictures: {}", reps.len(), g.frames.iter().map(|f| f.filename.as_str()).collect::<Vec<_>>().join(" ")));
    }
    lines
}

/// For tests outside this crate: store `s` as the frame's people and face
/// detections, as a detector run would ([`analysis`]'s record). Not used by
/// the app.
#[doc(hidden)]
pub fn put_subjects_probe(path: &str, s: subjects::Subjects) -> bool {
    analysis::put_subjects(Path::new(path), s)
}

/// Overall quality for every frame in a collection: the worst issue wins.
/// Every frame is judged alone; [`collection_quality_in_stacks`] weighs closed
/// eyes against the frames beside them.
pub fn collection_quality(dir: &str) -> std::collections::BTreeMap<String, FrameQuality> {
    collection_quality_in_stacks(dir, &[], &FrameHooks::NONE)
}

/// One frame of a stack, for judging it in its burst: its file name and its
/// capture time, unix seconds (`None` until the catalog has read it).
pub type StackFrame = (String, Option<i64>);

/// As [`collection_quality`], with the collection's `stacks`: a frame in a stack
/// is judged in its burst (the stack's frames a second or less apart,
/// [`rubric::face::burst_at`]), so lowered lids held across the burst are a
/// pose and a brief blink is penalised; a frame in no stack, or with no
/// neighbours, is judged alone. Runs `hooks` around each frame measured. Runs
/// on the chore pool. The burst reads only
/// what the frames' records hold: no decode beyond the per-frame one.
pub fn collection_quality_in_stacks(
    dir: &str,
    stacks: &[Vec<StackFrame>],
    hooks: &FrameHooks,
) -> std::collections::BTreeMap<String, FrameQuality> {
    use std::sync::atomic::Ordering::Relaxed;
    let paths = media_under(dir, &Default::default());
    (hooks.total)(paths.len());
    let done = std::sync::atomic::AtomicUsize::new(0);

    let measured: std::collections::BTreeMap<String, analysis::Measured> = chore_pool().install(|| {
        paths
            .par_iter()
            .filter_map(|p| {
                (hooks.before)();
                let name = p.file_name()?.to_string_lossy().into_owned();
                let m = quality_inputs(p, true);
                (hooks.after)(done.fetch_add(1, Relaxed) + 1);
                Some((name, m))
            })
            .collect()
    });
    quality_in_stacks(&measured, stacks)
}

/// Each measured frame's quality, judged in its burst when one of `stacks`
/// holds it (see [`collection_quality_in_stacks`]).
fn quality_in_stacks(
    measured: &std::collections::BTreeMap<String, analysis::Measured>,
    stacks: &[Vec<StackFrame>],
) -> std::collections::BTreeMap<String, FrameQuality> {
    let mut bursts = std::collections::HashMap::new();
    for stack in stacks {
        let frames: Vec<(&str, Option<i64>, &analysis::Measured)> =
            stack.iter().filter_map(|(name, t)| measured.get(name).map(|m| (name.as_str(), *t, m))).collect();
        let found = bursts_of(&frames.iter().map(|f| (f.1, f.2)).collect::<Vec<_>>());
        for (f, burst) in frames.iter().zip(found) {
            bursts.insert(f.0.to_string(), burst);
        }
    }
    measured
        .iter()
        .map(|(name, m)| {
            let burst = bursts.get(name).copied().unwrap_or_default();
            let issues = issues_in(m, burst);
            // Weakest link: the lowest issue score, or a clean 4.0 if none.
            let score = issues.iter().map(|i| i.score).fold(4.0_f32, f32::min);
            // Ranking score: a weighted composite, separate from the min-issue
            // acceptability score (docs/design/best-of-stack.md).
            let rank_score = rank_parts_in(m, burst).4;
            (name.clone(), FrameQuality { score, rank_score, issues })
        })
        .collect()
}

/// Measure one frame for the quality pass: sharpness, tone, blown area and the
/// people and face detectors, from the stored record or one preview decode. What
/// a queue worker runs for a quality job; hand the result to
/// [`QualityPass::record`].
pub fn measure_frame(path: &Path) -> Measured {
    quality_inputs(path, true)
}

/// One run of the quality chore over a collection, fed one measured frame at a
/// time by whoever runs the jobs (the work queue's workers). It hands back each
/// frame's quality as soon as it is final: a stack's frames together when the
/// last of them is recorded (a burst is judged from the stack's own records, so
/// that is the same answer [`collection_quality_in_stacks`] gives), a frame in no
/// stack alone.
pub struct QualityPass {
    measured: std::collections::BTreeMap<String, Measured>,
    stacks: Vec<Vec<StackFrame>>,
    stack_of: std::collections::HashMap<String, usize>,
    waiting: Vec<usize>,
    total: usize,
}

impl QualityPass {
    /// A pass over the media files directly under `dir`, with the collection's
    /// `stacks`. Also returns the files to measure, in name order.
    pub fn new(dir: &str, stacks: &[Vec<StackFrame>]) -> (QualityPass, Vec<PathBuf>) {
        Self::new_only(dir, stacks, None)
    }

    /// [`QualityPass::new`] over only the stacks that hold one of the `only` frames (a burst is judged together, so the whole stack is
    /// measured), plus each of those frames that is in no stack. `None` is every frame (#994: one frame's new raw verdict re-scored 207).
    pub fn new_only(dir: &str, stacks: &[Vec<StackFrame>], only: Option<&std::collections::HashSet<String>>) -> (QualityPass, Vec<PathBuf>) {
        let mut files = media_under(dir, &Default::default());
        if let Some(only) = only {
            let mut allowed: std::collections::HashSet<&str> = only.iter().map(|n| n.as_str()).collect();
            for stack in stacks.iter().filter(|s| s.iter().any(|(n, _)| only.contains(n))) {
                allowed.extend(stack.iter().map(|(n, _)| n.as_str()));
            }
            files.retain(|p| p.file_name().is_some_and(|n| allowed.contains(n.to_string_lossy().as_ref())));
        }
        let names: std::collections::HashSet<String> =
            files.iter().filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned())).collect();
        let mut stack_of = std::collections::HashMap::new();
        let mut waiting = Vec::new();
        for (i, stack) in stacks.iter().enumerate() {
            let here: std::collections::HashSet<&String> = stack.iter().map(|(n, _)| n).filter(|n| names.contains(*n)).collect();
            for n in &here {
                stack_of.insert((*n).clone(), i);
            }
            waiting.push(here.len());
        }
        let total = files.len();
        (QualityPass { measured: Default::default(), stacks: stacks.to_vec(), stack_of, waiting, total }, files)
    }

    /// Record the measurement of the frame called `name`; returns the frames whose
    /// quality is now final (none, one, or a whole stack). A frame recorded twice
    /// changes nothing.
    pub fn record(&mut self, name: &str, m: Measured) -> std::collections::BTreeMap<String, FrameQuality> {
        if self.measured.contains_key(name) {
            return Default::default();
        }
        self.measured.insert(name.to_string(), m);
        let Some(&p) = self.stack_of.get(name) else {
            let alone = std::iter::once((name.to_string(), self.measured[name].clone())).collect();
            return quality_in_stacks(&alone, &[]);
        };
        self.waiting[p] = self.waiting[p].saturating_sub(1);
        if self.waiting[p] > 0 {
            return Default::default();
        }
        let of_stack: std::collections::BTreeMap<String, Measured> =
            self.stacks[p].iter().filter_map(|(n, _)| self.measured.get(n).map(|m| (n.clone(), m.clone()))).collect();
        quality_in_stacks(&of_stack, std::slice::from_ref(&self.stacks[p]))
    }

    /// How many frames have been recorded, and how many there are.
    pub fn progress(&self) -> (usize, usize) {
        (self.measured.len(), self.total)
    }

    pub fn is_done(&self) -> bool {
        self.measured.len() >= self.total
    }
}

/// Each frame's place in its burst. `frames` are one stack's, in capture order
/// or not: each its capture time and record. They are put in capture order
/// (a stable sort, so frames within the same second keep the order given, the
/// camera's numbering) and each judged face's lids read from the record.
fn bursts_of(frames: &[(Option<i64>, &analysis::Measured)]) -> Vec<rubric::face::Burst> {
    let mut order: Vec<usize> = (0..frames.len()).collect();
    order.sort_by_key(|&i| frames[i].0);
    let lids = |m: &analysis::Measured| m.subjects.as_ref().and_then(rubric::face::judged).and_then(rubric::face::lids_lowered);
    let seq: Vec<(Option<i64>, Option<bool>)> = order.iter().map(|&i| (frames[i].0, lids(frames[i].1))).collect();
    let mut out = vec![rubric::face::Burst::Alone; frames.len()];
    for (k, &i) in order.iter().enumerate() {
        out[i] = rubric::face::burst_at(&seq, k);
    }
    out
}

/// Measure `paths` for a user action ([`quality_inputs`] each), at the caller's
/// priority on up to [`work::default_workers`] threads of their own, and give the
/// measurements in the order of `paths`. The frames' decodes then overlap instead
/// of queueing one after another: a cold 12-frame stack took 4.0 s this way
/// against 4.8 s one by one on a quiet machine, and stayed at 4.5 s with four busy
/// threads beside the workers while the one-by-one path took 8.9 to 25 s
/// (`examples/action_bench.rs`, 2026-09-13; the machine was busy during the
/// second run, so those spreads are wide). Each frame still goes through
/// `analysis::measure`: the record is read before the claim, a frame a chore is
/// decoding is waited for rather than decoded twice, the poison-file guards apply.
/// A path that cannot be read gives an empty measurement, as it does one by one.
#[cfg(test)]
pub(crate) fn measure_many(paths: &[PathBuf], detect: bool) -> Vec<analysis::Measured> {
    measure_many_until(paths, detect, &|| false).0.into_iter().map(Option::unwrap_or_default).collect()
}

/// [`measure_many`] that a caller can stop (#667): `stop` is asked before each frame is begun, and once it says yes no more are. The
/// frames it measured are `Some` (each one's record is stored by `analysis::measure` as it finishes, so a stopped call keeps its work and
/// the next call reads it); the ones it never began are `None`. The flag says whether it stopped before the end. A frame already
/// being measured finishes: a decode cannot be interrupted, and it returns whatever detector pair it borrowed when it does.
pub(crate) fn measure_many_until(paths: &[PathBuf], detect: bool, stop: &(dyn Fn() -> bool + Sync)) -> (Vec<Option<analysis::Measured>>, bool) {
    measure_many_with(paths, paths.len().min(work::default_workers()), |p| quality_inputs(p, detect), stop)
}

/// [`measure_many_until`] with the worker count and the measuring of one frame passed in, so a test can use a stub that blocks per frame.
pub(crate) fn measure_many_with(
    paths: &[PathBuf],
    threads: usize,
    measure: impl Fn(&Path) -> analysis::Measured + Sync,
    stop: &(dyn Fn() -> bool + Sync),
) -> (Vec<Option<analysis::Measured>>, bool) {
    let stopped = std::sync::atomic::AtomicBool::new(false);
    if threads <= 1 {
        let mut out = Vec::with_capacity(paths.len());
        for p in paths {
            if stopped.load(std::sync::atomic::Ordering::SeqCst) || stop() {
                stopped.store(true, std::sync::atomic::Ordering::SeqCst);
                out.push(None);
                continue;
            }
            out.push(Some(measure(p)));
        }
        return (out, stopped.load(std::sync::atomic::Ordering::SeqCst));
    }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: std::sync::Mutex<Vec<Option<analysis::Measured>>> = std::sync::Mutex::new(paths.iter().map(|_| None).collect());
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                // Asked before a frame is taken, not after: a frame taken is a frame measured.
                if stopped.load(std::sync::atomic::Ordering::SeqCst) || stop() {
                    stopped.store(true, std::sync::atomic::Ordering::SeqCst);
                    break;
                }
                let i = next.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let Some(p) = paths.get(i) else { break };
                let m = measure(p);
                out.lock().unwrap_or_else(|e| e.into_inner())[i] = Some(m);
            });
        }
    });
    (out.into_inner().unwrap_or_else(|e| e.into_inner()), stopped.load(std::sync::atomic::Ordering::SeqCst))
}

/// The rank and acceptability of one stack's frames, each judged in its burst:
/// for each of `frames` (full paths with capture times, unix seconds), in the
/// order given, [`rank_breakdown`]'s five numbers and [`frame_issues`]' issues.
/// Reads the stored records; a frame no pass has reached is measured now, detectors included, as an action (#535), like those two.
pub fn rank_stack(frames: &[(String, Option<i64>)]) -> Vec<((f32, f32, f32, f32, f32), Vec<Issue>)> {
    rank_stack_until(frames, &|| false).unwrap_or_default()
}

/// [`rank_stack`] that a caller can stop (#667, the MCP's stack_rank_get when its client cancels): `stop` is asked before each frame
/// is measured; stopped, it gives None. What it had measured is stored, so asking again does not start over.
pub fn rank_stack_until(frames: &[(String, Option<i64>)], stop: &(dyn Fn() -> bool + Sync)) -> Option<Vec<((f32, f32, f32, f32, f32), Vec<Issue>)>> {
    rank_stack_with(frames, |paths| measure_many_until(paths, true, stop))
}

/// [`rank_stack_until`] with the measuring passed in (the frames' paths, in order, to their measurements and whether it stopped), so a test
/// can check the wiring of each frame to its own measurement and its own burst without decoding anything (#196).
fn rank_stack_with(
    frames: &[(String, Option<i64>)],
    measure_all: impl FnOnce(&[PathBuf]) -> (Vec<Option<analysis::Measured>>, bool),
) -> Option<Vec<((f32, f32, f32, f32, f32), Vec<Issue>)>> {
    let paths: Vec<PathBuf> = frames.iter().map(|(p, _)| PathBuf::from(p)).collect();
    let (ms, stopped) = measure_all(&paths);
    if stopped {
        return None;
    }
    let ms: Vec<analysis::Measured> = ms.into_iter().map(Option::unwrap_or_default).collect();
    let bursts = bursts_of(&frames.iter().zip(&ms).map(|((_, t), m)| (*t, m)).collect::<Vec<_>>());
    Some(ms.iter().zip(bursts).map(|(m, b)| (rank_parts_in(m, b), issues_in(m, b))).collect())
}

#[cfg(test)]
mod stacking_key_tests {
    use super::*;

    #[test]
    fn one_folder_is_one_grouping_key_whatever_the_spelling() {
        let k = grouping_key("e:/photography/shoot", "IMG_1.CR3");
        assert_eq!(k, "e:/photography/shoot|IMG_1.CR3");
        assert_eq!(grouping_key(r"E:\Photography\Shoot\", "IMG_1.CR3"), k);
        assert_eq!(grouping_key("E:/Photography/Shoot/", "IMG_1.CR3"), k);
        assert_ne!(grouping_key("e:/photography/shoot", "img_1.cr3"), k, "the file name keeps its case");
    }

    fn run_of(n: i64, sig: impl Fn(i64) -> Signature) -> Vec<usize> {
        let items: Vec<(Frame, Signature)> = (0..n)
            .map(|i| {
                let f = Frame {
                    filename: format!("IMG_{i:03}.CR3"),
                    captured: String::new(),
                    epoch: 1_000 + i,
                    mtime: 0,
                    size: 1,
                    phash: String::new(),
                    path: format!("c:/x/IMG_{i:03}.CR3"),
                    raw: true,
                    ev: None,
                    iso: None,
                    unreadable: false,
                };
                (f, sig(i))
            })
            .collect();
        cluster_items("c:/x", items, &StackingParams::default()).iter().map(|g| g.frames.len()).collect()
    }

    /// 50 basically identical frames stay one stack: the cap is on similar
    /// frames, not duplicates.
    #[test]
    fn identical_frames_are_not_capped() {
        assert_eq!(run_of(50, |_| Signature::default()), vec![50]);
    }

    /// #1026 (JW 2026-11-29: "get rid of that number"). A burst of 30 near-duplicates, each a small jitter of one look (no frame
    /// more than 4.8 from another), is ONE stack: there is no ceiling on how many alike pictures a stack holds.
    #[test]
    fn a_burst_of_thirty_near_duplicates_is_one_stack() {
        let sizes = run_of(30, |i| Signature { dhash: if i % 2 == 0 { 0 } else { (1u64 << 8) - 1 }, color: [0; 48] });
        assert_eq!(sizes, vec![30]);
    }

    /// #1026. Twenty alike frames and then a clearly different scene are two stacks, cut at the scene change (not at 8, not in
    /// the middle of the twenty).
    #[test]
    fn twenty_alike_frames_then_another_scene_are_two_stacks() {
        let sizes = run_of(26, |i| {
            if i < 20 {
                Signature { dhash: if i % 2 == 0 { 0 } else { (1u64 << 8) - 1 }, color: [0; 48] }
            } else {
                look_y()
            }
        });
        assert_eq!(sizes, vec![20, 6]);
    }

    /// #1026. With no cap, only the look stops a stack. A steady drift from one scene to a clearly different one (40 frames, each
    /// about 1.6 further along the 0..64 scale, the two ends about 62 apart) must not chain into one stack through the neighbour
    /// rule (each step is far under its reach of 6) or through pass 2 (each run's centroid is within reach of the next): it breaks
    /// where the look has left the stack. Where it breaks is printed.
    #[test]
    fn a_slow_drift_between_two_scenes_still_breaks_into_stacks() {
        let sizes = run_of(40, |i| Signature { dhash: (1u64 << ((i * 8 / 5).min(63))) - 1, color: [i as u8; 48] });
        eprintln!("40-frame drift breaks as {sizes:?}");
        assert_eq!(sizes.iter().sum::<usize>(), 40);
        assert!(sizes.len() >= 2, "one chained stack: {sizes:?}");
        assert!(sizes[0] >= 10, "the first stack is not cut early: {sizes:?}");
    }

    /// #1026, pass 2. Four runs, each 10 along from the last (alike enough to pair: within 12) but the ends 30 apart, a gap of
    /// time between them: the pairs may join, the whole chain must not (a group is judged by all its pictures, not by one run).
    #[test]
    fn runs_that_are_each_near_the_next_do_not_chain_in_pass_two() {
        let look = |k: i64| Signature { dhash: (1u64 << (17 * k)) - 1, color: [0; 48] }; // 10.2 apart each
        let items: Vec<(Frame, Signature)> = (0..4)
            .flat_map(|k| (0..3).map(move |i| (k, i)))
            .map(|(k, i)| {
                let name = format!("IMG_{k}{i}.CR3");
                (frame(&name, 1_000 + k * 130 + i, true, None), look(k))
            })
            .collect();
        let gs = cluster_items("c:/x", items, &StackingParams::default());
        let sizes: Vec<usize> = gs.iter().map(|g| g.frames.len()).collect();
        assert!(gs.len() >= 2, "one chained stack: {sizes:?}");
        assert!(
            !gs.iter().any(|g| g.frames.iter().any(|f| f.filename == "IMG_00.CR3") && g.frames.iter().any(|f| f.filename == "IMG_30.CR3")),
            "the ends joined through the middle: {:?}",
            gs.iter().map(names).collect::<Vec<_>>()
        );
    }

    /// #580. Stacks are VERY similar: two looks 16 apart on the 0..64 scale (a
    /// different composition, not a nudge of the camera) do not share a stack.
    /// Alternating, they sort into one stack of each look (pass 2 puts the
    /// non-consecutive ones together), not one stack of both.
    #[test]
    fn looks_sixteen_apart_do_not_share_a_stack() {
        let look = |i: i64| Signature { dhash: if i % 2 == 0 { 0 } else { (1u64 << 27) - 1 }, color: [0; 48] };
        let mut sizes = run_of(6, look);
        sizes.sort();
        assert_eq!(sizes, vec![3, 3], "alike frames only");
    }

    /// #580. A burst, each frame a nudge from the last (about 2.4 apart), stays one
    /// stack although its ends are 20 apart: the neighbour rule keeps it together.
    #[test]
    fn a_burst_of_near_duplicates_stays_one_stack_though_its_ends_differ() {
        let burst = |n: i64| run_of(n, |i| Signature { dhash: (1u64 << (4 * i)) - 1, color: [0; 48] });
        assert_eq!(burst(8), vec![8]);
        assert_eq!(burst(10), vec![10], "a longer one is still one stack (#1026)");
    }

    /// #580. A drift, each frame about 8 from the last (13 bits of the hash), cannot
    /// chain into one stack: 8 is further than the neighbour rule's reach, so a
    /// stack ends where the look has left it.
    #[test]
    fn a_drift_does_not_chain_into_one_stack() {
        let sizes = run_of(5, |i| Signature { dhash: (1u64 << (13 * i)) - 1, color: [0; 48] });
        assert!(sizes.iter().all(|&n| n <= 3), "{sizes:?}");
    }

    // ---- brackets as units (HDR WP2) --------------------------------------

    /// Two looks far apart (distance ~45 on the 0..64 scale), and a third ~12
    /// from X: alike enough to join a stack, not identical.
    fn look_x() -> Signature {
        Signature::default()
    }
    fn look_y() -> Signature {
        Signature { dhash: (1u64 << 32) - 1, color: [40; 48] }
    }
    fn look_near_x() -> Signature {
        Signature { dhash: (1u64 << 20) - 1, color: [0; 48] }
    }

    fn frame(name: &str, epoch: i64, raw: bool, ev: Option<f64>) -> Frame {
        Frame {
            filename: name.into(),
            captured: String::new(),
            epoch,
            mtime: epoch,
            size: 1,
            phash: String::new(),
            path: format!("c:/x/{name}"),
            raw,
            ev,
            iso: None,
            unreadable: false,
        }
    }

    /// One camera set as the R5 writes it: the metered frame, the dark and the
    /// bright one (a second apart), then the camera's own JPG. `base_first`
    /// puts the metered frame first in time, else second. The wings look like
    /// `wing`, the base and the JPG like `base`.
    fn bracketed(name: &str, t: i64, base_first: bool, base: Signature, wing: Signature) -> Vec<(Frame, Signature)> {
        let (b, d, l) = (format!("{name}_base.CR3"), format!("{name}_dark.CR3"), format!("{name}_light.CR3"));
        let (base_t, dark_t) = if base_first { (t, t + 1) } else { (t + 1, t) };
        vec![
            (frame(&b, base_t, true, Some(10.0)), base),
            (frame(&d, dark_t, true, Some(12.0)), wing),
            (frame(&l, t + 2, true, Some(8.0)), wing),
            (frame(&format!("{name}.JPG"), t + 3, false, None), base),
        ]
    }

    fn loose(name: &str, t: i64, sig: Signature) -> (Frame, Signature) {
        (frame(&format!("{name}.CR3"), t, true, None), sig)
    }

    fn names(g: &Grouping) -> Vec<&str> {
        g.frames.iter().map(|f| f.filename.as_str()).collect()
    }

    fn group_of<'a>(gs: &'a [Grouping], file: &str) -> &'a Grouping {
        gs.iter().find(|g| g.frames.iter().any(|f| f.filename == file)).unwrap()
    }

    /// A bracket's wings look nothing like its base, yet the set is one picture.
    #[test]
    fn a_bracket_whose_wings_look_different_stays_one_stack() {
        let mut items = vec![loose("L0", 900, look_x())];
        items.extend(bracketed("B", 1000, true, look_x(), look_y()));
        items.push(loose("L1", 1030, look_y()));
        let gs = cluster_items("c:/x", items, &StackingParams::default());
        let g = group_of(&gs, "B_base.CR3");
        for f in ["B_dark.CR3", "B_light.CR3", "B.JPG"] {
            assert!(g.frames.iter().any(|x| x.filename == f), "{f} left the bracket: {:?}", gs.iter().map(names).collect::<Vec<_>>());
        }
        assert!(g.frames.iter().any(|x| x.filename == "L0.CR3"), "the base's look-alike joined it");
        assert!(!g.frames.iter().any(|x| x.filename == "L1.CR3"), "the wings' look-alike did not");
    }

    /// Run A looks like the base, run B like the wings: the bracket goes whole
    /// with its base's look.
    #[test]
    fn a_bracket_straddling_two_lookalike_runs_lands_whole() {
        let mut items: Vec<_> = (0..6).map(|i| loose(&format!("A{i}"), 100 + i * 5, look_x())).collect();
        items.extend(bracketed("B", 140, true, look_x(), look_y()));
        items.extend((0..6).map(|i| loose(&format!("C{i}"), 160 + i * 5, look_y())));
        let gs = cluster_items("c:/x", items, &StackingParams::default());
        let owners = gs
            .iter()
            .filter(|g| g.frames.iter().any(|f| f.filename.starts_with("B")))
            .count();
        assert_eq!(owners, 1, "{:?}", gs.iter().map(names).collect::<Vec<_>>());
        assert!(group_of(&gs, "B_dark.CR3").frames.iter().any(|f| f.filename == "A0.CR3"));
    }

    /// The picture a file belongs to: its name up to the first `_` or `.`.
    fn pictures(g: &Grouping) -> usize {
        let ids: std::collections::BTreeSet<&str> =
            g.frames.iter().map(|f| f.filename.split(['_', '.']).next().unwrap()).collect();
        ids.len()
    }

    /// #1026. Twelve brackets of alike-but-not-identical sets (4 files each) make ONE stack of 48 files, and loose frames
    /// alike to them join it: no ceiling on pictures, of either kind.
    #[test]
    fn many_alike_brackets_are_one_stack() {
        let set = |n: i64| {
            let sig = if n % 2 == 0 { look_x() } else { look_near_x() };
            bracketed(&format!("B{n:02}"), 1_000 + n * 10, true, sig, sig)
        };
        let items: Vec<_> = (0..12).flat_map(set).collect();
        let sizes: Vec<usize> =
            cluster_items("c:/x", items, &StackingParams::default()).iter().map(|g| g.frames.len()).collect();
        assert_eq!(sizes, vec![48]);

        let mut items: Vec<_> = (0..10).flat_map(set).collect();
        items.extend((0..5).map(|i| loose(&format!("L{i}"), 1_200 + i * 10, if i % 2 == 0 { look_x() } else { look_near_x() })));
        let gs = cluster_items("c:/x", items, &StackingParams::default());
        assert_eq!(gs.len(), 1, "{:?}", gs.iter().map(names).collect::<Vec<_>>());
        assert_eq!(pictures(&gs[0]), 15);
    }

    /// The scan clusters every second or so while frames are still arriving: a
    /// bracket seen a frame at a time is whole once its last frame is in, and
    /// the last snapshot is the final answer.
    #[test]
    fn a_partial_snapshot_regroups_a_bracket_once_complete() {
        let mut items = vec![loose("L0", 900, look_x())];
        items.extend(bracketed("B", 1000, true, look_x(), look_y()));
        let buf = ScanBuffer::default();
        let mut last = Vec::new();
        for item in items.clone() {
            buf.push(item);
            last = buf.cluster("c:/x", &StackingParams::default());
        }
        let g = group_of(&last, "B_base.CR3");
        assert_eq!(g.frames.iter().filter(|f| f.filename.starts_with('B')).count(), 4, "{:?}", last.iter().map(names).collect::<Vec<_>>());
        let whole = cluster_items("c:/x", items, &StackingParams::default());
        assert_eq!(last.iter().map(names).collect::<Vec<_>>(), whole.iter().map(names).collect::<Vec<_>>());
    }

    /// A user's split between two members of one bracket moves to the
    /// bracket's edge on the Base's side; a split at a loose frame is as before.
    #[test]
    fn a_split_inside_a_bracket_moves_to_its_edge() {
        let one_stack = |base_first: bool| {
            let mut items = vec![loose("L0", 900, look_x())];
            items.extend(bracketed("B", 1000, base_first, look_x(), look_x()));
            items.push(loose("L1", 1030, look_x()));
            let gs = cluster_items("c:/x", items, &StackingParams::default());
            assert_eq!(gs.len(), 1, "{:?}", gs.iter().map(names).collect::<Vec<_>>());
            gs
        };
        let split = |gs: Vec<Grouping>, at: &str| {
            let key = gs[0].key.clone();
            split_grouping(gs, &key, at, "c:/x").iter().map(|g| names(g).join(" ")).collect::<Vec<_>>()
        };
        // Base first: the cut goes after the bracket's JPG (the Base is before it).
        assert_eq!(
            split(one_stack(true), "B_dark.CR3"),
            vec!["L0.CR3 B_base.CR3 B_dark.CR3 B_light.CR3 B.JPG", "L1.CR3"]
        );
        // Base second (dark, base, light): the cut at the Base goes before the bracket.
        assert_eq!(
            split(one_stack(false), "B_base.CR3"),
            vec!["L0.CR3", "B_dark.CR3 B_base.CR3 B_light.CR3 B.JPG L1.CR3"]
        );
        // The control: a split at a loose frame is the split asked for.
        assert_eq!(
            split(one_stack(true), "L1.CR3"),
            vec!["L0.CR3 B_base.CR3 B_dark.CR3 B_light.CR3 B.JPG", "L1.CR3"]
        );
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sl-wp2-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The frame's epoch is the capture time in the cache record, its mtime is
    /// kept apart for thumbnail versioning, and the EV travels with the frame.
    #[test]
    fn epoch_is_capture_time_and_mtime_is_kept() {
        let dir = scratch("epoch");
        let file = dir.join("a.cr3");
        fs::write(&file, b"not really a raw").unwrap();
        let md = fs::metadata(&file).unwrap();
        let mtime = md.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let cache = dir.join("cache");
        fs::create_dir_all(&cache).unwrap();
        let path = storylight_ingest::pathkey::from_path(&file);
        let rec = CachedRecord { sig: Signature { dhash: 7, color: [3; 48] }, facts: CaptureFacts { captured_at: Some(1_234_567), ev: Some(9.5), iso: Some(800) } };
        fs::write(record_file(&cache, &path, mtime, md.len()), encode_record(&rec, true)).unwrap();

        let (f, sig) = fingerprint_in(&cache, &file).unwrap();
        assert_eq!(f.epoch, 1_234_567);
        assert_eq!(f.mtime, mtime as i64);
        assert_eq!(f.ev, Some(9.5));
        assert_eq!(f.iso, Some(800), "the ISO survives the record");
        assert!(f.raw);
        assert_eq!(sig.dhash, 7);
    }

    /// A 56-byte record keeps its signature and grows into a 77-byte one holding the header facts (a 73-byte one,
    /// from before the ISO, does the same).
    #[test]
    fn a_v1_signature_record_upgrades_to_v3_in_place() {
        let dir = scratch("v1");
        let file = dir.join("a.jpg");
        fs::write(&file, b"no exif in here").unwrap();
        let md = fs::metadata(&file).unwrap();
        let mtime = md.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let cache = dir.join("cache");
        fs::create_dir_all(&cache).unwrap();
        let path = storylight_ingest::pathkey::from_path(&file);
        let rf = record_file(&cache, &path, mtime, md.len());
        let mut v1 = Vec::new();
        v1.extend_from_slice(&42u64.to_le_bytes());
        v1.extend_from_slice(&[9u8; 48]);
        fs::write(&rf, &v1).unwrap();

        let rec = cached_record_in(&cache, &file, &path, mtime, md.len());
        assert_eq!(rec.sig, Signature { dhash: 42, color: [9; 48] });
        assert_eq!(rec.facts, CaptureFacts::default(), "no EXIF in a text file: the mtime stands in later");
        let after = fs::read(&rf).unwrap();
        assert_eq!(after.len(), RECORD_V3);
        assert_eq!(&after[..56], &v1[..], "the signature bytes are untouched");
        // A second read is served from the v3 record.
        assert_eq!(cached_record_in(&cache, &file, &path, mtime, md.len()).sig, rec.sig);
    }

    /// A frame whose thumbnail cannot be made is given the all-zero signature for
    /// this scan, but the zero is written to the cache only when the failure is the
    /// file's own: it opens and is as the scan stamped it. A file that is held by
    /// another program or changed under the decode would otherwise keep a zero for
    /// good (it is keyed by path+mtime+size and never retried), and group with
    /// every other failed frame (#302).
    fn undecodable_jpg(dir: &Path) -> (PathBuf, String, u64, u64) {
        let file = dir.join("bad.jpg");
        fs::write(&file, b"this is not a jpeg at all").unwrap();
        let md = fs::metadata(&file).unwrap();
        let mtime = md.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let path = storylight_ingest::pathkey::from_path(&file);
        (file, path, mtime, md.len())
    }

    #[test]
    fn a_failure_that_is_the_files_own_is_remembered() {
        let dir = scratch("sigfail-own");
        let (file, path, mtime, len) = undecodable_jpg(&dir);
        let cache = dir.join("cache");
        let rec = cached_record_in(&cache, &file, &path, mtime, len);
        assert_eq!(rec.sig, Signature::default());
        assert!(record_file(&cache, &path, mtime, len).exists(), "a file that opens and is unchanged is not retried on every scan");
    }

    #[test]
    fn a_failure_while_the_file_changed_is_not_remembered() {
        let dir = scratch("sigfail-changed");
        let (file, path, mtime, len) = undecodable_jpg(&dir);
        let cache = dir.join("cache");
        // The scan stamped the file, then it was written to before the decode ended.
        let rec = cached_record_in(&cache, &file, &path, mtime, len + 5);
        assert_eq!(rec.sig, Signature::default(), "this scan still gets a signature");
        assert!(!record_file(&cache, &path, mtime, len + 5).exists(), "but the zero is not kept for the stamp it was taken at");
    }

    #[cfg(windows)]
    #[test]
    fn a_failure_while_another_program_holds_the_file_is_not_remembered() {
        use std::os::windows::fs::OpenOptionsExt;
        let dir = scratch("sigfail-locked");
        let (file, path, mtime, len) = undecodable_jpg(&dir);
        let cache = dir.join("cache");
        // Antivirus or a sync client with the file open for itself: no sharing.
        let _held = fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
        let rec = cached_record_in(&cache, &file, &path, mtime, len);
        assert_eq!(rec.sig, Signature::default());
        assert!(!record_file(&cache, &path, mtime, len).exists(), "a locked file is retried at the next scan");
    }
}

#[cfg(test)]
mod frame_hook_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    /// A folder of three frames, with the caches and models pointed at throwaway
    /// places (the analysis tests' setup).
    fn three_frames(name: &str) -> String {
        let first = analysis::tests::frame(name);
        let dir = first.parent().unwrap().to_path_buf();
        // Distinct bytes (a byte after the end of the picture): the caches key on content now (#50), and three identical files are one entry.
        for n in ["b", "c"] {
            let mut bytes = std::fs::read(&first).unwrap();
            bytes.extend_from_slice(n.as_bytes());
            std::fs::write(dir.join(format!("{n}.jpg")), bytes).unwrap();
        }
        dir.to_string_lossy().into_owned()
    }

    /// #381 and #223: the three analysis passes call `before` ahead of every
    /// frame (the health throttle) and `after` with the running count (progress),
    /// and the EXIF pass reports progress too.
    #[test]
    fn the_passes_run_the_frame_hooks_around_every_frame() {
        let dir = three_frames("frame-hooks");
        let none = std::collections::HashSet::new();
        assert_eq!(media_count_under(&dir, &none), 3);
        let one: std::collections::HashSet<String> = [storylight_ingest::pathkey::key_from_path(&Path::new(&dir).join("b.jpg"))].into();
        assert_eq!(media_count_under(&dir, &one), 2, "the incremental skip is honoured");

        let (before, last, counted) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
        let t = |n: usize| {
            counted.store(n, SeqCst);
        };
        let b = || {
            before.fetch_add(1, SeqCst);
        };
        let a = |n: usize| {
            last.fetch_max(n, SeqCst);
        };
        let hooks = FrameHooks { total: &t, before: &b, after: &a };
        let reset = || {
            before.store(0, SeqCst);
            last.store(0, SeqCst);
            counted.store(0, SeqCst);
        };
        let seen = |pass: &str| {
            assert_eq!((counted.load(SeqCst), before.load(SeqCst), last.load(SeqCst)), (3, 3, 3), "{pass}: counted 3, throttle before each frame, progress to 3 of 3")
        };

        assert_eq!(image_stats_under_with(&dir, &none, &hooks).len(), 3);
        seen("stats");
        reset();
        assert_eq!(collection_quality_in_stacks(&dir, &[], &hooks).len(), 3);
        seen("quality");
        reset();
        assert_eq!(analyse_folder_with(&dir, &hooks), 3);
        seen("analysis");
        reset();
        read_exif_under_with(&dir, &none, &t, &a);
        assert_eq!((counted.load(SeqCst), before.load(SeqCst), last.load(SeqCst)), (3, 0, 3), "exif: count and progress, no throttle on the shared index pool");
    }
}

#[cfg(test)]
mod quality_pass_tests {
    use super::*;

    /// A folder of three frames (the analysis tests' setup: caches and models
    /// pointed at throwaway places).
    fn three_frames(name: &str) -> String {
        let first = analysis::tests::frame(name);
        let dir = first.parent().unwrap().to_path_buf();
        // Distinct bytes (a byte after the end of the picture): the caches key on content now (#50), and three identical files are one entry.
        for n in ["b", "c"] {
            let mut bytes = std::fs::read(&first).unwrap();
            bytes.extend_from_slice(n.as_bytes());
            std::fs::write(dir.join(format!("{n}.jpg")), bytes).unwrap();
        }
        dir.to_string_lossy().into_owned()
    }

    fn name_of(p: &Path) -> String {
        p.file_name().unwrap().to_string_lossy().into_owned()
    }

    /// #994: a pass over the frames of one stack (a new raw verdict for one of them) measures that stack and the named lone frames, not the
    /// collection.
    #[test]
    fn a_pass_for_named_frames_measures_only_their_stacks() {
        let dir = three_frames("quality-pass-only");
        let mut names: Vec<String> = media_under(&dir, &Default::default()).iter().map(|p| name_of(p)).collect();
        names.sort();
        let stacks = vec![vec![(names[0].clone(), Some(100)), (names[2].clone(), Some(101))]];
        let only: std::collections::HashSet<String> = [names[2].clone()].into();
        let (_, todo) = QualityPass::new_only(&dir, &stacks, Some(&only));
        let got: Vec<String> = todo.iter().map(|p| name_of(p)).collect();
        assert_eq!(got, vec![names[0].clone(), names[2].clone()], "the whole burst, and not the lone frame");
        let lone: std::collections::HashSet<String> = [names[1].clone()].into();
        let (_, todo) = QualityPass::new_only(&dir, &stacks, Some(&lone));
        assert_eq!(todo.iter().map(|p| name_of(p)).collect::<Vec<_>>(), vec![names[1].clone()]);
        assert_eq!(QualityPass::new_only(&dir, &stacks, None).1.len(), 3, "no list is every frame");
    }

    /// #45 B2: a stack's frames come out together when its last frame is recorded,
    /// a frame in no stack comes out alone, and what comes out is what the whole
    /// collection run gives.
    #[test]
    fn a_pass_hands_out_a_stack_with_its_last_frame_and_agrees_with_the_whole_run() {
        let dir = three_frames("quality-pass");
        let mut names: Vec<String> = media_under(&dir, &Default::default()).iter().map(|p| name_of(p)).collect();
        names.sort();
        assert_eq!(names.len(), 3);
        let stacks = vec![vec![(names[0].clone(), Some(100)), (names[2].clone(), Some(101))]];

        let (mut pass, todo) = QualityPass::new(&dir, &stacks);
        assert_eq!(todo.len(), 3);
        let m = |n: &str| measure_frame(&Path::new(&dir).join(n));

        let mut out = std::collections::BTreeMap::new();
        assert!(pass.record(&names[0], m(&names[0])).is_empty(), "the stack waits for its second frame");
        assert_eq!(pass.progress(), (1, 3));
        assert!(pass.record(&names[0], m(&names[0])).is_empty(), "the same frame again");
        assert_eq!(pass.progress(), (1, 3), "...is not counted twice, so the pass can't end early");
        assert!(!pass.is_done());
        let alone = pass.record(&names[1], m(&names[1]));
        assert_eq!(alone.keys().collect::<Vec<_>>(), [&names[1]], "a frame in no stack comes out alone");
        out.extend(alone);
        assert!(!pass.is_done());
        let stack = pass.record(&names[2], m(&names[2]));
        assert_eq!(stack.keys().collect::<Vec<_>>(), [&names[0], &names[2]], "the stack comes out whole with its last frame");
        out.extend(stack);
        assert!(pass.is_done());
        assert!(pass.record(&names[0], m(&names[0])).is_empty(), "a frame recorded twice changes nothing");

        let whole = collection_quality_in_stacks(&dir, &stacks, &FrameHooks::NONE);
        assert_eq!(out.len(), whole.len());
        for (n, q) in &whole {
            let got = &out[n];
            assert_eq!((got.score, got.rank_score, got.issues.len()), (q.score, q.rank_score, q.issues.len()), "{n}");
        }
    }
}

#[cfg(test)]
mod measure_many_tests {
    use super::*;

    /// A folder of a few real frames (the analysis tests' setup: caches and models
    /// pointed at throwaway places), as paths.
    fn frames(name: &str, n: usize) -> Vec<PathBuf> {
        let first = analysis::tests::frame(name);
        let dir = first.parent().unwrap().to_path_buf();
        let mut out = vec![first];
        for i in 1..n {
            let p = dir.join(format!("copy{i}.jpg"));
            // Distinct bytes: the caches key on content (#50), and identical copies are one entry (one decode, not four).
            let mut bytes = std::fs::read(&out[0]).unwrap();
            bytes.extend_from_slice(format!("copy{i}").as_bytes());
            std::fs::write(&p, bytes).unwrap();
            out.push(p);
        }
        out
    }

    /// #45 B4 step 3: the same measurements as one by one, in the order asked, an
    /// unreadable path in the middle keeping its place as an empty measurement,
    /// and a frame measured is never decoded again.
    #[test]
    fn measure_many_agrees_with_one_by_one_keeps_its_order_and_decodes_each_frame_once() {
        let mut paths = frames("measure-many", 4);
        let missing = paths[0].parent().unwrap().join("not-there.jpg");
        paths.insert(1, missing); // off the middle, so a reversed result is noticed
        let together = measure_many(&paths, false);
        assert_eq!(together.len(), 5);
        assert_eq!(together[1], analysis::Measured::default(), "the unreadable one keeps its place, empty");
        for (i, p) in paths.iter().enumerate() {
            assert_eq!(together[i], quality_inputs(p, false), "{}", p.display());
        }
        for p in paths.iter().filter(|p| p.exists()) {
            assert_eq!(analysis::tests::decodes_of(p), 1, "{} decoded once, and not again by the second pass", p.display());
        }
        // One path (or none) takes the plain path.
        assert_eq!(measure_many(&paths[..1], false)[0], together[0]);
        assert!(measure_many(&[], false).is_empty());
    }
}

#[cfg(all(test, windows))]
mod background_mode_tests {
    use super::*;

    /// #1007: the decision `subjects` makes from it (an action, not in background mode, goes ahead of the chores; a chore thread does not)
    /// is the one the CPU-priority reading gave before, in a process of the Normal class, where that reading is an absolute one; and it
    /// is made the same in any class (the reading it replaces was `GetThreadPriority < LOWEST`, which in an Idle-class process said
    /// "an action" for a chore thread).
    #[test]
    fn what_subjects_decides_from_background_mode_is_the_old_decision_in_a_normal_class_process() {
        use windows::Win32::System::Threading::{GetCurrentProcess, GetCurrentThread, GetPriorityClass, GetThreadPriority, NORMAL_PRIORITY_CLASS, THREAD_PRIORITY_LOWEST};
        let old = || unsafe { GetThreadPriority(GetCurrentThread()) < THREAD_PRIORITY_LOWEST.0 };
        let normal_class = unsafe { GetPriorityClass(GetCurrentProcess()) } == NORMAL_PRIORITY_CLASS.0;
        if !normal_class {
            eprintln!("the comparison with the old CPU-priority reading is made only in a Normal-class process (it is class-relative); the decision itself is checked below");
        }
        std::thread::spawn(move || {
            let urgent = |_: ()| !in_background_mode();
            assert!(urgent(()), "an action thread is urgent");
            if normal_class {
                assert_eq!(urgent(()), !old(), "as the old reading decided");
            }
            let guard = BackgroundMode::begin();
            assert!(!urgent(()), "a chore thread in background mode is not urgent");
            if normal_class {
                assert_eq!(urgent(()), !old(), "as the old reading decided");
            }
            drop(guard);
            assert!(urgent(()), "and an action again once out of it");
        })
        .join()
        .unwrap();
    }

    /// MSG-48: the guard puts the thread in background mode and takes it out again, back to
    /// the priority it had. Run on a thread of its own: it changes the thread's priority.
    #[test]
    fn background_mode_lasts_as_long_as_its_guard() {
        std::thread::spawn(|| {
            lowest_current_thread_priority();
            assert!(!in_background_mode(), "the lowest CPU priority alone is not background mode");
            {
                let guard = BackgroundMode::begin();
                assert!(guard.is_on());
                assert!(in_background_mode());
            }
            assert!(!in_background_mode(), "dropped: out of it again");
            background_current_thread();
            assert!(in_background_mode(), "a chore thread stays in it");
        })
        .join()
        .unwrap();
    }
}

#[cfg(test)]
mod shared_downscale_tests {
    use super::*;

    fn pic(w: u32, h: u32) -> image::RgbImage {
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, ((x * y) % 256) as u8]))
    }

    /// The luma of the (shrunk) preview is a raw's Rec. 709 luma and a non-raw's `to_luma8`, as it always was.
    #[test]
    fn the_luma_is_a_raws_rec709_and_a_non_raws_to_luma8() {
        let rgb = pic(64, 48);
        assert_eq!(small_luma("a.jpg", &rgb), image::DynamicImage::ImageRgb8(rgb.clone()).to_luma8());
        assert_eq!(small_luma("a.cr3", &rgb), image::imageops::grayscale(&rgb));
    }

    /// #369: a picture under twice the aim is left as it is; a bigger one is box-averaged by a whole number to about
    /// the aim, so it reaches the two resizes at 2048 px or a little under 4096, never full size.
    #[test]
    fn a_big_preview_is_averaged_down_once_and_a_small_one_is_left() {
        let small = pic(3000, 2000);
        assert!(matches!(analysis_small(&small), std::borrow::Cow::Borrowed(_)), "under 4096 long: untouched");
        let big = pic(8192, 5464);
        let s = analysis_small(&big);
        assert_eq!(s.dimensions(), (2048, 1366), "8192 wide is averaged by 4");
        let portrait = pic(5464, 8192);
        assert_eq!(analysis_small(&portrait).dimensions(), (1366, 2048));
    }

    /// Sharpness read through the shared downscale is the sharpness of the same picture read from full size, to
    /// within a few percent, on a picture with detail at several scales (the thresholds step by about 1.7x).
    #[test]
    fn the_shared_downscale_keeps_sharpness_close_to_the_full_size_reading() {
        let big = image::RgbImage::from_fn(4200, 2800, |x, y| {
            let v = 128.0 + 60.0 * ((x as f32 * 0.013).sin() * (y as f32 * 0.011).cos()) + 40.0 * ((x as f32 * 0.21).sin() * (y as f32 * 0.19).sin());
            image::Rgb([v as u8, (v * 0.9) as u8, (v * 0.8) as u8])
        });
        let (old, _) = measure_full_size("a.jpg", &big);
        let (new, _) = measure_shrunk("a.jpg", &big);
        let (old, new) = (old.unwrap().best_region, new.unwrap().best_region);
        assert!((new / old - 1.0).abs() < 0.35, "full size {old:.1}, shared downscale {new:.1}");
    }
}


#[cfg(test)]
mod exif_stop_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;

    /// A stopped pass reads no further file, hands back what it read, and a second pass over the files that are left
    /// reads each of them once: no file is read twice, none is lost (#692).
    #[test]
    fn a_stopped_exif_pass_keeps_what_it_read_and_the_next_one_reads_only_the_rest() {
        let files: Vec<PathBuf> = (0..60).map(|i| PathBuf::from(format!("E:/stop/{i:02}.cr3"))).collect();
        let reads = Mutex::new(Vec::<PathBuf>::new());
        let slow = |p: &Path| {
            std::thread::sleep(std::time::Duration::from_millis(15));
            reads.lock().unwrap().push(p.to_path_buf());
            Some(storylight_ingest::capture::ExifFacts::default())
        };
        let stop = AtomicBool::new(false);
        // the open collection is switched to once five files have been read
        let stop_after_five = || {
            if reads.lock().unwrap().len() >= 5 {
                stop.store(true, Ordering::Relaxed);
            }
            stop.load(Ordering::Relaxed)
        };
        let (first, complete) = read_exif_paths(&files, &slow, &stop_after_five, &|_| {});
        let read_first = reads.lock().unwrap().len();
        assert!(!complete, "it stopped");
        assert_eq!(first.len(), read_first, "everything read came back");
        assert!(read_first >= 5 && read_first < 5 + 2 * index_pool().current_num_threads(), "it stopped within one file per worker: {read_first}");

        let have: std::collections::HashSet<String> = first.iter().map(|(k, _)| k.clone()).collect();
        let rest: Vec<PathBuf> = files.iter().filter(|p| !have.contains(&storylight_ingest::pathkey::key_from_path(p))).cloned().collect();
        let (second, complete) = read_exif_paths(&rest, &slow, &|| false, &|_| {});
        assert!(complete);
        assert_eq!(first.len() + second.len(), files.len(), "every file has its facts");
        let mut all: Vec<PathBuf> = reads.lock().unwrap().clone();
        all.sort();
        all.dedup();
        assert_eq!(all.len(), files.len(), "and no file was read twice");
        assert_eq!(reads.lock().unwrap().len(), files.len());
    }
}

#[cfg(test)]
mod crop_hint_tests {
    use super::*;
    use crate::subjects::{Face, Person, Rect, Subjects};

    fn rect(x1: f32, y1: f32, x2: f32, y2: f32) -> Rect {
        Rect { x1, y1, x2, y2 }
    }

    fn face(r: Rect, eyes: Option<[(f32, f32); 5]>) -> Face {
        Face { rect: r, score: 0.9, landmarks: eyes, tiled: false, px: (100, 100), luma: None, vs_rest_ev: None, spread_ev: None, left_right_ev: None, top_bottom_ev: None, clip_any: None, sharp: None, eyes: None }
    }

    fn subjects(faces: Vec<Face>, persons: Vec<Person>) -> Subjects {
        Subjects { models: "m".into(), provider: "cpu".into(), preview_px: (100, 100), persons, faces, tiled: false, persons_searched: true, objects: vec![], eye_cap: 20 }
    }

    /// #758: what a cropped thumbnail keeps inside is read from the stored detections: both eyes of every face with
    /// landmarks, the faces and the person boxes; a frame with nobody has no hints.
    #[test]
    fn the_stored_detections_become_crop_hints() {
        let lm = [(0.46, 0.13), (0.54, 0.13), (0.5, 0.16), (0.47, 0.19), (0.53, 0.19)];
        let s = subjects(
            vec![face(rect(0.4, 0.08, 0.6, 0.2), Some(lm)), face(rect(0.7, 0.3, 0.75, 0.35), None)],
            vec![Person { rect: rect(0.3, 0.05, 0.7, 0.95), score: 0.8, blown: None }],
        );
        let h = crop_hints_of(&s).unwrap();
        assert_eq!(h.eyes, vec![[0.46, 0.13], [0.54, 0.13]], "eyes only from a face that has landmarks");
        assert_eq!(h.faces, vec![[0.4, 0.08, 0.6, 0.2], [0.7, 0.3, 0.75, 0.35]]);
        assert_eq!(h.persons, vec![[0.3, 0.05, 0.7, 0.95]]);
        assert_eq!(crop_hints_of(&subjects(vec![], vec![])), None, "nobody found: nothing to keep inside");
    }
}

/// #667: a measuring call a client cancels stops between frames, keeps what it measured and leaves nothing lent out.
#[cfg(test)]
mod measure_stop_tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};

    fn paths(n: usize) -> Vec<PathBuf> {
        (0..n).map(|i| PathBuf::from(format!("c:/x/IMG_{i:03}.CR3"))).collect()
    }

    /// A measurement that says which frame it is (its tone's first number is the frame's number).
    fn marked(p: &Path) -> analysis::Measured {
        let n: f32 = p.file_stem().unwrap().to_string_lossy().trim_start_matches("IMG_").parse().unwrap();
        analysis::Measured { tone: Some((n, 0.0, 0.0)), ..Default::default() }
    }

    /// Two workers, a stub that takes 40 ms a frame, and a stop that says yes once two frames have begun: the two in flight finish and
    /// are kept, in their places; the other six are never begun.
    #[test]
    fn a_stop_between_frames_keeps_what_was_measured_and_begins_no_more() {
        let begun = AtomicUsize::new(0);
        let ps = paths(8);
        let (out, stopped) = measure_many_with(
            &ps,
            2,
            |p| {
                begun.fetch_add(1, SeqCst);
                std::thread::sleep(std::time::Duration::from_millis(40));
                marked(p)
            },
            &|| begun.load(SeqCst) >= 2,
        );
        assert!(stopped, "it says it stopped before the end");
        assert_eq!(begun.load(SeqCst), 2, "no frame was begun after the stop");
        assert_eq!(out.len(), 8, "one place for every frame");
        let kept: Vec<usize> = out.iter().enumerate().filter(|(_, m)| m.is_some()).map(|(i, _)| i).collect();
        assert_eq!(kept.len(), 2, "the two frames in flight were kept: {kept:?}");
        for i in kept {
            assert_eq!(out[i].as_ref().unwrap().tone.unwrap().0 as usize, i, "each kept measurement is in its own frame's place");
        }
    }

    /// One worker takes the same path: stopped after three, three kept, the rest not begun.
    #[test]
    fn one_worker_stops_between_frames_too() {
        let begun = AtomicUsize::new(0);
        let ps = paths(6);
        let (out, stopped) = measure_many_with(&ps, 1, |p| { begun.fetch_add(1, SeqCst); marked(p) }, &|| begun.load(SeqCst) >= 3);
        assert!(stopped);
        assert_eq!(out.iter().filter(|m| m.is_some()).count(), 3);
        assert!(out[..3].iter().all(|m| m.is_some()) && out[3..].iter().all(|m| m.is_none()));
    }

    /// Nobody stops it: every frame, in order, and it does not say it stopped.
    #[test]
    fn without_a_stop_every_frame_is_measured_in_order() {
        let ps = paths(7);
        for threads in [1, 3] {
            let (out, stopped) = measure_many_with(&ps, threads, marked, &|| false);
            assert!(!stopped);
            assert_eq!(out.iter().map(|m| m.as_ref().unwrap().tone.unwrap().0 as usize).collect::<Vec<_>>(), (0..7).collect::<Vec<_>>());
        }
    }

    /// #196: the burst-aware stack rank gives one answer per frame, in the order the frames were given, and each answer is the one that
    /// frame's own measurement and its own burst produce (a mix-up of the frames, the measurements or the capture times would show here).
    #[test]
    fn a_stack_rank_answers_each_frame_in_order_from_its_own_measurement_and_burst() {
        // frame 0 and 1 a second apart (one burst), frame 2 an hour later, frame 3 without a capture time
        let frames: Vec<(String, Option<i64>)> = vec![
            ("c:/x/IMG_000.CR3".into(), Some(1_000)),
            ("c:/x/IMG_001.CR3".into(), Some(1_001)),
            ("c:/x/IMG_002.CR3".into(), Some(4_600)),
            ("c:/x/IMG_003.CR3".into(), None),
        ];
        let measure_all = |ps: &[PathBuf]| (ps.iter().map(|p| Some(marked(p))).collect::<Vec<_>>(), false);
        let got = rank_stack_with(&frames, measure_all).expect("not stopped");
        assert_eq!(got.len(), 4, "one answer for every frame");
        let ms: Vec<analysis::Measured> = frames.iter().map(|(p, _)| marked(Path::new(p))).collect();
        let bursts = bursts_of(&frames.iter().zip(&ms).map(|((_, t), m)| (*t, m)).collect::<Vec<_>>());
        for (i, (parts, issues)) in got.iter().enumerate() {
            assert_eq!(*parts, rank_parts_in(&ms[i], bursts[i]), "frame {i}: its own rank numbers");
            assert_eq!(issues.len(), issues_in(&ms[i], bursts[i]).len(), "frame {i}: its own issues");
        }
        assert!(rank_stack_with(&[], |ps| (ps.iter().map(|p| Some(marked(p))).collect(), false)).expect("empty is not stopped").is_empty(), "no frames, no answers");
        assert!(rank_stack_with(&frames, |ps| (ps.iter().map(|_| None).collect(), true)).is_none(), "stopped, it answers nothing");
    }

    /// Already cancelled when the call begins: nothing is measured at all.
    #[test]
    fn a_call_cancelled_before_it_starts_measures_nothing() {
        let called = AtomicUsize::new(0);
        let ps = paths(4);
        let (out, stopped) = measure_many_with(&ps, 2, |p| { called.fetch_add(1, SeqCst); marked(p) }, &|| true);
        assert!(stopped && called.load(SeqCst) == 0 && out.iter().all(|m| m.is_none()));
        assert!(rank_stack_until(&[("c:/x/IMG_000.CR3".to_string(), None)], &|| true).is_none(), "a stack rank that was cancelled answers nothing");
    }
}
