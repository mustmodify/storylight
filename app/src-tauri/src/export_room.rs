//! Is there room for this export? (#1050, JW 335: "we should check that there's room on the target disk before the user even clicks export").
//!
//! One answer, [`Room`], for three askers: the Export screen (its line under the destination, and whether Export is enabled), the user's run
//! (`export::start_export`, which asks again when it starts: the disk may have changed since the dialog) and Claude's `photo.export.run`
//! (same start, same sentence: "same buttons both ways", JW 248).
//!
//! The estimate over-estimates on purpose (a refusal that was not needed is one click away; a half-written export is not). Free space is read with the
//! import's helper (`diskfree`) and the import's margin ([`diskfree::margin`]: 2 GB or 2% of the volume). A volume that cannot be read, or answers slower
//! than [`READ_CAP`] (a network drive that has gone away), is not a reason to refuse: no line, nothing refused, as the import does.
//!
//! Nothing here touches the bus or the catalog's writer. The page's check is a Tauri command of its own ([`export_room`]), not a command-lane row: since
//! #1048 the lane carries Develop saves in order, and a slow free-space read must never sit in front of one.

use std::path::{Path, PathBuf};
use std::time::Duration;

use storylight_catalog::Catalog;
use storylight_ingest::diskfree::{self, DiskSpace};

/// A free-space read that takes longer than this counts as unreadable.
pub const READ_CAP: Duration = Duration::from_secs(2);

/// The q100 JPEG Export writes is 0.46 to 1.71 bytes per pixel at the original size, whatever the camera: it follows the picture's noise (12 real
/// exports, `tests::MEASURED_*`: mean 0.77, spread 0.40). So no constant fits one photo, but the mean of many photos holds: the estimate is the mean,
/// 25% over, plus 1.5 spreads of the mean of n photos (spread / sqrt n). A whole export is over by 35 to 50% in the measured set, a single photo by more;
/// it is under only for a single photo noisier than 1.56 bytes per pixel (1 of the 12 measured, at most 100 MB), well inside the margin.
pub const JPEG_MEAN_BYTES_PER_PIXEL: f64 = 0.96;
pub const JPEG_SPREAD_BYTES_PER_PIXEL: f64 = 0.40;
pub const JPEG_SPREADS_OVER: f64 = 1.5;
/// Bytes every file adds on top of its pixels: the header, the profile and the metadata.
pub const PER_FILE_BYTES: u64 = 64 * 1024;

/// What a photo without stored dimensions counts as: the biggest photo of this export, else a 61 MP body's.
pub const FALLBACK_DIMS: (u32, u32) = (9504, 6336);

/// What the export writes (only JPEG exists today; the others are Phase 2's, and are here so the estimate is ready: never under).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Jpeg,
    Tiff { bits: u8 },
    Png { bits: u8 },
}

/// Bytes per output pixel for an export of `n` photos. TIFF and PNG are counted uncompressed (a PNG is always smaller, a TIFF may be stored raw).
pub fn bytes_per_pixel(f: Format, n: usize) -> f64 {
    match f {
        Format::Jpeg => JPEG_MEAN_BYTES_PER_PIXEL + JPEG_SPREADS_OVER * JPEG_SPREAD_BYTES_PER_PIXEL / (n.max(1) as f64).sqrt(),
        Format::Tiff { bits } | Format::Png { bits } => 3.0 * bits as f64 / 8.0,
    }
}

/// A photo's pixels after its crop (fractions cut from each side: left, top, right, bottom) and the long-edge shrink (never an enlargement).
pub fn output_pixels(w: u32, h: u32, crop: [f32; 4], long_edge: Option<u32>) -> u64 {
    let keep = |a: f32, b: f32| (1.0 - a.clamp(0.0, 0.9) as f64 - b.clamp(0.0, 0.9) as f64).max(0.01);
    let (cw, ch) = (w as f64 * keep(crop[0], crop[2]), h as f64 * keep(crop[1], crop[3]));
    let scale = match long_edge {
        Some(le) if le as f64 > 0.0 && (le as f64) < cw.max(ch) => le as f64 / cw.max(ch),
        _ => 1.0,
    };
    ((cw * scale).ceil() * (ch * scale).ceil()) as u64
}

/// One photo as the estimate sees it: stored dimensions (None: not read yet) and the stored crop.
#[derive(Clone, Copy, Debug)]
pub struct Shot {
    pub dims: Option<(u32, u32)>,
    pub crop: [f32; 4],
}

/// The bytes these photos will write.
pub fn estimate(shots: &[Shot], long_edge: Option<u32>, format: Format) -> u64 {
    let biggest = shots.iter().filter_map(|s| s.dims).max_by_key(|(w, h)| *w as u64 * *h as u64).unwrap_or(FALLBACK_DIMS);
    let px: u64 = shots
        .iter()
        .map(|s| {
            let (w, h) = s.dims.unwrap_or(biggest);
            output_pixels(w, h, s.crop, long_edge)
        })
        .sum();
    (px as f64 * bytes_per_pixel(format, shots.len())).ceil() as u64 + PER_FILE_BYTES * shots.len() as u64
}

/// "1.4 GB", "62 GB", "640 MB": GB with a decimal under 10, whole above; MB under 100 MB.
pub fn human(bytes: u64) -> String {
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * MB;
    let b = bytes as f64;
    if b >= 10.0 * GB {
        format!("{:.0} GB", b / GB)
    } else if b >= 0.1 * GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.0} MB", b / MB)
    } else {
        "under 1 MB".into()
    }
}

/// The drive the destination lives on, as the words name it: "E:" (or a share, `\\server\share`).
pub fn drive_of(dest: &Path) -> String {
    use std::path::Component;
    match dest.components().next() {
        Some(Component::Prefix(p)) => {
            let s = p.as_os_str().to_string_lossy().into_owned();
            s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s)
        }
        _ => dest.display().to_string(),
    }
}

/// The answer.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub struct Room {
    /// The estimated bytes of the export.
    pub need: u64,
    /// Free bytes on the destination's volume; None when it could not be read.
    pub avail: Option<u64>,
    /// False only when the volume was read and the export, with the margin, does not fit.
    pub fits: bool,
    /// The sentence for the dialog and for the refusal; empty when there is nothing to say (no photos, or the disk could not be read).
    pub line: String,
}

/// The verdict from a number and a reading. `space` None (unreadable) fits and says nothing; no bytes needed says nothing.
pub fn judge(need: u64, space: Option<DiskSpace>, drive: &str) -> Room {
    let Some(sp) = space else { return Room { need, avail: None, fits: true, line: String::new() } };
    if need == 0 {
        return Room { need, avail: Some(sp.avail), fits: true, line: String::new() };
    }
    let fits = sp.avail >= need.saturating_add(diskfree::margin(sp.total));
    let line = if fits {
        format!("About {} · {} free on {drive}", human(need), human(sp.avail))
    } else {
        format!("Not enough room on {drive}. This export needs about {} and {} is free. Pick another folder or free up space.", human(need), human(sp.avail))
    };
    Room { need, avail: Some(sp.avail), fits, line }
}

/// The reading of free space, with the cap: None when unreadable or slower than [`READ_CAP`]. `read` is the helper (a fake in tests).
pub fn read_with_cap(dest: &Path, read: impl Fn(&Path) -> Option<DiskSpace> + Send + 'static, cap: Duration) -> Option<DiskSpace> {
    let (tx, rx) = std::sync::mpsc::channel();
    let dest = dest.to_path_buf();
    crate::spawn::spawn_named("export-room-read", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
        let _ = tx.send(read(&dest));
    })
    .ok()?;
    rx.recv_timeout(cap).ok().flatten()
}

/// What the stored edit crops from each side (left, top, right, bottom): zero for a photo with no stored edit.
fn crop_of(cat: &Catalog, path: &str) -> [f32; 4] {
    let Ok(Some((json, _))) = cat.develop_get(path) else { return [0.0; 4] };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&json) else { return [0.0; 4] };
    let f = |k: &str| v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0).clamp(0.0, 0.9) as f32;
    [f("crop_left"), f("crop_top"), f("crop_right"), f("crop_bottom")]
}

/// The photos as the estimate sees them: one read of the stored dimensions, one of each edit's crop.
pub fn shots_of(cat: &Catalog, paths: &[String]) -> Vec<Shot> {
    let dims = cat.dims_of(paths).unwrap_or_default();
    paths
        .iter()
        .map(|p| Shot { dims: dims.get(&storylight_ingest::pathkey::canon(p)).copied(), crop: crop_of(cat, p) })
        .collect()
}

/// Does this export fit in `dest`'s volume? `read` reads the volume (the real helper, or a fake).
pub fn room_for(cat: &Catalog, paths: &[String], dest: &Path, long_edge: Option<u32>, read: impl Fn(&Path) -> Option<DiskSpace> + Send + 'static) -> Room {
    let need = estimate(&shots_of(cat, paths), long_edge, Format::Jpeg);
    judge(need, read_with_cap(dest, read, READ_CAP), &drive_of(dest))
}

/// The real reading.
pub fn real_read(p: &Path) -> Option<DiskSpace> {
    diskfree::disk_space(p)
}

#[cfg(test)]
thread_local! {
    /// A test's disk: what `start_export` reads on this thread instead of the volume.
    pub static FAKE_SPACE: std::cell::Cell<Option<Option<DiskSpace>>> = const { std::cell::Cell::new(None) };
}

/// The reader `start_export` and the page's command use: the volume, or (in a test that set one) its fake.
pub fn reader() -> Box<dyn Fn(&Path) -> Option<DiskSpace> + Send + 'static> {
    #[cfg(test)]
    {
        if let Some(fake) = FAKE_SPACE.with(|f| f.get()) {
            return Box::new(move |_: &Path| fake);
        }
    }
    Box::new(real_read)
}

/// The run's check: Err(the sentence) when the export does not fit, before anything is made.
pub fn refuse_if_no_room(cat: &Catalog, paths: &[String], dest: &Path, long_edge: Option<u32>) -> Result<(), String> {
    let room = room_for(cat, paths, dest, long_edge, reader());
    if room.fits {
        Ok(())
    } else {
        Err(room.line)
    }
}

/// The Export screen's question (a Tauri command of its own, never a command-lane row): None when there is nothing to say yet (no folder, no photos, an
/// unreadable volume).
#[tauri::command]
pub async fn export_room(cat: tauri::State<'_, crate::CatalogState>, paths: Vec<String>, out_dir: Option<String>, long_edge: Option<u32>) -> Result<Option<Room>, String> {
    let cat = cat.0.clone();
    let work = tauri::async_runtime::spawn_blocking(move || -> Option<Room> {
        if paths.is_empty() {
            return None;
        }
        let dest: PathBuf = crate::export::export_dest_path(&cat, out_dir.as_deref()).ok()?;
        let room = room_for(&cat, &paths, &dest, long_edge, reader());
        (room.avail.is_some()).then_some(room)
    });
    Ok(work.await.ok().flatten())
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1024 * 1024 * 1024;

    /// What the real exports measured (#1050): width, height, bytes of the q100 JPEG Export wrote for 12 raws of `E:\random` (a spread of cameras, light and
    /// noise), at the original size, 2048 and 1024 px. Numbers only. A q100 JPEG's size follows the picture's noise: 0.46 to 1.71 bytes per pixel at the
    /// original size, so no constant is right for one photo; the estimate is built so that a whole export is never under (see the pins).
    pub(super) const MEASURED_ORIGINAL: [(u32, u32, u64); 12] = [
        (5760, 3840, 12330986),
        (5760, 3840, 14921470),
        (5760, 3840, 12223629),
        (8192, 5464, 43715909),
        (8192, 5464, 22415021),
        (5464, 8192, 47322247),
        (5464, 8192, 62564673),
        (8192, 5464, 76401347),
        (5464, 8192, 20626262),
        (5464, 8192, 23163109),
        (8192, 5464, 27820412),
        (8192, 5464, 30710998),
    ];
    pub(super) const MEASURED_2048: [(u32, u32, u64); 12] = [
        (2048, 1365, 1207066),
        (2048, 1365, 1361432),
        (2048, 1365, 1002089),
        (2048, 1366, 2518236),
        (2048, 1366, 1353303),
        (1366, 2048, 2563892),
        (1366, 2048, 3197397),
        (2048, 1366, 3931441),
        (1366, 2048, 1917505),
        (1366, 2048, 2046335),
        (2048, 1366, 1514916),
        (2048, 1366, 2425430),
    ];
    pub(super) const MEASURED_1024: [(u32, u32, u64); 12] = [
        (1024, 683, 331209),
        (1024, 683, 260824),
        (1024, 683, 234909),
        (1024, 683, 620592),
        (1024, 683, 391957),
        (683, 1024, 638249),
        (683, 1024, 778244),
        (1024, 683, 913965),
        (683, 1024, 534528),
        (683, 1024, 650702),
        (1024, 683, 359200),
        (1024, 683, 795990),
    ];

    fn shots(table: &[(u32, u32, u64)]) -> Vec<Shot> {
        table.iter().map(|(w, h, _)| Shot { dims: Some((*w, *h)), crop: [0.0; 4] }).collect()
    }

    fn actual(table: &[(u32, u32, u64)]) -> u64 {
        table.iter().map(|t| t.2).sum()
    }

    /// The estimate against the real outputs: never under for the whole set or any third of it, at each of the three sizes, and over by no more than 60% for
    /// the whole set. (The to-the-quarter pin the todo asked for cannot hold for a q100 JPEG: one photo is 0.46 to 1.71 bytes per pixel.)
    #[test]
    fn the_estimate_is_never_under_the_real_outputs_and_not_wildly_over() {
        for (name, table, edge) in [("original", &MEASURED_ORIGINAL, None), ("2048", &MEASURED_2048, Some(2048)), ("1024", &MEASURED_1024, Some(1024))] {
            // the measured outputs are already at their edge: the estimate is given the photos' full sizes and the same edge
            let full: Vec<Shot> = MEASURED_ORIGINAL.iter().map(|(w, h, _)| Shot { dims: Some((*w, *h)), crop: [0.0; 4] }).collect();
            let est = estimate(&full, edge, Format::Jpeg);
            let real = actual(table);
            assert!(est >= real, "{name}: the whole set is estimated {est} under the real {real}");
            assert!(est as f64 <= real as f64 * 1.6, "{name}: the whole set is estimated {est}, over 60% above the real {real}");
            for third in 0..3 {
                let (lo, hi) = (third * 4, third * 4 + 4);
                let est = estimate(&full[lo..hi], edge, Format::Jpeg);
                let real = actual(&table[lo..hi]);
                assert!(est >= real, "{name}, photos {lo}..{hi}: estimated {est} under the real {real}");
            }
        }
    }

    /// TIFF and PNG are counted uncompressed with a header allowance: never under what a stored TIFF takes.
    #[test]
    fn a_tiff_is_never_estimated_under_its_raw_size() {
        let one = [Shot { dims: Some((6000, 4000)), crop: [0.0; 4] }];
        assert!(estimate(&one, None, Format::Tiff { bits: 16 }) >= 6000 * 4000 * 6 + 1024, "a 16-bit TIFF is 6 bytes a pixel plus its header");
        assert!(estimate(&one, None, Format::Tiff { bits: 8 }) >= 6000 * 4000 * 3 + 1024);
        assert!(estimate(&one, None, Format::Png { bits: 16 }) >= 6000 * 4000 * 6);
    }

    /// The pixels after the crop and the shrink: a crop takes its fractions, a long edge below the picture shrinks it, one above it never enlarges.
    #[test]
    fn output_pixels_follow_the_crop_and_the_long_edge_and_never_enlarge() {
        assert_eq!(output_pixels(6000, 4000, [0.0; 4], None), 24_000_000);
        assert_eq!(output_pixels(6000, 4000, [0.25, 0.0, 0.25, 0.0], None), 3000 * 4000, "the stored crop's half the width");
        assert_eq!(output_pixels(6000, 4000, [0.0; 4], Some(3000)), 3000 * 2000, "shrunk to a 3000 px long edge");
        assert_eq!(output_pixels(6000, 4000, [0.0; 4], Some(20_000)), 24_000_000, "never enlarged");
        assert_eq!(output_pixels(4000, 6000, [0.0; 4], Some(3000)), 2000 * 3000, "a portrait's long edge is its height");
    }

    /// A photo whose dimensions are not stored yet counts as the biggest photo of this export, else the fallback: over, never under.
    #[test]
    fn a_photo_with_no_stored_size_counts_as_the_biggest_of_the_export() {
        let known = Shot { dims: Some((8000, 5000)), crop: [0.0; 4] };
        let unknown = Shot { dims: None, crop: [0.0; 4] };
        assert_eq!(estimate(&[known, unknown], None, Format::Tiff { bits: 8 }), estimate(&[known, known], None, Format::Tiff { bits: 8 }));
        let alone = estimate(&[unknown], None, Format::Tiff { bits: 8 });
        assert!(alone >= FALLBACK_DIMS.0 as u64 * FALLBACK_DIMS.1 as u64 * 3);
    }

    fn space(avail: u64, total: u64) -> Option<DiskSpace> {
        Some(DiskSpace { avail, total })
    }

    /// The words, as the Tech Lead ruled them (store 232), and the verdict: the margin (2 GB or 2% of the volume) decides, the raw free space is shown.
    #[test]
    fn the_line_says_what_fits_and_what_does_not_in_the_rulings_words() {
        let fits = judge(GB * 14 / 10, space(62 * GB, 1000 * GB), "E:");
        assert!(fits.fits);
        assert_eq!(fits.line, "About 1.4 GB · 62 GB free on E:");
        let no = judge(GB * 14 / 10, space(GB * 9 / 10, 1000 * GB), "E:");
        assert!(!no.fits);
        assert_eq!(no.line, "Not enough room on E:. This export needs about 1.4 GB and 0.9 GB is free. Pick another folder or free up space.");
    }

    /// The margin is the import's: need + margin must fit, exactly at the edge it fits, one byte short it does not.
    #[test]
    fn the_margin_is_the_imports_and_the_edge_is_exact() {
        let total = 1000 * GB; // 2% = 20 GB, over the 2 GB floor
        let margin = diskfree::margin(total);
        assert_eq!(margin, 20 * GB);
        let need = 5 * GB;
        assert!(judge(need, space(need + margin, total), "E:").fits, "exactly need + margin fits");
        assert!(!judge(need, space(need + margin - 1, total), "E:").fits, "a byte short does not");
        let small = 100 * GB; // the 2 GB floor
        assert!(judge(need, space(need + 2 * GB, small), "E:").fits);
        assert!(!judge(need, space(need + 2 * GB - 1, small), "E:").fits);
    }

    /// A volume that cannot be read says nothing and refuses nothing; no photos say nothing.
    #[test]
    fn an_unreadable_disk_and_an_empty_export_say_nothing_and_refuse_nothing() {
        let unread = judge(500 * GB, None, "E:");
        assert!(unread.fits && unread.line.is_empty() && unread.avail.is_none());
        let none = judge(0, space(GB, 1000 * GB), "E:");
        assert!(none.fits && none.line.is_empty());
    }

    /// A read slower than the cap counts as unreadable: the answer comes back at the cap, not when the drive does.
    #[test]
    fn a_read_slower_than_the_cap_is_unreadable_and_does_not_wait_for_the_drive() {
        let t = std::time::Instant::now();
        let got = read_with_cap(Path::new("E:/x"), |_| { std::thread::sleep(Duration::from_millis(1500)); space(GB, GB) }, Duration::from_millis(150));
        assert!(got.is_none());
        assert!(t.elapsed() < Duration::from_millis(900), "waited {:?} for a read capped at 150 ms", t.elapsed());
        assert!(read_with_cap(Path::new("E:/x"), |_| space(GB, 2 * GB), Duration::from_millis(500)).is_some());
    }

    #[test]
    fn the_drive_is_named_as_the_words_name_it() {
        assert_eq!(drive_of(Path::new("E:/Exports/2026")), "E:");
        assert_eq!(drive_of(Path::new(r"\\nas\share\x")), r"\\nas\share");
    }

    /// The run asks again when it starts, for the user's Export and Claude's alike: a disk that has no room refuses with the dialog's sentence before anything is made
    /// (no folder, no task), and a disk that has room starts nothing here (the tests stop at the check).
    #[test]
    fn the_run_refuses_with_the_dialogs_sentence_before_it_makes_anything() {
        let root = std::env::temp_dir().join(format!("sl-room-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let (cat, _) = Catalog::open_at(&root.join("c.slcat"), None).unwrap();
        let cat = std::sync::Arc::new(cat);
        let dest = root.join("never-made");
        let paths: Vec<String> = (0..20).map(|i| format!("E:/shoot/img_{i}.cr3")).collect(); // no stored size: 20 biggest-photo-sized files, over 1 GB
        let want = judge(estimate(&shots_of(&cat, &paths), None, Format::Jpeg), Some(DiskSpace { avail: 3 * GB, total: 100 * GB }), &drive_of(&dest));
        assert!(!want.fits, "the setup: 3 GB free with a 2 GB margin cannot take 20 big JPEGs: {}", want.line);
        FAKE_SPACE.with(|f| f.set(Some(Some(DiskSpace { avail: 3 * GB, total: 100 * GB }))));
        for actor in [storylight_catalog::Actor::User, storylight_catalog::Actor::Assistant] {
            let got = crate::export::start_export(cat.clone(), paths.clone(), Some(&dest.to_string_lossy()), None, actor);
            assert_eq!(got, Err(want.line.clone()), "the refusal is the dialog's sentence for {actor:?}");
            assert!(!dest.exists(), "nothing was made: the folder is not there");
        }
        FAKE_SPACE.with(|f| f.set(None));
        let _ = std::fs::remove_dir_all(&root);
    }
}
