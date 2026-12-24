//! Storylight ingest — source-device scanning, event grouping, and verified import.
//!
//! Design rule: **Storylight never writes to a source card.** All state (group
//! names, import history) lives app-side, keyed by volume + group anchor.

pub mod afpoint;
pub mod capture;
pub mod contentkey;
pub mod copycheck;
pub mod deepcache;
pub mod dest;
pub mod diskfree;
pub mod evictlog;
pub mod export_file;
pub mod localdata;
pub mod location;
pub mod place;
pub mod multiexp;
pub mod password;
pub mod pathkey;
pub mod rawwhite;
pub mod rendered;

use std::collections::{BTreeMap, BTreeSet};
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

    // Flushed to disk before the rename: after a power cut the target is the old file or the
    // whole new one, not a zero-filled file that replaced a sidecar of Lightroom's.
    let written = std::fs::File::create(&tmp).and_then(|mut f| {
        use std::io::Write;
        f.write_all(bytes)?;
        f.sync_all()
    });
    if let Err(e) = written {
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
/// What else a camera writes that is the photographer's: copied with their event, like video, and not
/// catalogued (the Library does not read them): a Canon R5's HDR PQ stills (`hif`, and the standard `heif`
/// and `heic`), its raw video (`crm`) and voice memos (`wav`). Before, they were dropped from the scan with
/// no trace, and the event still showed verified, so Delete from card lost them (#295).
pub const ALONG_EXTS: &[&str] = &["hif", "heif", "heic", "crm", "wav"];

fn is_media(ext: &str) -> bool {
    RAW_EXTS.contains(&ext) || IMG_EXTS.contains(&ext) || VIDEO_EXTS.contains(&ext) || ALONG_EXTS.contains(&ext)
}

/// Files a camera or card keeps for itself (video thumbnails, clip catalogues, system litter): not the
/// photographer's, so not reported as left behind.
const HOUSEKEEPING_EXTS: &[&str] = &["thm", "ctg", "bim", "db", "ini", "tmp"];

/// A file on the card that is not imported and not copied along (#295): named so it can be shown.
#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub struct SkippedFile {
    pub name: String,
    pub path: String,
    pub size: u64,
}

/// Every file under the card's `DCIM` (the root when there is none) that is neither media nor
/// housekeeping: the ones an import leaves on the card without a word. Sorted by path.
pub fn scan_skipped(root: &str) -> Vec<SkippedFile> {
    let start_dir = {
        let d = PathBuf::from(root).join("DCIM");
        if d.is_dir() {
            d
        } else {
            PathBuf::from(root)
        }
    };
    let mut out: Vec<SkippedFile> = walkdir::WalkDir::new(&start_dir)
        .into_iter()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_file())
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            // A dotfile is the operating system's litter, not the camera's.
            if name.starts_with('.') {
                return None;
            }
            let ext = ext_of(e.path()).unwrap_or_default();
            if is_media(&ext) || HOUSEKEEPING_EXTS.contains(&ext.as_str()) {
                return None;
            }
            Some(SkippedFile { name, path: e.path().to_string_lossy().into_owned(), size: e.metadata().map(|m| m.len()).unwrap_or(0) })
        })
        .collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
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

/// A volume's label and serial number as the app has always spelled them (the label as typed, the serial
/// as `vol` prints it: `1234-ABCD`), read with one call to Windows (#294). It used to run `cmd /C vol`
/// twice per card: two console windows flashed per card in the release build, and the English-only text
/// was parsed (a localized Windows gave a sentence for the label and no serial, so the volume id fell back
/// to the drive letter and the same card under another letter looked never imported). Event keys hold the
/// serial, so its spelling must not change.
#[derive(Debug, PartialEq, Eq)]
struct VolumeInfo {
    label: Option<String>,
    serial: String,
}

/// `vol`'s spelling of a serial number: the high and low words in hex, upper case.
fn serial_text(serial: u32) -> String {
    format!("{:04X}-{:04X}", serial >> 16, serial & 0xFFFF)
}

#[cfg(windows)]
fn volume_info(root: &str) -> Option<VolumeInfo> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
    let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    let mut label = [0u16; 261];
    let mut serial = 0u32;
    // SAFETY: `wide` is NUL-terminated and outlives the call; the buffers are the sizes the call is told.
    unsafe { GetVolumeInformationW(PCWSTR(wide.as_ptr()), Some(&mut label), Some(&mut serial as *mut u32), None, None, None) }.ok()?;
    let end = label.iter().position(|&c| c == 0).unwrap_or(label.len());
    let label = String::from_utf16_lossy(&label[..end]).trim().to_string();
    Some(VolumeInfo { label: (!label.is_empty()).then_some(label), serial: serial_text(serial) })
}

#[cfg(not(windows))]
fn volume_info(_root: &str) -> Option<VolumeInfo> {
    None
}

fn volume_label(root: &str) -> Option<String> {
    volume_info(root)?.label
}

fn volume_serial(root: &str) -> Option<String> {
    volume_info(root).map(|v| v.serial)
}

// ---------------------------------------------------------------- card time

/// What the zone says about a naive local time: its one offset from UTC (seconds, east positive), the earlier of two (the hour the
/// clocks repeat), or nothing (the hour the clocks skip).
enum ZoneAt {
    Single(i64),
    Earlier(i64),
    Gap,
}

/// The true UTC epoch of a file on a FAT or exFAT volume (#796). Those file systems keep the NAIVE local time the camera wrote, and
/// Windows turns it into UTC with the CURRENT offset, not the offset of the file's date, so the same file reads an hour apart
/// before and after the clocks change. The naive time is what Windows read plus that current offset; the true epoch is that naive
/// time put through the offset of ITS date, which is what the camera's clock meant (and what the import saw, so a record made
/// before the change still matches). In the repeated hour, the earlier; in the skipped hour, which no camera wrote, the current
/// offset.
fn fat_true_epoch(read_epoch: i64, current_offset: i64, zone_at: impl Fn(i64) -> ZoneAt) -> i64 {
    let naive = read_epoch + current_offset;
    match zone_at(naive) {
        ZoneAt::Single(off) | ZoneAt::Earlier(off) => naive - off,
        ZoneAt::Gap => naive - current_offset,
    }
}

/// `fat_true_epoch` with this machine's zone.
fn fat_true_epoch_here(read_epoch: i64) -> i64 {
    use chrono::{LocalResult, TimeZone};
    let current_offset = Local::now().offset().local_minus_utc() as i64;
    fat_true_epoch(read_epoch, current_offset, |naive| {
        let Some(nd) = DateTime::from_timestamp(naive, 0).map(|d| d.naive_utc()) else { return ZoneAt::Gap };
        match Local.from_local_datetime(&nd) {
            LocalResult::Single(d) => ZoneAt::Single(d.offset().local_minus_utc() as i64),
            LocalResult::Ambiguous(first, _) => ZoneAt::Earlier(first.offset().local_minus_utc() as i64),
            LocalResult::None => ZoneAt::Gap,
        }
    })
}

/// The time of a file on a card as an event sees it: its true UTC epoch and the local time the camera wrote ("%Y-%m-%d %H:%M:%S").
/// EVERY read of a card file's modified time for an event, its key, its labels, its folder date and the stamp a copy keeps goes
/// through here. A file system that keeps UTC (NTFS, a folder on a disk) is as the OS reports it.
fn card_time(modified: SystemTime, fat: bool) -> (i64, String) {
    let read = DateTime::<Local>::from(modified);
    if !fat {
        return (read.timestamp(), read.naive_local().format("%Y-%m-%d %H:%M:%S").to_string());
    }
    let current_offset = Local::now().offset().local_minus_utc() as i64;
    let naive = DateTime::from_timestamp(read.timestamp() + current_offset, 0).map(|d| d.naive_utc()).unwrap_or_default();
    (fat_true_epoch_here(read.timestamp()), naive.format("%Y-%m-%d %H:%M:%S").to_string())
}

/// A copy keeps the original's timestamp: the true one, so a file copied from a FAT card after the clocks changed is stamped as the
/// camera meant it, not an hour off.
fn card_system_time(modified: SystemTime, fat: bool) -> SystemTime {
    if !fat {
        return modified;
    }
    let (epoch, _) = card_time(modified, true);
    if epoch >= 0 {
        SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(epoch as u64)
    } else {
        modified
    }
}

/// Whether the volume a path is on is FAT, FAT32 or exFAT. Read once per volume: a copy asks for every file.
fn on_fat_volume(path: &Path) -> bool {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static KNOWN: OnceLock<Mutex<HashMap<String, bool>>> = OnceLock::new();
    let root = match path.components().next() {
        Some(std::path::Component::Prefix(p)) => format!("{}\\", p.as_os_str().to_string_lossy()),
        _ => return false,
    };
    let known = KNOWN.get_or_init(Default::default);
    if let Some(&fat) = known.lock().unwrap_or_else(|e| e.into_inner()).get(&root) {
        return fat;
    }
    let fat = volume_fs_name(&root).is_some_and(|n| matches!(n.to_ascii_uppercase().as_str(), "FAT" | "FAT32" | "EXFAT"));
    known.lock().unwrap_or_else(|e| e.into_inner()).insert(root, fat);
    fat
}

#[cfg(windows)]
fn volume_fs_name(root: &str) -> Option<String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
    let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    let mut fs_name = [0u16; 64];
    // SAFETY: `wide` is NUL-terminated and outlives the call; the buffer is the size the call is told.
    unsafe { GetVolumeInformationW(PCWSTR(wide.as_ptr()), None, None, None, None, Some(&mut fs_name)) }.ok()?;
    let end = fs_name.iter().position(|&c| c == 0).unwrap_or(fs_name.len());
    Some(String::from_utf16_lossy(&fs_name[..end]))
}

#[cfg(not(windows))]
fn volume_fs_name(_root: &str) -> Option<String> {
    None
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

    // A FAT or exFAT card keeps the camera's naive local time; every read of it goes through `card_time` (#796).
    let fat = on_fat_volume(Path::new(root));
    let mut shots: Vec<Shot> = entries
        .par_iter()
        .filter_map(|p| {
            let md = fs::metadata(p).ok()?;
            let (epoch, captured) = card_time(md.modified().ok()?, fat);
            let ext = ext_of(p).unwrap_or_default();
            Some(Shot {
                path: p.to_string_lossy().into_owned(),
                filename: p.file_name()?.to_string_lossy().into_owned(),
                captured,
                epoch,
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

/// A thumbnail as JPEG bytes, shrunk from a JPEG the camera embedded in the raw
/// (correctly rendered, and nothing is demosaiced). A CR3 asked for at most
/// [`CR3_PRVW_PX`] reads its ~1620 x 1080 PRVW JPEG ([`cr3_prvw_jpeg`]); every
/// other raw and size, and a CR3 whose PRVW is missing or won't decode, reads
/// rawler's choice, which for a CR3 is the full-size (~45 MP) preview. A
/// JPEG/PNG/TIFF is the image itself. The long edge is at most `max_px`: a
/// smaller source is returned at its own size, never enlarged.
///
/// `rawler` has been seen to PANIC (not return `Err`) on a raw file with
/// unusual embedded-thumbnail metadata (`index out of bounds` deep in its DNG
/// decoder). A panic unwinds straight past ordinary `Result` handling, so
/// every caller of this function — the thumb:// protocol, collection
/// scanning — would otherwise need its own `catch_unwind` to avoid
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
/// first, so a library full of files `rawler` panics on would flood the log
/// with identical `index out of bounds` traces for failures we already handle.
/// Panics from anywhere else still print exactly as before — this only mutes
/// the ones a `PanicQuiet` guard is actively expecting.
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
    raw_header_check(p).unwrap_or(false)
}

/// [`looks_like_raw`], but a file that cannot be opened or read is an `Err`, not "not a raw": a lock,
/// an offline placeholder or a flaky card read says nothing about the file's header (#261).
pub fn raw_header_check(p: &Path) -> std::io::Result<bool> {
    let mut hdr = [0u8; 16];
    let n = std::fs::File::open(p).and_then(|mut f| std::io::Read::read(&mut f, &mut hdr))?;
    Ok(is_raw_header(&hdr[..n]))
}

/// Do these first bytes of a file start a raw container? A TIFF byte-order mark ("II"/"MM": CR2, NEF, ARW, DNG, ORF,
/// RW2, PEF, ...), an ISO-BMFF "ftyp" box at byte 4 (CR3), or Fujifilm's "FUJIFILMCCD-RAW" at byte 0 (RAF, #413).
/// The one place the check lives: the pipeline's decode and the tools call it through [`looks_like_raw`].
pub fn is_raw_header(hdr: &[u8]) -> bool {
    hdr.len() >= 12 && (hdr.starts_with(b"II") || hdr.starts_with(b"MM") || &hdr[4..8] == b"ftyp" || hdr.starts_with(b"FUJIFILMCCD-RAW"))
}

/// A decode that failed because the file could not be read (open or read error), not because of what
/// is in it: the same file may decode a moment later. A caller that records "undecodable" must not
/// record this (#261); [`is_read_failure`] tells it from the rest.
#[derive(Debug)]
pub struct ReadFailed(pub String);

impl std::fmt::Display for ReadFailed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ReadFailed {}

/// Is this decode error a [`ReadFailed`]?
pub fn is_read_failure(e: &anyhow::Error) -> bool {
    e.downcast_ref::<ReadFailed>().is_some()
}

/// `image::open`, with a file that could not be read as a [`ReadFailed`].
fn open_image(p: &Path) -> Result<image::DynamicImage> {
    image::open(p).map_err(|e| match e {
        image::ImageError::IoError(io) => anyhow::Error::new(ReadFailed(format!("could not read {}: {io}", p.display()))),
        other => other.into(),
    })
}

fn thumbnail_jpeg_inner(path: &str, max_px: u32) -> Result<Vec<u8>> {
    let p = Path::new(path);
    let ext = ext_of(p).unwrap_or_default();

    let rgb = if RAW_EXTS.contains(&ext.as_str()) {
        match raw_header_check(p) {
            Ok(true) => {}
            Ok(false) => anyhow::bail!("unrecognizable or corrupt raw header (refusing to decode {path})"),
            Err(e) => return Err(anyhow::Error::new(ReadFailed(format!("could not read {path}: {e}")))),
        }
        let prvw = if ext == "cr3" && max_px <= CR3_PRVW_PX { cr3_prvw_rgb(p, max_px) } else { None };
        match prvw {
            Some(rgb) => rgb,
            None => {
                let thumb = rawler::analyze::extract_thumbnail_pixels(p, &Default::default())
                    .map_err(|e| anyhow::anyhow!("thumbnail failed: {e:?}"))?
                    .into_rgb8();
                // A DNG's thumbnail is its IFD0 reduced image (120 px on a merged picture, 256 on Lightroom's): asked for
                // more than that, scaling it up is a smear (#723). Its preview sub-IFD is the bigger picture.
                if ext == "dng" && thumb.width().max(thumb.height()) < max_px {
                    match rawler::analyze::extract_preview_pixels(p, &Default::default()).map(|d| d.into_rgb8()) {
                        Ok(big) if big.width().max(big.height()) > thumb.width().max(thumb.height()) => big,
                        _ => thumb,
                    }
                } else {
                    thumb
                }
            }
        }
    } else if IMG_EXTS.contains(&ext.as_str()) {
        // `into_rgb8`, not `to_rgb8`: a decoded 45 MP JPEG already is an RGB8 image, and `to_rgb8` would copy it (#296).
        open_image(p)?.into_rgb8()
    } else {
        anyhow::bail!("no thumbnail available for .{ext}");
    };
    thumbnail_jpeg_from_rgb(path, rgb, max_px)
}

/// The long edge of the JPEG in a CR3's PRVW box (1620 x 1080 on an R5).
const CR3_PRVW_PX: u32 = 1620;

/// The uuid of the top-level CR3 box that holds the PRVW box.
const CR3_PREVIEW_UUID: [u8; 16] = [0xea, 0xf4, 0x2b, 0x5e, 0x1c, 0x98, 0x4b, 0x88, 0xb9, 0xfb, 0xb7, 0xdc, 0x40, 0x6e, 0x4d, 0x16];

/// A CR3's PRVW JPEG decoded (unrotated), when it is there, decodes, and has a
/// long edge of at least `max_px`; otherwise `None`, and the caller reads the
/// full-size preview instead.
fn cr3_prvw_rgb(p: &Path, max_px: u32) -> Option<image::RgbImage> {
    let jpeg = cr3_prvw_jpeg(p).ok()??;
    let rgb = image::load_from_memory_with_format(&jpeg, image::ImageFormat::Jpeg).ok()?.into_rgb8();
    (rgb.width().max(rgb.height()) >= max_px).then_some(rgb)
}

/// The JPEG bytes of a CR3's PRVW box: `uuid eaf42b5e-...` at the top level of
/// the file, then 8 bytes, then `PRVW`, whose body is 16 bytes (width and
/// height at 6 and 8, the JPEG's length at 12, big-endian) and the JPEG.
/// Reads box headers only and seeks past everything else (the 45 MB `mdat`
/// included). `Ok(None)` when the file has no such box. Every size is checked
/// against the box holding it, and the outermost against the file's length,
/// so a corrupt file is an `Err`, never a read past the end or an allocation
/// larger than the file.
fn cr3_prvw_jpeg(p: &Path) -> Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut f = fs::File::open(p)?;
    let len = f.metadata()?.len();
    let mut at = 0;
    while let Some((kind, body, end)) = bmff_box_at(&mut f, at, len)? {
        if &kind == b"uuid" && end - body >= 16 {
            let mut id = [0u8; 16];
            f.read_exact(&mut id)?;
            if id == CR3_PREVIEW_UUID {
                let mut inner = body + 16 + 8;
                while let Some((kind, body, next)) = bmff_box_at(&mut f, inner, end)? {
                    if &kind == b"PRVW" {
                        let mut head = [0u8; 16];
                        anyhow::ensure!(next - body >= 16, "PRVW box too short for its header");
                        f.read_exact(&mut head)?;
                        let size = u32::from_be_bytes([head[12], head[13], head[14], head[15]]) as u64;
                        anyhow::ensure!(size <= next - body - 16, "PRVW JPEG length {size} runs past its box");
                        let mut jpeg = vec![0u8; size as usize];
                        f.read_exact(&mut jpeg)?;
                        anyhow::ensure!(jpeg.starts_with(&[0xFF, 0xD8]), "PRVW holds no JPEG");
                        return Ok(Some(jpeg));
                    }
                    inner = next;
                }
                return Ok(None);
            }
        }
        at = end;
    }
    Ok(None)
}

/// The ISO-BMFF box header at `at`, in a parent that ends at `end`: its type,
/// where its body starts, and where it ends. The file is left at the body.
/// `Ok(None)` when no header fits before `end`; `Err` for a box that runs past
/// its parent.
fn bmff_box_at(f: &mut fs::File, at: u64, end: u64) -> Result<Option<([u8; 4], u64, u64)>> {
    use std::io::{Read, Seek, SeekFrom};
    if end.saturating_sub(at) < 8 {
        return Ok(None);
    }
    f.seek(SeekFrom::Start(at))?;
    let mut h = [0u8; 8];
    f.read_exact(&mut h)?;
    let kind = [h[4], h[5], h[6], h[7]];
    let (size, body) = match u32::from_be_bytes([h[0], h[1], h[2], h[3]]) {
        0 => (end - at, at + 8),
        1 => {
            let mut big = [0u8; 8];
            f.read_exact(&mut big)?;
            (u64::from_be_bytes(big), at + 16)
        }
        n => (n as u64, at + 8),
    };
    anyhow::ensure!(
        size >= body - at && size <= end - at,
        "box {} at {at} (size {size}) runs past its parent",
        String::from_utf8_lossy(&kind)
    );
    Ok(Some((kind, body, at + size)))
}

/// The thumbnail JPEG for `path`, made from its already-decoded (unrotated)
/// preview, so a caller that has the pixels for another reason doesn't decode
/// the file again (#165). Shrinks first, then applies the EXIF orientation, so
/// only the small image is rotated. Never enlarges: a preview whose long edge
/// is at most `max_px` keeps its own size (`DynamicImage::thumbnail` would
/// scale it up to `max_px`).
pub fn thumbnail_jpeg_from_rgb(path: &str, rgb: image::RgbImage, max_px: u32) -> Result<Vec<u8>> {
    let _span = storylight_flight::span("thumbnail.jpeg", "decode"); // the flight recorder (#763)
    let img = image::DynamicImage::ImageRgb8(rgb);
    let img = if img.width().max(img.height()) > max_px { img.thumbnail(max_px, max_px) } else { img };
    let img = match orientation_of(Path::new(path)) {
        1 => img,
        o => image::DynamicImage::ImageRgb8(orient(img.into_rgb8(), o)),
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
    let (rgb, orientation) = unoriented_preview_rgb(path)?;
    let rgb = shrink_then_orient(rgb, orientation, MAX_PREVIEW_PX);
    let rgba = image::DynamicImage::ImageRgb8(rgb).into_rgba8();
    let (w, h) = (rgba.width(), rgba.height());
    Ok((rgba.into_raw(), w, h))
}

/// Cap the preview to a screen-sensible size. The embedded JPEG is full-res
/// (a CR3 is ~45 MP = a 179 MB RGBA texture); uploading that per open thrashed
/// a RAM-limited machine into a lockup. ~2048 px is sharper than any viewport
/// and ~11 MB — the full render (still sharper) swaps in a moment later.
const MAX_PREVIEW_PX: u32 = 2048;

/// `rgb` (as the camera stored it) shrunk to at most `max` px on its long side, then turned upright for EXIF
/// `orientation` (any of the 8). Shrinking first turns the 45 MP image's
/// second ~134 MB buffer and its 100-250 ms into a 2048 px one's few milliseconds (#345); the result is the picture
/// the other order gives, to resampling rounding.
fn shrink_then_orient(rgb: image::RgbImage, orientation: u32, max: u32) -> image::RgbImage {
    let small = if rgb.width().max(rgb.height()) > max {
        image::DynamicImage::ImageRgb8(rgb).thumbnail(max, max).into_rgb8()
    } else {
        rgb
    };
    orient(small, orientation)
}

/// `rgb` turned upright for EXIF `orientation`, all 8 tags (the one helper every thumbnail, preview and crop goes through, #IMP-39):
/// 2 mirrors left-right, 3 turns half a way round, 4 mirrors top-bottom, 5 transposes (mirror, then 90 degrees anticlockwise), 6 turns
/// 90 degrees clockwise, 7 transverses (mirror, then 90 degrees clockwise), 8 turns 90 degrees anticlockwise; anything else is left.
pub fn orient(rgb: image::RgbImage, orientation: u32) -> image::RgbImage {
    use image::imageops;
    match orientation {
        2 => imageops::flip_horizontal(&rgb),
        3 => imageops::rotate180(&rgb),
        4 => imageops::flip_vertical(&rgb),
        5 => imageops::rotate270(&imageops::flip_horizontal(&rgb)),
        6 => imageops::rotate90(&rgb),
        7 => imageops::rotate90(&imageops::flip_horizontal(&rgb)),
        8 => imageops::rotate270(&rgb),
        _ => rgb,
    }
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
        let (crop, dims, corner) = preview_crop_rgb(&path, cx, cy, size)?;
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(crop).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)?;
        Ok((out, dims, corner))
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(run)) {
        Ok(result) => result,
        Err(_) => anyhow::bail!("preview extract panicked (corrupt or unusual raw metadata)"),
    }
}

/// The 100% crop of an already decoded preview: a square of `size` px centred at
/// (`cx`, `cy`) as fractions of the frame, clamped to stay inside it, as JPEG bytes,
/// with the frame's size and the crop's top-left corner (what [`preview_crop_jpeg`]
/// returns, from a preview a caller holds: Winnow's press-and-hold zoom, #579).
pub fn crop_jpeg(rgb: &image::RgbImage, cx: f32, cy: f32, size: u32) -> Result<(Vec<u8>, (u32, u32), (u32, u32))> {
    let (crop, dims, corner) = crop_rgb(rgb, cx, cy, size);
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(crop).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)?;
    Ok((out, dims, corner))
}

/// [`crop_jpeg`]'s crop as pixels: the square, the frame's size and the square's top-left
/// corner. Several crops of the same fractions from different frames can then be laid
/// side by side (`crop_get` with `filenames`, #623).
pub fn crop_rgb(rgb: &image::RgbImage, cx: f32, cy: f32, size: u32) -> (image::RgbImage, (u32, u32), (u32, u32)) {
    let (w, h) = (rgb.width(), rgb.height());
    // Not `clamp`: it panics when a tiny image is under the 64 px floor.
    let side = size.max(64).min(w.min(h));
    let left = ((cx.clamp(0.0, 1.0) * w as f32) as i64 - side as i64 / 2).clamp(0, (w - side) as i64) as u32;
    let top = ((cy.clamp(0.0, 1.0) * h as f32) as i64 - side as i64 / 2).clamp(0, (h - side) as i64) as u32;
    let crop = image::imageops::crop_imm(rgb, left, top, side, side).to_image();
    (crop, (w, h), (left, top))
}

/// [`crop_rgb`] of a frame's full-size embedded preview, with the square cut out of the picture as the camera stored it
/// and only the crop turned upright, not the whole 45 MP frame first (#345): the same pixels, the same frame size and
/// corner (both in the upright frame), and a ~134 MB buffer and 100-250 ms less on a portrait frame.
pub fn preview_crop_rgb(path: &str, cx: f32, cy: f32, size: u32) -> Result<(image::RgbImage, (u32, u32), (u32, u32))> {
    let (rgb, orientation) = unoriented_preview_rgb(path)?;
    Ok(crop_oriented(&rgb, orientation, cx, cy, size))
}

/// [`crop_rgb`] of `rgb` after it is turned upright for EXIF `orientation`, but cutting before turning: the square's
/// place in the upright frame is worked out as `crop_rgb` does, mapped back into `rgb`, cut there, and the small
/// crop is turned.
pub fn crop_oriented(rgb: &image::RgbImage, orientation: u32, cx: f32, cy: f32, size: u32) -> (image::RgbImage, (u32, u32), (u32, u32)) {
    let (wu, hu) = (rgb.width(), rgb.height());
    let (w, h) = if matches!(orientation, 5..=8) { (hu, wu) } else { (wu, hu) };
    let side = size.max(64).min(w.min(h));
    let left = ((cx.clamp(0.0, 1.0) * w as f32) as i64 - side as i64 / 2).clamp(0, (w - side) as i64) as u32;
    let top = ((cy.clamp(0.0, 1.0) * h as f32) as i64 - side as i64 / 2).clamp(0, (h - side) as i64) as u32;
    // The same square, where the camera stored it. Stored (x, y) goes upright to: 2 (wu-1-x, y), 3 (wu-1-x, hu-1-y), 4 (x, hu-1-y),
    // 5 (y, x), 6 (hu-1-y, x), 7 (hu-1-y, wu-1-x), 8 (y, wu-1-x).
    let (sx, sy) = match orientation {
        2 => (wu - left - side, top),
        3 => (wu - left - side, hu - top - side),
        4 => (left, hu - top - side),
        5 => (top, left),
        6 => (top, hu - left - side),
        7 => (wu - top - side, hu - left - side),
        8 => (wu - top - side, left),
        _ => (left, top),
    };
    let crop = image::imageops::crop_imm(rgb, sx, sy, side, side).to_image();
    (orient(crop, orientation), (w, h), (left, top))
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
    let (rgb, orientation) = unoriented_preview_rgb(path)?;
    Ok(orient(rgb, orientation))
}

/// The frame's embedded preview (or the image itself) at full size as the camera stored it, and its EXIF orientation.
/// Embedded previews are stored unrotated; [`orient`] bakes the orientation in, so callers that can do the rotation
/// after shrinking or cropping do not turn the whole frame (#345).
fn unoriented_preview_rgb(path: &str) -> Result<(image::RgbImage, u32)> {
    let p = Path::new(path);
    let ext = ext_of(p).unwrap_or_default();
    let rgb: image::RgbImage = if RAW_EXTS.contains(&ext.as_str()) {
        if !looks_like_raw(p) {
            anyhow::bail!("unrecognizable or corrupt raw header (refusing to decode {path})");
        }
        // The preview, not the thumbnail: for a DNG the thumbnail call returns the IFD0
        // reduced image (256 px wide), the preview call the SubIFD image (1024 px on
        // Lightroom's DNGs). On a Canon CR3 both are the full camera JPEG (#344).
        rawler::analyze::extract_preview_pixels(p, &Default::default())
            .map_err(|e| anyhow::anyhow!("preview failed: {e:?}"))?
            .into_rgb8()
    } else if IMG_EXTS.contains(&ext.as_str()) {
        image::open(p)?.into_rgb8() // not `to_rgb8`: that copies the decoded image (#296)
    } else {
        anyhow::bail!("no preview available for .{ext}");
    };
    Ok((rgb, orientation_of(p)))
}

/// EXIF orientation, read from headers only. Embedded thumbnails are stored
/// unrotated, so the import grid has to apply this itself.
pub fn orientation_of(p: &Path) -> u32 {
    let ext = ext_of(p).unwrap_or_default();
    if RAW_EXTS.contains(&ext.as_str()) {
        let Ok(rawfile) = rawler::rawsource::RawSource::new(p) else { return 1 };
        let Ok(decoder) = rawler::get_decoder(&rawfile) else { return 1 };
        return decoder
            .raw_metadata(&rawfile, &Default::default())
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
    localdata::local_data_dir().join("thumbs")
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
    let mut removed_entries = Vec::new();
    let out = sweep_dir_collecting(&thumb_cache_dir(), max_bytes, None, &mut |name, len| removed_entries.push((name.to_string(), len)));
    evictlog::note_thumb_evictions(&removed_entries); // #983 D0: count what the cap took, and remember it
    out
}

/// [`thumb_cache_sweep`] for any flat cache folder: the analysis and signature records use it (#50, XC-15). Oldest written first;
/// a folder under its cap is not touched. These caches hold small records and are bounded only so that the entries of changed and
/// deleted files (orphans) cannot pile up for ever.
pub fn sweep_cache_dir(dir: &Path, max_bytes: u64) -> (usize, u64) {
    sweep_dir(dir, max_bytes)
}

/// [`thumb_cache_sweep`] for any flat cache folder (the rendered-preview cache shares it).
pub(crate) fn sweep_dir(dir: &Path, max_bytes: u64) -> (usize, u64) {
    sweep_dir_keeping(dir, max_bytes, None)
}

/// [`sweep_dir`] that never removes a file written at or after `keep_since`: they still count
/// toward the total, but only older files are taken. The rendered cache's launch sweep uses it so it
/// cannot delete what the render fill drew in the same session, whatever the cap (#645).
pub(crate) fn sweep_dir_keeping(dir: &Path, max_bytes: u64, keep_since: Option<std::time::SystemTime>) -> (usize, u64) {
    sweep_dir_collecting(dir, max_bytes, keep_since, &mut |_, _| {})
}

/// [`sweep_dir_keeping`] that also tells `removed` the name and size of each file it removed.
pub(crate) fn sweep_dir_collecting(
    dir: &Path,
    max_bytes: u64,
    keep_since: Option<std::time::SystemTime>,
    removed: &mut dyn FnMut(&str, u64),
) -> (usize, u64) {
    let Ok(rd) = fs::read_dir(dir) else { return (0, 0) };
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
    let (mut n_removed, mut freed) = (0usize, 0u64);
    for (written, len, path) in entries {
        if total - freed <= target {
            break;
        }
        if keep_since.is_some_and(|since| written >= since) {
            break; // oldest first, so everything after this is newer still
        }
        if fs::remove_file(&path).is_ok() {
            n_removed += 1;
            freed += len;
            removed(path.file_name().and_then(|n| n.to_str()).unwrap_or(""), len);
        }
    }
    (n_removed, freed)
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
/// Mixed into a DNG thumbnail's cache key (#723): the copies made when the thumbnail route returned the small reduced image.
const DNG_PREVIEW_MARKER: &[u8] = b"dng-preview-1";

/// The thumbnail cache key for `path` at `max_px` (#50): the file's CONTENT key ([`contentkey`]: its size and a hash of its first and
/// last 256 KB), the size asked for and the markers, not the path, so a copy of a photo finds the thumbnails its original has. An entry
/// that exists only under the older, path+mtime+size key ([`thumb_cache_key_stamped`]) is linked under this one the first time it is
/// asked for ([`adopt_thumb`]), so the switch decodes nothing again.
fn thumb_cache_key(path: &str, max_px: u32) -> Option<String> {
    let p = Path::new(path);
    // The FOREGROUND never waits for a hash when an older entry is valid (#50): the key is not remembered yet, but the entry the file
    // had under its path+mtime+size key is there, so that key is returned (the entry is served as it is) and the file is queued for
    // the background chore, which hashes it and links the entries under the content key. Only a file with no entry hashes here: it is
    // being decoded anyway.
    let content = match contentkey::peek(p) {
        Some(c) => c,
        None => {
            if let Some(old) = thumb_cache_key_stamped(path, max_px) {
                if thumb_cache_dir().join(format!("{old}.jpg")).exists() {
                    contentkey::queue(p);
                    return Some(old);
                }
            }
            contentkey::resolve(p)?
        }
    };
    let mut h = blake3::Hasher::new();
    h.update(b"content-key-1");
    h.update(content.as_bytes());
    h.update(&max_px.to_le_bytes());
    if let Some(m) = multiexp::marker(path) {
        h.update(&m);
    }
    if ext_of(Path::new(path)).as_deref() == Some("dng") {
        h.update(DNG_PREVIEW_MARKER);
    }
    Some(h.finalize().to_hex().to_string())
}

/// The key a thumbnail had before #50: the path, the modified time, the size and the size asked for. Kept to adopt what is cached.
fn thumb_cache_key_stamped(path: &str, max_px: u32) -> Option<String> {
    let md = fs::metadata(path).ok()?;
    let mtime = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    let mut h = blake3::Hasher::new();
    h.update(pathkey::canon(path).as_bytes());
    h.update(&mtime.as_secs().to_le_bytes());
    h.update(&md.len().to_le_bytes());
    h.update(&max_px.to_le_bytes());
    if let Some(m) = multiexp::marker(path) {
        h.update(&m);
    }
    // A DNG's thumbnail was its 120 px reduced image whatever the size asked (#723): those copies miss and are drawn again
    // from the preview. Only DNGs carry the marker; every other photo's key is what it was.
    if ext_of(Path::new(path)).as_deref() == Some("dng") {
        h.update(DNG_PREVIEW_MARKER);
    }
    Some(h.finalize().to_hex().to_string())
}

/// The cached bytes for an already-computed key, or `None` if not on disk.
fn read_thumb_cache(key: &str) -> Option<Vec<u8>> {
    let bytes = fs::read(thumb_cache_dir().join(format!("{key}.jpg"))).ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

/// [`read_thumb_cache`], and on a miss the entry the file had under its older path+mtime+size key is hard-linked (a copy where a link is
/// not possible) under `key` first: nothing already cached is decoded again (#50). The old entry stays; it ages out in the sweep.
fn read_thumb_cache_adopting(path: &str, max_px: u32, key: &str) -> Option<Vec<u8>> {
    if let Some(bytes) = read_thumb_cache(key) {
        return Some(bytes);
    }
    adopt_thumb(path, max_px, key)?;
    read_thumb_cache(key)
}

/// Link the entry `path` had at `max_px` under its older key to `key` (a copy where a link is not possible). `None` when there is
/// nothing to adopt; the older entry is never touched.
fn adopt_thumb(path: &str, max_px: u32, key: &str) -> Option<()> {
    let dir = thumb_cache_dir();
    let old = dir.join(format!("{}.jpg", thumb_cache_key_stamped(path, max_px)?));
    let new = dir.join(format!("{key}.jpg"));
    if old == new || new.exists() || !old.exists() {
        return None;
    }
    if fs::hard_link(&old, &new).is_err() {
        fs::copy(&old, &new).ok()?;
    }
    Some(())
}

/// The background chore's thumbnail half ([`contentkey::run_queue`]): every size `path` has cached under its older key is linked
/// under its content key.
pub(crate) fn adopt_thumbs(path: &Path) {
    let spelled = pathkey::from_path(path);
    for px in THUMB_SIZES {
        if let Some(key) = thumb_cache_key(&spelled, px) {
            let _ = adopt_thumb(&spelled, px, &key);
        }
    }
}

/// Cache-read-only half of `thumbnail_cached`: the bytes if they are already
/// on disk, no generation. Lets the thumb protocol serve warm tiles without
/// queueing behind cold decodes.
pub fn thumbnail_cache_try(path: &str, max_px: u32) -> Option<Vec<u8>> {
    read_thumb_cache_adopting(path, max_px, &thumb_cache_key(path, max_px)?)
}

/// Thumbnail bytes, from cache when possible.
pub fn thumbnail_cached(path: &str, max_px: u32) -> Result<Vec<u8>> {
    // Compute the cache key once — it stats the file — and reuse it for the read
    // and the write, instead of recomputing it on a miss (finding #28).
    let key = thumb_cache_key(path, max_px);
    if let Some(k) = &key {
        if let Some(bytes) = read_thumb_cache_adopting(path, max_px, k) {
            return Ok(bytes);
        }
    }
    if let Some(k) = &key {
        evictlog::note_thumb_miss(&format!("{k}.jpg")); // #983 D0: first seen, or evicted by the cap earlier (one set lookup)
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

/// The sizes the app asks thumbnails at (a key hashes the size, so they cannot
/// be listed from the folder): the grid and analysis 320, Develop's info 200,
/// the sheets 420, the Analysis view 1024, and the probes 256 and 640.
const THUMB_SIZES: [u32; 6] = [200, 256, 320, 420, 640, 1024];

/// `to` is `from` moved: give it the thumbnails `from` has (#315). A moved file
/// keeps its mtime and size, so the one thing that changes in its cache key is
/// its path. Each size `from` has cached is linked to `to`'s key (a copy where a
/// link is not possible); `from`'s entries stay, and an entry `to` already has is
/// left alone. A size with nothing cached, or a file that cannot be read, is
/// skipped.
pub fn thumbnail_cache_carry(from: &Path, to: &Path) {
    let (from, to) = (from.to_string_lossy(), to.to_string_lossy());
    let dir = thumb_cache_dir();
    for px in THUMB_SIZES {
        let (Some(old), Some(new)) = (thumb_cache_key(&from, px), thumb_cache_key(&to, px)) else {
            // One of the two cannot be read; no size will be any different.
            return;
        };
        let (old, new) = (dir.join(format!("{old}.jpg")), dir.join(format!("{new}.jpg")));
        if old == new || new.exists() || !old.exists() {
            continue;
        }
        if fs::hard_link(&old, &new).is_err() {
            let _ = fs::copy(&old, &new);
        }
    }
}

/// The blurred copy of a thumbnail's JPEG bytes (#707): the Sensitive set shows covers and thumbnails blurred. Kept beside the plain ones
/// (`thumbs/blur/<hash of the plain bytes>.jpg`), so it is made once and goes stale with the plain thumbnail it came from.
pub fn blurred_thumbnail(plain: &[u8]) -> Result<Vec<u8>> {
    let dir = thumb_cache_dir().join("blur");
    let key = blake3::hash(plain).to_hex().to_string();
    let file = dir.join(format!("{key}.jpg"));
    if let Ok(hit) = fs::read(&file) {
        return Ok(hit);
    }
    let out = blur_jpeg(plain)?;
    let _ = fs::create_dir_all(&dir);
    let _ = write_atomic(&file, &out);
    Ok(out)
}

/// A strongly blurred JPEG of `plain`: the sigma is a twentieth of the long edge, so the subject stays a colour and a shape and nothing more.
pub fn blur_jpeg(plain: &[u8]) -> Result<Vec<u8>> {
    let img = image::load_from_memory(plain)?;
    let sigma = (img.width().max(img.height()) as f32 / 20.0).max(4.0);
    let blurred = image::DynamicImage::ImageRgba8(image::imageops::blur(&img.to_rgba8(), sigma)).to_rgb8();
    let mut out = Vec::new();
    image::DynamicImage::ImageRgb8(blurred).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)?;
    Ok(out)
}

#[cfg(test)]
mod blur_tests {
    use super::*;

    fn stripes() -> Vec<u8> {
        // black and white vertical stripes, 8 px wide: the sharpest picture there is
        let img = image::RgbImage::from_fn(160, 120, |x, _| if (x / 8) % 2 == 0 { image::Rgb([0, 0, 0]) } else { image::Rgb([255, 255, 255]) });
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(img).write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg).unwrap();
        out
    }

    /// #707: the blurred copy is a picture of the same size whose edges are gone (the stripes' contrast collapses toward grey).
    /// #1070 A3: the import destination is stored without a trailing separator (the basket sentence uses it as is); a drive root keeps its one.
    #[test]
    fn the_import_destination_is_stored_without_a_trailing_separator() {
        // as it was typed, with its own separators: only the trailing ones go
        assert_eq!(trim_trailing_separator("D:/Shoots/Imports/"), "D:/Shoots/Imports");
        assert_eq!(trim_trailing_separator("D:\\Shoots\\Imports\\"), "D:\\Shoots\\Imports");
        assert_eq!(trim_trailing_separator("D:/"), "D:/");
        assert_eq!(trim_trailing_separator("D:\\"), "D:\\");
        assert_eq!(trim_trailing_separator(""), "");
        let s = Settings { library_root: "D:/Shoots".into(), import_destination: "D:/Shoots/Imports/".into(), ..Settings::default() }.normalized();
        assert_eq!(s.import_destination, "D:/Shoots/Imports");
    }

    /// #1070 A4b: a destination stored before (with backslashes) still imports into the same folder, by key, and Settings and the basket show it the platform's way
    /// (what was stored is shown as it was: backslashes on Windows).
    #[test]
    fn a_stored_backslash_destination_imports_into_the_same_folder_and_is_shown_as_stored() {
        let old = "D:\\Shoots\\Imports";
        let s = Settings { library_root: "D:\\Shoots".into(), import_destination: old.into(), folder_template: "{yyyy}".into(), ..Settings::default() }.normalized();
        let into = destination_for(&s, "Spring Concert", "2026-08-29 12:00:00");
        assert_eq!(pathkey::canon(&into.to_string_lossy()), "d:/shoots/imports/2026", "the same folder, by key");
        assert_eq!(pathkey::canon(&s.import_destination), pathkey::canon(old), "the stored destination is the same place by key");
        if cfg!(windows) {
            assert_eq!(s.import_destination, old, "shown as it was stored: backslashes on Windows");
        }
    }

    #[test]
    fn a_blurred_copy_keeps_the_size_and_loses_the_edges() {
        let plain = stripes();
        let blurred = blur_jpeg(&plain).unwrap();
        let (a, b) = (image::load_from_memory(&plain).unwrap().to_luma8(), image::load_from_memory(&blurred).unwrap().to_luma8());
        assert_eq!((a.width(), a.height()), (b.width(), b.height()));
        let spread = |im: &image::GrayImage| {
            let row: Vec<u8> = (20..140).map(|x| im.get_pixel(x, 60).0[0]).collect();
            row.iter().max().unwrap() - row.iter().min().unwrap()
        };
        assert!(spread(&a) > 200, "the plain stripes are black and white: {}", spread(&a));
        assert!(spread(&b) < 60, "the blurred ones are nearly grey: {}", spread(&b));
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
    /// "copy" while a file is copied and its size and header checked; "verify"
    /// while a file already at the destination is compared with the source, and
    /// per file in the verify pass that follows the last copy (when `verify`);
    /// "done" at the end. `bytes_done` is what has been copied (or found);
    /// `bytes_verified` counts only bytes whose hash has been compared: a file
    /// found already there, and, with `verify`, each fresh copy as the verify
    /// pass reaches it. The size-and-header check adds nothing to it.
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
    /// Files copied exactly as they are although the file on the card is itself
    /// broken (0 bytes, or cut short because the card was pulled or the battery
    /// died): one sentence each, naming the file and what is wrong with the
    /// card's own copy. Not failures: such a file is in `copied`, in
    /// `copied_files`, and does not keep `verified` from being true.
    pub warnings: Vec<String>,
    /// The files this run copied (not the ones found already there), with the
    /// hash taken as their bytes came off the source: what [`verify_copies`]
    /// checks later.
    #[serde(skip)]
    pub copied_files: Vec<CopiedFile>,
}

/// One file this import freshly copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopiedFile {
    /// The file's name on the source.
    pub name: String,
    /// Where it was published (a full path; may carry a numbered name).
    pub dest: String,
    pub size: u64,
    /// blake3 of the bytes read from the source, as hex.
    pub hash: String,
    /// The card file it was copied from ([`card_key`]: its folder on the card and its name), so a re-copy of the same card file can be
    /// told from another photo with the same name (#661).
    pub source: String,
}

/// Copy a group's files to `dest_dir`, preserving modification times. Never
/// touches the source. Each copy is hashed as it streams off the source, and its
/// size and header are checked before it is published ([`copycheck`]); a copy
/// that fails is a failure, unless its header fails exactly as the card's own
/// file's does (a file of 0 bytes, or cut short), when it is published as it is
/// and named in `warnings`. `verify` also runs [`verify_copies`] on the fresh copies before returning; a
/// run without it leaves them in `copied_files` for the caller to verify, and
/// they count as verified only once they have been. A copy that fails
/// [`verify_copies`] is reported in `failures`, not moved or deleted. `pace` is
/// called before each file; the app uses it to slow an import while the machine
/// is under pressure (it may sleep).
pub fn import_group<F: FnMut(ImportProgress), P: FnMut()>(
    key: &str,
    shots: &[Shot],
    dest_dir: &Path,
    verify: bool,
    on_progress: F,
    pace: P,
) -> Result<ImportOutcome> {
    import_group_landing(key, shots, dest_dir, verify, on_progress, pace, |_| {})
}

/// A file of an import that is now at its place in the destination folder:
/// freshly copied (size and header checked, published under its real name) or
/// found already there and compared with the source. [`import_group_landing`]
/// hands each one over as it lands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Landed {
    /// Where it is (a full path; may carry a numbered name).
    pub path: String,
    /// Its modification time, unix seconds: the copy keeps the card file's,
    /// which on a camera-written card is the capture time, and what the Library
    /// scan falls back on when the header has none. `None` when it cannot be read.
    pub mtime: Option<i64>,
}

/// [`import_group`] that also calls `on_landed` for each file as it lands, in the
/// order of `shots` (a file freshly copied, or one found already there and
/// compared with the source). A file that fails is not announced. The caller
/// learns of a file the moment it is in the folder, not when the whole run ends
/// (#559).
pub fn import_group_landing<F, P, L>(
    key: &str,
    shots: &[Shot],
    dest_dir: &Path,
    verify: bool,
    on_progress: F,
    pace: P,
    on_landed: L,
) -> Result<ImportOutcome>
where
    F: FnMut(ImportProgress),
    P: FnMut(),
    L: FnMut(Landed),
{
    import_group_via(key, shots, dest_dir, verify, on_progress, pace, on_landed, copy_to_temp)
}

/// [`import_group_landing`] with the copies given new names (#794, Rename images): `names[i]` is the file name `shots[i]` gets in
/// `dest_dir` (from [`plan_renames`]); the source is untouched, and a name that turns out taken still moves on to a numbered slot
/// (`colors-7-2.cr3`), as any copy does, never replacing a file.
pub fn import_group_landing_named<F, P, L>(
    key: &str,
    shots: &[Shot],
    names: &[String],
    dest_dir: &Path,
    verify: bool,
    on_progress: F,
    pace: P,
    on_landed: L,
) -> Result<ImportOutcome>
where
    F: FnMut(ImportProgress),
    P: FnMut(),
    L: FnMut(Landed),
{
    anyhow::ensure!(names.len() == shots.len(), "one name for each file");
    import_group_core(key, shots, Some(names), dest_dir, verify, on_progress, pace, on_landed, copy_to_temp)
}

/// [`import_group_landing`] with the staging step passed in, so a test can make a
/// copy go wrong between the write and the check.
fn import_group_via<F, P, L, S>(
    key: &str,
    shots: &[Shot],
    dest_dir: &Path,
    verify: bool,
    on_progress: F,
    pace: P,
    on_landed: L,
    stage: S,
) -> Result<ImportOutcome>
where
    F: FnMut(ImportProgress),
    P: FnMut(),
    L: FnMut(Landed),
    S: Fn(&Path, &Path) -> Result<(PathBuf, blake3::Hash, u64)> + Sync,
{
    import_group_core(key, shots, None, dest_dir, verify, on_progress, pace, on_landed, stage)
}

/// What one file's copy came to: `Ok(Some(copied))` copied and published, `Ok(None)` found already there and compared, `Err` failed;
/// with the warning to report if the card's own file is broken, and where the file is now when it landed.
struct FileResult {
    outcome: Result<Option<CopiedFile>, String>,
    warning: Option<String>,
    landed_at: Option<PathBuf>,
}

impl FileResult {
    fn failed(why: &str) -> Self {
        FileResult { outcome: Err(why.to_string()), warning: None, landed_at: None }
    }
}

thread_local! {
    /// A test's choice of how many files are copied at once (the import thread reads it; the environment is shared by every test).
    static WORKERS_FOR_TEST: std::cell::Cell<Option<usize>> = const { std::cell::Cell::new(None) };
}

/// For tests in other crates that read an import's progress one file at a time: this thread's imports copy `n` files at once (None: by the
/// drive). Not for the app.
#[doc(hidden)]
pub fn set_copy_workers_for_tests(n: Option<usize>) {
    WORKERS_FOR_TEST.with(|c| c.set(n));
}

/// How many files an import copies at once (#288). The drive decides: a solid-state or unreported drive takes three streams; one that
/// reports a seek penalty (a spinning disk, where three streams could thrash the heads) takes one, as the import always did. An unreported
/// drive (a USB bridge that does not say) takes two. `STORYLIGHT_COPY_WORKERS` sets it by hand (1 to 8).
fn copy_workers(dest_dir: &Path) -> usize {
    if let Some(n) = WORKERS_FOR_TEST.with(|c| c.get()) {
        return n.clamp(1, 8);
    }
    if let Some(n) = std::env::var("STORYLIGHT_COPY_WORKERS").ok().and_then(|v| v.trim().parse::<usize>().ok()) {
        return n.clamp(1, 8);
    }
    match seek_penalty(dest_dir) {
        Some(true) => 1,
        Some(false) => 3,
        None => 2,
    }
}

/// Does the drive `path` is on report that a seek costs time (a spinning disk)? `None` when it does not say. Read once per drive.
fn seek_penalty(path: &Path) -> Option<bool> {
    use std::collections::HashMap;
    use std::sync::{Mutex, OnceLock};
    static KNOWN: OnceLock<Mutex<HashMap<String, Option<bool>>>> = OnceLock::new();
    let root = match path.components().next() {
        Some(std::path::Component::Prefix(p)) => p.as_os_str().to_string_lossy().to_ascii_uppercase(),
        _ => return None,
    };
    let known = KNOWN.get_or_init(Default::default);
    if let Some(&v) = known.lock().unwrap_or_else(|e| e.into_inner()).get(&root) {
        return v;
    }
    let v = query_seek_penalty(&root);
    known.lock().unwrap_or_else(|e| e.into_inner()).insert(root, v);
    v
}

#[cfg(windows)]
fn query_seek_penalty(drive: &str) -> Option<bool> {
    // "C:" -> \\.\C: ; IOCTL_STORAGE_QUERY_PROPERTY with StorageDeviceSeekPenaltyProperty (7).
    #[repr(C)]
    struct Query {
        property_id: u32,
        query_type: u32,
        extra: [u8; 1],
    }
    #[repr(C)]
    #[derive(Default)]
    struct SeekPenalty {
        version: u32,
        size: u32,
        incurs_seek_penalty: u8,
    }
    extern "system" {
        fn CreateFileW(name: *const u16, access: u32, share: u32, security: *const u8, disposition: u32, flags: u32, template: isize) -> isize;
        fn DeviceIoControl(h: isize, code: u32, input: *const u8, in_len: u32, output: *mut u8, out_len: u32, returned: *mut u32, overlapped: *mut u8) -> i32;
        fn CloseHandle(h: isize) -> i32;
    }
    let wide: Vec<u16> = format!("\\\\.\\{drive}").encode_utf16().chain(std::iter::once(0)).collect();
    const SHARE_READ_WRITE: u32 = 3;
    const OPEN_EXISTING: u32 = 3;
    const IOCTL_STORAGE_QUERY_PROPERTY: u32 = 0x002D_1400;
    // SAFETY: the name is NUL-terminated and outlives the call; the buffers are the sizes the call is told; the handle is closed.
    unsafe {
        let h = CreateFileW(wide.as_ptr(), 0, SHARE_READ_WRITE, std::ptr::null(), OPEN_EXISTING, 0, 0);
        if h == -1 || h == 0 {
            return None;
        }
        let q = Query { property_id: 7, query_type: 0, extra: [0] };
        let mut out = SeekPenalty::default();
        let mut got = 0u32;
        let ok = DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            &q as *const Query as *const u8,
            std::mem::size_of::<Query>() as u32,
            &mut out as *mut SeekPenalty as *mut u8,
            std::mem::size_of::<SeekPenalty>() as u32,
            &mut got,
            std::ptr::null_mut(),
        );
        CloseHandle(h);
        (ok != 0 && got as usize >= std::mem::size_of::<u32>() * 2 + 1).then_some(out.incurs_seek_penalty != 0)
    }
}

#[cfg(not(windows))]
fn query_seek_penalty(_drive: &str) -> Option<bool> {
    None
}

/// One file of an import: look for its slot in the destination folder, copy it (or recognise it as already there), check the staged copy and
/// publish it. Everything that was once the body of the import loop, for one file; it shares nothing with the other files' copies but the
/// folder, where the publish never replaces a file and a lost race moves on to the next name.
fn copy_one<S>(shot: &Shot, planned: &std::result::Result<u32, String>, dest_name: &str, dest_dir: &Path, stage: &S) -> FileResult
where
    S: Fn(&Path, &Path) -> Result<(PathBuf, blake3::Hash, u64)>,
{
    let src = Path::new(&shot.path);
    let mut slot = match planned {
        Ok(n) => *n,
        Err(e) => return FileResult { outcome: Err(e.clone()), warning: None, landed_at: None },
    };
    let mut src_hash: Option<blake3::Hash> = None;
    let ext = ext_of(Path::new(&shot.filename)).unwrap_or_default();
    // Set while the copy that is about to be published is of a broken card file.
    let mut warning: Option<String> = None;

    // Publish at the planned slot, but look again right before writing:
    // another import into this folder may have taken the name since the
    // plan was made, and publishing never replaces a file, so a lost race
    // moves on to the next slot instead of costing anyone a photo.
    let mut races = 0u32;
    // Where the file is once it has landed (copied here, or found here).
    let mut landed_at: Option<PathBuf> = None;
    let outcome = loop {
        if slot > MAX_SLOT {
            break Err("no free name left for this photo".to_string());
        }
        let dest = dest_dir.join(slot_name(dest_name, slot));
        match slot_status(src, shot.size, &mut src_hash, &dest) {
            Slot::Match => {
                landed_at = Some(dest.clone());
                break Ok(None);
            }
            Slot::Diff => {
                slot += 1;
                races = 0;
                continue;
            }
            Slot::Unreadable(e) => break Err(e),
            // The leftover of an aborted earlier copy of this very photo.
            Slot::Stub => {
                // Held open or read-only: say so, rather than copy again
                // into a slot that will refuse the result. Taken aside, looked at again, and only then deleted (#484 12): another import
                // may have published a complete photo at this name since the look, and a plain delete would take it.
                match clear_stub(&dest, src, shot.size, &mut src_hash) {
                    Ok(StubCleared::Gone) => {}
                    Ok(StubCleared::Replaced) => continue, // it was a photo after all, and is back: read the slot again
                    Err(e) => break Err(e),
                }
            }
            Slot::Free => {}
        }
        match stage(src, &dest) {
            Ok((tmp, copied_hash, len)) => {
                // Check the staged copy's size and header *before*
                // publishing it at its real name, so a copy cut short or
                // with a broken header never appears at `dest`. Only a few
                // bytes are read; the whole file is read again by
                // `verify_copies`. The exception is a header that fails
                // exactly as the card's own file does (0 bytes, or cut
                // short when the card was pulled): the copy is faithful to
                // a file nothing can make whole, so it is published as it
                // is and warned about. A wrong size, or a header that fails
                // differently from the source's, is a damaged copy.
                warning = match copycheck::check_copy(&tmp, len, &ext) {
                    Ok(()) => None,
                    Err(copycheck::CopyFault::Header(why)) if copycheck::check_header(src, &ext).is_err_and(|s| s == why) => {
                        Some(format!("{}: the file on the card is itself broken ({why}); copied as it is", shot.filename))
                    }
                    Err(e) => {
                        let _ = fs::remove_file(&tmp);
                        break Err(e.to_string());
                    }
                };
                match commit_temp(&tmp, &dest) {
                    Ok(()) => {
                        landed_at = Some(dest.clone());
                        break Ok(Some(CopiedFile {
                            name: shot.filename.clone(),
                            dest: dest.to_string_lossy().into_owned(),
                            size: len,
                            hash: copied_hash.to_hex().to_string(),
                            source: card_key(shot),
                        }))
                    }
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
    FileResult { outcome, warning, landed_at }
}

/// What became of a name that held an aborted copy (a stub).
#[derive(Debug, PartialEq, Eq)]
enum StubCleared {
    /// The stub is gone (deleted, or already gone): the name is free.
    Gone,
    /// What was taken aside turned out NOT to be a stub (another import published a photo there after the look): it has been put back.
    Replaced,
}

/// Clear an aborted copy at `dest` without a check-then-delete race (#484 12): `slot_status` saw a stub, but between that look and a delete
/// another import may have published a complete photo at the name. So the file is renamed to a unique name first (one atomic step, taking whatever is
/// at `dest` at that instant), looked at again there, and only a file that is still a stub is deleted. Anything else is put back, never deleted;
/// if its name was taken again meanwhile it stays under the quarantine name (`<name>.held-<pid>-<n>`, not a media extension) and is reported as
/// replaced, so nothing complete is ever lost.
fn clear_stub(dest: &Path, src: &Path, size: u64, src_hash: &mut Option<blake3::Hash>) -> std::result::Result<StubCleared, String> {
    static COUNTER: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let mut held = dest.as_os_str().to_owned();
    held.push(format!(".held-{}-{}", std::process::id(), COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed)));
    let held = PathBuf::from(held);
    match fs::rename(dest, &held) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(StubCleared::Gone), // someone else cleared it
        Err(e) => return Err(format!("{}: cannot clear the aborted copy ({e})", dest.display())),
    }
    match slot_status(src, size, src_hash, &held) {
        Slot::Stub => fs::remove_file(&held).map(|()| StubCleared::Gone).map_err(|e| format!("{}: cannot clear the aborted copy ({e})", held.display())),
        _ => {
            // a photo (ours, or another's) was published at this name in the gap: back where it was; never deleted
            let _ = publish_no_replace(&held, dest);
            Ok(StubCleared::Replaced)
        }
    }
}

/// The import itself: `names`, when given, are the destination names (one per shot); else each file keeps its own.
fn import_group_core<F, P, L, S>(
    key: &str,
    shots: &[Shot],
    names: Option<&[String]>,
    dest_dir: &Path,
    verify: bool,
    mut on_progress: F,
    mut pace: P,
    mut on_landed: L,
    stage: S,
) -> Result<ImportOutcome>
where
    F: FnMut(ImportProgress),
    P: FnMut(),
    L: FnMut(Landed),
    S: Fn(&Path, &Path) -> Result<(PathBuf, blake3::Hash, u64)> + Sync,
{
    fs::create_dir_all(dest_dir)
        .with_context(|| format!("cannot create {}", dest_dir.display()))?;
    sweep_stale_temps(dest_dir);

    let bytes_total: u64 = shots.iter().map(|s| s.size).sum();
    let mut bytes_done = 0u64;
    let mut bytes_verified = 0u64;
    let mut copied = 0usize;
    let mut skipped = 0usize;
    let mut failures = Vec::new();
    let mut warnings = Vec::new();
    let mut copied_files: Vec<CopiedFile> = Vec::new();

    let total = shots.len();
    let dest_name = |i: usize| names.map_or(shots[i].filename.as_str(), |n| n[i].as_str());
    let plan = plan_slots(shots, names, dest_dir, |shot| {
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
    // Up to `workers` files are copied at once (#288): while one is flushed to the drive the next are already being read and written, which
    // the one-file-at-a-time loop never did (measured 195-208 MB/s with one file, 276-289 with two, 359 with three, on a CFexpress card to a
    // SATA SSD). Each file is handled exactly as before (`copy_one`); only the order they FINISH in can differ, so their results are taken
    // back and counted IN THE ORDER OF `shots`: progress, `on_landed`, failures, warnings and `copied_files` keep that order.
    let workers = copy_workers(dest_dir);
    std::thread::scope(|scope| {
        let (tx, rx) = std::sync::mpsc::channel::<(usize, FileResult)>();
        let mut results: std::collections::BTreeMap<usize, FileResult> = Default::default();
        let (mut next, mut flying, mut counted) = (0usize, 0usize, 0usize);
        while counted < total {
            while next < total && flying < workers {
                let (i, shot) = (next, &shots[next]);
                // Progress first, so the UI names the file it's waiting to copy.
                on_progress(ImportProgress {
                    key: key.to_string(),
                    phase: "copy".to_string(),
                    done: i,
                    total,
                    current: shot.filename.clone(),
                    bytes_done,
                    bytes_verified,
                    bytes_total,
                });
                pace();
                let (planned, name) = (&plan[i], dest_name(i));
                if workers == 1 {
                    // One at a time, as it always was: the file is counted before the next one is announced.
                    results.insert(i, copy_one(shot, planned, name, dest_dir, &stage));
                    next += 1;
                    break;
                } else {
                    let (tx, stage) = (tx.clone(), &stage);
                    scope.spawn(move || {
                        // A copy that panics is that file's failure, not the import's.
                        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| copy_one(shot, planned, name, dest_dir, stage)))
                            .unwrap_or_else(|_| FileResult::failed("the copy stopped unexpectedly"));
                        let _ = tx.send((i, r));
                    });
                    flying += 1;
                }
                next += 1;
            }
            if flying > 0 {
                let (i, r) = rx.recv().expect("a copy worker answers");
                flying -= 1;
                results.insert(i, r);
            }
            while let Some(r) = results.remove(&counted) {
                let shot = &shots[counted];
                bytes_done += shot.size;
                let landed = r.outcome.is_ok();
                match r.outcome {
                    // Copied, and its size and header checked: that adds nothing to
                    // `bytes_verified`, which counts only bytes whose hash has been
                    // compared. With `verify` the verify pass below counts it.
                    Ok(Some(fresh)) => {
                        copied += 1;
                        copied_files.push(fresh);
                        if let Some(w) = r.warning {
                            warnings.push(w);
                        }
                    }
                    // Found already there, and both sides hashed.
                    Ok(None) => {
                        skipped += 1;
                        bytes_verified += shot.size;
                    }
                    Err(e) => failures.push(format!("{}: {e}", shot.filename)),
                }
                // Announced the moment it is in the folder, in the order of `shots`.
                if let (true, Some(at)) = (landed, r.landed_at) {
                    let mtime = fs::metadata(&at)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map(|d| d.as_secs() as i64);
                    on_landed(Landed { path: at.to_string_lossy().into_owned(), mtime });
                }
                counted += 1;
            }
        }
    });

    // Whether the fresh copies, if there are any, were read back: the verify
    // hashed at least one of them.
    let mut fresh_read = copied_files.is_empty();
    if verify && !copied_files.is_empty() {
        let (base, mut verified_so_far) = (bytes_verified, 0u64);
        let report = verify_copies(&copied_files, |i, c| {
            if i > 0 {
                verified_so_far += copied_files[i - 1].size;
            }
            on_progress(ImportProgress {
                key: key.to_string(),
                phase: "verify".into(),
                done: i,
                total: copied_files.len(),
                current: c.name.clone(),
                bytes_done,
                bytes_verified: base + verified_so_far,
                bytes_total,
            })
        });
        for bad in &report.bad {
            let name = copied_files.iter().find(|c| c.dest == bad.dest).map_or(bad.dest.as_str(), |c| c.name.as_str());
            failures.push(format!("{name}: {}", bad.reason));
        }
        // A copy that is bad, or no longer there, was not verified.
        let hashed = |c: &&CopiedFile| !report.bad.iter().any(|b| b.dest == c.dest) && !report.moved.contains(&c.dest);
        bytes_verified = base + copied_files.iter().filter(hashed).map(|c| c.size).sum::<u64>();
        fresh_read = report.checked > 0;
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
        // Fresh copies count as verified once `verify_copies` has read at least
        // one back and found none bad; files found already there were compared
        // with the source.
        verified: failures.is_empty() && fresh_read,
        failures,
        warnings,
        copied_files,
    })
}

/// What [`verify_copies`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerifyReport {
    /// Files read and compared (`bad` and the good ones; not `moved`).
    pub checked: usize,
    /// Copies that are there and are not what came off the source.
    pub bad: Vec<BadCopy>,
    /// Paths of copies no longer at the path they were published at: moved or
    /// removed since the copy (Move to new collection, recycling a file). Not
    /// checked, and not bad: a copy that is gone is no copy of a wrong file.
    pub moved: Vec<String>,
}

/// A fresh copy that is there and is not, or cannot be shown to be, what was
/// read off the source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BadCopy {
    pub dest: String,
    pub reason: String,
}

/// Read each of `files` back from the library drive, one file at a time, and
/// compare it with the hash and size taken while it was copied. A file that is
/// there and differs, or cannot be read, is bad; one that is no longer at its
/// path is listed in `moved` and is neither. That is safe because deleting from
/// the card (`delete_verified_from_card`) hashes every card file against its
/// copy again and keeps any file that has none. `before_each` is called with
/// the file's index before each one (the app throttles and reports progress
/// there).
pub fn verify_copies(files: &[CopiedFile], mut before_each: impl FnMut(usize, &CopiedFile)) -> VerifyReport {
    let (mut checked, mut bad, mut moved) = (0, Vec::new(), Vec::new());
    for (i, c) in files.iter().enumerate() {
        before_each(i, c);
        match verify_copy(c) {
            Verdict::Moved => moved.push(c.dest.clone()),
            Verdict::Match => checked += 1,
            Verdict::Bad(reason) => {
                checked += 1;
                bad.push(BadCopy { dest: c.dest.clone(), reason });
            }
        }
    }
    VerifyReport { checked, bad, moved }
}

/// What verifying one fresh copy found.
enum Verdict {
    /// Not at its path any more.
    Moved,
    /// There, and the bytes that came off the source.
    Match,
    /// There, and not (or not provably) those bytes.
    Bad(String),
}

fn verify_copy(c: &CopiedFile) -> Verdict {
    let not_found = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    let dest = Path::new(&c.dest);
    let len = match fs::metadata(dest) {
        Ok(m) => m.len(),
        Err(e) if not_found(&e) => return Verdict::Moved,
        Err(e) => return Verdict::Bad(format!("the copy cannot be read ({e})")),
    };
    if len != c.size {
        return Verdict::Bad(format!("the copy is {len} bytes, not the {} that came off the card", c.size));
    }
    match hash_file(dest) {
        Ok(h) if h.to_hex().as_str() == c.hash => Verdict::Match,
        Ok(_) => Verdict::Bad("the copy differs from the bytes read from the card".to_string()),
        Err(e) if e.downcast_ref::<std::io::Error>().is_some_and(not_found) => Verdict::Moved,
        Err(e) => Verdict::Bad(format!("the copy cannot be read ({e})")),
    }
}

/// Stream `src` to a uniquely-named `.tmp` sibling of `dest`, preserving mtime,
/// returning the temp path, the blake3 of the bytes written and the source's
/// length when it was opened. The temp is fully written, flushed, and fsync'd on
/// return, but is **not** yet at `dest`'s real name: the caller checks it
/// ([`copycheck::check_copy`], against that length) and publishes it
/// ([`commit_temp`]) only on success. Nothing ever exists at the destination's
/// real name until it is complete and has passed that check (or failed its
/// header rule only as the card's own file does; `import_group` warns about
/// that), so an interrupted or corrupt import leaves a stray `.tmp`, never a
/// 0-byte, half-written, or damaged file that the card did not hold wearing a
/// real photo's name that a later scan mistakes for the genuine frame. That
/// exact failure produced the 110 empty `_T1A83xx.CR3`
/// stubs in a partial import. `.tmp.*` is not a media extension, so a leftover
/// is ignored by the scanner, catalog, and thumbnailer.
///
/// The temp sibling lives in the same directory so the eventual rename is a
/// same-volume atomic metadata op. A per-process counter + pid keeps two threads
/// (or two processes) copying the same dest from racing on one temp name — the
/// discipline [`write_atomic`] documents (CODE-REVIEW-FINDINGS.md #5).
fn copy_to_temp(src: &Path, dest: &Path) -> Result<(PathBuf, blake3::Hash, u64)> {
    copy_to_temp_flushing(src, dest, flush_and_stamp)
}

/// [`copy_to_temp`] with the flush-and-stamp step passed in, so a test can make the flush fail (#487 3) and see the frame fail.
fn copy_to_temp_flushing(
    src: &Path,
    dest: &Path,
    flush: impl Fn(&fs::File, SystemTime) -> std::io::Result<()>,
) -> Result<(PathBuf, blake3::Hash, u64)> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static SEQ: AtomicU64 = AtomicU64::new(0);

    let mut reader = fs::File::open(src)?;
    let src_meta = reader.metadata()?;
    // The original's true timestamp (a FAT card read after the clocks changed is an hour off as the OS reports it, #796).
    let mtime = card_system_time(src_meta.modified().unwrap_or(SystemTime::now()), on_fat_volume(src));
    let src_len = src_meta.len();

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
        flush(&writer, mtime)?;
        Ok(hasher.finalize())
    };

    match write() {
        Ok(hash) => Ok((tmp, hash, src_len)),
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
fn plan_slots(shots: &[Shot], names: Option<&[String]>, dest_dir: &Path, mut note: impl FnMut(&Shot)) -> Vec<Result<u32, String>> {
    use std::collections::HashSet;
    let dn = |i: usize| names.map_or(shots[i].filename.as_str(), |n| n[i].as_str());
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
                let name = slot_name(dn(i), n);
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
                taken.insert(dest_dir.join(slot_name(dn(i), *n)).to_string_lossy().to_lowercase());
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
    // The extended form switches Windows' own path normalisation off, so a "." or ".." in it is taken literally and the call fails
    // (#484 15, a hand-typed library root such as `E:\Photography\..\Photography`): they are resolved here, in the text, as Windows does.
    let text = p.as_os_str().to_string_lossy();
    let literal = text.starts_with(r"\\?\") || text.starts_with(r"\\.\");
    let normal;
    let p = if literal || p.is_relative() { p } else { normal = lexically_normal(p); normal.as_path() };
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

/// `p` with its "." segments dropped and each ".." taking the segment before it off, by the text alone (what Windows does before it
/// reaches the file system). A ".." at the root stays at the root.
#[cfg(windows)]
fn lexically_normal(p: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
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
/// only after this returns Ok. Used by the library's new-collection move, which
/// deletes its sources; anything that moves a user's originals must use it too.
pub fn copy_verified(src: &Path, dest: &Path) -> Result<()> {
    let (tmp, src_hash, _) = copy_to_temp(src, dest)?;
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
    hash_reader(&mut fs::File::open(p)?)
}

fn hash_reader(f: &mut impl Read) -> Result<blake3::Hash> {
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

/// A card file kept because it or its copy could not be read, and why (the path and the system's words).
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct UnreadableFile {
    pub filename: String,
    pub why: String,
}

/// What a delete from the card did.
#[derive(Debug, Default, Serialize, Deserialize, Clone, PartialEq, Eq)]
pub struct CardDelete {
    /// Card files removed (for a plan, [`plan_delete_from_card_progress`]: the ones a delete would remove, and none were).
    pub deleted: usize,
    /// Filenames kept because no identical copy was found in the destination: the copy is absent or holds other bytes.
    pub missing: Vec<String>,
    /// Filenames kept because a file could not be READ to compare (locked, permissions, a bad sector), with the reason (#487): not
    /// the same as `missing`, where the answer is known to be "no identical copy". The card file stays either way.
    pub unreadable: Vec<UnreadableFile>,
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

// ------------------------------------------------------------------ renaming the copies (#794)

/// What an import that renamed its copies keeps: the name typed, and, for each card file, the name its copy was given. It is how
/// Finish import, Verify, Import N new and Delete from card find a card file's copy afterwards; the copies are not matched by the
/// card's names any more.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq, Eq)]
pub struct RenameRecord {
    pub base: String,
    /// Card file (see [`card_key`]) -> the name of its copy.
    pub names: BTreeMap<String, String>,
}

/// A card file's key in a [`RenameRecord`]: its folder on the card and its name, so the two IMG_0001.CR3 of 100CANON and 101CANON
/// stay two files, and a card that comes back under another drive letter is the same card.
pub fn card_key(shot: &Shot) -> String {
    let folder = Path::new(&shot.path).parent().and_then(|d| d.file_name()).map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    format!("{folder}/{}", shot.filename)
}

/// The text typed for Rename images, as the base of every copy's name (`colors` gives `colors-1.cr3`): trimmed, or why Windows or
/// the library would refuse it.
pub fn check_rename_base(text: &str) -> Result<String, String> {
    let t = text.trim();
    if t.is_empty() {
        return Err("Type a name for the images.".into());
    }
    if let Some(c) = t.chars().find(|c| "<>:\"/\\|?*".contains(*c) || c.is_control()) {
        return Err(format!("A name can't contain {}.", if c.is_control() { "a control character".to_string() } else { format!("\"{c}\"") }));
    }
    if t.ends_with('.') {
        return Err("A name can't end with a dot.".into());
    }
    let stem = t.split('.').next().unwrap_or(t).to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.ends_with(|c: char| ('1'..='9').contains(&c)));
    if reserved {
        return Err(format!("{stem} is a name Windows keeps for itself."));
    }
    if t.chars().count() > 100 {
        return Err("A name can be at most 100 characters.".into());
    }
    Ok(t.to_string())
}

/// The name each of `shots` gets when the import is renamed to `base`: `<base>-<n>.<the original extension, case kept>`, `n` counting
/// from 1 with no padding, in capture time across all of them (the card's name breaks a tie). Files that are one shot (a RAW+JPEG
/// pair, a raw and its sidecar: the same name apart from the extension, in the same card folder) share one number. A file the
/// `prior` record already names keeps that name; a new one continues from the highest `n` already in `dest_dir` or in `prior`, and
/// skips any number whose name is already taken, so no file is ever replaced. Returns the names in the order of `shots`.
pub fn plan_renames(shots: &[Shot], base: &str, dest_dir: &Path, prior: &BTreeMap<String, String>) -> Vec<String> {
    use std::collections::HashSet;
    let stem = |f: &str| f.rsplit_once('.').map(|(s, _)| s).unwrap_or(f).to_lowercase();
    let folder = |p: &str| Path::new(p).parent().map(|d| d.to_string_lossy().to_lowercase()).unwrap_or_default();
    let mut units: Vec<((String, String), Vec<usize>)> = Vec::new();
    for (i, s) in shots.iter().enumerate() {
        let key = (folder(&s.path), stem(&s.filename));
        match units.iter_mut().find(|(k, _)| *k == key) {
            Some((_, v)) => v.push(i),
            None => units.push((key, vec![i])),
        }
    }
    let ext = |f: &str| f.rsplit_once('.').filter(|(s, _)| !s.is_empty()).map(|(_, e)| format!(".{e}")).unwrap_or_default();
    let prefix = format!("{}-", base.to_lowercase());
    // The number in a name of this import (`colors-12.cr3` -> 12), if it is one.
    let n_of = |name: &str| -> Option<u64> {
        let l = name.to_lowercase();
        let rest = l.strip_prefix(&prefix)?;
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
        let after = &rest[digits.len()..];
        if digits.is_empty() || !(after.is_empty() || after.starts_with('.')) {
            return None;
        }
        digits.parse().ok()
    };
    let mut taken: HashSet<String> = fs::read_dir(dest_dir)
        .map(|d| d.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().to_lowercase()).collect())
        .unwrap_or_default();
    taken.extend(prior.values().map(|v| v.to_lowercase()));
    let mut n = taken.iter().filter_map(|t| n_of(t)).max().unwrap_or(0);
    let mut names = vec![String::new(); shots.len()];
    let mut fresh: Vec<&((String, String), Vec<usize>)> = Vec::new();
    for u in &units {
        let known = u.1.iter().find_map(|&i| prior.get(&card_key(&shots[i])).and_then(|p| n_of(p)));
        match known {
            Some(k) => {
                for &i in &u.1 {
                    names[i] = prior.get(&card_key(&shots[i])).cloned().unwrap_or_else(|| format!("{base}-{k}{}", ext(&shots[i].filename)));
                }
            }
            None => fresh.push(u),
        }
    }
    let first_shot = |u: &((String, String), Vec<usize>)| u.1.iter().map(|&i| shots[i].epoch).min();
    fresh.sort_by(|a, b| first_shot(a).cmp(&first_shot(b)).then(a.0 .1.cmp(&b.0 .1)).then(a.0 .0.cmp(&b.0 .0)));
    for u in fresh {
        loop {
            n += 1;
            if u.1.iter().all(|&i| !taken.contains(&format!("{base}-{n}{}", ext(&shots[i].filename)).to_lowercase())) {
                break;
            }
        }
        for &i in &u.1 {
            let name = format!("{base}-{n}{}", ext(&shots[i].filename));
            taken.insert(name.to_lowercase());
            names[i] = name;
        }
    }
    names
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
    delete_verified_from_card_named(shots, None, dest_dir, card_roots)
}

/// [`delete_verified_from_card`] for an import whose copies were renamed (#794): `names[i]` is the name `shots[i]`'s copy carries
/// (from the import's rename record, [`RenameRecord`]), and each card file is deleted only after the file of THAT name holds
/// its exact bytes. A renamed copy that differs, or is missing, keeps its original on the card.
pub fn delete_verified_from_card_named(shots: &[Shot], names: Option<&[String]>, dest_dir: &Path, card_roots: &[PathBuf]) -> CardDelete {
    delete_verified_from_card_progress(shots, names, dest_dir, card_roots, |_| {})
}

/// [`delete_verified_from_card_named`] telling `on_file` how many card files have been dealt with (kept, failed or deleted) after
/// each one, so a long delete (minutes, 2,000 raws) shows its progress (#487 5).
pub fn delete_verified_from_card_progress(
    shots: &[Shot],
    names: Option<&[String]>,
    dest_dir: &Path,
    card_roots: &[PathBuf],
    on_file: impl FnMut(usize),
) -> CardDelete {
    card_delete_pass(shots, names, dest_dir, card_roots, false, on_file)
}

/// The same check as [`delete_verified_from_card_progress`] and NO delete (#132): `deleted` counts the card files a delete would remove
/// right now (each has an identical copy, by size and blake3), and `missing`, `unreadable`, `not_on_card` and `refused` are what it
/// would keep or refuse. The card is only read. It lets a confirmation name the count before anything irreversible is asked for.
pub fn plan_delete_from_card_progress(
    shots: &[Shot],
    names: Option<&[String]>,
    dest_dir: &Path,
    card_roots: &[PathBuf],
    on_file: impl FnMut(usize),
) -> CardDelete {
    card_delete_pass(shots, names, dest_dir, card_roots, true, on_file)
}

fn card_delete_pass(
    shots: &[Shot],
    names: Option<&[String]>,
    dest_dir: &Path,
    card_roots: &[PathBuf],
    dry_run: bool,
    mut on_file: impl FnMut(usize),
) -> CardDelete {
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
    for (i, s) in shots.iter().enumerate() {
        let _tick = Tick(&mut on_file, i + 1);
        let src = Path::new(&s.path);
        if !on_card(src) {
            out.not_on_card.push(s.filename.clone());
            continue;
        }
        let mut src_hash = None;
        let copy_name = names.map_or(s.filename.as_str(), |n| n[i].as_str());
        let mut has_copy = false;
        let mut unreadable: Option<String> = None;
        // The card file is held open from here to its deletion (#487 1): nobody can write to it or replace it between the hash that is
        // compared with the copy and the delete, so the file that was checked is the file deleted. Opened only when a copy of that
        // name is there to compare with. If it cannot be held (another program has it open), the copy is still looked for the usual
        // way, and a verified copy then reports the delete as failed, never as done.
        let any_copy = (1..=MAX_SLOT).any(|n| listing.contains(&slot_name(copy_name, n).to_lowercase()));
        let mut held = None;
        if any_copy {
            match open_for_delete(src) {
                Ok(mut f) => match hash_reader(&mut f) {
                    Ok(h) => {
                        src_hash = Some(h);
                        held = Some(f);
                    }
                    Err(e) => unreadable = Some(format!("{}: {e}", src.display())),
                },
                Err(_) => {} // read the usual way below
            }
        }
        for n in 1..=MAX_SLOT {
            let name = slot_name(copy_name, n);
            if !listing.contains(&name.to_lowercase()) {
                continue;
            }
            match slot_status(src, s.size, &mut src_hash, &dest_canon.join(&name)) {
                Slot::Match => {
                    has_copy = true;
                    break;
                }
                Slot::Unreadable(why) => {
                    unreadable.get_or_insert(why);
                }
                _ => {}
            }
        }
        if !has_copy {
            // A file that could not be read is not "no identical copy": say which it was.
            match unreadable {
                Some(why) => out.unreadable.push(UnreadableFile { filename: s.filename.clone(), why }),
                None => out.missing.push(s.filename.clone()),
            }
        } else if dry_run {
            out.deleted += 1; // a plan: this one WOULD go; nothing is marked for deletion, and the handle closes with it kept
        } else if match held.take() {
            // the handle that was hashed deletes: its close removes the file, and only if the delete was marked
            Some(f) => mark_delete(&f, src).is_ok() && { drop(f); !src.exists() },
            None => false,
        } {
            out.deleted += 1;
        } else {
            out.failed.push(s.filename.clone());
        }
    }
    out
}

/// Calls `f(n)` when dropped: the end of one file's turn, whichever way the loop left it.
struct Tick<'a, F: FnMut(usize)>(&'a mut F, usize);
impl<F: FnMut(usize)> Drop for Tick<'_, F> {
    fn drop(&mut self) {
        (self.0)(self.1);
    }
}

/// The card file opened to be hashed and then deleted through the SAME handle: readers may share it, writers and deleters may not, so
/// it cannot change or be swapped while it is held (#487).
#[cfg(windows)]
fn open_for_delete(p: &Path) -> std::io::Result<fs::File> {
    use std::os::windows::fs::OpenOptionsExt;
    const DELETE: u32 = 0x0001_0000;
    const GENERIC_READ: u32 = 0x8000_0000;
    const FILE_SHARE_READ: u32 = 1;
    fs::OpenOptions::new().access_mode(GENERIC_READ | DELETE).share_mode(FILE_SHARE_READ).open(p)
}

#[cfg(not(windows))]
fn open_for_delete(p: &Path) -> std::io::Result<fs::File> {
    fs::File::open(p)
}

/// Mark the held file for deletion: it goes when the handle closes.
#[cfg(windows)]
fn mark_delete(f: &fs::File, _path: &Path) -> std::io::Result<()> {
    use std::os::windows::io::AsRawHandle;
    use windows::Win32::Foundation::HANDLE;
    use windows::Win32::Storage::FileSystem::{FileDispositionInfo, SetFileInformationByHandle, FILE_DISPOSITION_INFO};
    let info = FILE_DISPOSITION_INFO { DeleteFile: true.into() };
    // SAFETY: the handle is open for DELETE and lives through the call; `info` is the struct the class names, with its size.
    unsafe {
        SetFileInformationByHandle(
            HANDLE(f.as_raw_handle()),
            FileDispositionInfo,
            &info as *const _ as *const std::ffi::c_void,
            std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
        )
    }
    .map_err(|e| std::io::Error::other(e.to_string()))
}

#[cfg(not(windows))]
fn mark_delete(_f: &fs::File, path: &Path) -> std::io::Result<()> {
    fs::remove_file(path)
}

/// Push a finished copy to the drive and give it the original's timestamp.
/// A flush that fails makes the copy a failure: swallowed, a later verify could
/// be served by the OS cache and call a photo safe that never reached the media.
/// A timestamp that cannot be set is ignored, silently (JW's ruling: the copy
/// still counts as copied and verified): the photo's content is what matters.
fn flush_and_stamp(writer: &fs::File, mtime: SystemTime) -> std::io::Result<()> {
    writer.sync_all()?;
    let _ = writer.set_modified(mtime);
    Ok(())
}

// ------------------------------------------------------------------ stacks

/// A kept stack: the filenames the user gathered, in one collection.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct GroupingStack {
    /// Lowercased collection folder path.
    pub collection: String,
    /// Filenames in this stack.
    pub files: Vec<String>,
    pub name: Option<String>,
}

/// `#[serde(default)]` on the struct: a stored blob that lacks (or cannot give) a field reads that field as its default and keeps the
/// others, so one new or damaged key does not reset the library root and every other setting with it (CAT-41).
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// Root of the photo library, e.g. `E:\Photography`
    pub library_root: String,
    /// Subfolder template. Tokens: {name} {yyyy} {mm} {dd} {date}
    pub folder_template: String,
    /// Gap that starts a new *event* on the import screen. An event is a
    /// shoot - the thing you name and import once - so this is hour-scale.
    /// Fine-grained scene grouping for culling happens later, in the library.
    pub gap_secs: i64,
    /// After an import, verify every freshly copied file from the library drive
    /// in a background job ([`verify_copies`]). Off, a fresh copy stays
    /// unverified, and Storylight will not offer to delete the originals.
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
    /// Ask "Are you sure? This can't be undone." before undoing an HDR merge, which deletes the
    /// merged file for good (JW, hdr-merge-plan.md D1). Off: undo deletes it at once. The
    /// dialog's own "Don't show this again" turns this off; Settings turns it back on.
    #[serde(default = "yes")]
    pub hdr_confirm_undo: bool,
    /// Keep a record of each run of Auto (what it measured and proposed, the parts it ran with), here in the catalog and nowhere else, so Auto can
    /// be tuned to the user's own edits later (#864; JW: "a setting, default on, for 'store data to train auto moving forward'"). Off stops new
    /// records; what is stored stays until the user deletes it.
    #[serde(default = "yes")]
    pub store_auto_training: bool,
    /// Make the describe-the-photo tags (waterfall, sunset, ... the person's words) by themselves (Settings > Images & Analysis, #1064; JW: "One checkbox
    /// should be 'auto-tag images'"). On, as it always was. Off: no describe tag is made or kept up to date; search by description still works.
    #[serde(default = "yes")]
    pub auto_tag_images: bool,
    /// Ask the project's public release list, at most once a day, whether a newer version is out, and say so in the notice bar (Settings > Advanced, #1090).
    /// On. Off: no request is ever made.
    #[serde(default = "yes")]
    pub check_for_updates: bool,
    /// A soft green or red glow around the big photo in full-view and the preview-view for a
    /// pick or a reject (#614; JW: "something you can disable in config"). Not shown in Develop.
    #[serde(default = "yes")]
    pub show_flag_in_preview: bool,
    /// The "processing" cover: while an agent works on a photo, the photo is blurred under a label the person can close (#939; JW 2026-11-15:
    /// "configurable, don't know if I will want that or not"). Settings > Advanced. Off: the agent's tools return ok and show nothing.
    #[serde(default = "yes")]
    pub processing_cover: bool,
    /// Auto corrects the white balance (Settings > Develop, #1069; JW 2026-12-13: "a setting default to yes"): on, Auto moves Temp together with the light,
    /// from the as-shot light toward the blend of as shot and grey world; off, Auto leaves Temp and Tint alone. A settings blob from before it reads as on.
    #[serde(default = "yes")]
    pub auto_wb: bool,
    /// Move to the next photo after P or X (Settings > Culling, #701; it was the Auto-advance toolbar button, #83). Off
    /// unless turned on: a cursor that moves unasked is worse than one that stays. Y, K and N always advance (#1073).
    #[serde(default)]
    pub advance_on_flag: bool,
    /// Where Export writes its JPEGs (docs/design/export.md section 3.4; a working name).
    /// Empty until the first export asks for it; the Export control and the Settings screen
    /// both set this one value.
    #[serde(default)]
    pub export_folder: String,
    /// The last export folders, newest first, at most [`EXPORT_RECENT_MAX`] (the Export screen offers them; #954). `export_folder` is the first.
    #[serde(default)]
    pub export_recent: Vec<String>,
    /// The Export screen's "High quality" choice, as the person last left it while it applied (#1066). Off until chosen.
    #[serde(default)]
    pub export_high_quality: bool,
    /// Where the user keeps the lensfun lens database (its `data/db` folder), read for the
    /// lens corrections (#604). Empty until chosen; none of the database is bundled.
    #[serde(default)]
    pub lensfun_folder: String,
    /// Apply the lens correction to raws that have no choice of their own (#688; JW: "we want to see images
    /// with lens correction applied"). A photo's edit stores its own choice (`lens_correction`) the first time
    /// it is edited, so changing this later leaves edited photos as they were.
    #[serde(default = "yes")]
    pub lens_correction_default: bool,
    /// Demosaic with RCD instead of the standard method (Malvar-He-Cutler) in the 100% view of preview-view and
    /// full-view, at 100% zoom and above (#711; JW: "use it as you propose for now but add it as a setting").
    #[serde(default = "yes")]
    pub rcd_preview_view: bool,
    /// The same in Develop at 100% zoom and above.
    #[serde(default = "yes")]
    pub rcd_develop: bool,
    /// The same in a full-size export, and in exports larger than full size.
    #[serde(default = "yes")]
    pub rcd_export: bool,
    /// Develop's photo view is drawn at a priority a step above normal, so it stays smooth while the machine is busy with other work
    /// (#1028; JW 258: "Yes"). Off, it is drawn at normal like everything else. Applied at once, no restart.
    #[serde(default = "yes")]
    pub render_above_normal: bool,
    /// Photo border widths in pixels (Settings > Culling and the palette's `/border`, #773; JW: "does config allow me to specify border
    /// size for flagged / current photos? it should"): a photo that is only flagged (1..=4, default 1), a selected one (default 2),
    /// and the active one, the focus cursor (default 2: JW's word is "active", #719). They drive the CSS variables of #772.
    #[serde(default = "border_flagged")]
    pub border_flagged: u8,
    #[serde(default = "border_selected")]
    pub border_selected: u8,
    #[serde(default = "border_selected")]
    pub border_active: u8,
    /// The gold wash over a selected photo, as a percent (0..=60, default 32; 0 turns it off).
    #[serde(default = "select_wash")]
    pub select_wash: u8,
    /// Settings > Appearance > Font size: Large rather than Normal (#1104).
    #[serde(default)]
    pub large_text: bool,
    /// Which defaults of the border widths this blob has been through (#914): 0 = before the widths became 2, 3 and 3 (a pick's green was too thin on a
    /// warm, light photo). Reading a blob below 2 moves a saved width that still equals its OLD default (1, 2, 2) to the new one, ONCE: any other saved
    /// width is JW's own choice and stays, and once the marker is 2 a deliberate `/border flagged 1` is not undone at the next start.
    #[serde(default)]
    pub border_defaults_v: u8,
    /// Collection privacy (Settings > Organize > Privacy, #707): which of the three features exist. A collection's Utilities card has a
    /// checkbox only for a feature that is on here. Archiving and Sensitive default on, Locked off (it has a warning to read first).
    /// Switching a feature off does not clear the flags already set on collections; it only takes the checkbox away.
    #[serde(default = "yes")]
    pub allow_archiving: bool,
    #[serde(default = "yes")]
    pub allow_sensitive: bool,
    #[serde(default)]
    pub allow_locked: bool,
    /// The waiting card (#970): whether it may show, and after how many seconds of waiting (1..=60, default 5: JW's "starting at 5s", store 234).
    #[serde(default = "yes")]
    pub wait_card: bool,
    #[serde(default = "wait_card_secs")]
    pub wait_card_secs: u32,
    /// How long a Locked collection stays open after its password is entered, in minutes (1..=240, default 10). The window is held in the
    /// app's memory only: a restart locks everything again.
    #[serde(default = "unlock_minutes")]
    pub unlock_minutes: u32,
    /// Places Storylight READS IN PLACE beside the library (#870, "Overflow": where JW keeps what does not fit on the SSD): never imported into,
    /// copied, moved or written to, apart from Delete's holding folder. Empty by default. An entry may name a drive that is not plugged in.
    #[serde(default)]
    pub overflow: Vec<OverflowRoot>,
    /// The folders Storylight looks in for photos, as the Settings screen lists them (#896, JW: "a list of all folders where it looks for images"), each
    /// with its own Read-only flag. The program reads them as `library_root` (the writable folder that holds the import destination), `library_more` (the other
    /// writable ones) and `overflow` (the Read-only ones, read in place: #870); [`Settings::normalized`] keeps the list and those fields in step on every read and
    /// save (so code that edits the fields keeps working). The screen sends the list, with `import_destination`, through [`Settings::from_folder_list`].
    #[serde(default)]
    pub folders: Option<Vec<OverflowRoot>>,
    /// Where an import goes by default (#896): a folder inside `library_root`, e.g. `E:/Photography/Imports`; the folder template applies below it.
    /// Empty (or outside `library_root`): `library_root` itself.
    #[serde(default)]
    pub import_destination: String,
    /// What the most recent import into each collection used (#1096, R18): its subfolder text and whether the "Into subfolder" box was on;
    /// the newest first. Written when an import starts; the Import card's Options step starts from it. See [`dest`].
    #[serde(default)]
    pub import_last: Vec<dest::ImportLast>,
    /// The collection the last import went into: the Options step starts on its tile.
    #[serde(default)]
    pub import_last_root: String,
    /// The excluded and Sensitive folders of the folder imports go into (#896): kept so that choosing another folder for imports does not lose what was set
    /// on it (the others keep theirs in `overflow`). Shown, and carried by the list; Synchronize does not apply them yet.
    #[serde(default)]
    pub library_exclude: Vec<String>,
    #[serde(default)]
    pub library_sensitive: Vec<String>,
    /// The other folders that are not Read-only (#896): Storylight writes there like in `library_root` (sidecars, moves, HDR output), but imports go
    /// into `library_root`'s. `overflow` is the Read-only ones, read in place (#870).
    #[serde(default)]
    pub library_more: Vec<OverflowRoot>,
}

/// One read-in-place place (#870): `{ path: "M:\media", name: "Overflow", exclude: ["M:\media\2026"], sensitive: ["M:\media\Private"] }`.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct OverflowRoot {
    /// The folder, e.g. `M:\media`.
    pub path: String,
    /// What the Library calls it.
    pub name: String,
    /// Folders below it the walk does not enter (JW: the 2026 leftovers). A year folder the library also has is skipped as well, when the walk runs.
    pub exclude: Vec<String>,
    /// Folders below it whose collections are registered SENSITIVE (#707) as the walk finds them, themselves and everything under them, so they
    /// never show on Home, in search or in Print until the user changes it.
    pub sensitive: Vec<String>,
    /// Storylight writes nothing in this folder (#896, JW's Read-only box): no sidecars, no moves or HDR output, nothing at all but Delete's holding folder,
    /// and imports cannot go into it. Off unless set, for a folder that comes from an Overflow place too.
    pub read_only: bool,
}

fn unlock_minutes() -> u32 {
    10
}

fn wait_card_secs() -> u32 {
    5
}

// #914 (JW 2026-11-15): a pick's green was too thin on a warm, light photo, so a flag is 2 px, and a selected or active photo 3 px (heavier than a flag)
/// The border-width defaults now in force (see [`Settings::border_defaults_v`]).
pub const BORDER_DEFAULTS_V: u8 = 2;
fn border_flagged() -> u8 {
    2
}
fn border_selected() -> u8 {
    3
}
fn select_wash() -> u8 {
    32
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
            hdr_confirm_undo: true,
            store_auto_training: true,
            auto_tag_images: true,
            check_for_updates: true,
            show_flag_in_preview: true,
            processing_cover: true,
            advance_on_flag: false,
            auto_wb: true,
            export_folder: String::new(),
            export_recent: Vec::new(),
            export_high_quality: false,
            lensfun_folder: String::new(),
            lens_correction_default: true,
            rcd_preview_view: true,
            rcd_develop: true,
            render_above_normal: true,
            rcd_export: true,
            border_flagged: border_flagged(),
            border_selected: border_selected(),
            border_active: border_selected(),
            select_wash: select_wash(),
            large_text: false,
            border_defaults_v: BORDER_DEFAULTS_V,
            allow_archiving: true,
            allow_sensitive: true,
            allow_locked: false,
            unlock_minutes: unlock_minutes(),
            wait_card: true,
            wait_card_secs: wait_card_secs(),
            overflow: Vec::new(),
            folders: None,
            import_destination: String::new(),
            import_last: Vec::new(),
            import_last_root: String::new(),
            library_exclude: Vec::new(),
            library_sensitive: Vec::new(),
            library_more: Vec::new(),
        }
    }
}

/// How many export folders the Export screen remembers (#954).
pub const EXPORT_RECENT_MAX: usize = 3;

impl Settings {
    /// An export went to `dir`: it is the export folder now and the newest of the recent ones. A folder already in the list moves to the front (the
    /// same folder written another way, by case or slash, counts as the same), and the list keeps at most [`EXPORT_RECENT_MAX`] (#954).
    pub fn remember_export_folder(&mut self, dir: &str) {
        let dir = dir.trim();
        if dir.is_empty() {
            return;
        }
        let key = |s: &str| pathkey::canon(s.trim());
        self.export_recent.retain(|r| key(r) != key(dir));
        self.export_recent.insert(0, dir.to_string());
        self.export_recent.truncate(EXPORT_RECENT_MAX);
        self.export_folder = dir.to_string();
    }

    /// The listed folders split the way the rest of the program reads them (#896): `library_root` (the writable folder that holds the import destination),
    /// its excludes and Sensitive folders, `library_more` (every other writable folder), `overflow` (the read-only ones, read in place: #870) and the
    /// import destination, made to sit inside `library_root` (the root itself when empty or elsewhere). The same `list` always gives the same split.
    fn split_folders(list: &[OverflowRoot], dest: &str) -> (String, Vec<String>, Vec<String>, Vec<OverflowRoot>, Vec<OverflowRoot>, String) {
        let inside = |p: &str, root: &str| {
            let (d, r) = (pathkey::canon(p), pathkey::canon(root));
            !r.is_empty() && (d == r || pathkey::is_under(p, root))
        };
        let writable: Vec<&OverflowRoot> = list.iter().filter(|f| !f.read_only).collect();
        let holder = writable.iter().position(|f| inside(dest, &f.path)).or(if writable.is_empty() { None } else { Some(0) });
        let Some(h) = holder else { return (String::new(), vec![], vec![], vec![], list.to_vec(), String::new()) };
        let lib = writable[h];
        let dest = if inside(dest, &lib.path) { dest.trim().to_string() } else { lib.path.clone() };
        let more = writable.iter().enumerate().filter(|(i, _)| *i != h).map(|(_, f)| (*f).clone()).collect();
        let ro = list.iter().filter(|f| f.read_only).cloned().collect();
        (lib.path.clone(), lib.exclude.clone(), lib.sensitive.clone(), more, ro, dest)
    }

    /// The settings with the folder list filled in (#896): the list is the folders Storylight looks in, each with a name, its excludes and Sensitive folders
    /// and a Read-only flag (off unless set: Storylight writes sidecars, moves and the rest there). The program still reads `library_root`, `library_more`
    /// and `overflow`; they are DERIVED from the list, and when code has edited them so they no longer match it (a rebuild putting back what the breadcrumbs
    /// hold, a tool) the list is rebuilt from them instead. A list from before it existed is built from `library_root` and `overflow`, once, every folder
    /// coming over with Read-only OFF (JW). Pure and idempotent. A folder on a drive that is not plugged in is as good as any other.
    pub fn normalized(mut self) -> Settings {
        // the border widths, once (#914): a saved width that is still the old default moves to the new one
        if self.border_defaults_v < BORDER_DEFAULTS_V {
            if self.border_flagged == 1 {
                self.border_flagged = border_flagged();
            }
            if self.border_selected == 2 {
                self.border_selected = border_selected();
            }
            if self.border_active == 2 {
                self.border_active = border_selected();
            }
            self.border_defaults_v = BORDER_DEFAULTS_V;
        }
        let leaf = |p: &str| pathkey::display_name(p);
        let named = |f: &OverflowRoot| {
            let n = f.name.trim();
            // the old default name "Overflow" was a word for the place, not a name of the folder: the folder's own name is the place's name now
            let n = if n.is_empty() || n == "Overflow" { leaf(f.path.trim()) } else { n.to_string() };
            OverflowRoot { path: f.path.trim().to_string(), name: n, exclude: f.exclude.clone(), sensitive: f.sensitive.clone(), read_only: f.read_only }
        };
        let list: Vec<OverflowRoot> = match self.folders.take() {
            Some(l) if !l.is_empty() => {
                let l: Vec<OverflowRoot> = l.iter().filter(|f| !f.path.trim().is_empty()).map(&named).collect();
                // the program's own fields agree with the list: it is the truth; they do not: someone edited them, and they are
                let (lr, ex, se, more, ro, _) = Settings::split_folders(&l, &self.import_destination);
                let same = |a: &[OverflowRoot], b: &[OverflowRoot]| a.len() == b.len() && a.iter().zip(b).all(|(x, y)| pathkey::canon(&x.path) == pathkey::canon(&y.path));
                let agrees = pathkey::canon(&lr) == pathkey::canon(&self.library_root) && same(&more, &self.library_more) && same(&ro, &self.overflow) && ex == self.library_exclude && se == self.library_sensitive;
                if agrees { l } else { Settings::from_fields(&self, &named) }
            }
            _ => Settings::from_fields(&self, &named),
        };
        let (lr, ex, se, more, ro, dest) = Settings::split_folders(&list, &self.import_destination);
        self.library_root = lr;
        self.library_exclude = ex;
        self.library_sensitive = se;
        self.library_more = more;
        self.overflow = ro;
        self.import_destination = trim_trailing_separator(&dest);
        self.folders = if list.is_empty() { None } else { Some(list) };
        self
    }

    /// The list the program's own fields spell: the library root, the other writable folders, then the read-only ones (the old Overflow places).
    fn from_fields(&self, named: &dyn Fn(&OverflowRoot) -> OverflowRoot) -> Vec<OverflowRoot> {
        let mut list = Vec::new();
        if !self.library_root.trim().is_empty() {
            list.push(named(&OverflowRoot { path: self.library_root.clone(), exclude: self.library_exclude.clone(), sensitive: self.library_sensitive.clone(), ..OverflowRoot::default() }));
        }
        for o in self.library_more.iter().chain(self.overflow.iter()) {
            if !o.path.trim().is_empty() {
                list.push(named(o));
            }
        }
        list
    }

    /// The settings the Settings screen sent: its `folders` list (in its order, each with its Read-only flag) and `import_destination`, made into the
    /// program's fields by [`Settings::normalized`]. A list that is empty empties them all. Without a list (an older screen, a tool) it is just `normalized`.
    pub fn from_folder_list(mut self) -> Settings {
        let Some(mut list) = self.folders.take() else { return self.normalized() };
        list.retain(|f| !f.path.trim().is_empty());
        if list.is_empty() {
            self.library_root = String::new();
            self.library_exclude = vec![];
            self.library_sensitive = vec![];
            self.library_more = vec![];
            self.overflow = vec![];
            self.import_destination = String::new();
            self.folders = None;
            return self.normalized();
        }
        // the fields are set from the list so that they agree with it: it is the truth
        let (lr, ex, se, more, ro, dest) = Settings::split_folders(&list, &self.import_destination);
        self.library_root = lr;
        self.library_exclude = ex;
        self.library_sensitive = se;
        self.library_more = more;
        self.overflow = ro;
        self.import_destination = dest;
        self.folders = Some(list);
        self.normalized()
    }
}

/// A folder text as the settings keep it: exactly as the person typed or picked it (its own separators, its own case) but for the trailing separators, which
/// the location module's rule says are not part of the place (a drive root keeps its one). A text that is no place stays as it was.
pub fn trim_trailing_separator(p: &str) -> String {
    let t = p.trim();
    // the module's text has as many characters as `t` less the trailing separators it drops, so the same count taken from `t` is `t` without them
    let kept = location::keep_case_of_text(t).chars().count();
    if kept < t.chars().count() {
        t.chars().take(kept).collect()
    } else {
        t.to_string()
    }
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
    // an import goes under the import destination (#896): a folder inside a listed folder; before the list, under the library root
    let base = if settings.import_destination.trim().is_empty() { &settings.library_root } else { &settings.import_destination };
    let mut p = PathBuf::from(base);
    for part in location::parts(&rel) {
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

/// Re-apply every stored merge to a fresh scan. `names` are the stored names by event key: a merged event has its earliest member's
/// key, so the name of the earliest NAMED member is carried onto it (a name stored under a later member's key would otherwise be
/// lost when the names are put on after the merge, IMP-38).
pub fn apply_merges(mut groups: Vec<Group>, merges: &[Vec<String>], volume_id: &str, names: &BTreeMap<String, String>) -> Vec<Group> {
    for set in merges {
        let present: Vec<String> = groups
            .iter()
            .filter(|g| set.contains(&g.key))
            .map(|g| g.key.clone())
            .collect();
        if present.len() > 1 {
            for g in groups.iter_mut().filter(|g| present.contains(&g.key)) {
                g.name = names.get(&g.key).cloned();
            }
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

/// An event's key holds the epoch of its first file, and Windows reads a FAT or exFAT card's local time with the CURRENT offset
/// (not the offset of the file's date), so when the clocks change, every event shot on the other side of the change moves by an
/// hour and misses what was stored under its old key: its name, its merges and splits and its import record (#796: an October event
/// read "Import 1797 photos" after the clocks went back, though the library held it). A group whose key matches nothing stored
/// therefore takes the stored key of the event with the same volume and first file whose epoch is exactly one hour off, and, when
/// there is none, the one stored import whose content hash (the hash of its file names) is the group's own. Nothing stored is
/// rewritten: the group simply wears the key it was stored under, so the name, the edits and the record all find it.
///
/// `stored` is every key held anywhere (imports, names, merges, splits); `import_hashes` is each import's key and content hash.
pub fn adopt_stored_keys(mut groups: Vec<Group>, stored: &BTreeSet<String>, import_hashes: &BTreeMap<String, String>) -> Vec<Group> {
    const HOUR: i64 = 3600;
    // (volume, first file, epoch) of a key; the volume may hold anything, so read from the right.
    fn parts(key: &str) -> Option<(&str, &str, i64)> {
        let mut it = key.rsplitn(3, '|');
        let epoch = it.next()?.parse().ok()?;
        let first = it.next()?;
        let volume = it.next()?;
        Some((volume, first, epoch))
    }
    let mut taken: BTreeSet<String> = groups.iter().map(|g| g.key.clone()).collect();
    for g in groups.iter_mut() {
        if stored.contains(&g.key) {
            continue;
        }
        let one_hour_off: Vec<&String> = stored
            .iter()
            .filter(|k| !taken.contains(*k))
            .filter(|k| {
                parts(k).is_some_and(|(v, f, e)| v == g.anchor.volume_id && f == g.anchor.first_file && (e - g.anchor.start_epoch).abs() == HOUR)
            })
            .collect();
        let by_content: Vec<&String> = import_hashes
            .iter()
            .filter(|(k, h)| !taken.contains(*k) && **h == g.content_hash && parts(k).is_some_and(|(v, _, _)| v == g.anchor.volume_id))
            .map(|(k, _)| k)
            .collect();
        let found = match (one_hour_off.as_slice(), by_content.as_slice()) {
            ([k], _) => Some((*k).clone()),
            ([], [k]) => Some((*k).clone()),
            _ => None,
        };
        if let Some((volume, first, epoch)) = found.as_deref().and_then(parts) {
            let (volume, first) = (volume.to_string(), first.to_string());
            taken.remove(&g.key);
            g.anchor = GroupAnchor { volume_id: volume, first_file: first, start_epoch: epoch };
            g.key = g.anchor.key();
            taken.insert(g.key.clone());
        }
    }
    groups
}

/// Apply stored names and import records onto a fresh scan.
pub fn decorate(
    groups: &mut [Group],
    names: &BTreeMap<String, String>,
    imports: &BTreeMap<String, ImportRecord>,
) {
    for g in groups.iter_mut() {
        // the name stored under this key, else the one a merge carried onto it (see `apply_merges`)
        g.name = names.get(&g.key).cloned().or(g.name.take());
        if let Some(rec) = imports.get(&g.key) {
            g.changed_since_import = rec.content_hash != g.content_hash;
            g.imported = Some(rec.clone());
        }
    }
}

#[cfg(test)]
mod merge_name_tests {
    use super::*;

    fn group(first_file: &str, epoch: i64) -> Group {
        let shot = Shot { path: format!("D:/card/{first_file}"), filename: first_file.into(), captured: "2026-01-01 10:00:00".into(), epoch, size: 10, is_raw: true };
        build_group(vec![shot], "vol")
    }

    /// IMP-38: merging an unnamed earlier event with a named later one keeps the name. The merged event has the earlier event's key, so
    /// a name stored under the later one's key used to vanish when the names were put on after the merge.
    #[test]
    fn merging_an_unnamed_earlier_event_with_a_named_later_one_shows_the_name() {
        let (a, b) = (group("a.cr3", 1000), group("b.cr3", 900_000));
        let names: BTreeMap<String, String> = [(b.key.clone(), "Sunset".to_string())].into();
        let merges = vec![vec![a.key.clone(), b.key.clone()]];
        let mut groups = apply_merges(vec![a.clone(), b.clone()], &merges, "vol", &names);
        decorate(&mut groups, &names, &BTreeMap::new());
        assert_eq!(groups.len(), 1);
        assert_eq!(groups[0].key, a.key, "the merged event keeps the earlier key");
        assert_eq!(groups[0].name.as_deref(), Some("Sunset"));
        // a name under the earlier key wins over the later one's
        let both: BTreeMap<String, String> = [(a.key.clone(), "Dawn".to_string()), (b.key.clone(), "Sunset".to_string())].into();
        let mut groups = apply_merges(vec![a, b], &merges, "vol", &both);
        decorate(&mut groups, &both, &BTreeMap::new());
        assert_eq!(groups[0].name.as_deref(), Some("Dawn"));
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

        // The key before #50, for a forward-slash path: unchanged, so that what is cached under it can be adopted.
        let md = fs::metadata(&forward).unwrap();
        let mtime = md.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        let mut h = blake3::Hasher::new();
        h.update(forward.to_ascii_lowercase().as_bytes());
        h.update(&mtime.as_secs().to_le_bytes());
        h.update(&md.len().to_le_bytes());
        h.update(&320u32.to_le_bytes());
        assert_eq!(thumb_cache_key_stamped(&forward, 320).unwrap(), h.finalize().to_hex().to_string(), "the older key must not move");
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

    /// IMP-39 / LIB-93: a picture whose stored top-left block is red and top-right block green comes out upright with the blocks where
    /// the EXIF spec puts them for each of the 8 orientation tags (the camera's row 0 / column 0 land on these sides), at the sizes the
    /// tag implies, through the thumbnail and through the preview path. `0` is top-left, `1` top-right, `2` bottom-right, `3` bottom-left.
    #[test]
    fn all_eight_exif_orientations_put_the_marked_corners_where_the_spec_says() {
        let dir = scratch("eight");
        // tag -> (corner of the stored top-left, red block; corner of the stored top-right, green block)
        let want: [(u16, usize, usize); 8] = [(1, 0, 1), (2, 1, 0), (3, 2, 3), (4, 3, 2), (5, 0, 3), (6, 1, 2), (7, 2, 1), (8, 3, 0)];
        let marked = || {
            image::RgbImage::from_fn(60, 40, |x, y| {
                if x < 12 && y < 12 {
                    image::Rgb([255, 0, 0])
                } else if x >= 48 && y < 12 {
                    image::Rgb([0, 255, 0])
                } else {
                    image::Rgb([40, 40, 200])
                }
            })
        };
        let at = |img: &image::RgbImage, corner: usize| {
            let (w, h) = img.dimensions();
            let (x, y) = match corner {
                0 => (6, 6),
                1 => (w - 7, 6),
                2 => (w - 7, h - 7),
                _ => (6, h - 7),
            };
            *img.get_pixel(x, y)
        };
        let is = |p: image::Rgb<u8>, red: bool| if red { p.0[0] > 200 && p.0[1] < 80 } else { p.0[1] > 200 && p.0[0] < 80 };
        for (tag, red_at, green_at) in want {
            let path = jpeg_with_orientation(&dir.join(format!("t{tag}.jpg")), tag);
            let sides = if tag >= 5 { (40, 60) } else { (60, 40) };
            for (how, img) in [
                ("thumbnail", image::load_from_memory(&thumbnail_jpeg_from_rgb(&path, marked(), 2048).unwrap()).unwrap().into_rgb8()),
                ("preview", orient(marked(), tag as u32)),
            ] {
                assert_eq!(img.dimensions(), sides, "{how}, tag {tag}: size");
                assert!(is(at(&img, red_at), true), "{how}, tag {tag}: red should be in corner {red_at}, got {:?}", at(&img, red_at));
                assert!(is(at(&img, green_at), false), "{how}, tag {tag}: green should be in corner {green_at}, got {:?}", at(&img, green_at));
            }
        }
        let _ = fs::remove_dir_all(&dir);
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
mod settings_tests {
    /// #954: the recent export folders: newest first, no repeats (a folder written another way is the same one), at most three; the first is the export folder.
    #[test]
    fn recent_export_folders_are_newest_first_without_repeats_and_at_most_three() {
        let mut s = super::Settings::default();
        for d in ["E:/a", "E:/b", "E:/c", "E:/d"] {
            s.remember_export_folder(d);
        }
        assert_eq!(s.export_recent, ["E:/d", "E:/c", "E:/b"], "the oldest falls off");
        s.remember_export_folder("e:\\C\\");
        assert_eq!(s.export_recent, ["e:\\C\\", "E:/d", "E:/b"], "the same folder moves to the front, written as given");
        assert_eq!(s.export_folder, "e:\\C\\");
        s.remember_export_folder("  ");
        assert_eq!(s.export_recent.len(), 3, "an empty folder is not remembered");
    }

    use super::*;

    /// #864: 'Store data to train Auto' is on unless the user turned it off (JW: default on), and a blob from before reads as on.
    /// #870 (the survey's B8): a thumbnail of a photo on a drive that is not there is a READ failure, never "undecodable": the app records an
    /// undecodable photo for good (a warning on its tile) and an unplugged M: must not mark 58,000 of them. Every kind of file, a missing folder and a
    /// missing drive letter alike.
    #[test]
    fn a_thumbnail_of_a_photo_on_a_drive_that_is_not_there_is_a_read_failure_not_a_decode_failure() {
        let gone = std::env::temp_dir().join(format!("sl-no-such-drive-{}", std::process::id())).join("media");
        let mut paths: Vec<String> = ["cr3", "cr2", "nef", "arw", "dng", "jpg", "jpeg", "png", "tif"]
            .iter()
            .map(|e| gone.join(format!("a.{e}")).to_string_lossy().into_owned())
            .collect();
        // a drive letter with nothing on it (Windows): the last letter nobody has
        if let Some(l) = ('D'..='Z').rev().find(|l| !std::path::Path::new(&format!("{l}:\\")).exists()) {
            for e in ["cr3", "dng", "jpg"] {
                paths.push(format!("{l}:/media/1999/a.{e}"));
            }
        }
        for p in &paths {
            let e = thumbnail_jpeg(p, 320).expect_err(p);
            assert!(is_read_failure(&e), "{p}: a file that cannot be read is not undecodable: {e:#}");
        }
    }

    #[test]
    fn settings_without_overflow_read_none_and_a_saved_overflow_comes_back_whole() {
        let old: Settings = serde_json::from_str(r#"{"library_root":"E:/p","folder_template":"{name}","gap_secs":60,"verify_after_copy":true}"#).unwrap();
        assert!(old.overflow.is_empty(), "an older blob has no Overflow place");
        let mut s = Settings::default();
        s.overflow = vec![OverflowRoot { path: "M:/media".into(), name: "Overflow".into(), exclude: vec!["M:/media/2026".into()], sensitive: vec!["M:/media/Private".into()], read_only: true }];
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.overflow, s.overflow);
    }

    #[test]
    fn storing_data_to_train_auto_is_on_by_default_and_an_older_blob_reads_as_on() {
        assert!(Settings::default().auto_tag_images && Settings::default().store_auto_training);
        assert!(serde_json::from_str::<Settings>("{}").unwrap().auto_tag_images, "a blob from before reads as on");
        assert!(!serde_json::from_str::<Settings>(&serde_json::to_string(&Settings { auto_tag_images: false, ..Settings::default() }).unwrap()).unwrap().auto_tag_images, "off is kept");
        let old: Settings = serde_json::from_str(r#"{"library_root":"","folder_template":"{name}","gap_secs":60,"verify_after_copy":true}"#).unwrap();
        assert!(old.store_auto_training, "a blob from before reads as on");
        let off = Settings { store_auto_training: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.store_auto_training, "off is kept");
    }

    /// #970: the waiting card is on and shows after 5 s by default, a settings blob from before reads the same, and a choice survives a round trip.
    #[test]
    fn the_waiting_card_settings_default_on_at_five_seconds_and_survive_a_round_trip() {
        let d = Settings::default();
        assert!(d.wait_card && d.wait_card_secs == 5, "on, after 5 s");
        let old: Settings = serde_json::from_str(r#"{"library_root":"","folder_template":"{name}","gap_secs":60,"verify_after_copy":true}"#).unwrap();
        assert!(old.wait_card && old.wait_card_secs == 5, "a blob from before reads as on, 5 s");
        let set = Settings { wait_card: false, wait_card_secs: 20, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
        assert!(!back.wait_card && back.wait_card_secs == 20, "a choice survives");
    }

    #[test]
    fn the_three_rcd_settings_are_on_by_default_and_an_older_blob_reads_as_on() {
        let d = Settings::default();
        assert!(d.rcd_preview_view && d.rcd_develop && d.rcd_export, "RCD is on as JW decided (#711)");
        assert!(d.render_above_normal, "Develop's picture is drawn above normal priority as JW said yes (#1028)");
        let old: Settings = serde_json::from_str(r#"{"library_root":"","folder_template":"{name}","gap_secs":60,"verify_after_copy":true}"#).unwrap();
        assert!(old.render_above_normal, "a blob from before reads as on (#1028)");
        let off = Settings { render_above_normal: false, ..Settings::default() };
        assert!(!serde_json::from_str::<Settings>(&serde_json::to_string(&off).unwrap()).unwrap().render_above_normal, "and off is kept (#1028)");
        assert!(old.rcd_preview_view && old.rcd_develop && old.rcd_export, "a blob from before reads as on");
        let off = Settings { rcd_develop: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.rcd_develop && back.rcd_export && back.rcd_preview_view, "one off is kept, the others stay on");
    }

    #[test]
    fn the_flag_glow_setting_is_on_by_default_and_survives_a_round_trip() {
        assert!(!Settings::default().advance_on_flag, "advancing after P and X is off unless turned on (#701)");
        assert!(Settings::default().show_flag_in_preview, "on unless turned off");
        let old: Settings = serde_json::from_str(r#"{"library_root":"","folder_template":"{name}","gap_secs":60,"verify_after_copy":true}"#).unwrap();
        assert!(old.show_flag_in_preview, "a settings blob from before the setting reads as on");
        assert!(!old.advance_on_flag, "...and a blob from before the advance setting reads as off");
        assert!(Settings::default().auto_wb && old.auto_wb, "Auto corrects the white balance: on by default, and a blob from before the setting reads as on (#1069)");
        let off: Settings = serde_json::from_str(r#"{"library_root":"","folder_template":"{name}","gap_secs":60,"verify_after_copy":true,"auto_wb":false}"#).unwrap();
        assert!(!off.auto_wb, "...and off is kept");
        assert_eq!((old.border_flagged, old.border_selected, old.border_active, old.select_wash), (2, 3, 3, 32), "...and one from before the border settings has the default widths and wash (#773)");
        // #914: the saved border widths that are still the OLD defaults move to the new ones, once; a width JW chose stays; the marker makes it once
        let saved = |json: &str| serde_json::from_str::<Settings>(json).unwrap().normalized();
        let m = saved(r#"{"border_flagged":1,"border_selected":2,"border_active":2}"#);
        assert_eq!((m.border_flagged, m.border_selected, m.border_active, m.border_defaults_v), (2, 3, 3, 2), "a saved 1/2/2 becomes 2/3/3");
        let m = saved(r#"{"border_flagged":4,"border_selected":1,"border_active":2}"#);
        assert_eq!((m.border_flagged, m.border_selected, m.border_active), (4, 1, 3), "a saved 4 stays 4 and a 1 on the selected width stays; only the widths equal to their old defaults move");
        let m = saved(r#"{"border_flagged":1,"border_selected":2,"border_active":2,"border_defaults_v":2}"#);
        assert_eq!((m.border_flagged, m.border_selected, m.border_active), (1, 2, 2), "once the marker is set, a saved 1 stays 1");
        let again = m.clone().normalized();
        assert_eq!((again.border_flagged, again.border_defaults_v), (1, 2), "and a second read changes nothing");
        assert_eq!(Settings::default().border_defaults_v, BORDER_DEFAULTS_V, "a fresh settings blob has been through it");
        let blank = saved(r#"{}"#);
        assert_eq!((blank.border_flagged, blank.border_selected, blank.border_active), (2, 3, 3), "a blob with no widths gets the new defaults");
        let off = Settings { show_flag_in_preview: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.show_flag_in_preview, "off is kept");
    }

    #[test]
    fn the_processing_cover_setting_is_on_by_default_reads_on_from_an_old_blob_and_off_is_kept() {
        assert!(Settings::default().processing_cover, "on unless turned off (#939)");
        let old: Settings = serde_json::from_str(r#"{"library_root":"","folder_template":"{name}","gap_secs":60,"verify_after_copy":true}"#).unwrap();
        assert!(old.processing_cover, "a settings blob from before the setting reads as on");
        let off = Settings { processing_cover: false, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&off).unwrap()).unwrap();
        assert!(!back.processing_cover, "off is kept");
    }

    #[test]
    fn the_privacy_settings_default_to_archiving_and_sensitive_on_locked_off_ten_minutes() {
        let d = Settings::default();
        assert!(d.allow_archiving && d.allow_sensitive && !d.allow_locked);
        assert_eq!(d.unlock_minutes, 10);
        let old: Settings = serde_json::from_str(r#"{"library_root":"","folder_template":"{name}","gap_secs":60,"verify_after_copy":true}"#).unwrap();
        assert!(old.allow_archiving && old.allow_sensitive && !old.allow_locked && old.unlock_minutes == 10, "a blob from before #707 reads as the defaults");
        let on = Settings { allow_locked: true, unlock_minutes: 25, ..Settings::default() };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&on).unwrap()).unwrap();
        assert!(back.allow_locked && back.unlock_minutes == 25, "a choice survives a round trip");
    }
}

#[cfg(test)]
mod cr3_prvw_tests {
    use super::*;
    use crate::copycheck::sample::bmff_box;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-prvw-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    fn jpeg(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 128])))
            .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Jpeg)
            .unwrap();
        out
    }

    /// `uuid` box with id `id` and `body`.
    fn uuid_box(id: &[u8; 16], body: &[u8]) -> Vec<u8> {
        bmff_box(b"uuid", &[id.as_slice(), body].concat())
    }

    /// The PRVW box as an R5 writes it: 16 bytes (width, height and the JPEG's
    /// length among them), then `jpeg`, claiming `claimed` bytes of JPEG.
    fn prvw_box(w: u16, h: u16, jpeg: &[u8], claimed: u32) -> Vec<u8> {
        let mut head = vec![0, 0, 0, 0, 0, 1];
        head.extend_from_slice(&w.to_be_bytes());
        head.extend_from_slice(&h.to_be_bytes());
        head.extend_from_slice(&[0, 2]);
        head.extend_from_slice(&claimed.to_be_bytes());
        bmff_box(b"PRVW", &[head, jpeg.to_vec()].concat())
    }

    /// A CR3 laid out like an R5's: ftyp, moov (with Canon's metadata uuid),
    /// the XMP uuid, the preview uuid holding `prvw`, then mdat.
    fn cr3_with(prvw: &[u8]) -> Vec<u8> {
        let canon_meta = [0x85, 0xc0, 0xb6, 0x87, 0x82, 0x0f, 0x11, 0xe0, 0x81, 0x11, 0xf4, 0xce, 0x46, 0x2b, 0x6a, 0x48];
        let xmp = [0xbe, 0x7a, 0xcf, 0xcb, 0x97, 0xa9, 0x42, 0xe8, 0x9c, 0x71, 0x99, 0x94, 0x91, 0xe3, 0xaf, 0xac];
        [
            bmff_box(b"ftyp", b"crx \0\0\0\x01crx isom"),
            bmff_box(b"moov", &uuid_box(&canon_meta, &bmff_box(b"THMB", &jpeg(16, 12)))),
            uuid_box(&xmp, b"<x:xmpmeta/>"),
            uuid_box(&CR3_PREVIEW_UUID, &[vec![0, 0, 0, 0, 0, 0, 0, 1], prvw.to_vec()].concat()),
            bmff_box(b"mdat", &[0x55; 4096]),
        ]
        .concat()
    }

    /// The PRVW JPEG is found past the boxes before it and returned byte for
    /// byte; `thumbnail_jpeg` shrinks it for a size it covers (the fake file
    /// has nothing rawler can read, so a thumbnail at all means PRVW was
    /// used), and falls back to rawler (here an error) for a size it doesn't.
    #[test]
    fn the_prvw_jpeg_makes_a_cr3s_thumbnail() {
        let dir = scratch("read");
        let big = jpeg(400, 300);
        let file = dir.join("IMG_0001.CR3");
        fs::write(&file, cr3_with(&prvw_box(400, 300, &big, big.len() as u32))).unwrap();
        assert_eq!(cr3_prvw_jpeg(&file).unwrap(), Some(big.clone()), "the PRVW JPEG, exactly");

        let path = file.to_string_lossy();
        let thumb = image::load_from_memory(&thumbnail_jpeg(&path, 320).unwrap()).unwrap();
        assert_eq!((thumb.width(), thumb.height()), (320, 240), "shrunk from the PRVW JPEG");
        assert!(thumbnail_jpeg(&path, 2000).is_err(), "a size over the PRVW's long edge reads the full preview");
        assert!(thumbnail_jpeg(&path, 401).is_err(), "so does one the PRVW turns out too small for");

        let none = dir.join("IMG_0002.CR3");
        fs::write(&none, copycheck::sample::file("cr3", b"pixels")).unwrap();
        assert_eq!(cr3_prvw_jpeg(&none).unwrap(), None, "a CR3 with no preview box");
        let _ = fs::remove_dir_all(&dir);
    }

    /// A file cut short anywhere, or with a length that lies, is an error or
    /// no preview: never a panic, never a JPEG, and never an allocation the
    /// size the file claims.
    #[test]
    fn a_cut_short_or_lying_cr3_is_an_error_not_a_panic() {
        let dir = scratch("broken");
        let small = jpeg(40, 30);
        let good = cr3_with(&prvw_box(40, 30, &small, small.len() as u32));
        let file = dir.join("IMG_0001.CR3");
        let jpeg_ends = good.len() - (8 + 4096);
        for cut in 0..good.len() {
            fs::write(&file, &good[..cut]).unwrap();
            match cr3_prvw_jpeg(&file) {
                Ok(Some(j)) => assert!(cut >= jpeg_ends && j == small, "cut at {cut} of {}: a JPEG only once it is all there", good.len()),
                Ok(None) | Err(_) => assert!(cut < jpeg_ends, "cut at {cut}: the whole PRVW is there, yet no JPEG"),
            }
        }
        let mut huge_box = good.clone();
        huge_box.splice(24..24, [0xFF, 0xFF, 0xFF, 0xF0, b'f', b'r', b'e', b'e']);
        for (why, bytes) in [
            ("a JPEG length past its box", cr3_with(&prvw_box(40, 30, &small, u32::MAX - 16))),
            ("a box size past the file, before the preview", huge_box),
            ("no JPEG in the box", cr3_with(&prvw_box(40, 30, &[0u8; 64], 64))),
        ] {
            fs::write(&file, &bytes).unwrap();
            assert!(cr3_prvw_jpeg(&file).is_err(), "{why}");
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_dng_thumbnail_key_differs_from_the_one_made_before_the_preview_fix_and_other_photos_keep_theirs() {
        let dir = std::env::temp_dir().join(format!("sl-dngkey-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let old_key = |p: &Path, px: u32| {
            let md = fs::metadata(p).unwrap();
            let mtime = md.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
            let mut h = blake3::Hasher::new();
            h.update(pathkey::canon(&p.to_string_lossy()).as_bytes());
            h.update(&mtime.as_secs().to_le_bytes());
            h.update(&md.len().to_le_bytes());
            h.update(&px.to_le_bytes());
            h.finalize().to_hex().to_string()
        };
        let (dng, jpg) = (dir.join("a-SL-HDR.dng"), dir.join("b.jpg"));
        fs::write(&dng, b"x").unwrap();
        fs::write(&jpg, b"y").unwrap();
        assert_ne!(thumb_cache_key_stamped(&dng.to_string_lossy(), 1024).unwrap(), old_key(&dng, 1024), "a DNG's cached 120 px copy misses (and is not adopted)");
        assert_eq!(thumb_cache_key_stamped(&jpg.to_string_lossy(), 1024).unwrap(), old_key(&jpg, 1024), "another photo's older key is unchanged, so what is cached under it is adopted");
        let _ = fs::remove_dir_all(&dir);
    }

    /// On real CR3s (`STORYLIGHT_TEST_RAW`, then crates/pipeline/live-tests):
    /// the PRVW JPEG decodes with a long edge of at most 1620, and the 320 px
    /// thumbnail made from it has the size and orientation the full-size
    /// preview gave. SKIP without one. Set `STORYLIGHT_TEST_RAW` to a portrait
    /// frame to check the turn.
    #[test]
    fn a_real_cr3s_thumbnail_keeps_its_shape() {
        let live = Path::new(env!("CARGO_MANIFEST_DIR")).join("../pipeline/live-tests");
        let mut raws: Vec<PathBuf> = std::env::var_os("STORYLIGHT_TEST_RAW").map(PathBuf::from).into_iter().collect();
        raws.extend(fs::read_dir(live).into_iter().flatten().flatten().map(|e| e.path()));
        raws.retain(|p| p.is_file() && ext_of(p).as_deref() == Some("cr3"));
        if raws.is_empty() {
            eprintln!("SKIP: no CR3 (set STORYLIGHT_TEST_RAW to one, or put one in crates/pipeline/live-tests)");
            return;
        }
        for p in &raws {
            let prvw = image::load_from_memory(&cr3_prvw_jpeg(p).unwrap().expect("an R5 CR3 has a PRVW box")).unwrap();
            let long = prvw.width().max(prvw.height());
            assert!((320..=CR3_PRVW_PX).contains(&long), "{}: PRVW long edge {long}", p.display());

            let path = p.to_string_lossy();
            let size = |j: &[u8]| image::load_from_memory(j).map(|i| (i.width(), i.height())).unwrap();
            let full = rawler::analyze::extract_thumbnail_pixels(p, &Default::default()).unwrap().into_rgb8();
            let before = size(&thumbnail_jpeg_from_rgb(&path, full, 320).unwrap());
            assert_eq!(size(&thumbnail_jpeg(&path, 320).unwrap()), before, "{}: the same size and turn", p.display());
        }
    }
}

#[cfg(test)]
mod copy_atomicity_tests {
    use super::*;
    use crate::copycheck::sample;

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

        let (tmp, hash, len) = copy_to_temp(&src, &dest).unwrap();
        assert!(!dest.exists(), "dest must not exist before commit");
        assert!(tmp.exists(), "the staged temp must exist");
        assert_eq!(hash, blake3::hash(&bytes), "streamed hash matches source");
        assert_eq!(len, bytes.len() as u64, "the source's length is returned");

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
            let bytes = sample::file("cr3", &vec![i.wrapping_add(1); 1024 * (i as usize + 1)]);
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
    use crate::copycheck::sample;

    fn scratch(tag: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("sl-samename-{tag}-{}-{nanos}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// A card file called `name` whose picture data is `body`: a minimal valid
    /// file of its extension's kind (see [`sample::file`]), so these tests copy
    /// a sound file and raise no broken-card-file warning.
    fn shot(dir: &Path, name: &str, body: &[u8]) -> Shot {
        let p = dir.join(name);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        let bytes = sample::file(&ext_of(&p).unwrap_or_default(), body);
        fs::write(&p, &bytes).unwrap();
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
        assert_eq!(fs::read(dest.join("IMG_0001-2.CR3")).unwrap(), sample::file("cr3", b"november photo, other size"));
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// Hard rule 1 (AGENTS): an import only reads the card. Whatever the import does (a copy, a same-named file already at the destination, a re-run that
    /// skips, verified or not), each card file is still where it was, byte for byte, and its modified time is unchanged.
    #[test]
    fn an_import_leaves_every_card_file_where_it_was_byte_for_byte() {
        for verify in [true, false] {
            let src = scratch("cardsafe-src");
            let dest = scratch("cardsafe-dest");
            fs::write(dest.join("IMG_0001.CR3"), b"already here, other photo").unwrap();
            let shots = vec![shot(&src, "100CANON/IMG_0001.CR3", b"card one"), shot(&src, "101CANON/IMG_0002.CR3", b"card two!")];
            let before: Vec<(String, Vec<u8>, std::time::SystemTime)> =
                shots.iter().map(|s| (s.path.clone(), fs::read(&s.path).unwrap(), fs::metadata(&s.path).unwrap().modified().unwrap())).collect();
            let first = import_group("k", &shots, &dest, verify, |_| {}, || {}).unwrap();
            let again = import_group("k", &shots, &dest, verify, |_| {}, || {}).unwrap();
            assert_eq!(first.copied, 2, "verify={verify}");
            assert_eq!(again.copied, 0, "the re-run copies nothing new");
            assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), b"already here, other photo", "the same-named file at the destination is never overwritten");
            for (path, bytes, mtime) in &before {
                assert!(Path::new(path).is_file(), "{path} is still on the card");
                assert_eq!(&fs::read(path).unwrap(), bytes, "{path} unchanged");
                assert_eq!(fs::metadata(path).unwrap().modified().unwrap(), *mtime, "{path} not touched");
            }
            assert_eq!(fs::read_dir(&src).unwrap().count(), 2, "nothing was added to the card");
            fs::remove_dir_all(&src).ok();
            fs::remove_dir_all(&dest).ok();
        }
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
        let mut want = vec![sample::file("cr3", b"first"), sample::file("cr3", b"second!")];
        want.sort();
        assert_eq!(got, want);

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
        fs::write(dest.join("IMG_0001.CR3"), sample::file("cr3", b"AAAA")).unwrap();
        let incoming = shot(&src, "IMG_0001.CR3", b"BBBB");
        let out = import_group("k", &[incoming], &dest, false, |_| {}, || {}).unwrap();
        assert_eq!((out.copied, out.skipped), (1, 0));
        assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), sample::file("cr3", b"AAAA"));
        assert_eq!(fs::read(dest.join("IMG_0001-2.CR3")).unwrap(), sample::file("cr3", b"BBBB"));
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
        let (tmp, _, _) = copy_to_temp(&src, &dest).unwrap();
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
            .map(|e| String::from_utf8_lossy(&fs::read(e.unwrap().path()).unwrap()).into_owned())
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
        let full = sample::file("cr3", b"full photo bytes");
        for stub in [&b""[..], &full[..full.len() / 2]] {
            let src = scratch("stub-src");
            let dest = scratch("stub-dest");
            fs::write(dest.join("IMG_0001.CR3"), stub).unwrap();
            let incoming = shot(&src, "IMG_0001.CR3", b"full photo bytes");
            let out = import_group("k", &[incoming], &dest, true, |_| {}, || {}).unwrap();
            assert!(out.verified, "{:?}", out.failures);
            assert_eq!(names(&dest), vec!["IMG_0001.CR3"], "no -2 next to a stub");
            assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), full);
            fs::remove_dir_all(&src).ok();
            fs::remove_dir_all(&dest).ok();
        }
    }

    /// #484 (12): a stub is cleared by taking it aside, looking again and only then deleting, so a complete photo another import published at the
    /// name between the look and the delete is never deleted. Temp folders only. The race itself is the third and fourth case: what is at the name
    /// when it is taken aside is not a stub any more.
    #[test]
    fn a_stub_is_cleared_but_a_photo_that_took_its_name_is_never_deleted() {
        let src = scratch("clear-src");
        let dest = scratch("clear-dest");
        let full = sample::file("cr3", b"the card's photo");
        let incoming = shot(&src, "IMG_0001.CR3", b"the card's photo");
        let name = dest.join("IMG_0001.CR3");
        let mut hash = None;
        // a real stub: gone, and nothing is left behind under any name
        fs::write(&name, &full[..full.len() / 2]).unwrap();
        assert_eq!(clear_stub(&name, Path::new(&incoming.path), incoming.size, &mut hash), Ok(StubCleared::Gone));
        assert!(names(&dest).is_empty(), "a stub leaves nothing behind: {:?}", names(&dest));
        // the name is already free (someone else cleared it): free
        assert_eq!(clear_stub(&name, Path::new(&incoming.path), incoming.size, &mut hash), Ok(StubCleared::Gone));
        // the same photo, complete, got there in the gap: it is put back, byte for byte
        fs::write(&name, &full).unwrap();
        assert_eq!(clear_stub(&name, Path::new(&incoming.path), incoming.size, &mut hash), Ok(StubCleared::Replaced));
        assert_eq!(fs::read(&name).unwrap(), full, "the complete photo was not deleted");
        assert_eq!(names(&dest), vec!["IMG_0001.CR3"], "and nothing is left under another name: {:?}", names(&dest));
        // another photo of the same name and size: put back too
        let other = vec![7u8; full.len()];
        fs::write(&name, &other).unwrap();
        assert_eq!(clear_stub(&name, Path::new(&incoming.path), incoming.size, &mut hash), Ok(StubCleared::Replaced));
        assert_eq!(fs::read(&name).unwrap(), other, "another photo is not deleted either");
        assert_eq!(names(&dest), vec!["IMG_0001.CR3"]);
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// #484 (16): a destination that keeps changing under an import (here: another import's aborted stub appears at the name again each time it is
    /// cleared) ends that photo's copy after `MAX_RACES_PER_SLOT` lost races with a message, never loops, never leaves a wrong file at the name or a
    /// staged file behind, and the other photo of the import still lands.
    #[test]
    fn a_destination_that_keeps_changing_ends_the_copy_after_the_race_cap() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let src = scratch("race-src");
        let dest = scratch("race-dest");
        let a = shot(&src, "IMG_0001.CR3", &sample::file("cr3", &[1u8; 4096]));
        let b = shot(&src, "IMG_0002.CR3", &sample::file("cr3", &[2u8; 4096]));
        let staged = AtomicUsize::new(0);
        let stage = |from: &Path, to: &Path| {
            let r = copy_to_temp(from, to)?;
            if to.file_name().is_some_and(|n| n == "IMG_0001.CR3") {
                staged.fetch_add(1, Ordering::SeqCst);
                fs::write(to, b"").unwrap(); // the other import's stub, back at the name before this copy is published
            }
            Ok(r)
        };
        let out = import_group_via("k", &[a, b], &dest, false, |_| {}, || {}, |_| {}, stage).unwrap();
        assert_eq!(out.failures.len(), 1, "{:?}", out.failures);
        assert!(out.failures[0].contains("keeps changing"), "{:?}", out.failures);
        assert_eq!(staged.load(Ordering::SeqCst), MAX_RACES_PER_SLOT as usize + 1, "tried once and again up to the cap, then stopped");
        assert_eq!(out.copied, 1, "the other photo landed");
        assert!(dest.join("IMG_0002.CR3").is_file());
        assert_eq!(fs::metadata(dest.join("IMG_0001.CR3")).map(|m| m.len()).unwrap_or(0), 0, "no half-written photo at the contested name");
        let left: Vec<String> = names(&dest).into_iter().filter(|n| n.contains(".tmp") || n.contains(".held")).collect();
        assert!(left.is_empty(), "no staged or quarantined file is left behind: {left:?}");
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// #484 (14), pinned: the same bytes in two card folders of ONE first import are two photos with one name, so they get two slots and are written
    /// twice (planning does not hash every source to find twins; each is hashed as it is copied). Nothing is lost, and a re-run finds both there and
    /// writes nothing.
    #[test]
    fn identical_bytes_in_two_card_folders_land_twice_and_a_rerun_writes_nothing() {
        let src = scratch("twin-src");
        let dest = scratch("twin-dest");
        let a = shot(&src, "100CANON/IMG_0001.CR3", b"the same bytes");
        let b = shot(&src, "101CANON/IMG_0001.CR3", b"the same bytes");
        let out = import_group("k", &[a.clone(), b.clone()], &dest, true, |_| {}, || {}).unwrap();
        assert_eq!((out.copied, out.skipped), (2, 0));
        assert!(out.verified, "{:?}", out.failures);
        assert_eq!(names(&dest), vec!["IMG_0001-2.CR3", "IMG_0001.CR3"]);
        let again = import_group("k", &[a, b], &dest, true, |_| {}, || {}).unwrap();
        assert_eq!((again.copied, again.skipped), (0, 2), "found by content, nothing new written");
        assert_eq!(names(&dest), vec!["IMG_0001-2.CR3", "IMG_0001.CR3"], "no third file");
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// #484 (15): the extended-length form that the publish uses turns Windows' path normalisation off, so a destination typed with "." or ".."
    /// segments used to fail at the publish. They are resolved in the text first. The same folder, spelled with and without them, takes the photo.
    #[cfg(windows)]
    #[test]
    fn a_destination_with_dot_segments_is_published_to() {
        let src = scratch("dots-src");
        let base = scratch("dots-dest");
        let a = shot(&src, "IMG_0001.CR3", b"a photo");
        let spelled = base.join("lib").join(".").join("x").join("..").join("2026");
        let out = import_group("k", &[a.clone()], &spelled, true, |_| {}, || {}).unwrap();
        assert_eq!(out.copied, 1, "{:?}", out.failures);
        assert!(out.failures.is_empty(), "{:?}", out.failures);
        assert!(base.join("lib").join("2026").join("IMG_0001.CR3").is_file(), "it landed in the folder the text names");
        let wide = |p: &Path| String::from_utf16_lossy(&extended_wide(p)[..]).trim_end_matches('\0').to_string();
        assert_eq!(wide(Path::new(r"C:\a\.\b\..\c\x.cr3")), r"\\?\C:\a\c\x.cr3");
        assert_eq!(wide(Path::new(r"C:\..\x.cr3")), r"\\?\C:\x.cr3", "a .. at the root stays at the root");
        assert_eq!(wide(Path::new(r"\\?\C:\a\..\b")), r"\\?\C:\a\..\b", "an extended path is taken literally");
        assert_eq!(wide(Path::new(r"\\srv\share\a\..\b")), r"\\?\UNC\srv\share\b");
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&base).ok();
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
        fs::write(dest.join("IMG_0001-2.CR3"), sample::file("cr3", b"Y")).unwrap();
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
        fs::write(&locked, sample::file("cr3", b"same size!")).unwrap();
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
        fs::write(dest.join("IMG_0001.CR3"), sample::file("cr3", b"same")).unwrap();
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
        assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), sample::file("cr3", b"A raw"));
        assert_eq!(fs::read(dest.join("IMG_0001-2.JPG")).unwrap(), sample::file("jpg", b"B jpeg"));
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
        assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), sample::file("cr3", b"long path photo"));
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
        assert_eq!(fs::read(dest.join("IMG_0001-2.CR3")).unwrap(), sample::file("cr3", b"photo"));
        fs::remove_dir_all(&src).ok();
        fs::remove_dir_all(&dest).ok();
    }
}

/// The size-and-header check at import, and the later verify of what was copied.
#[cfg(test)]
mod copy_check_tests {
    use super::*;
    use crate::copycheck::sample;

    /// A fresh folder named after the test and the process (tests run in
    /// parallel), removed when dropped.
    struct Scratch(PathBuf);
    impl std::ops::Deref for Scratch {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn scratch(tag: &str) -> Scratch {
        let d = std::env::temp_dir().join(format!("sl-copychk-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }

    /// A card file with exactly `bytes` in it.
    fn card_file(dir: &Path, name: &str, bytes: &[u8]) -> Shot {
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

    /// The real staging step, then `damage` done to the staged file: a drive
    /// that lost or changed something between the write and the publish.
    fn staged_then(damage: impl Fn(&Path) + Sync) -> impl Fn(&Path, &Path) -> Result<(PathBuf, blake3::Hash, u64)> + Sync {
        move |src, dest| {
            let staged = copy_to_temp(src, dest)?;
            damage(&staged.0);
            Ok(staged)
        }
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut v: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        v.sort();
        v
    }

    /// The import tells its caller about each file as it lands, in the order of
    /// the shots, with the file's mtime: the copied ones, and the ones found
    /// already there on a second run; a file that fails is not announced (#559).
    #[test]
    fn each_file_is_announced_as_it_lands_in_order() {
        let (src, dest) = (scratch("landed-src"), scratch("landed-dest"));
        let shots: Vec<Shot> = ["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0003.CR3"]
            .iter()
            .enumerate()
            .map(|(i, n)| card_file(&src, n, &sample::file("cr3", &[i as u8 + 1; 4096])))
            .collect();
        let mut heard: Vec<Landed> = Vec::new();
        let mut seen_at_announce: Vec<bool> = Vec::new();
        let out = import_group_landing("k", &shots, &dest, false, |_| {}, || {}, |l| {
            seen_at_announce.push(Path::new(&l.path).is_file());
            heard.push(l);
        })
        .unwrap();
        assert_eq!((out.copied, out.skipped), (3, 0));
        let tails: Vec<String> = heard.iter().map(|l| Path::new(&l.path).file_name().unwrap().to_string_lossy().into_owned()).collect();
        assert_eq!(tails, vec!["IMG_0001.CR3", "IMG_0002.CR3", "IMG_0003.CR3"], "in the order of the shots");
        assert!(seen_at_announce.iter().all(|b| *b), "each file is in the folder by the time it is announced");
        assert!(heard.iter().all(|l| l.mtime.is_some()), "with its modification time");

        // The same import again: everything is found there, and still announced.
        let mut again: Vec<Landed> = Vec::new();
        let out = import_group_landing("k", &shots, &dest, false, |_| {}, || {}, |l| again.push(l)).unwrap();
        assert_eq!((out.copied, out.skipped), (0, 3));
        assert_eq!(again, heard, "files found already there are announced as well");
    }

    #[test]
    fn a_file_that_fails_is_not_announced() {
        let (src, dest) = (scratch("landed-fail-src"), scratch("landed-fail-dest"));
        let shots = vec![
            card_file(&src, "IMG_0001.CR3", &sample::file("cr3", &[1u8; 4096])),
            card_file(&src, "IMG_0002.CR3", &sample::file("cr3", &[2u8; 4096])),
        ];
        // The second copy comes out with a zeroed header.
        let zero_second = |tmp: &Path| {
            if tmp.to_string_lossy().contains("IMG_0002") {
                let mut b = fs::read(tmp).unwrap();
                b[..16].fill(0);
                fs::write(tmp, b).unwrap();
            }
        };
        let mut heard = Vec::new();
        let out = import_group_via("k", &shots, &dest, false, |_| {}, || {}, |l| heard.push(l.path), staged_then(zero_second)).unwrap();
        assert_eq!(out.failures.len(), 1, "{:?}", out.failures);
        assert_eq!(heard.len(), 1, "only the file that landed is announced: {heard:?}");
        assert!(heard[0].ends_with("IMG_0001.CR3"));
    }

    #[test]
    fn a_copy_cut_short_fails_the_size_check_and_nothing_lands() {
        let (src, dest) = (scratch("cut-src"), scratch("cut-dest"));
        // A JPEG, whose header does not reach the end: only the size check can see the loss.
        let shot = card_file(&src, "IMG_0001.JPG", &sample::file("jpg", &[3u8; 4000]));
        let cut_one_byte = |tmp: &Path| {
            let f = fs::OpenOptions::new().write(true).open(tmp).unwrap();
            f.set_len(f.metadata().unwrap().len() - 1).unwrap();
        };
        let out = import_group_via("k", &[shot], &dest, false, |_| {}, || {}, |_| {}, staged_then(cut_one_byte)).unwrap();
        assert_eq!(out.failures.len(), 1, "{:?}", out.failures);
        assert!(out.failures[0].starts_with("IMG_0001.JPG: ") && out.failures[0].contains("bytes"), "{:?}", out.failures);
        assert_eq!((out.copied, out.skipped, out.verified), (0, 0, false));
        assert!(out.copied_files.is_empty());
        assert_eq!(names(&dest), Vec::<String>::new(), "nothing at the real name, and no staged file left");
    }

    #[test]
    fn a_damaged_header_fails_the_header_check_and_nothing_lands() {
        for (name, ext) in [("IMG_0001.CR3", "cr3"), ("IMG_0002.DNG", "dng"), ("IMG_0003.JPG", "jpg"), ("IMG_0004.PNG", "png")] {
            let (src, dest) = (scratch(&format!("hdr-src-{ext}")), scratch(&format!("hdr-dest-{ext}")));
            let valid = sample::file(ext, &[3u8; 4000]);
            // A valid file of its kind is copied...
            let out = import_group("k", &[card_file(&src, name, &valid)], &dest, false, |_| {}, || {}).unwrap();
            assert_eq!((out.copied, out.failures.len()), (1, 0), ".{ext}: {:?}", out.failures);
            assert_eq!(fs::read(dest.join(name)).unwrap(), valid);
            // ...and the same file with its first bytes zeroed on the way is not.
            let zero_head = |tmp: &Path| {
                let mut b = fs::read(tmp).unwrap();
                b[..16].fill(0);
                fs::write(tmp, b).unwrap();
            };
            let (src, dest) = (scratch(&format!("hdr2-src-{ext}")), scratch(&format!("hdr2-dest-{ext}")));
            let out = import_group_via("k", &[card_file(&src, name, &valid)], &dest, false, |_| {}, || {}, |_| {}, staged_then(zero_head)).unwrap();
            assert_eq!(out.failures.len(), 1, ".{ext}: {:?}", out.failures);
            assert!(out.failures[0].starts_with(&format!("{name}: ")), "{:?}", out.failures);
            assert_eq!((out.copied, out.verified), (0, false), ".{ext}");
            assert!(out.warnings.is_empty(), ".{ext}: the card's own file is fine, so the damaged copy is a failure, not a warning: {out:?}");
            assert_eq!(names(&dest), Vec::<String>::new(), ".{ext}: nothing at the real name, no staged file left");
        }
    }

    /// The check is per file: one that fails does not stop the import, and only
    /// the files that landed are counted and listed.
    #[test]
    fn a_file_that_fails_the_check_does_not_stop_the_others_of_its_group() {
        let (src, dest) = (scratch("mix-src"), scratch("mix-dest"));
        let shots: Vec<Shot> = (0..3u8).map(|i| card_file(&src, &format!("IMG_000{i}.CR3"), &sample::file("cr3", &[i + 1; 2000]))).collect();
        // Only the middle file's staged copy is damaged (the staged name is the real name plus ".tmp...").
        let zero_the_middle = |tmp: &Path| {
            if tmp.file_name().unwrap().to_string_lossy().starts_with("IMG_0001.CR3") {
                let mut b = fs::read(tmp).unwrap();
                b[..16].fill(0);
                fs::write(tmp, b).unwrap();
            }
        };
        let out = import_group_via("k", &shots, &dest, false, |_| {}, || {}, |_| {}, staged_then(zero_the_middle)).unwrap();
        assert_eq!(out.copied, 2, "the files either side of the bad one are copied");
        assert_eq!(out.failures.len(), 1, "{:?}", out.failures);
        assert!(out.failures[0].starts_with("IMG_0001.CR3: "), "{:?}", out.failures);
        let listed: Vec<&str> = out.copied_files.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(listed, vec!["IMG_0000.CR3", "IMG_0002.CR3"], "a failed file is not in `copied_files`");
        assert!(!out.verified, "one failure and the import is not verified");
        assert_eq!(names(&dest), vec!["IMG_0000.CR3", "IMG_0002.CR3"], "the bad one left nothing, not even a staged file");
    }

    /// #487 (3): a flush that fails fails the FRAME at the import_group level. A `copy_to_temp` that swallowed the flush error (`.ok()`)
    /// would publish the file and count it copied; the others of the group are unaffected and nothing is left behind.
    #[test]
    fn a_failing_flush_fails_the_frame_and_publishes_nothing_for_it() {
        let (src, dest) = (scratch("flushfail-src"), scratch("flushfail-dest"));
        let shots: Vec<Shot> = (0..3u8).map(|i| card_file(&src, &format!("IMG_000{i}.CR3"), &sample::file("cr3", &[i + 1; 2000]))).collect();
        let flush_fails_for_the_middle = |s: &Path, d: &Path| {
            copy_to_temp_flushing(s, d, |w, t| {
                if d.file_name().unwrap().to_string_lossy() == "IMG_0001.CR3" {
                    Err(std::io::Error::other("the drive refused the flush"))
                } else {
                    flush_and_stamp(w, t)
                }
            })
        };
        let out = import_group_via("k", &shots, &dest, false, |_| {}, || {}, |_| {}, flush_fails_for_the_middle).unwrap();
        assert_eq!(out.copied, 2, "the files either side are copied");
        assert_eq!(out.failures.len(), 1, "{:?}", out.failures);
        assert!(out.failures[0].starts_with("IMG_0001.CR3: ") && out.failures[0].contains("refused the flush"), "{:?}", out.failures);
        let listed: Vec<&str> = out.copied_files.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(listed, vec!["IMG_0000.CR3", "IMG_0002.CR3"], "the frame whose flush failed is not announced");
        assert!(!out.verified, "a failed frame leaves the import unverified");
        assert_eq!(names(&dest), vec!["IMG_0000.CR3", "IMG_0002.CR3"], "nothing for it, not even a staged file");
    }

    /// A card file that is itself broken (0 bytes, or cut short because the card
    /// was pulled or the battery died) has a faithful copy that fails the same
    /// header rule. Nothing can make the card's file whole, so the copy is
    /// published exactly as it is and reported as a warning, not a failure; the
    /// rest of the event is unaffected and `verified` follows the usual rule.
    #[test]
    fn a_broken_card_file_is_copied_as_it_is_and_warned_about() {
        let good = sample::file("cr3", &[7u8; 3000]);
        let cut_short = good[..good.len() - 500].to_vec(); // its mdat box claims more than the file holds
        for (what, broken) in [("zero", Vec::new()), ("cut", cut_short)] {
            for verify in [false, true] {
                let tag = format!("{what}-{verify}");
                let (src, dest) = (scratch(&format!("warn-src-{tag}")), scratch(&format!("warn-dest-{tag}")));
                let shots = [card_file(&src, "IMG_0001.CR3", &broken), card_file(&src, "IMG_0002.CR3", &good)];
                let out = import_group("k", &shots, &dest, verify, |_| {}, || {}).unwrap();
                let why = format!("{what}, verify {verify}: {out:?}");

                assert!(out.failures.is_empty(), "{why}");
                assert_eq!((out.copied, out.skipped), (2, 0), "{why}");
                assert_eq!(out.warnings.len(), 1, "{why}");
                let w = &out.warnings[0];
                assert!(w.starts_with("IMG_0001.CR3: ") && w.contains("card") && w.contains("header"), "names the file and what is wrong: {w}");
                assert_eq!(fs::read(dest.join("IMG_0001.CR3")).unwrap(), broken, "copied exactly as it is: {why}");
                assert_eq!(names(&dest), vec!["IMG_0001.CR3", "IMG_0002.CR3"], "{why}");
                let kept: Vec<(&str, String)> = out.copied_files.iter().map(|c| (c.name.as_str(), c.hash.clone())).collect();
                let want = [("IMG_0001.CR3", blake3::hash(&broken)), ("IMG_0002.CR3", blake3::hash(&good))].map(|(n, h)| (n, h.to_hex().to_string()));
                assert_eq!(kept, want, "its hash is kept like any fresh copy's: {why}");
                // A warning does not block `verified`: it follows whether the verify pass read the copies back.
                assert_eq!(out.verified, verify, "{why}");
                let report = verify_copies(&out.copied_files, |_, _| {});
                assert_eq!((report.checked, report.bad.len()), (2, 0), "the verify pass hashes the broken file like any other: {report:?}");
            }
        }
    }

    /// Only a copy that is faithful to its broken card file is kept. Anything
    /// else is a failure with nothing left at the real name: a copy whose header
    /// fails differently from the card file's, a copy of a different size, and
    /// (the other tests above) a copy of a good file that was damaged.
    #[test]
    fn a_broken_card_file_whose_copy_is_damaged_further_is_still_a_failure() {
        let good = sample::file("cr3", &[7u8; 3000]);
        let cut_short = good[..good.len() - 500].to_vec();
        let mut no_byte_order = sample::file("dng", &[5u8; 2000]); // a TIFF raw with its header zeroed: "no byte-order mark"
        no_byte_order[..16].fill(0);
        let zero_head = |tmp: &Path| {
            let mut b = fs::read(tmp).unwrap();
            b[..16].fill(0);
            fs::write(tmp, b).unwrap();
        };
        let one_byte_more = |tmp: &Path| {
            let mut b = fs::read(tmp).unwrap();
            b.push(0);
            fs::write(tmp, b).unwrap();
        };
        type Damage = Box<dyn Fn(&Path) + Sync>;
        let cases: [(&str, &str, Vec<u8>, Damage); 2] = [
            ("header fails differently", "IMG_0001.CR3", cut_short, Box::new(zero_head)),
            ("header fails alike, size differs", "IMG_0002.DNG", no_byte_order, Box::new(one_byte_more)),
        ];
        for (i, (what, name, broken, damage)) in cases.into_iter().enumerate() {
            let (src, dest) = (scratch(&format!("further-src-{i}")), scratch(&format!("further-dest-{i}")));
            let out = import_group_via("k", &[card_file(&src, name, &broken)], &dest, false, |_| {}, || {}, |_| {}, staged_then(damage)).unwrap();
            assert_eq!(out.failures.len(), 1, "{what}: {out:?}");
            assert!(out.failures[0].starts_with(&format!("{name}: ")), "{what}: {:?}", out.failures);
            assert!(out.warnings.is_empty(), "{what}: {out:?}");
            assert_eq!((out.copied, out.verified), (0, false), "{what}");
            assert!(out.copied_files.is_empty(), "{what}");
            assert_eq!(names(&dest), Vec::<String>::new(), "{what}: nothing at the real name, and no staged file left");
        }
    }

    /// A warned file leaves the card by the same gate as any other: only when a
    /// file with its size and its blake3 is found in the destination.
    #[test]
    fn a_warned_file_is_deleted_from_the_card_only_after_its_copy_hashes_identical() {
        let (card, dest) = (scratch("warn-del-card"), scratch("warn-del-dest"));
        let good = sample::file("cr3", &[7u8; 3000]);
        let cut_short = good[..good.len() - 500].to_vec();
        let shots = [
            card_file(&card, "IMG_0001.CR3", &good),
            card_file(&card, "IMG_0002.CR3", b""),
            card_file(&card, "IMG_0003.CR3", &cut_short),
        ];
        let out = import_group("k", &shots, &dest, true, |_| {}, || {}).unwrap();
        assert_eq!((out.copied, out.failures.len(), out.warnings.len(), out.verified), (3, 0, 2, true), "{out:?}");

        // One byte of the cut-short file's copy is not what the card holds (same size, other bytes).
        let mut damaged = fs::read(dest.join("IMG_0003.CR3")).unwrap();
        damaged[100] ^= 1;
        fs::write(dest.join("IMG_0003.CR3"), damaged).unwrap();

        let r = delete_verified_from_card(&shots, &dest, &[card.to_path_buf()]);
        assert_eq!((r.deleted, r.missing.clone(), r.failed.len()), (2, vec!["IMG_0003.CR3".to_string()], 0), "{r:?}");
        assert!(!Path::new(&shots[0].path).exists(), "the good file left the card");
        assert!(!Path::new(&shots[1].path).exists(), "the 0-byte file left the card: its copy is identical");
        assert!(Path::new(&shots[2].path).exists(), "the file whose copy differs stays on the card");
    }

    /// One flipped byte in the picture data is what the quick check cannot see:
    /// it passes at import and is found by verifying the copies.
    #[test]
    fn a_flipped_byte_passes_the_import_and_is_caught_by_verify_copies() {
        let (src, dest) = (scratch("flip-src"), scratch("flip-dest"));
        let at = sample::file("cr3", b"").len() + 100; // inside the picture data
        let flip = move |tmp: &Path| {
            let mut b = fs::read(tmp).unwrap();
            b[at] ^= 1;
            fs::write(tmp, b).unwrap();
        };
        let shot = || card_file(&src, "IMG_0001.CR3", &sample::file("cr3", &[0x55u8; 4096]));

        let out = import_group_via("k", &[shot()], &dest, false, |_| {}, || {}, |_| {}, staged_then(flip)).unwrap();
        assert!(out.failures.is_empty(), "the size and header look right: {:?}", out.failures);
        assert_eq!(out.copied, 1);
        assert!(!out.verified, "a fresh copy is not verified until it has been verified");
        assert_eq!(out.copied_files.len(), 1);
        let report = verify_copies(&out.copied_files, |_, _| {});
        assert_eq!(report.checked, 1);
        assert_eq!(report.bad.len(), 1, "{report:?}");
        assert_eq!(report.bad[0].dest, dest.join("IMG_0001.CR3").to_string_lossy());
        assert!(report.bad[0].reason.contains("card"), "{}", report.bad[0].reason);
        assert!(report.moved.is_empty(), "a file that is there and differs is bad, not moved: {report:?}");

        // The same, verifying inside the import: the import reports the file and is not verified.
        let dest2 = scratch("flip-dest2");
        let out = import_group_via("k", &[shot()], &dest2, true, |_| {}, || {}, |_| {}, staged_then(flip)).unwrap();
        assert_eq!(out.failures.len(), 1, "{:?}", out.failures);
        assert!(out.failures[0].starts_with("IMG_0001.CR3: "), "{:?}", out.failures);
        assert!(!out.verified);
        assert!(dest2.join("IMG_0001.CR3").exists(), "a bad copy is reported, not moved or deleted");
    }

    #[test]
    fn verify_copies_goes_one_file_at_a_time_and_names_each_bad_one() {
        let (src, dest) = (scratch("vc-src"), scratch("vc-dest"));
        let shots: Vec<Shot> = (0..4u8).map(|i| card_file(&src, &format!("IMG_000{i}.CR3"), &sample::file("cr3", &[i + 1; 2000]))).collect();
        let out = import_group("k", &shots, &dest, false, |_| {}, || {}).unwrap();
        assert_eq!(out.copied_files.len(), 4);

        let mut seen = Vec::new();
        let clean = verify_copies(&out.copied_files, |i, c| seen.push((i, c.name.clone())));
        assert_eq!((clean.checked, clean.bad.len(), clean.moved.len()), (4, 0, 0), "{clean:?}");
        let order: Vec<(usize, String)> = (0..4).map(|i| (i, format!("IMG_000{i}.CR3"))).collect();
        assert_eq!(seen, order, "before_each runs once per file, in order");

        fs::remove_file(dest.join("IMG_0001.CR3")).unwrap(); // moved away
        let f = fs::OpenOptions::new().write(true).open(dest.join("IMG_0002.CR3")).unwrap();
        f.set_len(100).unwrap(); // cut short
        drop(f);
        let mut b = fs::read(dest.join("IMG_0003.CR3")).unwrap();
        let last = b.len() - 1;
        b[last] ^= 0x80; // one bit
        fs::write(dest.join("IMG_0003.CR3"), b).unwrap();

        let report = verify_copies(&out.copied_files, |_, _| {});
        let name = |p: &String| Path::new(p).file_name().unwrap().to_string_lossy().into_owned();
        assert_eq!(report.checked, 3, "a copy that is gone is not looked at: {report:?}");
        assert_eq!(report.moved.iter().map(name).collect::<Vec<_>>(), vec!["IMG_0001.CR3"], "{report:?}");
        let bad: Vec<String> = report.bad.iter().map(|b| name(&b.dest)).collect();
        assert_eq!(bad, vec!["IMG_0002.CR3", "IMG_0003.CR3"], "a copy that is there and differs is bad: {report:?}");
        assert!(report.bad[0].reason.contains("100 bytes"), "{}", report.bad[0].reason);
    }

    /// A fresh copy the user moves out of the folder before the verify reaches it
    /// (Move to new collection, recycling an undecodable file) is not a bad copy:
    /// it does not fail the verify or keep the import from counting as verified.
    #[test]
    fn a_copy_moved_away_before_the_verify_does_not_fail_it() {
        WORKERS_FOR_TEST.with(|c| c.set(Some(1))); // these read the progress of one file at a time (#288: three at once announce a file before its neighbour is counted)
        let (src, dest) = (scratch("gone-src"), scratch("gone-dest"));
        let shots: Vec<Shot> = (0..3u8).map(|i| card_file(&src, &format!("IMG_000{i}.CR3"), &sample::file("cr3", &[i + 1; 1000]))).collect();
        // `pace` runs before each file; the first file is moved away before the third.
        let mut calls = 0;
        let pace = || {
            calls += 1;
            if calls == 3 {
                fs::remove_file(dest.join("IMG_0000.CR3")).unwrap();
            }
        };
        let out = import_group("k", &shots, &dest, true, |_| {}, pace).unwrap();
        assert!(out.failures.is_empty(), "{:?}", out.failures);
        assert!(out.verified, "the copy that was moved away does not keep the import from being verified");
        assert_eq!(out.copied, 3);
        assert_eq!(names(&dest), vec!["IMG_0001.CR3", "IMG_0002.CR3"]);
    }

    /// Every fresh copy gone when the verify reaches it (the library drive
    /// unplugged, the folder renamed): nothing was read back, so nothing is
    /// verified, though no copy is bad.
    #[test]
    fn a_verify_that_reads_no_copy_does_not_verify_the_import() {
        let (src, dest) = (scratch("none-src"), scratch("none-dest"));
        let shots: Vec<Shot> = (0..3u8).map(|i| card_file(&src, &format!("IMG_000{i}.CR3"), &sample::file("cr3", &[i + 1; 1000]))).collect();
        let clear_the_folder = |p: ImportProgress| {
            if p.phase == "verify" {
                for e in fs::read_dir(&*dest).unwrap() {
                    fs::remove_file(e.unwrap().path()).unwrap();
                }
            }
        };
        let out = import_group("k", &shots, &dest, true, clear_the_folder, || {}).unwrap();
        assert_eq!((out.copied, out.failures.len()), (3, 0), "{:?}", out.failures);
        assert_eq!(names(&dest), Vec::<String>::new(), "the copies are gone when the verify reaches them");
        assert!(!out.verified, "no copy was hashed, so none is verified");
    }

    /// The hash kept from the copy is the source's, and `verified` says what has
    /// been checked: a fresh copy only once it has been verified, a file found
    /// already there (and compared with the source) already.
    #[test]
    fn copies_keep_the_hash_and_verified_follows_whether_the_verify_ran() {
        let (src, dest) = (scratch("kept-src"), scratch("kept-dest"));
        let bytes: Vec<Vec<u8>> = (0..3u8).map(|i| sample::file("cr3", &vec![i + 7; 1500 + 100 * i as usize])).collect();
        let shots: Vec<Shot> = bytes.iter().enumerate().map(|(i, b)| card_file(&src, &format!("IMG_000{i}.CR3"), b)).collect();

        let first = import_group("k", &shots, &dest, false, |_| {}, || {}).unwrap();
        assert!(!first.verified, "fresh copies, not yet verified");
        let want: Vec<CopiedFile> = bytes
            .iter()
            .enumerate()
            .map(|(i, b)| CopiedFile {
                name: format!("IMG_000{i}.CR3"),
                dest: dest.join(format!("IMG_000{i}.CR3")).to_string_lossy().into_owned(),
                size: b.len() as u64,
                hash: blake3::hash(b).to_hex().to_string(),
                source: card_key(&shots[i]),
            })
            .collect();
        assert_eq!(first.copied_files, want);

        // Everything is there now: found, compared, verified, nothing copied.
        let again = import_group("k", &shots, &dest, false, |_| {}, || {}).unwrap();
        assert_eq!((again.copied, again.skipped), (0, 3));
        assert!(again.copied_files.is_empty(), "only fresh copies are listed");
        assert!(again.verified, "files compared with the source need no further verify");

        let dest2 = scratch("kept-dest2");
        let done = import_group("k", &shots, &dest2, true, |_| {}, || {}).unwrap();
        assert!(done.verified && done.failures.is_empty(), "{:?}", done.failures);
        assert_eq!(done.copied_files.len(), 3);
    }

    /// `bytes_verified` is bytes whose hash has been compared: a file found
    /// already at the destination (both sides hashed), and, with `verify`, each
    /// fresh copy as the verify pass reaches it. The size-and-header check at
    /// copy time adds nothing: a fresh copy is shown as copied (`bytes_done`).
    #[test]
    fn the_verified_bar_counts_only_bytes_that_were_hashed_back() {
        WORKERS_FOR_TEST.with(|c| c.set(Some(1))); // these read the progress of one file at a time (#288: three at once announce a file before its neighbour is counted)
        let (src, dest, dest2) = (scratch("bar-src"), scratch("bar-dest"), scratch("bar-dest2"));
        let shots: Vec<Shot> = (0..3u8).map(|i| card_file(&src, &format!("IMG_000{i}.CR3"), &sample::file("cr3", &[i; 1000]))).collect();
        let total: u64 = shots.iter().map(|s| s.size).sum();
        let last = |events: &[ImportProgress]| events.last().map(|p| (p.phase.clone(), p.bytes_done, p.bytes_verified));

        // Verify off, the first file already there: it was compared with the source, so it
        // counts; the two fresh copies were only checked for size and header, so they do not.
        fs::write(dest.join("IMG_0000.CR3"), fs::read(&shots[0].path).unwrap()).unwrap();
        let mut events = Vec::new();
        let out = import_group("k", &shots, &dest, false, |p| events.push(p), || {}).unwrap();
        assert_eq!((out.copied, out.skipped), (2, 1));
        let copying: Vec<u64> = events.iter().filter(|p| p.phase == "copy").map(|p| p.bytes_verified).collect();
        assert_eq!(copying, vec![0, shots[0].size, shots[0].size], "{events:?}");
        assert_eq!(last(&events), Some(("done".to_string(), total, shots[0].size)), "{events:?}");

        // Verify on, nothing there: the copy pass verifies nothing; the verify pass does, file by file.
        let mut events = Vec::new();
        import_group("k", &shots, &dest2, true, |p| events.push(p), || {}).unwrap();
        assert!(events.iter().filter(|p| p.phase == "copy").all(|p| p.bytes_verified == 0), "{events:?}");
        let verifying: Vec<(String, u64)> = events.iter().filter(|p| p.phase == "verify").map(|p| (p.current.clone(), p.bytes_verified)).collect();
        let want: Vec<(String, u64)> = vec![
            ("IMG_0000.CR3".into(), 0),
            ("IMG_0001.CR3".into(), shots[0].size),
            ("IMG_0002.CR3".into(), shots[0].size + shots[1].size),
        ];
        assert_eq!(verifying, want, "{events:?}");
        assert_eq!(last(&events), Some(("done".to_string(), total, total)));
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

    /// #132: the plan says, before anything is deleted, how many card files have an identical copy (`deleted` counts what a delete WOULD
    /// remove) and which would stay; it removes nothing; and the delete that follows does exactly what the plan said. Temp folders only.
    #[test]
    fn a_plan_counts_what_a_delete_would_remove_and_removes_nothing() {
        let card = scratch("card-plan");
        let dest = scratch("dest-plan");
        let a = shot(&card, "IMG_0001.CR3", b"first photo");
        let b = shot(&card, "IMG_0002.CR3", b"second photo");
        let c = shot(&card, "IMG_0003.CR3", b"third photo");
        let d = shot(&card, "IMG_0004.CR3", b"fourth photo");
        fs::write(dest.join("IMG_0001.CR3"), b"first photo").unwrap();
        fs::write(dest.join("IMG_0002.CR3"), b"second photo, but cut short").unwrap(); // a copy that differs
        // IMG_0003 never copied
        fs::write(dest.join("IMG_0004-2.CR3"), b"fourth photo").unwrap(); // a numbered copy
        let shots = [a.clone(), b.clone(), c.clone(), d.clone()];
        let plan = plan_delete_from_card_progress(&shots, None, &dest, &[card.clone()], |_| {});
        assert_eq!(plan.deleted, 2, "{plan:?}");
        assert_eq!(plan.missing, vec!["IMG_0002.CR3".to_string(), "IMG_0003.CR3".to_string()], "{plan:?}");
        assert!(shots.iter().all(|s| Path::new(&s.path).exists()), "a plan removes nothing from the card");
        let real = delete_verified_from_card(&shots, &dest, &[card.clone()]);
        assert_eq!((real.deleted, &real.missing), (plan.deleted, &plan.missing), "the delete does what the plan said");
        assert!(!Path::new(&a.path).exists() && !Path::new(&d.path).exists());
        assert!(Path::new(&b.path).exists() && Path::new(&c.path).exists(), "a card file whose copy differs or is absent is never deleted");
        // a destination inside the card is refused by the plan too, so the user is never offered a delete that would be refused
        let inside = card.join("copies");
        fs::create_dir_all(&inside).unwrap();
        let refused = plan_delete_from_card_progress(&shots, None, &inside, &[card.clone()], |_| {});
        assert!(refused.refused.is_some() && refused.deleted == 0, "{refused:?}");
        fs::remove_dir_all(&card).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// #487 (2): a copy that cannot be read is kept on the card and reported as UNREADABLE, with the reason, not as "no identical copy".
    #[cfg(windows)]
    #[test]
    fn an_unreadable_copy_is_reported_as_unreadable_not_as_missing() {
        use std::os::windows::fs::OpenOptionsExt;
        let card = scratch("card-unreadable");
        let dest = scratch("dest-unreadable");
        let a = shot(&card, "IMG_0001.CR3", b"first photo");
        let b = shot(&card, "IMG_0002.CR3", b"second photo");
        fs::write(dest.join("IMG_0001.CR3"), b"first photo").unwrap();
        fs::write(dest.join("IMG_0002.CR3"), b"second photo").unwrap();
        let c = shot(&card, "IMG_0003.CR3", b"third photo"); // never imported
        // Another program holds the first copy open exclusively: it cannot be read to compare.
        let _lock = fs::OpenOptions::new().read(true).share_mode(0).open(dest.join("IMG_0001.CR3")).unwrap();
        let r = delete_verified_from_card(&[a.clone(), b.clone(), c.clone()], &dest, &[card.clone()]);
        assert_eq!(r.deleted, 1, "{r:?}");
        assert_eq!(r.missing, vec!["IMG_0003.CR3".to_string()], "only the never-imported photo has no copy: {r:?}");
        assert_eq!(r.unreadable.len(), 1, "{r:?}");
        assert_eq!(r.unreadable[0].filename, "IMG_0001.CR3");
        assert!(r.unreadable[0].why.contains("IMG_0001.CR3"), "the reason names the file: {:?}", r.unreadable[0].why);
        assert!(Path::new(&a.path).exists() && Path::new(&c.path).exists(), "both stay on the card");
        assert!(!Path::new(&b.path).exists(), "the readable, identical one went");
        drop(_lock);
        fs::remove_dir_all(&card).ok();
        fs::remove_dir_all(&dest).ok();
    }

    /// #487 (1): the card file is held open from the hash to the delete, so nobody can change or replace it in between; the file that was
    /// checked is the file deleted.
    /// #487 (5): the delete reports each file as it is dealt with, kept ones and skipped ones included, in order.
    #[test]
    fn a_delete_reports_progress_per_file() {
        let card = scratch("card-prog");
        let dest = scratch("dest-prog");
        let a = shot(&card, "IMG_0001.CR3", b"first photo");
        let b = shot(&card, "IMG_0002.CR3", b"second photo");
        let c = shot(&card, "IMG_0003.CR3", b"third photo");
        fs::write(dest.join("IMG_0001.CR3"), b"first photo").unwrap();
        fs::write(dest.join("IMG_0003.CR3"), b"third photo").unwrap();
        let mut seen = Vec::new();
        let r = delete_verified_from_card_progress(&[a, b, c], None, &dest, &[card.clone()], |n| seen.push(n));
        assert_eq!((r.deleted, r.missing.len()), (2, 1), "{r:?}");
        assert_eq!(seen, vec![1, 2, 3], "one report per file, the kept one too");
        fs::remove_dir_all(&card).ok();
        fs::remove_dir_all(&dest).ok();
    }

    #[cfg(windows)]
    #[test]
    fn the_card_file_cannot_be_changed_or_replaced_between_the_hash_and_the_delete() {
        let card = scratch("card-hold");
        let p = card.join("IMG_0001.CR3");
        fs::write(&p, b"photo").unwrap();
        let held = open_for_delete(&p).unwrap();
        assert!(fs::OpenOptions::new().write(true).open(&p).is_err(), "no writer while it is held");
        assert!(fs::remove_file(&p).is_err(), "no other delete while it is held");
        assert!(fs::rename(&p, card.join("moved.CR3")).is_err(), "no swap by rename while it is held");
        assert_eq!(fs::read(&p).unwrap(), b"photo", "readers are welcome");
        mark_delete(&held, &p).unwrap();
        assert!(p.exists(), "marked, not yet gone: the handle's close removes it");
        drop(held);
        assert!(!p.exists(), "closing the handle that was hashed deleted that file");
        fs::remove_dir_all(&card).ok();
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

#[cfg(test)]
mod cache_carry_tests {
    use super::*;

    /// A shoot folder holding `a.jpg` (its mtime well in the past, so the key
    /// is not the copy's own timestamp by accident) and a folder to move it to.
    fn shoot(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("sl-thumbcarry-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("shoot")).unwrap();
        fs::create_dir_all(root.join("moved")).unwrap();
        let from = root.join("shoot").join("a.jpg");
        fs::write(&from, vec![7u8; 3000]).unwrap();
        fs::File::options()
            .write(true)
            .open(&from)
            .unwrap()
            .set_modified(SystemTime::now() - std::time::Duration::from_secs(40 * 86_400))
            .unwrap();
        (root.clone(), from, root.join("moved").join("a.jpg"))
    }

    fn s(p: &Path) -> String {
        pathkey::from_path(p)
    }

    #[test]
    fn a_moved_photo_keeps_the_thumbnails_it_had() {
        let (root, from, to) = shoot("keeps");
        let _cache = localdata::redirect_local_data(root.join("cache"));
        thumbnail_cache_put(&s(&from), 320, b"grid");
        thumbnail_cache_put(&s(&from), 1024, b"big");
        copy_verified(&from, &to).unwrap();
        thumbnail_cache_carry(&from, &to);
        assert_eq!(thumbnail_cache_try(&s(&to), 320).as_deref(), Some(&b"grid"[..]));
        assert_eq!(thumbnail_cache_try(&s(&to), 1024).as_deref(), Some(&b"big"[..]));
        assert!(thumbnail_cache_try(&s(&to), 200).is_none(), "a size that was never cached is not invented");
        assert_eq!(thumbnail_cache_try(&s(&from), 320).as_deref(), Some(&b"grid"[..]), "the old entry stays");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_carry_leaves_an_entry_the_new_path_already_has() {
        let (root, from, to) = shoot("leaves");
        let _cache = localdata::redirect_local_data(root.join("cache"));
        thumbnail_cache_put(&s(&from), 320, b"old");
        copy_verified(&from, &to).unwrap();
        thumbnail_cache_put(&s(&to), 320, b"fresh");
        thumbnail_cache_carry(&from, &to);
        // (the entry is keyed by content now: `to` has the same bytes as `from`, so the "fresh" bytes replaced the shared entry)
        assert_eq!(thumbnail_cache_try(&s(&to), 320).as_deref(), Some(&b"fresh"[..]));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_carry_with_nothing_cached_or_a_missing_file_does_nothing() {
        let (root, from, to) = shoot("nothing");
        let _cache = localdata::redirect_local_data(root.join("cache"));
        copy_verified(&from, &to).unwrap();
        thumbnail_cache_carry(&from, &to);
        assert!(thumbnail_cache_try(&s(&to), 320).is_none(), "nothing cached, nothing found");
        thumbnail_cache_carry(&root.join("shoot").join("gone.jpg"), &root.join("moved").join("gone.jpg"));
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod crop_tests {
    use super::*;

    /// #344: for a DNG the embedded image rawler calls its thumbnail is the IFD0 reduced
    /// image (256 px wide), and the loupe, the mask trial and the instant preview cut their
    /// "100% crop" from that. The preview is the SubIFD image (1024 px on Lightroom's DNGs,
    /// 4x more). Needs a real DNG: set `STORYLIGHT_TEST_DNG` (SKIP without one).
    #[test]
    fn a_dngs_full_preview_is_its_preview_image_not_the_ifd0_thumbnail() {
        let Some(dng) = std::env::var_os("STORYLIGHT_TEST_DNG") else {
            eprintln!("skipping: STORYLIGHT_TEST_DNG not set");
            return;
        };
        let rgb = preview_rgb_full(&dng.to_string_lossy()).expect("a DNG's preview");
        assert!(rgb.width().max(rgb.height()) >= 1000, "the preview is {}x{}: the 256 px IFD0 thumbnail?", rgb.width(), rgb.height());
    }

    /// Winnow's zoom crops a preview it already holds (#579): the crop is a square of
    /// the asked size centred where asked, kept inside the frame, and says where it is.
    #[test]
    fn a_crop_of_a_held_preview_is_centred_clamped_and_reports_its_corner() {
        let rgb = image::RgbImage::from_fn(400, 300, |x, y| image::Rgb([(x % 256) as u8, (y % 256) as u8, 0]));
        let (jpeg, dims, corner) = crop_jpeg(&rgb, 0.5, 0.5, 100).unwrap();
        assert_eq!(dims, (400, 300));
        assert_eq!(corner, (150, 100), "100 px centred on the middle");
        let img = image::load_from_memory(&jpeg).unwrap();
        assert_eq!((img.width(), img.height()), (100, 100));
        // At an edge the square stays inside the frame.
        let (_, _, corner) = crop_jpeg(&rgb, 0.0, 1.0, 100).unwrap();
        assert_eq!(corner, (0, 200));
        let (_, _, corner) = crop_jpeg(&rgb, 2.0, -1.0, 100).unwrap();
        assert_eq!(corner, (300, 0), "a point outside the frame lands on its nearest edge");
        // Larger than the frame, or under the 64 px floor: no panic.
        let (jpeg, _, _) = crop_jpeg(&rgb, 0.5, 0.5, 5000).unwrap();
        assert_eq!(image::load_from_memory(&jpeg).unwrap().height(), 300);
        assert!(crop_jpeg(&rgb, 0.5, 0.5, 10).is_ok());
    }

    /// #623: the same fractions on frames of different sizes crop the same part of each
    /// picture. The pattern's red is the x position and green the y, as fractions of the
    /// frame, so the crop's pixels say where in the frame it came from.
    #[test]
    fn the_same_fractions_crop_the_same_part_of_frames_of_any_size() {
        let pattern = |w: u32, h: u32| {
            image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 255 / (w - 1)) as u8, (y * 255 / (h - 1)) as u8, 0]))
        };
        for (w, h) in [(400u32, 300u32), (800, 600), (1200, 600)] {
            let (crop, dims, (left, top)) = crop_rgb(&pattern(w, h), 0.25, 0.75, 64);
            assert_eq!(dims, (w, h));
            assert_eq!((crop.width(), crop.height()), (64, 64));
            let centre = crop.get_pixel(32, 32);
            let (want_r, want_g) = (255.0 * 0.25, 255.0 * 0.75);
            assert!((centre[0] as f32 - want_r).abs() <= 255.0 * 1.5 / w as f32 + 1.0, "{w}x{h}: red {} at {left},{top}", centre[0]);
            assert!((centre[1] as f32 - want_g).abs() <= 255.0 * 1.5 / h as f32 + 1.0, "{w}x{h}: green {}", centre[1]);
        }
    }

    /// `vol`'s text for a drive, parsed the old way (what the app did before #294): the compatibility check.
    fn vol_the_old_way(root: &str) -> (Option<String>, Option<String>) {
        let out = std::process::Command::new("cmd").args(["/C", "vol", root.trim_end_matches('\\')]).output().unwrap();
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let label = text.lines().next().filter(|l| !l.contains("has no label")).and_then(|l| l.rsplit(" is ").next()).map(|l| l.trim().to_string()).filter(|l| !l.is_empty());
        let serial = text.lines().find(|l| l.contains("Serial Number")).and_then(|l| l.rsplit(' ').next()).map(|l| l.trim().to_string());
        (label, serial)
    }

    /// #294: a serial number is spelled the way `vol` prints it, so every event key already stored stays valid.
    #[test]
    fn a_serial_is_spelled_as_vol_prints_it() {
        assert_eq!(serial_text(0x1234_ABCD), "1234-ABCD");
        assert_eq!(serial_text(0x0000_00FF), "0000-00FF");
        assert_eq!(serial_text(0xDEAD_0001), "DEAD-0001");
    }

    /// #294: the label and serial from one call to Windows are what `cmd /C vol` says, on every drive
    /// this machine has (the same text, so no stored volume id changes).
    #[cfg(windows)]
    #[test]
    fn the_volume_info_is_what_vol_says_for_every_drive_here() {
        let mut checked = 0;
        for letter in 'C'..='Z' {
            let root = format!("{letter}:\\");
            if !Path::new(&root).exists() {
                continue;
            }
            let (label, serial) = vol_the_old_way(&root);
            let Some(info) = volume_info(&root) else { continue };
            assert_eq!(Some(info.serial.clone()), serial, "serial of {root}");
            assert_eq!(info.label, label, "label of {root}");
            checked += 1;
        }
        assert!(checked >= 1, "no drive to compare");
    }

    /// #295: what a card holds beyond raws and JPEGs. The R5's HDR stills (HIF), raw video (CRM) and voice
    /// memos (WAV) are copied along with their event; a file of a kind nobody here knows is NAMED as left on
    /// the card, not dropped without a word; camera housekeeping (.THM) is neither.
    #[test]
    fn a_card_is_scanned_for_what_the_camera_made_and_what_is_left_behind() {
        let root = std::env::temp_dir().join(format!("sl-card-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("DCIM").join("100CANON");
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["IMG_0001.CR3", "IMG_0002.HIF", "MVI_0003.CRM", "REC_0004.WAV", "NOTES.XYZ", "MVI_0003.THM", "IMG_0005.JPG"] {
            std::fs::write(dir.join(name), b"some bytes").unwrap();
        }
        let groups = scan(&root.to_string_lossy(), "vol", 3600).unwrap();
        let mut names: Vec<String> = groups.iter().flat_map(|g| g.shots.iter().map(|s| s.filename.clone())).collect();
        names.sort();
        assert_eq!(names, ["IMG_0001.CR3", "IMG_0002.HIF", "IMG_0005.JPG", "MVI_0003.CRM", "REC_0004.WAV"], "the camera's own kinds are copied along");
        let skipped: Vec<String> = scan_skipped(&root.to_string_lossy()).into_iter().map(|f| f.name).collect();
        assert_eq!(skipped, ["NOTES.XYZ"], "an unknown file is named, camera housekeeping is not");
        // A card with nothing unknown on it has nothing to say.
        std::fs::remove_file(dir.join("NOTES.XYZ")).unwrap();
        assert!(scan_skipped(&root.to_string_lossy()).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #261: a file that cannot be read is a read failure (a caller must not record it as undecodable);
    /// a file that reads but is not a raw is a decode failure (recorded, as before).
    #[test]
    fn an_unreadable_file_is_a_read_failure_and_a_bad_header_is_not() {
        let d = std::env::temp_dir().join(format!("sl-readfail-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let missing = d.join("gone.cr3");
        let e = thumbnail_jpeg(&missing.to_string_lossy(), 320).unwrap_err();
        assert!(is_read_failure(&e), "a missing raw: {e}");
        let missing_jpg = d.join("gone.jpg");
        let e = thumbnail_jpeg(&missing_jpg.to_string_lossy(), 320).unwrap_err();
        assert!(is_read_failure(&e), "a missing jpeg: {e}");
        let zeroed = d.join("zeroed.cr3");
        std::fs::write(&zeroed, [0u8; 64]).unwrap();
        let e = thumbnail_jpeg(&zeroed.to_string_lossy(), 320).unwrap_err();
        assert!(!is_read_failure(&e), "a zeroed header is a decode failure: {e}");
        assert!(raw_header_check(&zeroed).is_ok() && raw_header_check(&missing).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}

#[cfg(test)]
mod orient_tests {
    use super::*;

    /// An asymmetric picture, each pixel its own colour, as a camera would store it for an upright frame turned by `o`.
    fn pic(w: u32, h: u32) -> image::RgbImage {
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x * 7 % 256) as u8, (y * 11 % 256) as u8, ((x + 2 * y) % 256) as u8]))
    }

    /// #345: cutting the square before turning is cutting it after, for every orientation, at the corners and the
    /// middle, with the frame size and corner in the upright frame as before.
    #[test]
    fn a_crop_cut_before_turning_is_the_crop_of_the_turned_frame() {
        for o in 1u32..=8 {
            for (w, h) in [(300u32, 200u32), (200, 300), (120, 120)] {
                let stored = pic(w, h);
                let upright = orient(stored.clone(), o);
                for (cx, cy) in [(0.0, 0.0), (1.0, 1.0), (0.5, 0.5), (0.1, 0.9), (0.9, 0.2), (0.33, 0.66)] {
                    let want = crop_rgb(&upright, cx, cy, 64);
                    let got = crop_oriented(&stored, o, cx, cy, 64);
                    assert_eq!(got.1, want.1, "frame size, o={o} {w}x{h}");
                    assert_eq!(got.2, want.2, "corner, o={o} {w}x{h} at {cx},{cy}");
                    assert_eq!(got.0, want.0, "pixels, o={o} {w}x{h} at {cx},{cy}");
                }
            }
        }
    }

    /// #345: shrinking then turning gives the size and, to resampling rounding, the picture of turning then shrinking.
    #[test]
    fn a_preview_shrunk_before_turning_is_the_picture_of_turning_first() {
        let stored = image::RgbImage::from_fn(400, 300, |x, y| image::Rgb([(x * 255 / 399) as u8, (y * 255 / 299) as u8, 128]));
        for o in 2u32..=8 {
            let first = shrink_then_orient(stored.clone(), o, 100);
            let turned = orient(stored.clone(), o);
            let after = image::DynamicImage::ImageRgb8(turned).thumbnail(100, 100).into_rgb8();
            assert_eq!(first.dimensions(), after.dimensions(), "o={o}");
            let worst = first.pixels().zip(after.pixels()).map(|(a, b)| (0..3).map(|c| (a.0[c] as i32 - b.0[c] as i32).abs()).max().unwrap()).max().unwrap();
            assert!(worst <= 3, "o={o}: the two orders differ by {worst} levels");
        }
        // a picture already under the cap is only turned
        let small = pic(50, 30);
        assert_eq!(shrink_then_orient(small.clone(), 6, 100), orient(small, 6));
    }
}

#[cfg(test)]
mod raw_header_tests {
    use super::*;

    /// #413: the first bytes of a real file of every raw extension we list. A RAF begins "FUJIFILMCCD-RAW ", which
    /// the check refused, so every Fuji raw had no thumbnail, time or Develop decode.
    #[test]
    fn every_raw_extension_has_a_header_the_check_accepts() {
        const TIFF_LE: &[u8] = b"II*\x00\x08\x00\x00\x00\x00\x1b\x00\xfe\x00\x04\x00\x00";
        const TIFF_BE: &[u8] = b"MM\x00*\x00\x00\x00\x08\x00\x1b\x00\xfe\x00\x04\x00\x00";
        let heads: &[(&str, &[u8])] = &[
            ("cr2", b"II*\x00\x10\x00\x00\x00CR\x02\x00\x00\x00\x00\x00"),
            ("cr3", b"\x00\x00\x00\x18ftypcrx \x00\x00\x00\x01crx isom"),
            ("nef", TIFF_BE),
            ("nrw", TIFF_LE),
            ("arw", TIFF_LE),
            ("srf", TIFF_LE),
            ("sr2", TIFF_LE),
            ("raf", b"FUJIFILMCCD-RAW 0201FF129502"),
            ("orf", b"IIRO\x08\x00\x00\x00\x00\x1b\x00\xfe\x00\x04\x00\x00"),
            ("rw2", b"IIU\x00\x18\x00\x00\x00\x00\x1b\x00\xfe\x00\x04\x00\x00"),
            ("dng", TIFF_LE),
            ("pef", TIFF_BE),
            ("srw", TIFF_LE),
            ("3fr", TIFF_LE),
            ("iiq", b"IIII\x08\x00\x00\x00\x00\x1b\x00\xfe\x00\x04\x00\x00"),
        ];
        for ext in RAW_EXTS {
            let (_, head) = heads.iter().find(|(e, _)| e == ext).unwrap_or_else(|| panic!("no header sample for .{ext}"));
            assert!(is_raw_header(head), ".{ext} header refused");
            let dir = std::env::temp_dir().join(format!("sl-rawhdr-{}", std::process::id()));
            std::fs::create_dir_all(&dir).unwrap();
            let p = dir.join(format!("x.{ext}"));
            std::fs::write(&p, head).unwrap();
            assert!(looks_like_raw(&p), ".{ext} file refused");
        }
    }

    #[test]
    fn a_zeroed_or_short_header_is_still_refused() {
        assert!(!is_raw_header(&[0u8; 16]));
        assert!(!is_raw_header(b"FUJIFILM"));
        assert!(!is_raw_header(b"II"));
        assert!(!is_raw_header(b"\xff\xd8\xff\xe0\x00\x10JFIF\x00\x01\x01"));
    }
}

/// The sweep of the record caches (#50, XC-15): a folder over its cap loses its oldest files, one under it loses nothing.
#[cfg(test)]
mod sweep_cache_dir_tests {
    use super::*;

    #[test]
    fn a_folder_under_its_cap_is_untouched_and_over_it_loses_its_oldest() {
        let dir = std::env::temp_dir().join(format!("sl-sweepcache-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        for (i, name) in ["old", "mid", "new"].iter().enumerate() {
            let p = dir.join(name);
            fs::write(&p, vec![0u8; 100]).unwrap();
            fs::File::options().write(true).open(&p).unwrap().set_modified(SystemTime::now() - std::time::Duration::from_secs(1000 - i as u64 * 100)).unwrap();
        }
        assert_eq!(sweep_cache_dir(&dir, 300), (0, 0), "at its cap: nothing goes");
        let (n, freed) = sweep_cache_dir(&dir, 150);
        assert!(n >= 1 && freed >= 100);
        assert!(!dir.join("old").exists(), "the oldest goes first");
        assert!(dir.join("new").exists(), "the newest stays");
        let _ = fs::remove_dir_all(&dir);
    }
}

/// #50: the thumbnail cache is keyed by content; what was cached under the older key is adopted, not decoded again.
#[cfg(test)]
mod thumb_content_key_tests {
    use super::*;

    fn shoot(tag: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("sl-thumbcontent-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a")).unwrap();
        fs::create_dir_all(root.join("b")).unwrap();
        let from = root.join("a").join("IMG_1.jpg");
        let data: Vec<u8> = (0..4000u32).map(|i| (i % 253) as u8).collect();
        fs::write(&from, &data).unwrap();
        fs::File::options().write(true).open(&from).unwrap().set_modified(SystemTime::now() - std::time::Duration::from_secs(40 * 86_400)).unwrap();
        (root.clone(), from)
    }

    /// A cache filled under the older keys serves every entry after the switch, with nothing decoded: the entry is adopted (linked
    /// under the content key) by the first ask, and the second ask finds it there.
    #[test]
    fn a_cache_filled_under_the_older_keys_serves_after_the_switch_without_a_decode() {
        let (root, file) = shoot("adopt");
        let _cache = localdata::redirect_local_data(root.join("cache"));
        let path = pathkey::from_path(&file);
        // what the app had stored before #50
        let old = thumb_cache_key_stamped(&path, 320).unwrap();
        fs::create_dir_all(thumb_cache_dir()).unwrap();
        fs::write(thumb_cache_dir().join(format!("{old}.jpg")), b"cached-before").unwrap();
        // `thumbnail_cached` would decode the (not-a-jpeg) file and fail if it did not find the entry
        let hashed = contentkey::hashed_here();
        assert_eq!(thumbnail_cached(&path, 320).unwrap(), b"cached-before", "served from the older entry, no decode");
        assert_eq!(thumbnail_cache_try(&path, 320).as_deref(), Some(&b"cached-before"[..]));
        assert_eq!(contentkey::hashed_here(), hashed, "no hash in the foreground for a file with a valid older entry");
        assert!(contentkey::queued() >= 1, "the file is queued for the background chore");
        // the chore: hash the file and link its entries under the content key
        contentkey::run_queue(None);
        assert!(contentkey::hashed_here() > hashed, "the chore hashed it");
        let new = thumb_cache_key(&path, 320).unwrap();
        assert_ne!(new, old);
        assert!(thumb_cache_dir().join(format!("{new}.jpg")).exists(), "now also under the content key");
        assert!(thumb_cache_dir().join(format!("{old}.jpg")).exists(), "the older entry is never deleted by the switch (it ages out in the sweep)");
        assert_eq!(thumbnail_cache_try(&path, 320).as_deref(), Some(&b"cached-before"[..]));
        let _ = fs::remove_dir_all(&root);
    }

    /// A copy of the file (another folder, a newer modified time, the same bytes) hits the original's thumbnail by content.
    #[test]
    fn a_copy_with_a_new_modified_time_hits_the_cache_by_content() {
        let (root, file) = shoot("copy");
        let _cache = localdata::redirect_local_data(root.join("cache"));
        thumbnail_cache_put(&pathkey::from_path(&file), 320, b"original's tile");
        let copy = root.join("b").join("IMG_1 copy.jpg");
        fs::copy(&file, &copy).unwrap();
        fs::File::options().write(true).open(&copy).unwrap().set_modified(SystemTime::now()).unwrap();
        assert_eq!(thumbnail_cache_try(&pathkey::from_path(&copy), 320).as_deref(), Some(&b"original's tile"[..]));
        // another size is its own entry
        assert!(thumbnail_cache_try(&pathkey::from_path(&copy), 200).is_none());
        // and a file with other bytes does not
        let other = root.join("b").join("other.jpg");
        fs::write(&other, b"different bytes").unwrap();
        assert!(thumbnail_cache_try(&pathkey::from_path(&other), 320).is_none());
        let _ = fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod adopt_key_tests {
    use super::*;

    fn shot(name: &str, epoch: i64) -> Shot {
        Shot { path: format!("D:/DCIM/{name}"), filename: name.to_string(), captured: String::new(), epoch, size: 10, is_raw: true }
    }
    /// A card event of `n` files, `_T1A0001..`, the first at `epoch`.
    fn event(first: &str, epoch: i64, n: usize) -> Group {
        let shots = (0..n).map(|i| shot(&format!("{first}-{i}"), epoch + i as i64)).collect();
        build_group(shots, "1234-ABCD")
    }
    fn stored_of(keys: &[&str]) -> BTreeSet<String> {
        keys.iter().map(|k| k.to_string()).collect()
    }

    /// #796: an event imported before the clocks went back and scanned after (its epoch one hour later) still finds its record and
    /// its name; the event of the same size shot after the change is untouched.
    #[test]
    fn an_event_whose_epoch_moved_an_hour_finds_what_was_stored_under_its_old_key() {
        let at_import = event("A", 1_000_000, 4);
        let record_key = at_import.key.clone();
        let moved = event("A", 1_000_000 + 3600, 4);
        let other = event("B", 5_000_000, 4);
        let other_key = other.key.clone();
        let stored = stored_of(&[&record_key, &other_key]);
        let hashes: BTreeMap<String, String> = [(record_key.clone(), at_import.content_hash.clone())].into();
        let out = adopt_stored_keys(vec![moved, other], &stored, &hashes);
        assert_eq!(out[0].key, record_key, "it wears the key it was stored under");
        assert_eq!(out[0].anchor.start_epoch, 1_000_000);
        assert_eq!(out[1].key, other_key, "an event that matched already is as it was");
        let mut names = BTreeMap::new();
        names.insert(record_key.clone(), "Forest".to_string());
        let mut imports = BTreeMap::new();
        imports.insert(
            record_key,
            ImportRecord { destination: "E:/Photography/Forest".into(), imported_at: "t".into(), file_count: 4, verified: true, content_hash: at_import.content_hash, copies: vec![] },
        );
        let mut out = out;
        decorate(&mut out, &names, &imports);
        assert!(out[0].imported.is_some() && !out[0].changed_since_import, "it reads Imported");
        assert_eq!(out[0].name.as_deref(), Some("Forest"));
        assert!(out[1].imported.is_none());
    }

    /// The other way (the clocks going forward) and only by an hour: two hours, or another first file, is another event.
    #[test]
    fn only_an_hour_either_way_on_the_same_first_file_is_adopted() {
        let stored_ev = event("A", 1_000_000, 4);
        let stored = stored_of(&[&stored_ev.key]);
        let none = BTreeMap::new();
        for (name, epoch, adopted) in [("A", 1_000_000 - 3600, true), ("A", 1_000_000 + 7200, false), ("A", 1_000_000 + 60, false), ("Z", 1_000_000 + 3600, false)] {
            let out = adopt_stored_keys(vec![event(name, epoch, 4)], &stored, &none);
            assert_eq!(out[0].key == stored_ev.key, adopted, "{name} {epoch}");
        }
    }

    /// With no same first file, the one stored import with this event's file names is its record; a different event with the same
    /// number of files (other names) is not, and two stored imports with the same names are not guessed between.
    #[test]
    fn a_record_is_found_by_content_when_the_key_misses_and_never_guessed() {
        let was = event("A", 1_000_000, 4);
        let stored = stored_of(&[&was.key]);
        let hashes: BTreeMap<String, String> = [(was.key.clone(), was.content_hash.clone())].into();
        // the same file names under another first epoch (more than an hour away, so only the content can say)
        let same_names = build_group((0..4).map(|i| shot(&format!("A-{i}"), 9_000_000 + i)).collect(), "1234-ABCD");
        assert_eq!(adopt_stored_keys(vec![same_names.clone()], &stored, &hashes)[0].key, was.key);
        // a different event with four files
        let other = event("Q", 9_000_000, 4);
        let other_key = other.key.clone();
        assert_eq!(adopt_stored_keys(vec![other], &stored, &hashes)[0].key, other_key, "same count, other names: not adopted");
        // another card is not this one
        let mut elsewhere = same_names.clone();
        elsewhere.anchor.volume_id = "FFFF-0000".into();
        elsewhere.key = elsewhere.anchor.key();
        let k = elsewhere.key.clone();
        assert_eq!(adopt_stored_keys(vec![elsewhere], &stored, &hashes)[0].key, k);
        // two stored imports with the same names: no guess
        let twin_key = "1234-ABCD|A-0|7".to_string();
        let stored2 = stored_of(&[&was.key, &twin_key]);
        let hashes2: BTreeMap<String, String> = [(was.key.clone(), was.content_hash.clone()), (twin_key, was.content_hash.clone())].into();
        let k2 = same_names.key.clone();
        assert_eq!(adopt_stored_keys(vec![same_names], &stored2, &hashes2)[0].key, k2);
    }
}

#[cfg(test)]
mod card_time_tests {
    use super::*;

    const EDT: i64 = -4 * 3600;
    const EST: i64 = -5 * 3600;
    /// 2026-10-04 15:49 and 01:00 as naive seconds (the clocks go back from 02:00 EDT to 01:00 EST).
    const FALL_END: i64 = 1_793_498_400; // 2026-10-04T15:49:43 naive
    const FALL_START: i64 = FALL_END - 3600;
    /// 2026-03-08 02:00 naive (the clocks skip 02:00-03:00).
    const SPRING: i64 = 1_772_935_200;

    /// A zone like America/New_York in 2026: EST, DST from the second Sunday in March to the first in November.
    fn zone(naive: i64) -> ZoneAt {
        if naive < SPRING {
            ZoneAt::Single(EST)
        } else if naive < SPRING + 3600 {
            ZoneAt::Gap
        } else if naive < FALL_START {
            ZoneAt::Single(EDT)
        } else if naive < FALL_END {
            ZoneAt::Earlier(EDT)
        } else {
            ZoneAt::Single(EST)
        }
    }
    /// What Windows reports for a file whose card holds naive time `n`, with the clocks at `current` offset.
    fn read_epoch(n: i64, current: i64) -> i64 {
        n - current
    }

    /// #796: a file imported under the summer offset reads the same true epoch after the clocks went back, and the reverse.
    #[test]
    fn a_fat_file_has_the_same_epoch_before_and_after_the_clocks_change() {
        let oct5 = FALL_END - 27 * 86_400 + 5 * 3600; // an October afternoon, naive
        let at_import = fat_true_epoch(read_epoch(oct5, EDT), EDT, zone);
        let after = fat_true_epoch(read_epoch(oct5, EST), EST, zone);
        assert_eq!(at_import, after, "a record made under -4 still matches a scan under -5");
        assert_eq!(at_import, oct5 - EDT, "and it is the camera's own time in its own offset");
        // the reverse: a winter file imported in winter, scanned in summer
        let jan = SPRING - 60 * 86_400;
        let winter_import = fat_true_epoch(read_epoch(jan, EST), EST, zone);
        let summer_scan = fat_true_epoch(read_epoch(jan, EDT), EDT, zone);
        assert_eq!(winter_import, summer_scan);
        assert_eq!(winter_import, jan - EST);
    }

    #[test]
    fn the_repeated_hour_takes_the_earlier_and_the_skipped_hour_the_current_offset() {
        let in_repeat = FALL_START + 1800; // 01:30, which happened twice
        assert_eq!(fat_true_epoch(read_epoch(in_repeat, EST), EST, zone), in_repeat - EDT, "the earlier (still summer time)");
        let in_gap = SPRING + 1800; // 02:30, which never happened
        assert_eq!(fat_true_epoch(read_epoch(in_gap, EST), EST, zone), in_gap - EST, "read as the current offset reads it");
    }

    /// Not FAT: the OS's own epoch and local time, as before; FAT: the camera's naive time, the same whatever the clocks say.
    #[test]
    fn a_non_fat_volume_is_as_the_os_reports_it_and_fat_shows_the_cameras_time() {
        let t = SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_790_000_000);
        let (epoch, text) = card_time(t, false);
        assert_eq!(epoch, 1_790_000_000);
        assert_eq!(text, DateTime::<Local>::from(t).naive_local().format("%Y-%m-%d %H:%M:%S").to_string());
        assert_eq!(card_system_time(t, false), t, "an NTFS original is stamped as it is");
        // the Oct 5 spot file of #796: the library copy kept 16:03:26 (the camera's time); the card read 17:03:26 after the change.
        // The FAT time shown is the naive one, whatever the date's offset: read + the current offset.
        let (_, shown) = card_time(t, true);
        let current = Local::now().offset().local_minus_utc() as i64;
        let naive = DateTime::from_timestamp(1_790_000_000 + current, 0).unwrap().naive_utc();
        assert_eq!(shown, naive.format("%Y-%m-%d %H:%M:%S").to_string());
    }
}

#[cfg(test)]
mod rename_tests {
    use super::*;
    use crate::copycheck::sample;

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-rename-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }
    fn shot(folder: &str, name: &str, epoch: i64) -> Shot {
        Shot { path: format!("D:/DCIM/{folder}/{name}"), filename: name.into(), captured: String::new(), epoch, size: 4, is_raw: true }
    }

    /// n follows capture time across every file, not the card's order; the extension keeps its case; no padding.
    #[test]
    fn the_numbers_follow_capture_time_and_keep_the_extension_as_it_was() {
        let shots = vec![shot("100CANON", "IMG_0003.CR3", 300), shot("100CANON", "IMG_0001.CR3", 100), shot("100CANON", "IMG_0002.jpg", 200)];
        let names = plan_renames(&shots, "colors", &tmp("a"), &BTreeMap::new());
        assert_eq!(names, vec!["colors-3.CR3", "colors-1.CR3", "colors-2.jpg"]);
    }

    /// A RAW+JPEG pair is one number; two photos of one name in two card folders are two numbers; a tie goes by the card's name.
    #[test]
    fn a_pair_shares_a_number_and_a_tie_goes_by_the_cards_name() {
        let shots = vec![
            shot("100CANON", "IMG_0001.CR3", 100),
            shot("100CANON", "IMG_0001.JPG", 100),
            shot("101CANON", "IMG_0001.CR3", 100),
            shot("100CANON", "IMG_0002.CR3", 100),
        ];
        let names = plan_renames(&shots, "colors", &tmp("b"), &BTreeMap::new());
        assert_eq!(names[0], "colors-1.CR3");
        assert_eq!(names[1], "colors-1.JPG", "the pair keeps one number");
        assert_eq!(names[2], "colors-2.CR3", "the same name in another folder is another photo; a tie goes by the card's name (IMG_0001 before IMG_0002)");
        assert_eq!(names[3], "colors-3.CR3");
    }

    /// Import N new into a renamed import: the files the record names keep their names, a new one continues from the highest
    /// number in the folder, and a name already taken is never used again.
    #[test]
    fn a_later_import_continues_from_the_highest_number_and_never_takes_a_name_in_use() {
        let dest = tmp("c");
        fs::write(dest.join("colors-1.CR3"), b"a").unwrap();
        fs::write(dest.join("colors-7.cr3"), b"b").unwrap();
        fs::write(dest.join("colors-8.jpg"), b"someone else's").unwrap();
        let old = shot("100CANON", "IMG_0001.CR3", 100);
        let prior: BTreeMap<String, String> = [(card_key(&old), "colors-1.CR3".to_string())].into();
        let shots = vec![old, shot("100CANON", "IMG_0002.CR3", 200), shot("100CANON", "IMG_0003.CR3", 300)];
        let names = plan_renames(&shots, "Colors", &dest, &prior);
        assert_eq!(names, vec!["colors-1.CR3", "Colors-9.CR3", "Colors-10.CR3"], "the old one keeps its name, the new ones go after the highest in the folder (8)");
    }

    #[test]
    fn a_name_windows_refuses_is_refused_with_the_reason() {
        assert_eq!(check_rename_base("  colors  "), Ok("colors".to_string()));
        assert!(check_rename_base("").is_err() && check_rename_base("   ").is_err());
        for bad in ["a/b", "a\\b", "a:b", "a*b", "a?b", "a\"b", "a<b", "a>b", "a|b", "name.", "CON", "con.txt", "LPT3", "a\u{7}b"] {
            assert!(check_rename_base(bad).is_err(), "{bad:?} is refused");
        }
        assert!(check_rename_base("COM0").is_ok() && check_rename_base("CONCERT").is_ok());
        assert!(check_rename_base(&"x".repeat(101)).is_err() && check_rename_base(&"x".repeat(100)).is_ok());
        assert!(check_rename_base("a/b").unwrap_err().contains('/'), "the reason names the character");
    }

    /// The copies are published under their new names and found again through the names; the card's files are untouched.
    #[test]
    fn an_import_publishes_the_new_names_and_delete_finds_each_copy_by_its_new_name() {
        let root = tmp("d");
        let card = root.join("card");
        let dest = root.join("lib");
        fs::create_dir_all(card.join("100CANON")).unwrap();
        let (one, two) = (card.join("100CANON").join("IMG_0001.CR3"), card.join("100CANON").join("IMG_0002.CR3"));
        fs::write(&one, sample::file("cr3", b"photo one")).unwrap();
        fs::write(&two, sample::file("cr3", b"photo two")).unwrap();
        let mk = |p: &Path| Shot {
            path: p.to_string_lossy().into_owned(),
            filename: p.file_name().unwrap().to_string_lossy().into_owned(),
            captured: String::new(),
            epoch: if p.ends_with("IMG_0001.CR3") { 100 } else { 200 },
            size: fs::metadata(p).unwrap().len(),
            is_raw: true,
        };
        let shots = vec![mk(&one), mk(&two)];
        let names = plan_renames(&shots, "trip", &dest, &BTreeMap::new());
        assert_eq!(names, vec!["trip-1.CR3", "trip-2.CR3"]);
        let out = import_group_landing_named("k", &shots, &names, &dest, true, |_| {}, || {}, |_| {}).unwrap();
        assert_eq!((out.copied, out.failures.len()), (2, 0), "{:?}", out.failures);
        assert!(dest.join("trip-1.CR3").is_file() && dest.join("trip-2.CR3").is_file() && !dest.join("IMG_0001.CR3").exists());
        // the copy of the second photo is damaged afterwards: it keeps its original, the other goes
        fs::write(dest.join("trip-2.CR3"), b"damaged").unwrap();
        let r = delete_verified_from_card_named(&shots, Some(&names), &dest, &[card.clone()]);
        assert_eq!((r.deleted, r.missing.clone()), (1, vec!["IMG_0002.CR3".to_string()]), "{r:?}");
        assert!(!one.exists() && two.exists(), "only the file whose RENAMED copy matched is gone");
        // without the names the same copies are not found at all
        let r = delete_verified_from_card(&shots, &dest, &[card]);
        assert_eq!(r.deleted, 0);
    }

    /// Two card folders hold a file of the same name (100CANON and 101CANON both have IMG_0001.CR3). Both are renamed; the record keys
    /// them by folder AND name, so each original is matched only against ITS OWN copy: with one copy damaged, only that original stays.
    #[test]
    fn two_card_folders_with_one_file_name_are_matched_each_to_its_own_copy() {
        let root = tmp("e");
        let card = root.join("card");
        let dest = root.join("lib");
        let mut shots = Vec::new();
        for (folder, body, epoch) in [("100CANON", "the first photo", 100i64), ("101CANON", "the second photo", 200)] {
            fs::create_dir_all(card.join(folder)).unwrap();
            let p = card.join(folder).join("IMG_0001.CR3");
            fs::write(&p, sample::file("cr3", body.as_bytes())).unwrap();
            shots.push(Shot { path: p.to_string_lossy().into_owned(), filename: "IMG_0001.CR3".into(), captured: String::new(), epoch, size: fs::metadata(&p).unwrap().len(), is_raw: true });
        }
        assert_ne!(card_key(&shots[0]), card_key(&shots[1]), "the record key holds the card folder");
        let names = plan_renames(&shots, "trip", &dest, &BTreeMap::new());
        assert_eq!(names, vec!["trip-1.CR3", "trip-2.CR3"]);
        // the record as the app keeps it, and the names read back from it by key
        let record: BTreeMap<String, String> = shots.iter().zip(&names).map(|(s, n)| (card_key(s), n.clone())).collect();
        assert_eq!(record.len(), 2, "two files, two entries");
        let from_record: Vec<String> = shots.iter().map(|s| record[&card_key(s)].clone()).collect();
        let out = import_group_landing_named("k", &shots, &from_record, &dest, true, |_| {}, || {}, |_| {}).unwrap();
        assert_eq!((out.copied, out.failures.len()), (2, 0), "{:?}", out.failures);
        // damage the copy of the SECOND photo (101CANON): its original must stay, the first goes
        fs::write(dest.join("trip-2.CR3"), b"damaged").unwrap();
        let r = delete_verified_from_card_named(&shots, Some(&from_record), &dest, &[card.clone()]);
        assert_eq!(r.deleted, 1, "{r:?}");
        assert!(!Path::new(&shots[0].path).exists(), "100CANON's original went, against its own copy");
        assert!(Path::new(&shots[1].path).exists(), "101CANON's original stays: its own copy is damaged, and the other photo's good copy does not stand in for it");
    }
}

/// #288: several files copied at once, counted in the order of the shots.
#[cfg(test)]
mod copy_overlap_tests {
    use super::*;
    use crate::copycheck::sample;

    struct Scratch(PathBuf);
    impl std::ops::Deref for Scratch {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }
    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn scratch(tag: &str) -> Scratch {
        let d = std::env::temp_dir().join(format!("sl-overlap-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        Scratch(d)
    }

    fn card(dir: &Path, name: &str, payload: &[u8]) -> Shot {
        fs::create_dir_all(dir).unwrap();
        let p = dir.join(name);
        let bytes = sample::file("cr3", payload);
        fs::write(&p, &bytes).unwrap();
        Shot { path: p.to_string_lossy().into_owned(), filename: name.to_string(), captured: String::new(), epoch: 0, size: bytes.len() as u64, is_raw: true }
    }

    fn six(src: &Path) -> Vec<Shot> {
        (0..6).map(|k| card(src, &format!("IMG_{k:04}.CR3"), format!("photo number {k} {}", "x".repeat(200 * (k + 1))).as_bytes())).collect()
    }

    fn run(
        shots: &[Shot],
        dest: &Path,
        workers: usize,
        stage: impl Fn(&Path, &Path) -> Result<(PathBuf, blake3::Hash, u64)> + Sync,
    ) -> (ImportOutcome, Vec<String>, Vec<usize>) {
        WORKERS_FOR_TEST.with(|c| c.set(Some(workers)));
        let (mut landed, mut copy_progress) = (Vec::new(), Vec::new());
        let out = import_group_core(
            "k",
            shots,
            None,
            dest,
            false,
            |p| {
                if p.phase == "copy" {
                    copy_progress.push(p.done);
                }
            },
            || {},
            |l| landed.push(Path::new(&l.path).file_name().unwrap().to_string_lossy().into_owned()),
            stage,
        )
        .unwrap();
        WORKERS_FOR_TEST.with(|c| c.set(None));
        (out, landed, copy_progress)
    }

    /// Files that finish in the opposite order they started are still announced, counted and listed in the order of the shots; one at a time
    /// and three at a time leave the same folder, the same counts and the same order.
    #[test]
    fn files_copied_at_once_are_counted_and_announced_in_the_order_of_the_shots() {
        let src = scratch("order-src");
        let shots = six(&src);
        // the first files are the slowest to stage, so the last ones finish first
        let slow_first = |s: &Path, d: &Path| {
            let n: u64 = s.file_stem().unwrap().to_string_lossy()[4..].parse().unwrap();
            std::thread::sleep(std::time::Duration::from_millis((6 - n) * 40));
            copy_to_temp(s, d)
        };
        let (d1, d3) = (scratch("order-one"), scratch("order-three"));
        let (one, landed1, prog1) = run(&shots, &d1, 1, copy_to_temp);
        let (three, landed3, prog3) = run(&shots, &d3, 3, slow_first);
        let want: Vec<String> = shots.iter().map(|s| s.filename.clone()).collect();
        assert_eq!(landed1, want);
        assert_eq!(landed3, want, "announced in the order of the shots, though the last finished first");
        assert_eq!((one.copied, three.copied), (6, 6));
        assert_eq!(three.copied_files.iter().map(|c| c.name.clone()).collect::<Vec<_>>(), want, "the copied list keeps the order of the shots too");
        assert!(one.failures.is_empty() && three.failures.is_empty());
        assert_eq!(prog1, vec![0, 1, 2, 3, 4, 5]);
        assert_eq!(prog3, vec![0, 1, 2, 3, 4, 5], "each file is announced as it starts, in order");
        for s in &shots {
            assert_eq!(fs::read(d1.join(&s.filename)).unwrap(), fs::read(d3.join(&s.filename)).unwrap(), "{}", s.filename);
            assert_eq!(fs::read(d3.join(&s.filename)).unwrap(), fs::read(&s.path).unwrap());
        }
        assert_eq!(
            three.copied_files.iter().map(|c| c.hash.clone()).collect::<Vec<_>>(),
            one.copied_files.iter().map(|c| c.hash.clone()).collect::<Vec<_>>()
        );
    }

    /// A file that fails does not stop the ones after it, and is the only thing reported; the files before and after it land in order.
    #[test]
    fn a_failed_file_among_files_copied_at_once_stops_nothing_else() {
        let src = scratch("fail-src");
        let shots = six(&src);
        let dest = scratch("fail-dest");
        let broken = |s: &Path, d: &Path| {
            if s.file_name().unwrap().to_string_lossy().contains("0002") {
                anyhow::bail!("the card gave up on this one")
            }
            copy_to_temp(s, d)
        };
        let (out, landed, _) = run(&shots, &dest, 3, broken);
        assert_eq!(out.copied, 5);
        assert_eq!(out.failures.len(), 1, "{:?}", out.failures);
        assert!(out.failures[0].starts_with("IMG_0002.CR3:") && out.failures[0].contains("gave up"));
        assert_eq!(landed, ["IMG_0000.CR3", "IMG_0001.CR3", "IMG_0003.CR3", "IMG_0004.CR3", "IMG_0005.CR3"]);
        assert!(!dest.join("IMG_0002.CR3").exists());
        assert!(fs::read_dir(&*dest).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains(".tmp.")), "no staged leftover");
    }

    /// Two files with one name (two card folders) copied at once never replace one another: they take distinct names.
    #[test]
    fn two_files_with_one_name_copied_at_once_take_distinct_names() {
        let (a, b) = (scratch("same-a"), scratch("same-b"));
        let shots = vec![card(&a, "IMG_0001.CR3", b"first photo of the name"), card(&b, "IMG_0001.CR3", b"second photo of the same name")];
        let dest = scratch("same-dest");
        let (out, _, _) = run(&shots, &dest, 3, copy_to_temp);
        assert_eq!((out.copied, out.failures.len()), (2, 0), "{:?}", out.failures);
        let mut got: Vec<Vec<u8>> = fs::read_dir(&*dest).unwrap().map(|e| fs::read(e.unwrap().path()).unwrap()).collect();
        got.sort();
        let mut want = vec![fs::read(&shots[0].path).unwrap(), fs::read(&shots[1].path).unwrap()];
        want.sort();
        assert_eq!(got, want, "both photos are in the folder, neither replaced the other");
    }

    /// The count follows the drive, and a hand-set count is clamped to 1..8.
    #[test]
    fn the_worker_count_follows_the_drive_and_is_clamped() {
        // (the real query is read for the temp drive; whatever it says, the answer is one of the three counts)
        let n = copy_workers(&std::env::temp_dir());
        assert!((1..=3).contains(&n), "{n}");
        WORKERS_FOR_TEST.with(|c| c.set(Some(99)));
        assert_eq!(copy_workers(&std::env::temp_dir()), 8);
        WORKERS_FOR_TEST.with(|c| c.set(Some(0)));
        assert_eq!(copy_workers(&std::env::temp_dir()), 1);
        WORKERS_FOR_TEST.with(|c| c.set(None));
    }

    /// Never more files in flight than the count, and `pace` (where the app slows an import down, or holds it while the disk is full) is asked
    /// once per file, before that file starts, in order.
    #[test]
    fn at_most_the_count_of_files_are_in_flight_and_pace_comes_before_each_start() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let src = scratch("flight-src");
        let shots = six(&src);
        let dest = scratch("flight-dest");
        let (now, peak, started) = (AtomicUsize::new(0), AtomicUsize::new(0), AtomicUsize::new(0));
        let gauge = |s: &Path, d: &Path| {
            started.fetch_add(1, Ordering::SeqCst);
            let n = now.fetch_add(1, Ordering::SeqCst) + 1;
            peak.fetch_max(n, Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(30));
            let r = copy_to_temp(s, d);
            now.fetch_sub(1, Ordering::SeqCst);
            r
        };
        WORKERS_FOR_TEST.with(|c| c.set(Some(3)));
        let mut paced_with_started = Vec::new();
        let out = import_group_core("k", &shots, None, &dest, false, |_| {}, || paced_with_started.push(started.load(Ordering::SeqCst)), |_| {}, gauge).unwrap();
        WORKERS_FOR_TEST.with(|c| c.set(None));
        assert_eq!(out.copied, 6);
        assert!(peak.load(Ordering::SeqCst) <= 3, "peak {}", peak.load(Ordering::SeqCst));
        assert!(peak.load(Ordering::SeqCst) >= 2, "they really overlap: peak {}", peak.load(Ordering::SeqCst));
        assert_eq!(paced_with_started.len(), 6, "pace once per file");
        assert!(paced_with_started.windows(2).all(|w| w[0] <= w[1]) && paced_with_started[0] == 0, "pace is asked BEFORE the file it holds back starts: {paced_with_started:?}");
    }

    /// An import that stopped part-way, with a later file published and an earlier one not (three at once make that the normal way to be
    /// cut short): finishing it copies the missing file, skips the published one byte for byte, and leaves no staged leftover.
    #[test]
    fn finishing_an_import_cut_short_copies_only_what_is_missing() {
        let src = scratch("cut-src");
        let shots = six(&src);
        let dest = scratch("cut-dest");
        // file 4 never made it (the stage gave up); files 3 and 5 did
        let dies = |s: &Path, d: &Path| {
            if s.file_name().unwrap().to_string_lossy().contains("0004") {
                anyhow::bail!("the drive went away")
            }
            copy_to_temp(s, d)
        };
        let (first, _, _) = run(&shots, &dest, 3, dies);
        assert_eq!((first.copied, first.failures.len()), (5, 1));
        assert!(dest.join("IMG_0005.CR3").exists() && !dest.join("IMG_0004.CR3").exists(), "5 is published, 4 is not");
        let published = fs::read(dest.join("IMG_0005.CR3")).unwrap();
        let stamp = fs::metadata(dest.join("IMG_0005.CR3")).unwrap().modified().unwrap();
        let (again, landed, _) = run(&shots, &dest, 3, copy_to_temp);
        assert_eq!((again.copied, again.skipped, again.failures.len()), (1, 5, 0), "{:?}", again.failures);
        assert_eq!(landed.len(), 6, "every file is announced, the missing one copied and the others found");
        assert_eq!(fs::read(dest.join("IMG_0004.CR3")).unwrap(), fs::read(&shots[4].path).unwrap());
        assert_eq!(fs::read(dest.join("IMG_0005.CR3")).unwrap(), published, "the published file is as it was");
        assert_eq!(fs::metadata(dest.join("IMG_0005.CR3")).unwrap().modified().unwrap(), stamp, "and was not written again");
        assert!(fs::read_dir(&*dest).unwrap().all(|e| !e.unwrap().file_name().to_string_lossy().contains(".tmp.")));
    }

    /// A full disk part-way: the files that could not be written fail and leave nothing behind (no stub at the real name, no staged file),
    /// the ones in flight beside them still succeed, and nothing is half-published.
    #[test]
    fn a_full_disk_mid_run_fails_those_files_and_publishes_nothing_half_written() {
        let src = scratch("full-src");
        let shots = six(&src);
        let dest = scratch("full-dest");
        let full = |s: &Path, d: &Path| {
            let name = s.file_name().unwrap().to_string_lossy().into_owned();
            if name.contains("0003") || name.contains("0004") {
                // the write started, filled the drive, and gave up part-way
                let tmp = d.with_file_name(format!("{}.tmp.stub", d.file_name().unwrap().to_string_lossy()));
                fs::write(&tmp, b"half of a photo").unwrap();
                let _ = fs::remove_file(&tmp);
                anyhow::bail!("There is not enough space on the disk. (os error 112)")
            }
            copy_to_temp(s, d)
        };
        let (out, landed, _) = run(&shots, &dest, 3, full);
        assert_eq!(out.copied, 4);
        assert_eq!(out.failures.len(), 2, "{:?}", out.failures);
        assert!(out.failures.iter().all(|f| f.contains("not enough space")));
        assert_eq!(landed, ["IMG_0000.CR3", "IMG_0001.CR3", "IMG_0002.CR3", "IMG_0005.CR3"]);
        for name in ["IMG_0003.CR3", "IMG_0004.CR3"] {
            assert!(!dest.join(name).exists(), "{name} must not be there, whole or half");
        }
        for ok in ["IMG_0000.CR3", "IMG_0001.CR3", "IMG_0002.CR3", "IMG_0005.CR3"] {
            let i: usize = ok[4..8].parse().unwrap();
            assert_eq!(fs::read(dest.join(ok)).unwrap(), fs::read(&shots[i].path).unwrap(), "{ok} is whole");
        }
    }

    /// #896: the list is filled in on every read; a settings blob from before it comes over whole, every folder with Read-only OFF (JW: "Storylight can write
    /// to M"), the old default name "Overflow" giving way to the folder's own name; a place that is marked read-only stays read in place.
    #[test]
    fn a_blob_from_before_the_folder_list_comes_over_with_every_folder_writable_and_named_by_its_folder() {
        let old: Settings = serde_json::from_str(
            r#"{"library_root":"E:/Photography","folder_template":"{yyyy}/{name}","gap_secs":3600,"verify_after_copy":true,
                "overflow":[{"path":"M:/media","name":"Overflow","exclude":["M:/media/2026"],"sensitive":["M:/media/Private"]}]}"#,
        )
        .unwrap();
        assert!(old.folders.is_none(), "an older blob has no list");
        let n = old.clone().normalized();
        let list = n.folders.clone().unwrap();
        assert_eq!(list.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["E:/Photography", "M:/media"], "the library root first, then each Overflow place");
        assert_eq!(list.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Photography", "media"], "each named by its folder, the word Overflow gone");
        assert!(list.iter().all(|f| !f.read_only), "the folder that was an Overflow place comes over with Read-only OFF");
        assert_eq!((list[1].exclude.clone(), list[1].sensitive.clone()), (old.overflow[0].exclude.clone(), old.overflow[0].sensitive.clone()), "its excludes and Sensitive folders come along");
        assert_eq!(n.import_destination, "E:/Photography", "imports keep going where they went");
        assert_eq!((n.library_root.as_str(), n.library_more.iter().map(|o| o.path.as_str()).collect::<Vec<_>>(), n.overflow.len()), ("E:/Photography", vec!["M:/media"], 0), "M is a writable folder, no longer read in place");
        assert_eq!(n.clone().normalized().folders, n.folders, "normalizing again changes nothing");
        // a folder marked Read-only is a read-in-place one
        let ro = Settings { library_root: "E:/Photography".into(), overflow: vec![OverflowRoot { path: "M:/media".into(), read_only: true, ..OverflowRoot::default() }], ..Settings::default() }.normalized();
        assert_eq!((ro.overflow.len(), ro.library_more.len(), ro.folders.unwrap()[1].read_only), (1, 0, true), "Read-only is what puts a folder in `overflow`");
        // a name the user gave a place is kept
        let named: Settings = serde_json::from_str(r#"{"overflow":[{"path":"M:/media","name":"Archive"}]}"#).unwrap();
        assert_eq!(named.normalized().folders.unwrap().iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["Archive"]);
        // code that edits the program's fields (a rebuild putting back what the breadcrumbs hold) is not undone by the list
        let mut edited = Settings { library_root: "E:/Photography".into(), ..Settings::default() }.normalized();
        edited.library_root = "E:/Lib".into();
        edited.overflow = vec![OverflowRoot { path: "M:/media".into(), read_only: true, ..OverflowRoot::default() }];
        let e = edited.normalized();
        assert_eq!((e.library_root.as_str(), e.overflow.len(), e.import_destination.as_str()), ("E:/Lib", 1, "E:/Lib"), "a field edited in code stands");
        assert_eq!(e.folders.unwrap().len(), 2);
        let none = Settings::default().normalized();
        assert!(none.folders.is_none() && none.library_root.is_empty() && none.overflow.is_empty() && none.import_destination.is_empty(), "nothing set up: nothing invented");
    }

    /// #896: the screen's list: the first writable folder that holds the import destination is the library root, the other writable ones are `library_more`,
    /// the read-only ones `overflow`; a read-only folder cannot hold the import destination; an emptied list empties it all.
    #[test]
    fn the_screens_list_makes_the_library_root_the_other_writable_folders_and_the_read_only_ones() {
        let f = |p: &str, ro: bool| OverflowRoot { path: p.into(), read_only: ro, ..OverflowRoot::default() };
        let s = Settings { folders: Some(vec![f("E:/Photography", false), f("M:/media", false), f("N:/old", true)]), import_destination: "M:/media/Imports".into(), ..Settings::default() }.from_folder_list();
        assert_eq!(s.library_root, "M:/media", "the destination is inside M, so M is where imports land");
        assert_eq!(s.library_more.iter().map(|o| o.path.as_str()).collect::<Vec<_>>(), ["E:/Photography"], "E is writable too");
        assert_eq!(s.overflow.iter().map(|o| o.path.as_str()).collect::<Vec<_>>(), ["N:/old"], "and N is read in place");
        assert_eq!(s.import_destination, "M:/media/Imports");
        assert_eq!(s.folders.unwrap().iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["E:/Photography", "M:/media", "N:/old"], "the list keeps the screen's order");
        let first = Settings { folders: Some(vec![f("E:/Photography", false), f("M:/media", false)]), ..Settings::default() }.from_folder_list();
        assert_eq!((first.library_root.as_str(), first.import_destination.as_str()), ("E:/Photography", "E:/Photography"), "no destination: the first writable folder");
        // a read-only folder cannot hold imports: the destination falls back to the first writable folder
        let ro = Settings { folders: Some(vec![f("E:/Photography", false), f("M:/media", true)]), import_destination: "M:/media/x".into(), ..Settings::default() }.from_folder_list();
        assert_eq!((ro.library_root.as_str(), ro.import_destination.as_str()), ("E:/Photography", "E:/Photography"));
        let all_ro = Settings { folders: Some(vec![f("M:/media", true)]), ..Settings::default() }.from_folder_list();
        assert!(all_ro.library_root.is_empty() && all_ro.overflow.len() == 1 && all_ro.import_destination.is_empty(), "every folder read-only: nowhere to import");
        let emptied = Settings { folders: Some(vec![]), library_root: "E:/Photography".into(), overflow: vec![f("M:/media", true)], import_destination: "E:/Photography/New".into(), ..Settings::default() }.from_folder_list();
        assert!(emptied.library_root.is_empty() && emptied.overflow.is_empty() && emptied.library_more.is_empty() && emptied.import_destination.is_empty() && emptied.folders.is_none(), "an emptied list empties it all");
        // an import lands under the import destination, with the template below it
        let d = destination_for(&Settings { folders: Some(vec![f("E:/Photography", false)]), import_destination: "E:/Photography/New".into(), folder_template: "{yyyy}/{name}".into(), ..Settings::default() }.from_folder_list(), "Trip", "2026-07-04 10:00:00");
        assert_eq!(d, PathBuf::from("E:/Photography/New").join("2026").join("Trip"));
        // the excludes of the folder that holds imports are kept with it, and go back with it
        let rules = OverflowRoot { path: "M:/media".into(), exclude: vec!["M:/media/2026".into()], sensitive: vec!["M:/media/Private".into()], ..OverflowRoot::default() };
        let m = Settings { folders: Some(vec![f("E:/Photography", false), rules.clone()]), import_destination: "M:/media".into(), ..Settings::default() }.from_folder_list();
        assert_eq!((m.library_exclude.clone(), m.library_sensitive.clone()), (rules.exclude.clone(), rules.sensitive.clone()));
        assert_eq!(m.folders.unwrap()[1].exclude, rules.exclude, "still on its entry in the list");
        // without a list it is the plain normalizing
        assert_eq!(Settings { library_root: "E:/P".into(), ..Settings::default() }.from_folder_list().import_destination, "E:/P");
    }
}
