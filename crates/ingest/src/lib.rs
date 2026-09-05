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
/// (fast, and correctly rendered) rather than decoding the raw. The long edge is
/// at most `max_px`: a smaller preview is returned at its own size, never
/// enlarged.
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
/// only the small image is rotated. Never enlarges: a preview whose long edge
/// is at most `max_px` keeps its own size (`DynamicImage::thumbnail` would
/// scale it up to `max_px`).
pub fn thumbnail_jpeg_from_rgb(path: &str, rgb: image::RgbImage, max_px: u32) -> Result<Vec<u8>> {
    let img = image::DynamicImage::ImageRgb8(rgb);
    let img = if img.width().max(img.height()) > max_px { img.thumbnail(max_px, max_px) } else { img };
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
    let plan = plan_slots(shots, dest_dir, |shot| {
        // Comparing against files already there is a read of both sides.
        on_progress(ImportProgress {
            key: key.to_string(),
            phase: "verify".to_string(),
            done: 0,
            total,
            current: shot.filename.clone(),
            bytes_done: 0,
            bytes_verified: 0,
            bytes_total,
        })
    });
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
        let mut slot = match &plan[i] {
            Ok(n) => *n,
            Err(e) => {
                all_verified = false;
                failures.push(format!("{}: {e}", shot.filename));
                bytes_done += shot.size;
                continue;
            }
        };
        let mut src_hash: Option<blake3::Hash> = None;

        // Publish at the planned slot, but look again right before writing:
        // another import into this folder may have taken the name since the
        // plan was made, and publishing never replaces a file, so a lost race
        // moves on to the next slot instead of costing anyone a photo.
        let mut races = 0u32;
        let outcome = loop {
            if slot > MAX_SLOT {
                break Err("no free name left for this photo".to_string());
            }
            let dest = dest_dir.join(slot_name(&shot.filename, slot));
            match slot_status(src, shot.size, &mut src_hash, &dest) {
                Slot::Match => break Ok(false),
                Slot::Diff => {
                    slot += 1;
                    races = 0;
                    continue;
                }
                Slot::Unreadable(e) => break Err(e),
                // The leftover of an aborted earlier copy of this very photo.
                Slot::Stub => {
                    // Held open or read-only: say so, rather than copy again
                    // into a slot that will refuse the result.
                    if let Err(e) = fs::remove_file(&dest) {
                        break Err(format!("{}: cannot clear the aborted copy ({e})", dest.display()));
                    }
                }
                Slot::Free => {}
            }
            match copy_to_temp(src, &dest) {
                Ok((tmp, copied_hash)) => {
                    // When verifying, read the temp back and confirm it matches
                    // the bytes we streamed *before* publishing it at its real
                    // name, so a file that ever appears at `dest` is a complete
                    // and verified copy. Unverified imports skip the read-back
                    // but still publish only a fully-written temp.
                    if verify {
                        emit("verify", i, bytes_done, bytes_verified, &shot.filename, &mut on_progress);
                        match hash_file(&tmp) {
                            Ok(h) if h == copied_hash => {}
                            Ok(_) => {
                                let _ = fs::remove_file(&tmp);
                                break Err("verification mismatch".to_string());
                            }
                            Err(e) => {
                                let _ = fs::remove_file(&tmp);
                                break Err(e.to_string());
                            }
                        }
                    }
                    match commit_temp(&tmp, &dest) {
                        Ok(()) => break Ok(true),
                        // Another import got here first. Read this slot again:
                        // its copy of this same photo is a match, a different
                        // one sends us on to the next slot.
                        Err(e) if is_already_exists(&e) => {
                            races += 1;
                            if races > MAX_RACES_PER_SLOT {
                                break Err(format!("{}: the destination keeps changing", dest.display()));
                            }
                            continue;
                        }
                        Err(e) => break Err(e.to_string()),
                    }
                }
                Err(e) => break Err(e.to_string()),
            }
        };
        bytes_done += shot.size;
        match outcome {
            Ok(true) => {
                copied += 1;
                bytes_verified += shot.size;
            }
            Ok(false) => {
                skipped += 1;
                bytes_verified += shot.size;
            }
            Err(e) => {
                all_verified = false;
                failures.push(format!("{}: {e}", shot.filename));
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
        // Durability before the publish makes the bytes visible at the real
        // name, and the original's capture time (a plain copy stamps today's).
        flush_and_stamp(&writer, mtime)?;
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

/// Highest numbered name tried for one photo (`IMG_0001-99.CR3`).
const MAX_SLOT: u32 = 99;
/// How many times a copy may lose the publish race for one name before the
/// frame is reported as failed.
const MAX_RACES_PER_SLOT: u32 = 3;

/// The name for slot `n`: the plain name for 1, `IMG_0001-2.CR3` for 2, ...
fn slot_name(filename: &str, n: u32) -> String {
    if n <= 1 { filename.to_string() } else { numbered_name(filename, n) }
}

/// What a destination name holds, relative to the photo being imported.
enum Slot {
    /// Nothing there.
    Free,
    /// These exact bytes: imported before.
    Match,
    /// Empty, or the first part of this photo: an aborted earlier copy, safe
    /// to replace.
    Stub,
    /// Someone else's photo. Never touched.
    Diff,
    /// Could not be read (locked, permissions): a failure, not a reason to
    /// write a duplicate beside it.
    Unreadable(String),
}

fn slot_status(src: &Path, size: u64, src_hash: &mut Option<blake3::Hash>, dest: &Path) -> Slot {
    let len = match fs::metadata(dest) {
        Ok(m) if !m.is_file() => return Slot::Diff, // a folder or the like: not ours to clear
        Ok(m) => m.len(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Slot::Free,
        Err(e) => return Slot::Unreadable(format!("{}: {e}", dest.display())),
    };
    if len > size {
        return Slot::Diff;
    }
    if len == 0 && size > 0 {
        return Slot::Stub;
    }
    if len < size {
        return match is_prefix_of(dest, src) {
            Ok(true) => Slot::Stub,
            Ok(false) => Slot::Diff,
            Err(e) => Slot::Unreadable(format!("{}: {e}", dest.display())),
        };
    }
    // Same size: only the bytes can say. Hash the source once, on first need.
    if src_hash.is_none() {
        match hash_file(src) {
            Ok(h) => *src_hash = Some(h),
            Err(e) => return Slot::Unreadable(format!("{}: {e}", src.display())),
        }
    }
    match hash_file(dest) {
        Ok(h) if Some(h) == *src_hash => Slot::Match,
        Ok(_) => Slot::Diff,
        Err(e) => Slot::Unreadable(format!("{}: {e}", dest.display())),
    }
}

/// True when every byte of `short` equals the start of `long`.
fn is_prefix_of(short: &Path, long: &Path) -> std::io::Result<bool> {
    use std::io::Read;
    let mut a = fs::File::open(short)?;
    let mut b = fs::File::open(long)?;
    let (mut x, mut y) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let n = a.read(&mut x)?;
        if n == 0 {
            return Ok(true);
        }
        b.read_exact(&mut y[..n])?;
        if x[..n] != y[..n] {
            return Ok(false);
        }
    }
}

fn is_already_exists(e: &anyhow::Error) -> bool {
    e.downcast_ref::<std::io::Error>()
        .map(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
        .unwrap_or(false)
}

/// Choose each photo's numbered slot before copying anything. Files that share
/// a stem (IMG_0001.CR3 and IMG_0001.JPG, a RAW+JPEG pair) take ONE slot: the
/// lowest where every one of them is free, an aborted stub, or already there
/// byte for byte, preferring a slot that already holds some of them. So a pair
/// is never split across two numbers, and a photo already imported under -2 is
/// found even when the plain name has since been freed. Two photos of one name
/// in one group (100CANON and 101CANON) are separate units, keyed by source
/// folder, and get separate slots. `note` is called before reading a file that
/// already exists.
fn plan_slots(shots: &[Shot], dest_dir: &Path, mut note: impl FnMut(&Shot)) -> Vec<Result<u32, String>> {
    use std::collections::HashSet;
    let stem = |f: &str| f.rsplit_once('.').map(|(s, _)| s).unwrap_or(f).to_lowercase();
    // A unit is one shot's files: same stem in the same source folder. Two
    // folders that both hold IMG_0001 (100CANON, 101CANON) are two photos.
    let folder = |p: &str| Path::new(p).parent().map(|d| d.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut units: Vec<((String, String), Vec<usize>)> = Vec::new();
    for (i, shot) in shots.iter().enumerate() {
        let key = (folder(&shot.path), stem(&shot.filename));
        match units.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(i),
            None => units.push((key, vec![i])),
        }
    }
    // One listing of the destination instead of a lookup per name: a name that
    // is not in it is free, with no call to the disk (or the NAS).
    let listing: Option<HashSet<String>> = fs::read_dir(dest_dir)
        .ok()
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_lowercase()).collect());
    let mut hashes: Vec<Option<blake3::Hash>> = vec![None; shots.len()];
    let mut taken: HashSet<String> = HashSet::new();
    let mut plan: Vec<Result<u32, String>> = vec![Err("not planned".into()); shots.len()];
    for (_, idxs) in units {
        let mut chosen = None;
        let mut first_free = None;
        let mut failed = None;
        for n in 1..=MAX_SLOT {
            let (mut diff, mut matched) = (false, false);
            for &i in &idxs {
                let name = slot_name(&shots[i].filename, n);
                let dest = dest_dir.join(&name);
                let on_disk = listing.as_ref().map_or(true, |l| l.contains(&name.to_lowercase()));
                if on_disk {
                    note(&shots[i]);
                }
                let status = if on_disk {
                    slot_status(Path::new(&shots[i].path), shots[i].size, &mut hashes[i], &dest)
                } else {
                    Slot::Free
                };
                match status {
                    Slot::Match => matched = true,
                    Slot::Diff => diff = true,
                    Slot::Unreadable(e) => failed = Some(e),
                    // Already planned for an earlier photo of this group.
                    Slot::Free | Slot::Stub if taken.contains(&dest.to_string_lossy().to_lowercase()) => diff = true,
                    Slot::Free | Slot::Stub => {}
                }
            }
            if failed.is_some() {
                break;
            }
            if diff {
                continue;
            }
            if matched {
                chosen = Some(n);
                break;
            }
            first_free.get_or_insert(n);
        }
        let result = match (failed, chosen.or(first_free)) {
            (Some(e), _) => Err(e),
            (None, Some(n)) => Ok(n),
            (None, None) => Err("no free name left for this photo".to_string()),
        };
        for &i in &idxs {
            if let Ok(n) = &result {
                taken.insert(dest_dir.join(slot_name(&shots[i].filename, *n)).to_string_lossy().to_lowercase());
            }
            plan[i] = result.clone();
        }
    }
    plan
}

/// `IMG_0001.CR3` -> `IMG_0001-2.CR3` for n = 2, 3, ...
fn numbered_name(filename: &str, n: u32) -> String {
    match filename.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}-{n}.{ext}"),
        _ => format!("{filename}-{n}"),
    }
}

/// Publish a temp produced by [`copy_to_temp`] at `dest` WITHOUT replacing
/// anything: if `dest` exists (another import into this folder got there first)
/// the call fails with `AlreadyExists` and the existing file is untouched. On
/// any failure the temp is removed rather than left behind.
///
/// Windows: `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`, which is atomic
/// and refuses an existing name on NTFS, FAT, exFAT and SMB shares alike (a
/// portable SSD library is usually exFAT, which has no hard links). Elsewhere:
/// a hard link, which fails atomically with `AlreadyExists`, then the temp is
/// removed; a filesystem without links gets a rename after an exists check.
fn commit_temp(tmp: &Path, dest: &Path) -> Result<()> {
    let r = publish_no_replace(tmp, dest);
    if let Err(e) = r {
        let _ = fs::remove_file(tmp);
        return Err(e.into());
    }
    Ok(())
}

#[cfg(windows)]
fn publish_no_replace(tmp: &Path, dest: &Path) -> std::io::Result<()> {
    #[link(name = "kernel32")]
    extern "system" {
        fn MoveFileExW(from: *const u16, to: *const u16, flags: u32) -> i32;
    }
    const MOVEFILE_WRITE_THROUGH: u32 = 0x8;
    let (from, to) = (extended_wide(tmp), extended_wide(dest));
    // SAFETY: both buffers are NUL-terminated UTF-16 that outlive the call.
    if unsafe { MoveFileExW(from.as_ptr(), to.as_ptr(), MOVEFILE_WRITE_THROUGH) } != 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

/// `p` as NUL-terminated UTF-16 in the extended-length form (`\\?\C:\...`,
/// `\\?\UNC\server\share\...`), which lifts the 260-character limit. std's
/// own file calls add this prefix themselves; a raw Win32 call does not.
/// Relative paths and ones already prefixed are left as they are.
#[cfg(windows)]
fn extended_wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    let mut w: Vec<u16> = p.as_os_str().encode_wide().map(|c| if c == b'/' as u16 { b'\\' as u16 } else { c }).collect();
    let starts = |w: &[u16], s: &str| w.len() >= s.len() && w.iter().zip(s.encode_utf16()).all(|(a, b)| *a == b);
    if starts(&w, r"\\?\") || starts(&w, r"\\.\") {
        // already extended or a device path
    } else if starts(&w, r"\\") {
        let mut v: Vec<u16> = r"\\?\UNC\".encode_utf16().collect();
        v.extend_from_slice(&w[2..]);
        w = v;
    } else if w.len() >= 3 && w[1] == b':' as u16 && w[2] == b'\\' as u16 {
        let mut v: Vec<u16> = r"\\?\".encode_utf16().collect();
        v.extend_from_slice(&w);
        w = v;
    }
    w.push(0);
    w
}

#[cfg(not(windows))]
fn publish_no_replace(tmp: &Path, dest: &Path) -> std::io::Result<()> {
    match fs::hard_link(tmp, dest) {
        Ok(()) => {
            let _ = fs::remove_file(tmp);
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Err(e),
        Err(_) if dest.exists() => Err(std::io::ErrorKind::AlreadyExists.into()),
        Err(_) => fs::rename(tmp, dest),
    }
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

/// What a delete from the card did.
#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct CardDelete {
    /// Card files removed.
    pub deleted: usize,
    /// Filenames kept because no identical copy was found in the destination.
    pub missing: Vec<String>,
    /// Filenames with a verified copy whose card file could not be removed.
    pub failed: Vec<String>,
    /// Filenames whose path is not on a card (not under any card root), so
    /// were never touched.
    pub not_on_card: Vec<String>,
    /// Set when nothing was attempted, and why: the destination cannot be
    /// resolved, or is on the card itself.
    pub refused: Option<String>,
}

/// The `DCIM` folder of every drive that has one: the cards the Import view
/// lists, without counting their files.
pub fn card_dcim_roots() -> Vec<PathBuf> {
    ('A'..='Z')
        .map(|l| PathBuf::from(format!("{l}:\\")).join("DCIM"))
        .filter(|d| d.is_dir())
        .collect()
}

/// The `DCIM` folder of the attached card whose volume id (the part of a group
/// key before the first `|`) is `volume_id`; `None` when that card is not
/// attached, so a different card at the same drive letter, or a backup drive
/// that has its own `DCIM`, is never taken for it.
pub fn card_dcim_for_volume(volume_id: &str) -> Option<PathBuf> {
    let cards = ('A'..='Z')
        .filter_map(|l| {
            let root = format!("{l}:\\");
            let dcim = PathBuf::from(&root).join("DCIM");
            dcim.is_dir().then(|| (dcim, volume_serial(&root).unwrap_or_else(|| l.to_string())))
        })
        .collect();
    dcim_for_volume_in(volume_id, cards)
}

/// The match behind [`card_dcim_for_volume`], on (DCIM folder, volume id)
/// pairs. Two drives with one id is ambiguous, so it finds neither.
fn dcim_for_volume_in(volume_id: &str, cards: Vec<(PathBuf, String)>) -> Option<PathBuf> {
    let mut hits = cards.into_iter().filter(|(_, id)| id.eq_ignore_ascii_case(volume_id));
    match (hits.next(), hits.next()) {
        (Some((dcim, _)), None) => Some(dcim),
        _ => None,
    }
}

/// Is `path` on the same drive as one of the card roots? A folder that cannot
/// be resolved is not on it (the caller has to refuse that separately).
pub fn on_card_volume(path: &Path, card_roots: &[PathBuf]) -> bool {
    use std::path::Component;
    let prefix = |p: &Path| match p.components().next() {
        Some(Component::Prefix(x)) => Some(x.as_os_str().to_ascii_lowercase()),
        _ => None,
    };
    let Some(mine) = fs::canonicalize(path).ok().and_then(|p| prefix(&p)) else { return false };
    card_roots.iter().filter_map(|r| fs::canonicalize(r).ok()).any(|r| prefix(&r).as_ref() == Some(&mine))
}

/// Remove from the card the photos that have an identical copy in `dest_dir`
/// and keep the rest. Removable media has no Recycle Bin, so this is
/// irreversible, and the only thing that makes it safe is the copy: each card
/// file is deleted only after a file with the same size and the same blake3 is
/// found in the destination, under its own name or a numbered one
/// (`IMG_0001-2.CR3`, from a name clash at import). Nothing else counts: a
/// folder that exists, a name that matches, a record that says "verified".
///
/// It only ever touches the card: a path must lie under one of `card_roots`
/// (the `DCIM` folders of the attached cards), or it is reported in
/// `not_on_card` and left alone. That keeps a stale list, a UI bug or the
/// user's own second backup, which also holds an identical copy, safe. And
/// nothing is attempted (`refused`) when the destination cannot be resolved or
/// lies inside a card, because then the "copy" would go with the card.
///
/// `missing` names the photos kept for want of a copy; `failed`, the ones that
/// have a copy but could not be removed from the card.
pub fn delete_verified_from_card(shots: &[Shot], dest_dir: &Path, card_roots: &[PathBuf]) -> CardDelete {
    use std::collections::HashSet;
    let mut out = CardDelete::default();
    let Some(dest_canon) = fs::canonicalize(dest_dir).ok() else {
        out.refused = Some(format!("The imported folder cannot be checked: {}", dest_dir.display()));
        return out;
    };
    let roots: Vec<PathBuf> = card_roots.iter().filter_map(|r| fs::canonicalize(r).ok()).collect();
    // Inside the card, or a folder that contains it (a whole drive): either way
    // the "copies" would go with the card.
    if roots.iter().any(|r| dest_canon.starts_with(r) || r.starts_with(&dest_canon)) {
        out.refused = Some("The imported folder is on the card itself, so it is not a copy.".to_string());
        return out;
    }
    let on_card = |p: &Path| fs::canonicalize(p).ok().is_some_and(|p| roots.iter().any(|r| p.starts_with(r)));
    let listing: HashSet<String> = fs::read_dir(&dest_canon)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_lowercase()).collect())
        .unwrap_or_default();
    for s in shots {
        let src = Path::new(&s.path);
        if !on_card(src) {
            out.not_on_card.push(s.filename.clone());
            continue;
        }
        let mut src_hash = None;
        let has_copy = (1..=MAX_SLOT).any(|n| {
            let name = slot_name(&s.filename, n);
            listing.contains(&name.to_lowercase())
                && matches!(slot_status(src, s.size, &mut src_hash, &dest_canon.join(&name)), Slot::Match)
        });
        if !has_copy {
            out.missing.push(s.filename.clone());
        } else if fs::remove_file(src).is_ok() {
            out.deleted += 1;
        } else {
            out.failed.push(s.filename.clone());
        }
    }
    out
}

/// Push a finished copy to the drive and give it the original's timestamp.
/// A flush that fails makes the copy a failure: swallowed, the read-back would
/// verify against the cache and call a photo safe that never reached the media.
/// A timestamp that cannot be set is ignored, silently (JW's ruling: the copy
/// still counts as copied and verified): the photo's content is what matters.
fn flush_and_stamp(writer: &fs::File, mtime: SystemTime) -> std::io::Result<()> {
    writer.sync_all()?;
    let _ = writer.set_modified(mtime);
    Ok(())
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
mod thumb_size_tests {
    use super::*;

    fn size_of_jpeg(jpeg: &[u8]) -> (u32, u32) {
        let img = image::load_from_memory(jpeg).unwrap();
        (img.width(), img.height())
    }

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-thumbsize-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A JPEG file whose EXIF says `orientation`: the image crate's JPEG with
    /// an APP1 (Exif) segment spliced in right after the start-of-image marker.
    fn jpeg_with_orientation(path: &Path, orientation: u16) -> String {
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(8, 8))
            .write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg)
            .unwrap();
        // Big-endian TIFF with one IFD of one entry: Orientation (0x0112), SHORT.
        let mut tiff = b"MM\0\x2A\0\0\0\x08\0\x01\x01\x12\0\x03\0\0\0\x01".to_vec();
        tiff.extend_from_slice(&orientation.to_be_bytes());
        tiff.extend_from_slice(&[0, 0, 0, 0, 0, 0]);
        let mut app1 = vec![0xFF, 0xE1];
        app1.extend_from_slice(&((2 + 6 + tiff.len()) as u16).to_be_bytes());
        app1.extend_from_slice(b"Exif\0\0");
        app1.extend_from_slice(&tiff);
        jpeg.splice(2..2, app1);
        fs::write(path, jpeg).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// A source smaller than `max_px` is written at its own size (a render for
    /// an album must not hand back a soft, enlarged copy); a larger one shrinks
    /// to `max_px` on its long edge, whichever edge is long.
    #[test]
    fn a_thumbnail_is_never_enlarged_but_still_shrinks() {
        let missing = scratch("sizes").join("no-such-file.jpg").to_string_lossy().into_owned();
        let size = |w: u32, h: u32, max_px: u32| {
            size_of_jpeg(&thumbnail_jpeg_from_rgb(&missing, image::RgbImage::new(w, h), max_px).unwrap())
        };
        assert_eq!(size(300, 200, 2048), (300, 200), "a small landscape source keeps its size");
        assert_eq!(size(200, 300, 2048), (200, 300), "a small portrait source keeps its size");
        assert_eq!(size(300, 200, 299), (299, 199), "a source one pixel over max_px shrinks");
        assert_eq!(size(1200, 500, 600), (600, 250), "a landscape source with only its long edge over max_px shrinks");
        assert_eq!(size(500, 1200, 600), (250, 600), "a portrait source with only its long edge over max_px shrinks");
        let _ = fs::remove_dir_all(Path::new(&missing).parent().unwrap());
    }

    /// The EXIF rotation still applies after the size guard: orientation 6
    /// swaps the two sides, for a source that was not resized and one that was.
    #[test]
    fn the_exif_orientation_is_still_applied() {
        let dir = scratch("orientation");
        let path = jpeg_with_orientation(&dir.join("turned.jpg"), 6);
        assert_eq!(orientation_of(Path::new(&path)), 6, "the test file carries orientation 6");
        let size = |w: u32, h: u32, max_px: u32| {
            size_of_jpeg(&thumbnail_jpeg_from_rgb(&path, image::RgbImage::new(w, h), max_px).unwrap())
        };
        assert_eq!(size(300, 200, 2048), (200, 300), "a small source is turned, not enlarged");
        assert_eq!(size(1200, 500, 600), (250, 600), "a large source is shrunk, then turned");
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
            filename: p.file_name().unwrap().to_string_lossy().into_owned(),
            captured: String::new(),
            epoch: 0,
            size: bytes.len() as u64,
            is_raw: true,
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        v.sort();
        v
    }

    /// A different photo already at the destination under the same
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

    /// Publishing must never replace a file that appeared
    /// after the name was chosen (another import into the same folder).
    #[test]
    fn publishing_never_replaces_an_existing_file() {
        let d = scratch("noreplace");
        let dest = d.join("IMG_0001.CR3");
        fs::write(&dest, b"the other import's photo").unwrap();
        let src = d.join("src.bin");
        fs::write(&src, b"mine").unwrap();
        let (tmp, _) = copy_to_temp(&src, &dest).unwrap();
        let r = commit_temp(&tmp, &dest);
        assert!(r.is_err(), "publishing onto an existing file must fail");
        assert_eq!(fs::read(&dest).unwrap(), b"the other import's photo", "untouched");
        assert!(!tmp.exists(), "temp cleaned up");
        fs::remove_dir_all(&d).ok();
    }

    /// ...and two imports running at once into one folder lose nothing.
    #[test]
    fn two_imports_into_one_folder_lose_nothing() {
        let dest = scratch("race-dest");
        let mut handles = Vec::new();
        for who in 0..2u8 {
            let dest = dest.clone();
            handles.push(std::thread::spawn(move || {
                let src = scratch(&format!("race-src{who}"));
                let shots: Vec<Shot> = (0..25)
                    .map(|i| shot(&src, &format!("IMG_{i:04}.CR3"), format!("card {who} frame {i}").as_bytes()))
                    .collect();
                let out = import_group(&format!("k{who}"), &shots, &dest, true, |_| {}, || {}).unwrap();
                fs::remove_dir_all(&src).ok();
                out
            }));
        }
        let outs: Vec<ImportOutcome> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        for o in &outs {
            assert!(o.verified, "every frame verified: {:?}", o.failures);
        }
        let mut bodies: Vec<String> = fs::read_dir(&dest)
            .unwrap()
            .map(|e| String::from_utf8(fs::read(e.unwrap().path()).unwrap()).unwrap())
            .collect();
        bodies.sort();
        bodies.dedup();
        assert_eq!(bodies.len(), 50, "all 50 distinct photos are on disk");
        fs::remove_dir_all(&dest).ok();
    }

    /// The leftover of an aborted older import (0 bytes, or the first
    /// part of this very file) is repaired in place.
    #[test]
    fn an_aborted_stub_is_repaired_in_place() {
        for stub in [&b""[..], &b"full pho"[..]] {
            let src = scratch("stub-src");
            let dest = scratch("stub-dest");
            fs::write(dest.join("IMG_0001.CR3"), stub).unwrap();
            let incoming = shot(&src, "IMG_0001.CR3", b"full photo bytes");
            let out = import_group("k", &[incoming], &dest, true, |_| {}, || {}).unwrap();
            assert!(out.verified, "{:?}", out.failures);
            assert_eq!(names(&dest), vec!["IMG_0001.CR3"], "no -2 next to a stub");
            assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), b"full photo bytes");
            fs::remove_dir_all(&src).ok();
            fs::remove_dir_all(&dest).ok();
        }
    }

    /// A RAW+JPEG pair takes one suffix for both files, so Y's JPEG
    /// never lands under X's raw's name.
    #[test]
    fn a_raw_jpeg_pair_shares_one_suffix() {
        let src = scratch("pair-src");
        let dest = scratch("pair-dest");
        fs::write(dest.join("IMG_0001.CR3"), b"X raw only").unwrap();
        let raw = shot(&src, "IMG_0001.CR3", b"Y raw");
        let mut jpg = shot(&src, "IMG_0001.JPG", b"Y jpeg");
        jpg.is_raw = false;
        let out = import_group("k", &[raw, jpg], &dest, true, |_| {}, || {}).unwrap();
        assert!(out.verified, "{:?}", out.failures);
        assert_eq!(names(&dest), vec!["IMG_0001-2.CR3", "IMG_0001-2.JPG", "IMG_0001.CR3"]);
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// A photo already imported under -2 is recognised even when the
    /// plain name has since been freed.
    #[test]
    fn an_earlier_numbered_copy_is_found_past_a_gap() {
        let src = scratch("gap-src");
        let dest = scratch("gap-dest");
        fs::write(dest.join("IMG_0001-2.CR3"), b"Y").unwrap();
        let incoming = shot(&src, "IMG_0001.CR3", b"Y");
        let out = import_group("k", &[incoming], &dest, true, |_| {}, || {}).unwrap();
        assert_eq!((out.copied, out.skipped), (0, 1));
        assert_eq!(names(&dest), vec!["IMG_0001-2.CR3"], "no duplicate at the plain name");
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// A destination file that cannot be read is a failure, not a
    /// reason to write a duplicate next to it.
    #[cfg(windows)]
    #[test]
    fn an_unreadable_destination_is_a_failure_not_a_duplicate() {
        use std::os::windows::fs::OpenOptionsExt;
        let src = scratch("lock-src");
        let dest = scratch("lock-dest");
        let locked = dest.join("IMG_0001.CR3");
        fs::write(&locked, b"same size!").unwrap();
        let _hold = fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&locked).unwrap();
        let incoming = shot(&src, "IMG_0001.CR3", b"same size!");
        let out = import_group("k", &[incoming], &dest, true, |_| {}, || {}).unwrap();
        assert!(!out.verified);
        assert_eq!(out.failures.len(), 1, "{:?}", out.failures);
        assert_eq!(names(&dest), vec!["IMG_0001.CR3"], "no -2 duplicate");
        drop(_hold);
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// Hashing an existing file is reported as "verify", not "copy".
    #[test]
    fn comparing_an_existing_file_reports_the_verify_phase() {
        let src = scratch("ph-src");
        let dest = scratch("ph-dest");
        fs::write(dest.join("IMG_0001.CR3"), b"same").unwrap();
        let incoming = shot(&src, "IMG_0001.CR3", b"same");
        let mut phases = Vec::new();
        import_group("k", &[incoming], &dest, false, |p| phases.push(p.phase), || {}).unwrap();
        assert!(phases.iter().any(|p| p == "verify"), "{phases:?}");
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// A stub that cannot be removed (held open by a viewer, read-only) is a
    /// failure for that frame. It must not send the import round the same slot
    /// for ever, and the frame must not be reported as verified.
    #[cfg(windows)]
    #[test]
    fn a_stub_that_cannot_be_removed_ends_the_import() {
        use std::os::windows::fs::OpenOptionsExt;
        let src = scratch("held-src");
        let dest = scratch("held-dest");
        let stub = dest.join("IMG_0001.CR3");
        fs::write(&stub, b"").unwrap();
        let _hold = fs::OpenOptions::new().read(true).write(true).share_mode(0).open(&stub).unwrap();
        let incoming = shot(&src, "IMG_0001.CR3", b"full photo bytes");
        let (tx, rx) = std::sync::mpsc::channel();
        let (d2, i2) = (dest.clone(), incoming);
        std::thread::spawn(move || {
            let out = import_group("k", &[i2], &d2, true, |_| {}, || {});
            let _ = tx.send(out.map(|o| (o.verified, o.failures.len())));
        });
        let got = rx.recv_timeout(std::time::Duration::from_secs(20)).expect("the import must end");
        assert_eq!(got.unwrap(), (false, 1), "one failed frame, not verified");
        // It failed because the stub could not be cleared, not for another reason.
        let again = import_group("k", &[shot(&src, "IMG_0001.CR3", b"full photo bytes")], &dest, true, |_| {}, || {}).unwrap();
        assert!(again.failures[0].contains("cannot clear"), "{:?}", again.failures);
        drop(_hold);
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// A raw-only folder next to a RAW+JPEG folder, same file numbers: each
    /// folder's files keep their own number, so no JPEG ends up beside the
    /// wrong raw.
    #[test]
    fn pairs_are_per_source_folder() {
        let src = scratch("folders-src");
        let dest = scratch("folders-dest");
        let a = shot(&src, "100CANON/IMG_0001.CR3", b"A raw");
        let b_raw = shot(&src, "101CANON/IMG_0001.CR3", b"B raw");
        let mut b_jpg = shot(&src, "101CANON/IMG_0001.JPG", b"B jpeg");
        b_jpg.is_raw = false;
        let out = import_group("k", &[a, b_raw, b_jpg], &dest, true, |_| {}, || {}).unwrap();
        assert!(out.verified, "{:?}", out.failures);
        assert_eq!(names(&dest), vec!["IMG_0001-2.CR3", "IMG_0001-2.JPG", "IMG_0001.CR3"]);
        assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), b"A raw");
        assert_eq!(fs::read(dest.join("IMG_0001-2.JPG")).unwrap(), b"B jpeg");
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// A destination deeper than MAX_PATH imports like any other: the publish
    /// step must address it the way std's own calls do.
    #[cfg(windows)]
    #[test]
    fn a_destination_path_over_260_characters_imports() {
        let src = scratch("long-src");
        let mut dest = scratch("long-dest");
        for i in 0..9 {
            dest.push(format!("a-folder-name-of-some-length-{i:02}"));
        }
        assert!(dest.to_string_lossy().len() > 260, "{}", dest.to_string_lossy().len());
        let incoming = shot(&src, "IMG_0001.CR3", b"long path photo");
        let out = import_group("k", &[incoming], &dest, true, |_| {}, || {}).unwrap();
        assert!(out.verified, "{:?}", out.failures);
        assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), b"long path photo");
        fs::remove_dir_all(&src).ok();
        let mut root = dest.clone();
        for _ in 0..9 {
            root.pop();
        }
        fs::remove_dir_all(&root).ok();
    }

    /// A folder sitting at a photo's name is a taken name, not a stub to clear.
    #[test]
    fn a_folder_at_the_photos_name_is_walked_past() {
        let src = scratch("dirname-src");
        let dest = scratch("dirname-dest");
        fs::create_dir(dest.join("IMG_0001.CR3")).unwrap();
        let incoming = shot(&src, "IMG_0001.CR3", b"photo");
        let out = import_group("k", &[incoming], &dest, true, |_| {}, || {}).unwrap();
        assert!(out.verified, "{:?}", out.failures);
        assert!(dest.join("IMG_0001.CR3").is_dir(), "the folder is untouched");
        assert_eq!(fs::read(dest.join("IMG_0001-2.CR3")).unwrap(), b"photo");
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }
}

#[cfg(test)]
mod card_delete_tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let nanos = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("sl-carddel-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn shot(dir: &Path, name: &str, bytes: &[u8]) -> Shot {
        let p = dir.join(name);
        fs::write(&p, bytes).unwrap();
        Shot {
            path: p.to_string_lossy().into_owned(),
            filename: name.to_string(),
            captured: String::new(),
            epoch: 0,
            size: bytes.len() as u64,
            is_raw: true,
        }
    }

    #[test]
    fn only_photos_with_an_identical_copy_are_deleted() {
        let card = scratch("card");
        let dest = scratch("dest");
        let a = shot(&card, "IMG_0001.CR3", b"first photo");
        let b = shot(&card, "IMG_0002.CR3", b"second photo");
        let c = shot(&card, "IMG_0003.CR3", b"third photo");
        fs::write(dest.join("IMG_0001.CR3"), b"first photo").unwrap();
        // Imported under a numbered name since two photos shared a name.
        fs::write(dest.join("IMG_0002-2.CR3"), b"second photo").unwrap();
        // Never imported.
        let r = delete_verified_from_card(&[a.clone(), b.clone(), c.clone()], &dest, &[card.clone()]);
        assert_eq!(r.deleted, 2);
        assert_eq!(r.missing, vec!["IMG_0003.CR3".to_string()]);
        assert!(!Path::new(&a.path).exists() && !Path::new(&b.path).exists(), "copied photos left the card");
        assert!(Path::new(&c.path).exists(), "the photo with no copy stays on the card");
        fs::remove_dir_all(&card).ok();
        fs::remove_dir_all(&dest).ok();
    }

    #[test]
    fn a_second_card_with_the_same_names_loses_nothing() {
        let card = scratch("card2");
        let dest = scratch("dest2");
        fs::write(dest.join("IMG_0001.CR3"), b"the first card's photo").unwrap();
        let other = shot(&card, "IMG_0001.CR3", b"a different card's photo");
        let r = delete_verified_from_card(&[other.clone()], &dest, &[card.clone()]);
        assert_eq!(r.deleted, 0);
        assert_eq!(r.missing, vec!["IMG_0001.CR3".to_string()]);
        assert!(Path::new(&other.path).exists());
        fs::remove_dir_all(&card).ok();
        fs::remove_dir_all(&dest).ok();
    }

    #[test]
    fn an_empty_or_missing_destination_deletes_nothing() {
        let card = scratch("card3");
        let dest = scratch("dest3");
        let a = shot(&card, "IMG_0001.CR3", b"photo");
        assert_eq!(delete_verified_from_card(&[a.clone()], &dest, &[card.clone()]).deleted, 0, "relinked to an empty folder");
        assert_eq!(delete_verified_from_card(&[a.clone()], &dest.join("gone"), &[card.clone()]).deleted, 0, "folder missing");
        assert!(Path::new(&a.path).exists());
        fs::remove_dir_all(&card).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// Delete from card only ever touches the card. A backup the user kept on
    /// purpose holds an identical copy too, and must survive a stale or wrong list.
    #[test]
    fn a_duplicate_that_is_not_on_a_card_is_left_alone() {
        let card = scratch("bk-card");
        let backup = scratch("bk-backup");
        let dest = scratch("bk-dest");
        let on_card = shot(&card, "IMG_0001.CR3", b"photo one");
        let in_backup = shot(&backup, "IMG_0001.CR3", b"photo one");
        fs::write(dest.join("IMG_0001.CR3"), b"photo one").unwrap();
        let r = delete_verified_from_card(&[in_backup.clone(), on_card.clone()], &dest, &[card.clone()]);
        assert_eq!(r.deleted, 1, "only the card's file: {r:?}");
        assert_eq!(r.not_on_card, vec!["IMG_0001.CR3".to_string()]);
        assert!(Path::new(&in_backup.path).exists(), "the backup stays");
        assert!(!Path::new(&on_card.path).exists());
        fs::remove_dir_all(&card).ok();
        fs::remove_dir_all(&backup).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// A path that is not on the card at all, the library's own copy, would
    /// "verify" against itself. It must never be deleted.
    #[test]
    fn a_path_inside_the_imported_folder_is_never_deleted() {
        let dest = scratch("self");
        let card = scratch("selfcard");
        let copy = shot(&dest, "IMG_0001.CR3", b"the only copy");
        let r = delete_verified_from_card(&[copy.clone()], &dest, &[card.clone()]);
        assert_eq!(r.deleted, 0, "{r:?}");
        assert_eq!(r.not_on_card, vec!["IMG_0001.CR3".to_string()]);
        assert_eq!(fs::read(&copy.path).unwrap(), b"the only copy");
        // Also by a different spelling of the same path.
        let alt = Shot { path: format!("{}/./IMG_0001.CR3", dest.to_string_lossy()), ..copy.clone() };
        assert_eq!(delete_verified_from_card(&[alt], &dest, &[card.clone()]).deleted, 0);
        // Even if the destination itself were listed as a card.
        assert_eq!(delete_verified_from_card(&[copy.clone()], &dest, &[dest.clone()]).deleted, 0);
        assert!(Path::new(&copy.path).exists());
        fs::remove_dir_all(&dest).ok();
    }

    /// The copies must not be on the card that is about to be wiped: a
    /// destination under the card, or one that cannot be resolved, deletes nothing.
    #[test]
    fn a_destination_on_the_card_or_unresolvable_deletes_nothing() {
        let card = scratch("dc-card");
        let a = shot(&card, "IMG_0001.CR3", b"photo");
        let on_card_dest = card.join("101CANON");
        fs::create_dir_all(&on_card_dest).unwrap();
        fs::write(on_card_dest.join("IMG_0001.CR3"), b"photo").unwrap();
        let r = delete_verified_from_card(&[a.clone()], &on_card_dest, &[card.clone()]);
        assert_eq!(r.deleted, 0, "{r:?}");
        assert!(r.refused.is_some(), "{r:?}");
        let r = delete_verified_from_card(&[a.clone()], &card.join("no-such-folder"), &[card.clone()]);
        assert_eq!((r.deleted, r.refused.is_some()), (0, true), "{r:?}");
        assert!(Path::new(&a.path).exists());
        fs::remove_dir_all(&card).ok();
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_on_the_cards_drive_is_on_the_card_volume() {
        let here = scratch("vol");
        fs::create_dir_all(here.join("DCIM")).unwrap();
        let roots = vec![here.join("DCIM")];
        assert!(on_card_volume(&here, &roots), "same drive as a card root");
        assert!(!on_card_volume(Path::new("Z:\\nowhere"), &roots), "a path that cannot be resolved is not on it");
        assert!(!on_card_volume(&here, &[]), "no cards, no card volume");
        fs::remove_dir_all(&here).ok();
    }

    #[test]
    fn the_card_is_found_by_its_volume_id_and_only_by_it() {
        let cards = vec![
            (PathBuf::from("E:\\DCIM"), "AAAA-1111".to_string()),
            (PathBuf::from("F:\\DCIM"), "BBBB-2222".to_string()),
        ];
        assert_eq!(dcim_for_volume_in("bbbb-2222", cards.clone()), Some(PathBuf::from("F:\\DCIM")), "case does not matter");
        assert_eq!(dcim_for_volume_in("CCCC-3333", cards.clone()), None, "a card that is not attached");
        let twins = vec![(PathBuf::from("E:\\DCIM"), "AAAA".to_string()), (PathBuf::from("F:\\DCIM"), "AAAA".to_string())];
        assert_eq!(dcim_for_volume_in("AAAA", twins), None, "two drives with one id: refuse rather than guess");
    }

    /// The imported folder may not be the card, inside it, or a folder that
    /// contains it (a whole drive): in each case the card's files are among
    /// "copies" that go with the card.
    #[test]
    fn a_destination_that_is_or_contains_the_card_deletes_nothing() {
        let card = scratch("dc2-card");
        let a = shot(&card, "IMG_0001.CR3", b"photo");
        let spellings: Vec<(&str, PathBuf)> = vec![
            ("the card folder itself", card.clone()),
            ("its parent", card.parent().unwrap().to_path_buf()),
            ("another spelling", PathBuf::from(card.to_string_lossy().to_uppercase())),
        ];
        for (what, dest) in spellings {
            let r = delete_verified_from_card(&[a.clone()], &dest, &[card.clone()]);
            assert_eq!(r.deleted, 0, "{what}: {r:?}");
            assert!(r.refused.is_some(), "{what}: {r:?}");
            assert!(Path::new(&a.path).exists(), "{what}");
        }
        fs::remove_dir_all(&card).ok();
    }

    /// A file that cannot be removed is reported, not counted as deleted.
    #[cfg(windows)]
    #[test]
    fn a_card_file_that_cannot_be_removed_is_reported() {
        use std::os::windows::fs::OpenOptionsExt;
        let card = scratch("card4");
        let dest = scratch("dest4");
        let a = shot(&card, "IMG_0001.CR3", b"photo");
        fs::write(dest.join("IMG_0001.CR3"), b"photo").unwrap();
        let _hold = fs::OpenOptions::new().read(true).share_mode(1).open(&a.path).unwrap();
        let r = delete_verified_from_card(&[a.clone()], &dest, &[card.clone()]);
        assert_eq!((r.deleted, r.failed.clone()), (0, vec!["IMG_0001.CR3".to_string()]), "{r:?}");
        drop(_hold);
        fs::remove_dir_all(&card).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// A flush that fails makes the copy fail. A read-only handle cannot be
    /// flushed, so it stands in for a drive that errors.
    #[cfg(windows)]
    #[test]
    fn a_failed_flush_is_an_error() {
        let d = scratch("flush");
        let p = d.join("f.bin");
        fs::write(&p, b"x").unwrap();
        let ro = fs::File::open(&p).unwrap();
        assert!(flush_and_stamp(&ro, SystemTime::now()).is_err());
        let rw = fs::OpenOptions::new().write(true).open(&p).unwrap();
        assert!(flush_and_stamp(&rw, SystemTime::now()).is_ok());
        fs::remove_dir_all(&d).ok();
    }

    /// A timestamp that cannot be set is ignored: the copy still succeeds.
    /// A handle opened for data writes only (no right to change attributes)
    /// flushes fine but cannot be stamped.
    #[cfg(windows)]
    #[test]
    fn a_failed_stamp_is_ignored() {
        use std::os::windows::fs::OpenOptionsExt;
        let d = scratch("stamp");
        let p = d.join("f.bin");
        fs::write(&p, b"x").unwrap();
        let data_only = fs::OpenOptions::new().access_mode(0x2).open(&p).unwrap(); // FILE_WRITE_DATA
        let stamp = SystemTime::now() - std::time::Duration::from_secs(86_400);
        assert!(data_only.set_modified(stamp).is_err(), "the test handle really cannot be stamped");
        assert!(data_only.sync_all().is_ok(), "...and can be flushed");
        assert!(flush_and_stamp(&data_only, stamp).is_ok(), "a stamp failure must not fail the copy");
        fs::remove_dir_all(&d).ok();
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
