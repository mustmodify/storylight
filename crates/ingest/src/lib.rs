//! Storylight ingest — source-device scanning, event grouping, and verified import.
//!
//! Design rule: **Storylight never writes to a source card.** All state (group
//! names, import history) lives app-side, keyed by volume + group anchor.

pub mod capture;
pub mod pathkey;

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use anyhow::{Context, Result};
use chrono::{DateTime, Local, NaiveDateTime};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

mod sanitize;
pub use sanitize::sanitize_folder_name;

pub const RAW_EXTS: &[&str] = &[
    "cr2", "cr3", "nef", "nrw", "arw", "srf", "sr2", "raf", "orf", "rw2", "dng", "pef", "srw",
    "3fr", "iiq",
];
pub const IMG_EXTS: &[&str] = &["jpg", "jpeg", "png", "tif", "tiff"];

/// Write a file so a reader never sees a partial one: write a uniquely-named
/// temp beside it, then rename over the target (atomic on Windows and POSIX).
///
/// The three call sites that needed this each rolled their own
/// (CODE-REVIEW-FINDINGS.md #32), and two used a *pid-based* temp name — so
/// two threads in the same process writing the same file raced on one temp,
/// and one could rename a file the other was mid-write (#5). The counter here
/// makes every temp name unique within the process as well as between
/// processes.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".tmp.{}.{seq}", std::process::id()));
    let tmp = path.with_file_name(name);

    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// Is this a file Storylight treats as a photo?
///
/// The one definition. This predicate had five copies across the workspace
/// (CODE-REVIEW-FINDINGS.md #33), which is how `.xmp` ended up excluded in
/// some of them and not others. Lives here because this is where the extension
/// lists live and it is the crate everything else depends on.
pub fn is_media_path(p: &std::path::Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .map(|e| {
            let e = e.to_ascii_lowercase();
            RAW_EXTS.contains(&e.as_str()) || IMG_EXTS.contains(&e.as_str())
        })
        .unwrap_or(false)
}

/// Is this a raw file, by its extension? (Whether the bytes really are a raw is
/// [`looks_like_raw`].)
pub fn is_raw_path(p: &std::path::Path) -> bool {
    ext_of(p).is_some_and(|e| RAW_EXTS.contains(&e.as_str()))
}
pub const VIDEO_EXTS: &[&str] = &["mp4", "mov", "avi"];

fn is_media(ext: &str) -> bool {
    RAW_EXTS.contains(&ext) || IMG_EXTS.contains(&ext) || VIDEO_EXTS.contains(&ext)
}

/// A removable/source device that looks like it holds photos.
#[derive(Serialize, Clone, Debug)]
pub struct Device {
    /// Drive root, e.g. `D:\`
    pub root: String,
    pub label: String,
    /// Stable-ish identity for keying saved names: Windows volume serial when
    /// available, else the drive letter.
    pub volume_id: String,
    pub file_count: usize,
    pub total_bytes: u64,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Shot {
    pub path: String,
    pub filename: String,
    /// Capture time. On a camera-written card the file mtime *is* the capture
    /// time, and reading it is far faster than parsing EXIF for every frame —
    /// which matters when a card holds thousands of files.
    pub captured: String,
    pub epoch: i64,
    pub size: u64,
    pub is_raw: bool,
}

/// Stable identity for a group across rescans. Deliberately excludes the file
/// count, so a group keeps its name when you shoot more into the same event.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct GroupAnchor {
    pub volume_id: String,
    pub first_file: String,
    pub start_epoch: i64,
}

impl GroupAnchor {
    pub fn key(&self) -> String {
        format!("{}|{}|{}", self.volume_id, self.first_file, self.start_epoch)
    }
}

#[derive(Serialize, Clone, Debug)]
pub struct Group {
    pub anchor: GroupAnchor,
    pub key: String,
    pub start: String,
    pub end: String,
    pub count: usize,
    pub total_bytes: u64,
    pub shots: Vec<Shot>,
    /// blake3 of the sorted filename list — changes when frames are added or removed.
    pub content_hash: String,
    /// User-assigned name, if one is stored for this anchor.
    pub name: Option<String>,
    /// Import record, if this group has been imported before.
    pub imported: Option<ImportRecord>,
    /// True when an import exists but the group has gained frames since.
    pub changed_since_import: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ImportRecord {
    pub destination: String,
    /// When the import finished. Empty while one is copying, so an import
    /// that died part-way is still empty and the UI says it didn't finish.
    pub imported_at: String,
    pub file_count: usize,
    pub verified: bool,
    pub content_hash: String,
    /// Extra copies made via "Make Another Copy".
    #[serde(default)]
    pub copies: Vec<String>,
}

// ---------------------------------------------------------------- device scan

pub fn list_devices() -> Vec<Device> {
    let mut out = Vec::new();
    for letter in 'A'..='Z' {
        let root = format!("{letter}:\\");
        let dcim = PathBuf::from(&root).join("DCIM");
        if !dcim.is_dir() {
            continue;
        }
        let mut count = 0usize;
        let mut bytes = 0u64;
        for e in walkdir::WalkDir::new(&dcim).into_iter().filter_map(|e| e.ok()) {
            if e.file_type().is_file() && ext_of(e.path()).map(|x| is_media(&x)).unwrap_or(false) {
                count += 1;
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
        if count == 0 {
            continue;
        }
        out.push(Device {
            label: volume_label(&root).unwrap_or_else(|| format!("Drive {letter}")),
            volume_id: volume_serial(&root).unwrap_or_else(|| letter.to_string()),
            root,
            file_count: count,
            total_bytes: bytes,
        });
    }
    out
}

fn ext_of(p: &Path) -> Option<String> {
    p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase())
}

fn vol_output(root: &str) -> Option<String> {
    let out = std::process::Command::new("cmd")
        .args(["/C", "vol", root.trim_end_matches('\\')])
        .output()
        .ok()?;
    Some(String::from_utf8_lossy(&out.stdout).into_owned())
}

fn volume_label(root: &str) -> Option<String> {
    // `vol` prints: "Volume in drive D is CANON_DC"
    let text = vol_output(root)?;
    let line = text.lines().next()?;
    if line.contains("has no label") {
        return None;
    }
    let label = line.rsplit(" is ").next()?.trim().to_string();
    if label.is_empty() {
        None
    } else {
        Some(label)
    }
}

fn volume_serial(root: &str) -> Option<String> {
    let text = vol_output(root)?;
    let line = text.lines().find(|l| l.contains("Serial Number"))?;
    Some(line.rsplit(' ').next()?.trim().to_string())
}

// ---------------------------------------------------------------- group scan

/// Scan a device root and group its media into events by capture-time gaps.
pub fn scan(root: &str, volume_id: &str, gap_secs: i64) -> Result<Vec<Group>> {
    let start_dir = {
        let d = PathBuf::from(root).join("DCIM");
        if d.is_dir() {
            d
        } else {
            PathBuf::from(root)
        }
    };

    let entries: Vec<PathBuf> = walkdir::WalkDir::new(&start_dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .map(|e| e.into_path())
        .filter(|p| ext_of(p).map(|x| is_media(&x)).unwrap_or(false))
        .collect();

    let mut shots: Vec<Shot> = entries
        .par_iter()
        .filter_map(|p| {
            let md = fs::metadata(p).ok()?;
            let mtime: DateTime<Local> = md.modified().ok()?.into();
            let ext = ext_of(p).unwrap_or_default();
            Some(Shot {
                path: p.to_string_lossy().into_owned(),
                filename: p.file_name()?.to_string_lossy().into_owned(),
                captured: mtime.naive_local().format("%Y-%m-%d %H:%M:%S").to_string(),
                epoch: mtime.timestamp(),
                size: md.len(),
                is_raw: RAW_EXTS.contains(&ext.as_str()),
            })
        })
        .collect();

    shots.sort_by(|a, b| a.epoch.cmp(&b.epoch).then(a.filename.cmp(&b.filename)));

    let mut buckets: Vec<Vec<Shot>> = Vec::new();
    for s in shots {
        let start_new = buckets
            .last()
            .and_then(|g: &Vec<Shot>| g.last())
            .map(|prev| s.epoch - prev.epoch > gap_secs)
            .unwrap_or(true);
        if start_new {
            buckets.push(Vec::new());
        }
        buckets.last_mut().unwrap().push(s);
    }

    Ok(buckets
        .into_iter()
        .map(|shots| build_group(shots, volume_id))
        .collect())
}

fn build_group(shots: Vec<Shot>, volume_id: &str) -> Group {
    let first = shots.first().expect("non-empty group");
    let last = shots.last().unwrap();
    let anchor = GroupAnchor {
        volume_id: volume_id.to_string(),
        first_file: first.filename.clone(),
        start_epoch: first.epoch,
    };
    let mut hasher = blake3::Hasher::new();
    for s in &shots {
        hasher.update(s.filename.as_bytes());
    }
    Group {
        key: anchor.key(),
        start: first.captured.clone(),
        end: last.captured.clone(),
        count: shots.len(),
        total_bytes: shots.iter().map(|s| s.size).sum(),
        content_hash: hasher.finalize().to_hex().to_string(),
        anchor,
        shots,
        name: None,
        imported: None,
        changed_since_import: false,
    }
}

/// Merge groups (by key) into the earliest one, which keeps its anchor so any
/// stored name survives the merge.
pub fn merge_groups(groups: Vec<Group>, keys: &[String], volume_id: &str) -> Vec<Group> {
    let (mut chosen, rest): (Vec<Group>, Vec<Group>) =
        groups.into_iter().partition(|g| keys.contains(&g.key));
    if chosen.len() < 2 {
        let mut all = chosen;
        all.extend(rest);
        all.sort_by_key(|g| g.anchor.start_epoch);
        return all;
    }
    chosen.sort_by_key(|g| g.anchor.start_epoch);
    let name = chosen.iter().find_map(|g| g.name.clone());
    let mut shots: Vec<Shot> = chosen.into_iter().flat_map(|g| g.shots).collect();
    shots.sort_by_key(|s| s.epoch);
    let mut merged = build_group(shots, volume_id);
    merged.name = name;
    let mut all = rest;
    all.push(merged);
    all.sort_by_key(|g| g.anchor.start_epoch);
    all
}

// ---------------------------------------------------------------- thumbnails

/// Extract an embedded thumbnail as JPEG bytes. Uses the camera's own thumbnail
/// (fast, and correctly rendered) rather than decoding the raw.
///
/// `rawler` has been seen to PANIC (not return `Err`) on a raw file with
/// unusual embedded-thumbnail metadata (`index out of bounds` deep in its DNG
/// decoder). A panic unwinds straight past ordinary `Result` handling, so
/// every caller of this function — the thumb:// protocol, collection
/// scanning, slcli — would otherwise need its own `catch_unwind` to avoid
/// that one file taking down whatever background task touched it. Caught
/// once, here, at the source instead.
pub fn thumbnail_jpeg(path: &str, max_px: u32) -> Result<Vec<u8>> {
    let path = path.to_string();
    let _quiet = PanicQuiet::new();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| thumbnail_jpeg_inner(&path, max_px))) {
        Ok(result) => result,
        Err(_) => anyhow::bail!("thumbnail decode panicked (corrupt or unusual raw metadata)"),
    }
}

thread_local! {
    /// Set while this thread is inside a `catch_unwind` that expects to catch
    /// a third-party panic. The hook below stays quiet for those.
    static EXPECTING_PANIC: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// RAII guard marking the current thread as "a panic here is expected and
/// handled". Restores the previous value, so nesting is safe.
pub struct PanicQuiet(bool);
impl PanicQuiet {
    pub fn new() -> Self {
        Self(EXPECTING_PANIC.with(|f| f.replace(true)))
    }
}
impl Drop for PanicQuiet {
    fn drop(&mut self) {
        EXPECTING_PANIC.with(|f| f.set(self.0));
    }
}

/// Silence the default panic hook for panics we deliberately catch.
///
/// `catch_unwind` stops the unwind but does NOT stop the hook from printing
/// first, so a library full of unreadable files (Lightroom HDR-merged DNGs,
/// which `rawler` 0.6 cannot read at all) floods the log with identical
/// `index out of bounds` traces for failures we already handle. Panics from
/// anywhere else still print exactly as before — this only mutes the ones a
/// `PanicQuiet` guard is actively expecting.
///
/// Call once at startup. Idempotent.
pub fn install_panic_filter() {
    use std::sync::Once;
    static ONCE: Once = Once::new();
    ONCE.call_once(|| {
        let prev = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if EXPECTING_PANIC.with(|f| f.get()) {
                return;
            }
            prev(info);
        }));
    });
}

/// Cheap corrupt-file guard, run BEFORE handing a path to rawler. A real raw
/// starts with a recognizable container magic — a TIFF byte-order mark
/// ("II"/"MM": CR2, NEF, ARW, CRW…) or an ISO-BMFF "ftyp" box (CR3). A
/// corrupt/truncated file (e.g. a zeroed header from a failed card copy) has
/// neither, and letting rawler parse it makes it read bogus dimensions and
/// attempt a multi-GB allocation — which ABORTS the process, and `catch_unwind`
/// cannot stop an abort. So refuse it up front. (Found in the wild: a
/// zeroed-header .CR2 on M:\ made rawler attempt a 48 GiB allocation and hang a
/// RAM-tight machine; #127 poison-file follow-up.)
pub fn looks_like_raw(p: &Path) -> bool {
    let mut hdr = [0u8; 16];
    match std::fs::File::open(p).and_then(|mut f| std::io::Read::read(&mut f, &mut hdr)) {
        Ok(n) if n >= 12 => &hdr[0..2] == b"II" || &hdr[0..2] == b"MM" || &hdr[4..8] == b"ftyp",
        _ => false,
    }
}

fn thumbnail_jpeg_inner(path: &str, max_px: u32) -> Result<Vec<u8>> {
    let p = Path::new(path);
    let ext = ext_of(p).unwrap_or_default();

    let rgb = if RAW_EXTS.contains(&ext.as_str()) {
        if !looks_like_raw(p) {
            anyhow::bail!("unrecognizable or corrupt raw header (refusing to decode {path})");
        }
        let dynimg = rawler::analyze::extract_thumbnail_pixels(p, Default::default())
            .map_err(|e| anyhow::anyhow!("thumbnail failed: {e:?}"))?;
        let t = dynimg.to_rgb8();
        let (w, h) = (t.width(), t.height());
        image::RgbImage::from_raw(w, h, t.into_raw()).context("thumb buffer size mismatch")?
    } else if IMG_EXTS.contains(&ext.as_str()) {
        image::open(p)?.to_rgb8()
    } else {
        anyhow::bail!("no thumbnail available for .{ext}");
    };
    thumbnail_jpeg_from_rgb(path, rgb, max_px)
}

/// The thumbnail JPEG for `path`, made from its already-decoded (unrotated)
/// preview, so a caller that has the pixels for another reason doesn't decode
/// the file again (#165). Shrinks first, then applies the EXIF orientation, so
/// only the small image is rotated.
pub fn thumbnail_jpeg_from_rgb(path: &str, rgb: image::RgbImage, max_px: u32) -> Result<Vec<u8>> {
    let img = image::DynamicImage::ImageRgb8(rgb).thumbnail(max_px, max_px);
    let img = match orientation_of(Path::new(path)) {
        3 => img.rotate180(),
        6 => img.rotate90(),
        8 => img.rotate270(),
        _ => img,
    };
    let mut out = Vec::new();
    img.write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)?;
    Ok(out)
}

/// Extract the raw's embedded full-quality preview as oriented **RGBA8** pixels
/// for the GPU viewport — the instant half of a progressive Develop open (#128).
/// Canon CR3 embeds a ~45 MP camera JPEG, extracted in ~200 ms vs ~800 ms for a
/// full raw decode, so the frame paints ~3× sooner while the real render loads
/// behind it. Same panic guard as `thumbnail_jpeg` (rawler can panic, not Err).
/// Returns `(rgba, width, height)`, already rotated so the viewport shows it
/// with no orientation transform.
pub fn preview_rgba8(path: &str) -> Result<(Vec<u8>, u32, u32)> {
    let path = path.to_string();
    let _quiet = PanicQuiet::new();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| preview_rgba8_inner(&path))) {
        Ok(result) => result,
        Err(_) => anyhow::bail!("preview extract panicked (corrupt or unusual raw metadata)"),
    }
}

fn preview_rgba8_inner(path: &str) -> Result<(Vec<u8>, u32, u32)> {
    let rgb = oriented_preview_rgb(path)?;
    // Cap the preview to a screen-sensible size. The embedded JPEG is full-res
    // (a CR3 is ~45 MP = a 179 MB RGBA texture); uploading that per open thrashed
    // a RAM-limited machine into a lockup. ~2048 px is sharper than any viewport
    // and ~11 MB — the full render (still sharper) swaps in a moment later.
    const MAX_PREVIEW_PX: u32 = 2048;
    let dyn_rgb = image::DynamicImage::ImageRgb8(rgb);
    let dyn_rgb = if dyn_rgb.width().max(dyn_rgb.height()) > MAX_PREVIEW_PX {
        dyn_rgb.thumbnail(MAX_PREVIEW_PX, MAX_PREVIEW_PX)
    } else {
        dyn_rgb
    };
    let rgba = dyn_rgb.into_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    Ok((rgba.into_raw(), w, h))
}

/// A 100% crop of a frame's full-resolution embedded preview, as JPEG bytes —
/// the loupe (#162): a square of `size` px centred at (`cx`, `cy`), given as
/// fractions of the oriented frame (0.5, 0.5 = the centre), clamped to stay
/// inside it. Returns the JPEG plus the full frame's (width, height) and the
/// crop's top-left corner in pixels. The preview is the camera's own JPEG (its
/// sharpening and noise reduction), so it confirms focus, not raw detail.
pub fn preview_crop_jpeg(path: &str, cx: f32, cy: f32, size: u32) -> Result<(Vec<u8>, (u32, u32), (u32, u32))> {
    let path = path.to_string();
    let _quiet = PanicQuiet::new();
    let run = || -> Result<_> {
        let rgb = oriented_preview_rgb(&path)?;
        let (w, h) = (rgb.width(), rgb.height());
        // Not `clamp`: it panics when a tiny image is under the 64 px floor.
        let side = size.max(64).min(w.min(h));
        let left = ((cx.clamp(0.0, 1.0) * w as f32) as i64 - side as i64 / 2).clamp(0, (w - side) as i64) as u32;
        let top = ((cy.clamp(0.0, 1.0) * h as f32) as i64 - side as i64 / 2).clamp(0, (h - side) as i64) as u32;
        let crop = image::imageops::crop_imm(&rgb, left, top, side, side).to_image();
        drop(rgb);
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(crop).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)?;
        Ok((out, (w, h), (left, top)))
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
        Ok(result) => result,
        Err(_) => anyhow::bail!("preview extract panicked (corrupt or unusual raw metadata)"),
    }
}

/// The frame's embedded preview at full size (a CR3's is ~45 MP), upright, as
/// RGB8, with the same guards as `preview_rgba8`. For offline tools that need
/// every pixel (the masking trial's 100% crops); the app's viewport uses
/// `preview_rgba8`, which is capped at 2048 px.
pub fn preview_rgb_full(path: &str) -> Result<image::RgbImage> {
    let path = path.to_string();
    let _quiet = PanicQuiet::new();
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| oriented_preview_rgb(&path))) {
        Ok(result) => result,
        Err(_) => anyhow::bail!("preview extract panicked (corrupt or unusual raw metadata)"),
    }
}

/// The frame's embedded preview (or the image itself) at full size, rotated
/// upright by its EXIF orientation.
fn oriented_preview_rgb(path: &str) -> Result<image::RgbImage> {
    let p = Path::new(path);
    let ext = ext_of(p).unwrap_or_default();
    // rawler hands back a DynamicImage from its own (older) `image` version, so
    // rebuild it as our `image::RgbImage` via raw bytes — the same bridge
    // `thumbnail_jpeg_inner` uses to reconcile the two crate versions.
    let rgb: image::RgbImage = if RAW_EXTS.contains(&ext.as_str()) {
        if !looks_like_raw(p) {
            anyhow::bail!("unrecognizable or corrupt raw header (refusing to decode {path})");
        }
        let t = rawler::analyze::extract_thumbnail_pixels(p, Default::default())
            .map_err(|e| anyhow::anyhow!("preview failed: {e:?}"))?
            .to_rgb8();
        let (w, h) = (t.width(), t.height());
        image::RgbImage::from_raw(w, h, t.into_raw()).context("preview buffer size mismatch")?
    } else if IMG_EXTS.contains(&ext.as_str()) {
        image::open(p)?.to_rgb8()
    } else {
        anyhow::bail!("no preview available for .{ext}");
    };
    // Embedded previews are stored unrotated; bake in EXIF orientation so the
    // viewport shows it with no transform (the 5/7 transposes are rare and left
    // upright, matching the thumbnail path).
    Ok(match orientation_of(p) {
        3 => image::imageops::rotate180(&rgb),
        6 => image::imageops::rotate90(&rgb),
        8 => image::imageops::rotate270(&rgb),
        _ => rgb,
    })
}

/// EXIF orientation, read from headers only. Embedded thumbnails are stored
/// unrotated, so the import grid has to apply this itself.
pub fn orientation_of(p: &Path) -> u32 {
    let ext = ext_of(p).unwrap_or_default();
    if RAW_EXTS.contains(&ext.as_str()) {
        let Ok(file) = fs::File::open(p) else { return 1 };
        let mut rawfile = rawler::RawFile::new(p, std::io::BufReader::new(file));
        let Ok(decoder) = rawler::get_decoder(&mut rawfile) else { return 1 };
        return decoder
            .raw_metadata(&mut rawfile, Default::default())
            .ok()
            .and_then(|m| m.exif.orientation)
            .unwrap_or(1) as u32;
    }
    let Ok(file) = fs::File::open(p) else { return 1 };
    let mut r = std::io::BufReader::new(file);
    let Ok(ex) = exif::Reader::new().read_from_container(&mut r) else { return 1 };
    ex.get_field(exif::Tag::Orientation, exif::In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .unwrap_or(1)
}

// -------------------------------------------------------------- thumb cache

/// On-disk thumbnail cache. Keyed by path + mtime + size + requested size, so
/// an edited or replaced file misses the cache rather than showing a stale tile.
pub fn thumb_cache_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("APPDATA"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Storylight").join("thumbs")
}

/// How large the on-disk thumbnail cache may grow before a sweep trims it.
/// At ~45 KB a tile this is roughly 45,000 thumbnails — more than a working set
/// and far less than the unbounded growth it replaces (#91).
pub const THUMB_CACHE_MAX_BYTES: u64 = 2 * 1024 * 1024 * 1024;

/// Trim the thumbnail cache to `max_bytes`, oldest first. Returns
/// `(files_removed, bytes_freed)`.
///
/// **Eviction order is by file mtime, i.e. when the thumbnail was generated —
/// least-recently-*written*, not least-recently-used.** Real LRU would mean
/// touching a file on every cache hit, which is a disk write per tile on a grid
/// that draws hundreds of them; that trade is not worth it for a cache whose
/// entries are all cheap to rebuild. The consequence is honest and small: a
/// thumbnail you look at constantly can still be evicted if it is old, and it
/// costs one decode to come back.
///
/// A file that vanishes mid-sweep (another process, or a racing generation) is
/// skipped rather than failing the sweep — the cache is disposable by
/// construction, so nothing here is worth an error.
pub fn thumb_cache_sweep(max_bytes: u64) -> (usize, u64) {
    let dir = thumb_cache_dir();
    let Ok(rd) = fs::read_dir(&dir) else { return (0, 0) };
    let mut entries: Vec<(std::time::SystemTime, u64, PathBuf)> = rd
        .filter_map(|e| e.ok())
        .filter_map(|e| {
            let md = e.metadata().ok()?;
            if !md.is_file() {
                return None;
            }
            Some((md.modified().unwrap_or(std::time::UNIX_EPOCH), md.len(), e.path()))
        })
        .collect();
    let total: u64 = entries.iter().map(|(_, n, _)| *n).sum();
    if total <= max_bytes {
        return (0, 0);
    }
    // Oldest first, and take the cache to 80% of the cap rather than exactly to
    // it, so the next sweep is not immediately due again.
    entries.sort_by_key(|(t, _, _)| *t);
    let target = max_bytes / 5 * 4;
    let (mut removed, mut freed) = (0usize, 0u64);
    for (_, len, path) in entries {
        if total - freed <= target {
            break;
        }
        if fs::remove_file(&path).is_ok() {
            removed += 1;
            freed += len;
        }
    }
    (removed, freed)
}

/// The thumbnail cache key for `path` at `max_px`.
///
/// The path is hashed in its canonical form ([`pathkey::canon`]), so a file
/// gets one key however a caller spelled it. It used to hash the caller's
/// spelling (only lowercased), so `…/shoot\img.cr3` and `…/shoot/img.cr3` were
/// two keys: the second spelling decoded the full embedded JPEG again and
/// stored a duplicate thumbnail (#165; 6742338 fixed one such caller, the MCP
/// metrics/rank tools were another). For a forward-slash path `canon` is just
/// the lowercasing that was already here, so every key the grid and the
/// fingerprint use is unchanged; only the spellings that missed now hit.
fn thumb_cache_key(path: &str, max_px: u32) -> Option<String> {
    let md = fs::metadata(path).ok()?;
    let mtime = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    let mut h = blake3::Hasher::new();
    h.update(pathkey::canon(path).as_bytes());
    h.update(&mtime.as_secs().to_le_bytes());
    h.update(&md.len().to_le_bytes());
    h.update(&max_px.to_le_bytes());
    Some(h.finalize().to_hex().to_string())
}

/// The cached bytes for an already-computed key, or `None` if not on disk.
fn read_thumb_cache(key: &str) -> Option<Vec<u8>> {
    let bytes = fs::read(thumb_cache_dir().join(format!("{key}.jpg"))).ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

/// Cache-read-only half of `thumbnail_cached`: the bytes if they are already
/// on disk, no generation. Lets the thumb protocol serve warm tiles without
/// queueing behind cold decodes.
pub fn thumbnail_cache_try(path: &str, max_px: u32) -> Option<Vec<u8>> {
    read_thumb_cache(&thumb_cache_key(path, max_px)?)
}

/// Thumbnail bytes, from cache when possible.
pub fn thumbnail_cached(path: &str, max_px: u32) -> Result<Vec<u8>> {
    // Compute the cache key once — it stats the file — and reuse it for the read
    // and the write, instead of recomputing it on a miss (finding #28).
    let key = thumb_cache_key(path, max_px);
    if let Some(k) = &key {
        if let Some(bytes) = read_thumb_cache(k) {
            return Ok(bytes);
        }
    }
    let bytes = thumbnail_jpeg(path, max_px)?;
    if let Some(k) = &key {
        store_thumb(k, &bytes);
    }
    Ok(bytes)
}

/// Store thumbnail bytes made elsewhere (see [`thumbnail_jpeg_from_rgb`]) under
/// `path`'s cache key, so the grid and the fingerprint find them.
pub fn thumbnail_cache_put(path: &str, max_px: u32, bytes: &[u8]) {
    if let Some(k) = thumb_cache_key(path, max_px) {
        store_thumb(&k, bytes);
    }
}

fn store_thumb(key: &str, bytes: &[u8]) {
    let dir = thumb_cache_dir();
    let _ = fs::create_dir_all(&dir);
    // Write-then-rename so a parallel reader can never see a half-written
    // file (rename over an existing file is atomic on Windows).
    let _ = write_atomic(&dir.join(format!("{key}.jpg")), bytes);
}

// ------------------------------------------------------------------- import

#[derive(Serialize, Clone, Debug)]
pub struct ImportProgress {
    pub key: String,
    /// "copy" or "verify" — copying and verifying interleave per file (the data
    /// is still in cache right after the write), so both bars advance together.
    pub phase: String,
    pub done: usize,
    pub total: usize,
    pub current: String,
    pub bytes_done: u64,
    pub bytes_verified: u64,
    pub bytes_total: u64,
}

#[derive(Serialize, Clone, Debug)]
pub struct ImportOutcome {
    pub destination: String,
    pub copied: usize,
    pub skipped: usize,
    pub verified: bool,
    pub failures: Vec<String>,
}

/// Copy a group's files to `dest_dir`, preserving modification times, verifying
/// each by content hash. Never touches the source. `pace` is called before
/// each file; the app uses it to slow an import while the machine is under
/// pressure (it may sleep).
pub fn import_group<F: FnMut(ImportProgress), P: FnMut()>(
    key: &str,
    shots: &[Shot],
    dest_dir: &Path,
    verify: bool,
    mut on_progress: F,
    mut pace: P,
) -> Result<ImportOutcome> {
    fs::create_dir_all(dest_dir)
        .with_context(|| format!("cannot create {}", dest_dir.display()))?;
    sweep_stale_temps(dest_dir);

    let bytes_total: u64 = shots.iter().map(|s| s.size).sum();
    let mut bytes_done = 0u64;
    let mut bytes_verified = 0u64;
    let mut copied = 0usize;
    let mut skipped = 0usize;
    let mut failures = Vec::new();
    let mut all_verified = true;

    let total = shots.len();
    for (i, shot) in shots.iter().enumerate() {
        let emit = |phase: &str, done: usize, bd: u64, bv: u64, cur: &str, f: &mut F| {
            f(ImportProgress {
                key: key.to_string(),
                phase: phase.to_string(),
                done,
                total,
                current: cur.to_string(),
                bytes_done: bd,
                bytes_verified: bv,
                bytes_total,
            })
        };

        // Progress first, so the UI names the file it's waiting to copy.
        emit("copy", i, bytes_done, bytes_verified, &shot.filename, &mut on_progress);
        pace();

        let src = Path::new(&shot.path);
        // Never rename over a different photo that already has this name (an
        // earlier event of the same name, a second DCIM folder with the same
        // counter). Walk IMG_0001.CR3, IMG_0001-2.CR3, ...: the first slot that
        // is free gets the copy; the first that already holds these exact bytes
        // means it was imported before (a resumed import). Only a hash match
        // counts, whether or not we are verifying: size alone proves nothing.
        let mut src_hash: Option<blake3::Hash> = None;
        let mut dest = dest_dir.join(&shot.filename);
        let mut already = false;
        let mut unreadable = None;
        for n in 1u32.. {
            if n > 1 {
                dest = dest_dir.join(numbered_name(&shot.filename, n));
            }
            if !dest.exists() {
                break;
            }
            if fs::metadata(&dest).map(|m| m.len()).unwrap_or(0) != shot.size {
                continue;
            }
            // Hash the source only when there is something to compare it to.
            if src_hash.is_none() {
                match hash_file(src) {
                    Ok(h) => src_hash = Some(h),
                    Err(e) => {
                        unreadable = Some(e);
                        break;
                    }
                }
            }
            if hash_file(&dest).ok() == src_hash {
                already = true;
                break;
            }
        }
        if let Some(e) = unreadable {
            all_verified = false;
            failures.push(format!("{}: {e}", shot.filename));
            bytes_done += shot.size;
            continue;
        }

        if already {
            skipped += 1;
            bytes_done += shot.size;
            bytes_verified += shot.size;
            continue;
        }

        match copy_to_temp(src, &dest) {
            Ok((tmp, src_hash)) => {
                bytes_done += shot.size;
                // When verifying, read the temp back and confirm it matches the
                // bytes we streamed *before* publishing it at its real name — so
                // a file that ever appears at `dest` is, by construction, a
                // complete and verified copy. A mismatch drops the temp and the
                // frame never becomes "real". Unverified imports skip the
                // read-back but still publish only a fully-written temp.
                let publish = if verify {
                    emit("verify", i, bytes_done, bytes_verified, &shot.filename, &mut on_progress);
                    match hash_file(&tmp) {
                        Ok(h) if h == src_hash => true,
                        Ok(_) => {
                            all_verified = false;
                            failures.push(format!("{}: verification mismatch", shot.filename));
                            false
                        }
                        Err(e) => {
                            all_verified = false;
                            failures.push(format!("{}: {e}", shot.filename));
                            false
                        }
                    }
                } else {
                    true
                };
                if publish {
                    match commit_temp(&tmp, &dest) {
                        Ok(()) => {
                            copied += 1;
                            bytes_verified += shot.size;
                        }
                        Err(e) => {
                            all_verified = false;
                            failures.push(format!("{}: {e}", shot.filename));
                        }
                    }
                } else {
                    let _ = fs::remove_file(&tmp);
                }
            }
            Err(e) => {
                all_verified = false;
                failures.push(format!("{}: {e}", shot.filename));
                bytes_done += shot.size;
            }
        }
    }

    on_progress(ImportProgress {
        key: key.to_string(),
        phase: "done".into(),
        done: total,
        total,
        current: String::new(),
        bytes_done,
        bytes_verified,
        bytes_total,
    });

    Ok(ImportOutcome {
        destination: dest_dir.to_string_lossy().into_owned(),
        copied,
        skipped,
        verified: verify && all_verified && failures.is_empty(),
        failures,
    })
}

/// Stream `src` to a uniquely-named `.tmp` sibling of `dest`, preserving mtime,
/// returning the temp path and the blake3 of the bytes written. The temp is
/// fully written, flushed, and fsync'd on return, but is **not** yet at `dest`'s
/// real name — the caller verifies it (see [`commit_temp`]) and publishes it
/// only on success. Nothing ever exists at the destination's real name until it
/// is both complete and (when verifying) read-back-checked, so an interrupted or
/// corrupt import leaves a stray `.tmp` — never a 0-byte, half-written, or
/// unverified file wearing a real photo's name that a later scan mistakes for
/// the genuine frame. That exact failure produced the 110 empty `_T1A83xx.CR3`
/// stubs in a partial import. `.tmp.*` is not a media extension, so a leftover
/// is ignored by the scanner, catalog, and thumbnailer.
///
/// The temp sibling lives in the same directory so the eventual rename is a
/// same-volume atomic metadata op. A per-process counter + pid keeps two threads
/// (or two processes) copying the same dest from racing on one temp name — the
/// discipline [`write_atomic`] documents (CODE-REVIEW-FINDINGS.md #5).
fn copy_to_temp(src: &Path, dest: &Path) -> Result<(PathBuf, blake3::Hash)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let mut reader = fs::File::open(src)?;
    let mtime = reader.metadata()?.modified().unwrap_or(SystemTime::now());

    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let mut tmp_name = dest.file_name().unwrap_or_default().to_os_string();
    tmp_name.push(format!(".tmp.{}.{seq}", std::process::id()));
    let tmp = dest.with_file_name(tmp_name);

    let mut write = || -> Result<blake3::Hash> {
        let mut writer = fs::File::create(&tmp)?;
        let mut hasher = blake3::Hasher::new();
        let mut buf = vec![0u8; 1 << 20];
        loop {
            let n = reader.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
            writer.write_all(&buf[..n])?;
        }
        writer.flush()?;
        // Durability before the rename would make the bytes visible at the real name.
        writer.sync_all().ok();
        // Preserve capture time — a plain copy stamps today's date on every file.
        writer.set_modified(mtime).ok();
        Ok(hasher.finalize())
    };

    match write() {
        Ok(hash) => Ok((tmp, hash)),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

/// Remove staged copies an earlier import left in `dir` when it died before
/// publishing them (see [`copy_to_temp`]). Only names of exactly that shape
/// (`<media file>.tmp.<pid>.<n>`) from another process, untouched for
/// [`STALE_TEMP_AGE`], are removed: never a photo, never a copy this process
/// is writing, and not one another running build is still writing.
fn sweep_stale_temps(dir: &Path) {
    let Ok(entries) = fs::read_dir(dir) else { return };
    let me = std::process::id().to_string();
    for e in entries.filter_map(|e| e.ok()) {
        let name = e.file_name().to_string_lossy().into_owned();
        let old = e
            .metadata()
            .ok()
            .filter(|m| m.is_file())
            .and_then(|m| m.modified().ok())
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= STALE_TEMP_AGE);
        if old && is_stale_temp(&name, &me) {
            let _ = fs::remove_file(e.path());
        }
    }
}

/// A staged copy this long untouched belongs to no running import.
const STALE_TEMP_AGE: std::time::Duration = std::time::Duration::from_secs(3600);

fn is_stale_temp(name: &str, my_pid: &str) -> bool {
    let mut parts = name.rsplitn(4, '.');
    let (Some(seq), Some(pid), Some(tmp), Some(file)) = (parts.next(), parts.next(), parts.next(), parts.next()) else {
        return false;
    };
    let digits = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit());
    tmp == "tmp"
        && digits(seq)
        && digits(pid)
        && pid != my_pid
        && ext_of(Path::new(file)).map(|x| is_media(&x)).unwrap_or(false)
}

/// `IMG_0001.CR3` -> `IMG_0001-2.CR3` for n = 2, 3, ...
fn numbered_name(filename: &str, n: u32) -> String {
    match filename.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}-{n}.{ext}"),
        _ => format!("{filename}-{n}"),
    }
}

/// Atomically publish a temp produced by [`copy_to_temp`] onto `dest`. On any
/// failure the temp is removed rather than left behind. `std::fs::rename`
/// replaces an existing `dest` on both Windows and POSIX, so re-copying over a
/// bad earlier file just works.
fn commit_temp(tmp: &Path, dest: &Path) -> Result<()> {
    if let Err(e) = fs::rename(tmp, dest) {
        let _ = fs::remove_file(tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Copy `src` to `dest`, preserving mtime, confirming the written bytes by
/// re-reading the staged copy and comparing blake3 *before* it is published at
/// `dest`. On any mismatch it errors and leaves `dest` untouched (the unverified
/// bytes never reach the real name), so a caller may safely delete the source
/// only after this returns Ok. This is the discipline the import path uses; anything
/// that moves a user's originals must use it too.
pub fn copy_verified(src: &Path, dest: &Path) -> Result<()> {
    let (tmp, src_hash) = copy_to_temp(src, dest)?;
    // Read the temp back and confirm it before renaming it into place, so `dest`
    // is never briefly occupied by an unverified copy — a failed check drops the
    // temp and leaves `dest` untouched.
    match hash_file(&tmp) {
        Ok(h) if h == src_hash => commit_temp(&tmp, dest),
        Ok(_) => {
            let _ = fs::remove_file(&tmp);
            anyhow::bail!("verification mismatch after copy")
        }
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

fn hash_file(p: &Path) -> Result<blake3::Hash> {
    let mut f = fs::File::open(p)?;
    let mut hasher = blake3::Hasher::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize())
}

/// Permanently delete a group's files from the source card. Removable media has
/// no Recycle Bin, so this is irreversible — callers must confirm and must only
/// offer it for a verified import.
pub fn delete_from_card(shots: &[Shot]) -> Result<usize> {
    let mut removed = 0;
    for s in shots {
        if fs::remove_file(&s.path).is_ok() {
            removed += 1;
        }
    }
    Ok(removed)
}

// -------------------------------------------------------------------- ledger

/// The retired JSON ledger's shape. Live state now lives in the SQLite
/// catalog (`storylight-catalog`); this struct remains as the migration
/// source type for old `ingest-ledger.json` files.
#[derive(Serialize, Deserialize, Default, Clone, Debug)]
pub struct Ledger {
    #[serde(default)]
    pub names: BTreeMap<String, String>,
    #[serde(default)]
    pub imports: BTreeMap<String, ImportRecord>,
    /// Group keys the user has merged together. Re-applied on every rescan so a
    /// merge is not lost when the card is re-inserted.
    #[serde(default)]
    pub merges: Vec<Vec<String>>,
    /// Events the user split, as (group key, filename the split happens before).
    #[serde(default)]
    pub splits: Vec<(String, String)>,
    /// Optional names for groupings inside a collection, keyed by grouping key.
    #[serde(default)]
    pub grouping_names: BTreeMap<String, String>,
    /// Grouping merges and splits the user has made, per collection.
    #[serde(default)]
    pub grouping_merges: Vec<Vec<String>>,
    #[serde(default)]
    pub grouping_splits: Vec<(String, String)>,
    /// Manual piles: authoritative sets of frames the user has carved out or
    /// gathered, applied after automatic clustering. This is the mechanism
    /// behind "create new pile" and drag-to-gather-frames, and unlike merges /
    /// splits (which reference fragile auto keys) a pile is defined by the
    /// filenames it contains, so it survives re-clustering.
    #[serde(default)]
    pub grouping_piles: Vec<GroupingPile>,
    /// Collections registered in the library that did not come from a card
    /// import — folders the user added directly, or new collections carved out
    /// of an existing one. Stored as {path, name}.
    #[serde(default)]
    pub collections: Vec<RegisteredCollection>,
    /// Most-recently-viewed collection folder paths, newest first. Drives the
    /// home screen.
    #[serde(default)]
    pub recent_collections: Vec<String>,
    /// Most-recently-viewed photo paths, newest first.
    #[serde(default)]
    pub recent_photos: Vec<String>,
    /// Pick/reject flags per photo, keyed by lowercased absolute path.
    /// `1` = pick, `-1` = reject; an absent entry is unflagged. Keyed by path
    /// (not grouping) so a flag survives re-clustering and follows the photo if
    /// it moves between piles.
    #[serde(default)]
    pub flags: BTreeMap<String, i8>,
    #[serde(default)]
    pub settings: Settings,
}


#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct RegisteredCollection {
    pub path: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct GroupingPile {
    /// Lowercased collection folder path.
    pub collection: String,
    /// Filenames in this pile.
    pub files: Vec<String>,
    pub name: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Settings {
    /// Root of the photo library, e.g. `E:\Photography`
    pub library_root: String,
    /// Subfolder template. Tokens: {name} {yyyy} {mm} {dd} {date}
    pub folder_template: String,
    /// Gap that starts a new *event* on the import screen. An event is a
    /// shoot - the thing you name and import once - so this is hour-scale.
    /// Fine-grained scene grouping for culling happens later, in the library.
    pub gap_secs: i64,
    pub verify_after_copy: bool,
    /// Write XMP sidecars next to each raw, so Lightroom (and anything else
    /// that reads XMP) sees Storylight's picks, labels and develop settings.
    ///
    /// Off means the catalog is the only record of that work — nothing is
    /// deleted, and turning it back on re-writes every sidecar, since the
    /// rows stay marked dirty until one is written. Reading sidecars is not
    /// affected: a sidecar Lightroom left behind is still imported, because
    /// declining to publish is not the same as declining to listen.
    #[serde(default = "yes")]
    pub store_lightroom_sidecars: bool,
}

/// `serde(default)` for a bool is `false`; these want `true` when absent from
/// an older settings blob.
fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            library_root: String::new(),
            folder_template: "{yyyy}/{name}".into(),
            gap_secs: 3600,
            verify_after_copy: true,
            store_lightroom_sidecars: true,
        }
    }
}

pub fn ledger_path() -> PathBuf {
    let base = std::env::var("APPDATA").unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Storylight").join("ingest-ledger.json")
}

/// Resolve the destination folder for a group name using the settings template.
pub fn destination_for(settings: &Settings, name: &str, start: &str) -> PathBuf {
    let dt = NaiveDateTime::parse_from_str(start, "%Y-%m-%d %H:%M:%S").ok();
    let (y, m, d) = dt
        .map(|t| {
            (
                t.format("%Y").to_string(),
                t.format("%m").to_string(),
                t.format("%d").to_string(),
            )
        })
        .unwrap_or_default();
    let safe = sanitize_folder_name(name);
    let rel = settings
        .folder_template
        .replace("{name}", &safe)
        .replace("{yyyy}", &y)
        .replace("{mm}", &m)
        .replace("{dd}", &d)
        .replace("{date}", &format!("{y}-{m}-{d}"));
    let mut p = PathBuf::from(&settings.library_root);
    for part in rel.split(['/', '\\']).filter(|s| !s.is_empty()) {
        p.push(part);
    }
    p
}

/// Split an event immediately before `filename`, yielding two events. The
/// earlier half keeps the original anchor, so a name already given to it stays.
pub fn split_group(groups: Vec<Group>, key: &str, filename: &str, volume_id: &str) -> Vec<Group> {
    let mut out: Vec<Group> = Vec::new();
    for g in groups {
        if g.key != key {
            out.push(g);
            continue;
        }
        match g.shots.iter().position(|s| s.filename == filename) {
            Some(i) if i > 0 && i < g.shots.len() => {
                let (a, b) = g.shots.split_at(i);
                let mut first = build_group(a.to_vec(), volume_id);
                first.name = g.name.clone();
                out.push(first);
                out.push(build_group(b.to_vec(), volume_id));
            }
            _ => out.push(g),
        }
    }
    out.sort_by_key(|g| g.anchor.start_epoch);
    out
}

/// Re-apply stored splits to a fresh scan.
pub fn apply_splits(mut groups: Vec<Group>, splits: &[(String, String)], volume_id: &str) -> Vec<Group> {
    for (key, filename) in splits {
        if groups.iter().any(|g| &g.key == key) {
            groups = split_group(groups, key, filename, volume_id);
        }
    }
    groups
}

pub fn record_split(
    merges: &mut Vec<Vec<String>>,
    splits: &mut Vec<(String, String)>,
    key: &str,
    filename: &str,
) {
    // Splitting inside a merged set means that merge is no longer wanted.
    merges.retain(|set| !set.contains(&key.to_string()));
    if !splits.iter().any(|(k, f)| k == key && f == filename) {
        splits.push((key.to_string(), filename.to_string()));
    }
}

/// Forget any manual split or merge involving this event.
pub fn forget_edits(merges: &mut Vec<Vec<String>>, splits: &mut Vec<(String, String)>, key: &str) {
    merges.retain(|set| !set.contains(&key.to_string()));
    splits.retain(|(k, _)| k != key);
}

/// Re-apply every stored merge to a fresh scan.
pub fn apply_merges(mut groups: Vec<Group>, merges: &[Vec<String>], volume_id: &str) -> Vec<Group> {
    for set in merges {
        let present: Vec<String> = groups
            .iter()
            .filter(|g| set.contains(&g.key))
            .map(|g| g.key.clone())
            .collect();
        if present.len() > 1 {
            groups = merge_groups(groups, &present, volume_id);
        }
    }
    groups
}

/// Record a merge, folding in any existing set that overlaps it.
pub fn record_merge(merges: &mut Vec<Vec<String>>, keys: &[String]) {
    let mut combined: Vec<String> = keys.to_vec();
    merges.retain(|set| {
        if set.iter().any(|k| keys.contains(k)) {
            combined.extend(set.iter().cloned());
            false
        } else {
            true
        }
    });
    combined.sort();
    combined.dedup();
    merges.push(combined);
}

/// Undo a merge involving this key.
pub fn forget_merge(merges: &mut Vec<Vec<String>>, key: &str) {
    merges.retain(|set| !set.contains(&key.to_string()));
}

/// Apply stored names and import records onto a fresh scan.
pub fn decorate(
    groups: &mut [Group],
    names: &BTreeMap<String, String>,
    imports: &BTreeMap<String, ImportRecord>,
) {
    for g in groups.iter_mut() {
        g.name = names.get(&g.key).cloned();
        if let Some(rec) = imports.get(&g.key) {
            g.changed_since_import = rec.content_hash != g.content_hash;
            g.imported = Some(rec.clone());
        }
    }
}

#[cfg(test)]
mod thumb_key_tests {
    use super::*;

    /// One file, one thumbnail key, however the caller spelled the path - and
    /// a forward-slash spelling keeps exactly the key it always had, so the
    /// change invalidates nothing already cached.
    #[test]
    fn one_key_per_file_whatever_the_spelling() {
        let dir = std::env::temp_dir().join(format!("sl-thumbkey-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = dir.join("IMG_0001.CR3");
        fs::write(&file, b"x").unwrap();
        let native = file.to_string_lossy().into_owned(); // backslashes on Windows
        let forward = native.replace('\\', "/");
        let a = thumb_cache_key(&native, 320).unwrap();
        let b = thumb_cache_key(&forward, 320).unwrap();
        assert_eq!(a, b, "the same file spelled two ways must share a key");

        // The old formula, for a forward-slash path: unchanged.
        let md = fs::metadata(&forward).unwrap();
        let mtime = md.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        let mut h = blake3::Hasher::new();
        h.update(forward.to_ascii_lowercase().as_bytes());
        h.update(&mtime.as_secs().to_le_bytes());
        h.update(&md.len().to_le_bytes());
        h.update(&320u32.to_le_bytes());
        assert_eq!(b, h.finalize().to_hex().to_string(), "existing forward-slash keys must not move");
        let _ = fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod copy_atomicity_tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let mut d = std::env::temp_dir();
        let nanos = SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        d.push(format!("sl-ingest-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn tmp_litter(dir: &Path) -> Vec<String> {
        fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .filter(|n| n.contains(".tmp."))
            .collect()
    }

    // The core invariant behind the 110 zero-byte stubs: a copy never occupies
    // the destination's real name until it is fully written. copy_to_temp stages
    // into a sibling; only commit_temp publishes it.
    #[test]
    fn nothing_exists_at_the_real_name_until_commit() {
        let dir = scratch("invariant");
        let src = dir.join("src.bin");
        let dest = dir.join("_T1A0001.CR3");
        // Larger than one 1 MiB read buffer, with an odd tail.
        let bytes = vec![7u8; 3 * (1 << 20) + 123];
        fs::write(&src, &bytes).unwrap();

        let (tmp, hash) = copy_to_temp(&src, &dest).unwrap();
        assert!(!dest.exists(), "dest must not exist before commit");
        assert!(tmp.exists(), "the staged temp must exist");
        assert_eq!(hash, blake3::hash(&bytes), "streamed hash matches source");

        commit_temp(&tmp, &dest).unwrap();
        assert!(dest.exists(), "dest exists after commit");
        assert!(!tmp.exists(), "temp is gone after commit");
        assert_eq!(fs::read(&dest).unwrap(), bytes, "published bytes match source");

        fs::remove_dir_all(&dir).ok();
    }

    // A verified import lands complete, verified files and leaves no .tmp litter.
    #[test]
    fn verified_import_lands_complete_with_no_litter() {
        let src_dir = scratch("src");
        let dest_dir = scratch("dest");
        let mut shots = Vec::new();
        for i in 0u8..3 {
            let name = format!("_T1A000{i}.CR3");
            let p = src_dir.join(&name);
            let bytes = vec![i.wrapping_add(1); 1024 * (i as usize + 1)];
            fs::write(&p, &bytes).unwrap();
            shots.push(Shot {
                path: p.to_string_lossy().into_owned(),
                filename: name,
                captured: String::new(),
                epoch: 0,
                size: bytes.len() as u64,
                is_raw: true,
            });
        }

        let mut paced = 0;
        let outcome = import_group("k", &shots, &dest_dir, true, |_| {}, || paced += 1).unwrap();
        assert_eq!(paced, shots.len(), "paced once per file");
        assert!(outcome.verified, "verified import reports verified");
        assert_eq!(outcome.copied, 3);
        assert!(outcome.failures.is_empty(), "no failures: {:?}", outcome.failures);

        for s in &shots {
            let d = dest_dir.join(&s.filename);
            assert!(d.exists(), "{} published", s.filename);
            assert_eq!(fs::metadata(&d).unwrap().len(), s.size, "full size");
            assert_eq!(fs::read(&d).unwrap(), fs::read(&s.path).unwrap(), "bytes match");
        }
        assert!(tmp_litter(&dest_dir).is_empty(), "no temp files remain");

        fs::remove_dir_all(&src_dir).ok();
        fs::remove_dir_all(&dest_dir).ok();
    }
}

#[cfg(test)]
mod same_name_tests {
    use super::*;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("sl-samename-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn shot(dir: &Path, name: &str, bytes: &[u8]) -> Shot {
        let p = dir.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(&p, bytes).unwrap();
        Shot {
            path: p.to_string_lossy().into_owned(),
            filename: "IMG_0001.CR3".into(),
            captured: String::new(),
            epoch: 0,
            size: bytes.len() as u64,
            is_raw: true,
        }
    }

    /// Audit IMP-1: a different photo already at the destination under the same
    /// name (an earlier event of the same name, a second DCIM folder) must
    /// survive; the incoming one gets its own name and the import still counts
    /// as verified because every byte was checked.
    #[test]
    fn a_different_photo_with_the_same_name_is_never_overwritten() {
        let src = scratch("src");
        let dest = scratch("dest");
        fs::write(dest.join("IMG_0001.CR3"), b"february original").unwrap();
        let incoming = shot(&src, "100CANON/IMG_0001.CR3", b"november photo, other size");

        let out = import_group("k", &[incoming], &dest, true, |_| {}, || {}).unwrap();

        assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), b"february original", "original untouched");
        assert_eq!(out.copied, 1, "the new photo was copied");
        assert!(out.failures.is_empty(), "{:?}", out.failures);
        assert_eq!(fs::read(dest.join("IMG_0001-2.CR3")).unwrap(), b"november photo, other size");
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// Two files of one name in one import (100CANON and 101CANON) both land.
    #[test]
    fn two_cards_folders_with_one_name_both_land() {
        let src = scratch("src2");
        let dest = scratch("dest2");
        let a = shot(&src, "100CANON/IMG_0001.CR3", b"first");
        let b = shot(&src, "101CANON/IMG_0001.CR3", b"second!");
        let out = import_group("k", &[a, b], &dest, true, |_| {}, || {}).unwrap();
        assert_eq!(out.copied, 2);
        assert!(out.verified);
        let mut got: Vec<Vec<u8>> = fs::read_dir(&dest).unwrap().map(|e| fs::read(e.unwrap().path()).unwrap()).collect();
        got.sort();
        assert_eq!(got, vec![b"first".to_vec(), b"second!".to_vec()]);

        // Re-running is idempotent: both are found by content, nothing new written.
        let a = shot(&src, "100CANON/IMG_0001.CR3", b"first");
        let b = shot(&src, "101CANON/IMG_0001.CR3", b"second!");
        let again = import_group("k", &[a, b], &dest, true, |_| {}, || {}).unwrap();
        assert_eq!((again.copied, again.skipped), (0, 2));
        assert_eq!(fs::read_dir(&dest).unwrap().count(), 2, "no third file");
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// Without verification, a same-size same-name file with other bytes is not
    /// a copy of this photo: it must not be skipped as 'already imported'.
    #[test]
    fn unverified_same_size_different_bytes_is_not_skipped() {
        let src = scratch("src3");
        let dest = scratch("dest3");
        fs::write(dest.join("IMG_0001.CR3"), b"AAAA").unwrap();
        let incoming = shot(&src, "IMG_0001.CR3", b"BBBB");
        let out = import_group("k", &[incoming], &dest, false, |_| {}, || {}).unwrap();
        assert_eq!((out.copied, out.skipped), (1, 0));
        assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), b"AAAA");
        assert_eq!(fs::read(dest.join("IMG_0001-2.CR3")).unwrap(), b"BBBB");
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }
}

#[cfg(test)]
mod stale_temp_tests {
    use super::*;

    /// Only an earlier process's staged copy of a photo is swept; a photo, a
    /// look-alike name, or this process's own copy in flight never is.
    #[test]
    fn only_another_runs_staged_copies_are_stale() {
        assert!(is_stale_temp("_T1A8297.CR3.tmp.4242.17", "1"));
        assert!(is_stale_temp("IMG_0001.jpg.tmp.4242.0", "1"));
        assert!(!is_stale_temp("_T1A8297.CR3.tmp.4242.17", "4242"), "this process's own copy");
        assert!(!is_stale_temp("_T1A8297.CR3", "1"), "a photo");
        assert!(!is_stale_temp("notes.txt.tmp.4242.1", "1"), "not a staged photo");
        assert!(!is_stale_temp("_T1A8297.CR3.tmp.x.1", "1"));
        assert!(!is_stale_temp("_T1A8297.CR3.bak.4242.1", "1"));
        assert!(!is_stale_temp(".tmp.1.2", "1"));
    }

    #[test]
    fn an_import_sweeps_a_dead_runs_temp_and_leaves_the_photos() {
        let dir = std::env::temp_dir().join(format!("sl-sweep-{}-{}", std::process::id(), SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("_T1A0001.CR3"), b"photo").unwrap();
        let old = dir.join("_T1A0002.CR3.tmp.999999.3");
        fs::write(&old, b"half").unwrap();
        fs::File::options()
            .write(true)
            .open(&old)
            .unwrap()
            .set_modified(SystemTime::now() - STALE_TEMP_AGE - std::time::Duration::from_secs(60))
            .unwrap();
        // Another build may be writing this one right now.
        let fresh = dir.join("_T1A0003.CR3.tmp.999998.1");
        fs::write(&fresh, b"in flight").unwrap();
        sweep_stale_temps(&dir);
        assert!(dir.join("_T1A0001.CR3").exists());
        assert!(!old.exists(), "a dead run's old temp is swept");
        assert!(fresh.exists(), "a recent temp is left alone");
        fs::remove_dir_all(&dir).ok();
    }
}
