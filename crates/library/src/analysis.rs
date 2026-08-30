//! One preview decode per frame (#165).
//!
//! The thumbnail, sharpness, the develop-state stats and the rank's tone/colour
//! inputs all start from the same embedded preview. On a CR3 that is a ~45 MP
//! JPEG, and decoding it is most of the cost of each measurement. So the first
//! of the sharpness or stats passes (or the post-import pass) to reach a frame
//! decodes it once and stores all of them: the thumbnail in the shared
//! thumbnail cache, everything else in a small per-frame record here. The
//! passes that come after find what they need on disk.
//!
//! The grouping scan is not one of them: it decodes for the thumbnail alone
//! (443 ms on a CR3, against 884 ms to measure everything), because the user is
//! waiting for its piles.
//!
//! Records are keyed by the path's canonical key (`pathkey::key_from_path`,
//! lowercased, as the catalog keys photos) + mtime + size, so any spelling of
//! the path finds the record, and an edited or replaced file is measured
//! afresh. A record written under the path's case-kept spelling, as records
//! were before, is still read, and moved to the key by the next `measure`.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{ImageStats, Sharpness};

/// The thumbnail size the grid, the fingerprint and the rank share.
pub(crate) const THUMB_PX: u32 = 320;

/// What a caller needs. A decode, when one is needed, measures everything
/// anyway; this only decides whether a decode is needed.
#[derive(Clone, Copy, Default)]
pub(crate) struct Want {
    pub sharp: bool,
    pub stats: bool,
    pub tone: bool,
    /// The blown-area measure ([`crate::blown`]). The standard chores ask for it
    /// with the rest, so a frame measured before it existed is decoded once more
    /// the first time a chore reaches it.
    pub blown: bool,
    /// People and faces ([`crate::subjects`]), when the detectors are
    /// available. The standard chores ask for it like blown; a frame with no
    /// record of it, or one made by other models, is decoded once more the
    /// first time a chore reaches it. Without the models it never forces a
    /// decode.
    pub subjects: bool,
}

/// Bump when `sharpness_of`, `stats_of`, `tone_of` or what feeds them changes,
/// so records measured the old way are measured again rather than trusted.
const ANALYSIS_VERSION: u32 = 1;

fn current_version() -> u32 {
    ANALYSIS_VERSION
}

/// A frame's stored measurements. Any of them can be missing: the file failed
/// to decode, or no pass has wanted that one yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Measured {
    /// [`ANALYSIS_VERSION`] when written. A record from another version is
    /// ignored.
    #[serde(default = "current_version")]
    pub v: u32,
    /// The preview couldn't be decoded. Not retried until the file changes
    /// (its mtime or size is in the record's key).
    #[serde(default)]
    pub undecodable: bool,
    #[serde(default)]
    pub sharp: Option<Sharpness>,
    #[serde(default)]
    pub stats: Option<ImageStats>,
    /// Exposure, contrast, colour: the rank's 0..1 sub-scores from the thumbnail.
    #[serde(default)]
    pub tone: Option<(f32, f32, f32)>,
    /// How much is blown out and in how big a piece. `ANALYSIS_VERSION` was not
    /// bumped for it: a record written without it is not out of date, it is
    /// filled in by the next decode that wants it, and a frame without it is not
    /// penalised for it.
    #[serde(default)]
    pub blown: Option<crate::blown::BlownArea>,
    /// What the person and face detectors found, and the measures inside their
    /// boxes. Like `blown`, added without bumping `ANALYSIS_VERSION`: a record
    /// without it is filled in by the next decode that wants it, and a frame
    /// without it is not penalised.
    #[serde(default)]
    pub subjects: Option<crate::subjects::Subjects>,
}

impl Default for Measured {
    fn default() -> Self {
        Measured { v: ANALYSIS_VERSION, undecodable: false, sharp: None, stats: None, tone: None, blown: None, subjects: None }
    }
}

fn cache_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("APPDATA"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Storylight").join("analysis")
}

fn stamp(p: &Path) -> Option<(u64, u64)> {
    let md = fs::metadata(p).ok()?;
    let mtime = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    Some((mtime.as_secs(), md.len()))
}

fn key(spelling: &str, mtime: u64, len: u64) -> String {
    let mut h = blake3::Hasher::new();
    h.update(spelling.as_bytes());
    h.update(&mtime.to_le_bytes());
    h.update(&len.to_le_bytes());
    h.finalize().to_hex().to_string()
}

/// Where `path`'s record lives.
fn record_file(path: &Path, mtime: u64, len: u64) -> PathBuf {
    cache_dir().join(format!("{}.json", key(&storylight_ingest::pathkey::key_from_path(path), mtime, len)))
}

/// Where a record for this spelling of `path` was written before records were
/// keyed case-insensitively.
fn old_record_file(path: &Path, mtime: u64, len: u64) -> PathBuf {
    cache_dir().join(format!("{}.json", key(&storylight_ingest::pathkey::from_path(path), mtime, len)))
}

fn read_record(file: &Path) -> Option<Measured> {
    serde_json::from_slice::<Measured>(&fs::read(file).ok()?).ok().filter(|r| r.v == ANALYSIS_VERSION)
}

/// The sharpness the old per-pass cache stored, if any. It hashed the caller's
/// spelling lowercased, and the collection pass spelled paths walkdir's way
/// (`e:/shoot\img.cr3`), so try that and the canonical one. Reading it here
/// means frames measured before this record existed aren't decoded again.
fn old_sharpness(spellings: &[&str], mtime: u64, len: u64) -> Option<Sharpness> {
    let dir = cache_dir().with_file_name("sharpness");
    spellings.iter().find_map(|s| {
        let text = fs::read_to_string(dir.join(format!("{}.txt", key(&s.to_ascii_lowercase(), mtime, len)))).ok()?;
        let mut it = text.split_whitespace();
        Some(Sharpness { overall: it.next()?.parse().ok()?, best_region: it.next()?.parse().ok()? })
    })
}

/// Frames being measured right now, so two passes reaching the same cold frame
/// (the sharpness and stats passes run side by side) decode it once: the second
/// waits, then reads the first one's record.
static BUSY: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
static DONE: std::sync::Condvar = std::sync::Condvar::new();

struct Claim(String);

impl Claim {
    fn take(k: &str) -> Claim {
        let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        while busy.iter().any(|b| b == k) {
            busy = DONE.wait(busy).unwrap_or_else(|e| e.into_inner());
        }
        busy.push(k.to_string());
        Claim(k.to_string())
    }
}

impl Drop for Claim {
    fn drop(&mut self) {
        let mut busy = BUSY.lock().unwrap_or_else(|e| e.into_inner());
        busy.retain(|b| *b != self.0);
        DONE.notify_all();
    }
}

/// The stored record for `path` as it is on disk, without decoding or waiting
/// for a pass measuring it. `None` when there is none (or it is from another
/// version).
pub(crate) fn stored(path: &Path) -> Option<Measured> {
    let (mtime, len) = stamp(path)?;
    read_record(&record_file(path, mtime, len)).or_else(|| read_record(&old_record_file(path, mtime, len)))
}

/// Store `s` as the frame's detections in its record, as a detector run would,
/// marked as made by the current models when they are available (so a later
/// pass keeps it). For tests that need a frame with people in it without the
/// models. `false` when the file can't be read.
pub(crate) fn put_subjects(path: &Path, mut s: crate::subjects::Subjects) -> bool {
    let Some((mtime, len)) = stamp(path) else { return false };
    if let Ok(id) = crate::subjects::availability() {
        s.models = id;
    }
    let mut m = stored(path).unwrap_or_default();
    m.subjects = Some(s);
    let _ = fs::create_dir_all(cache_dir());
    let Ok(bytes) = serde_json::to_vec(&m) else { return false };
    storylight_ingest::write_atomic(&record_file(path, mtime, len), &bytes).is_ok()
}

/// The stored measurements for `path`, decoding its preview only when
/// something in `want` is missing. A decode measures everything and stores the
/// thumbnail too. `path` may be any spelling.
pub(crate) fn measure(path: &Path, want: Want) -> Measured {
    let spelled = path.to_string_lossy();
    let canon = storylight_ingest::pathkey::from_path(path);
    let Some((mtime, len)) = stamp(path) else { return Measured::default() };
    let file = record_file(path, mtime, len);
    let _claim = Claim::take(&file.to_string_lossy());
    let (mut m, moved) = match read_record(&file) {
        Some(m) => (m, false),
        None => match read_record(&old_record_file(path, mtime, len)) {
            Some(m) => (m, true),
            None => (Measured::default(), false),
        },
    };
    let before = m.clone();

    if want.sharp && m.sharp.is_none() {
        m.sharp = old_sharpness(&[&spelled, &canon], mtime, len);
    }
    // Tone comes from the thumbnail, so a cached thumbnail answers it without
    // touching the file.
    let mut thumb = if want.tone && m.tone.is_none() { storylight_ingest::thumbnail_cache_try(&canon, THUMB_PX) } else { None };

    // Subjects need measuring when the detectors are available and the record
    // has none, or has some from other models.
    let subjects_id = if want.subjects { crate::subjects::availability().ok() } else { None };
    let need_subjects = subjects_id.as_ref().is_some_and(|id| m.subjects.as_ref().map_or(true, |s| &s.models != id));
    let decode = !m.undecodable
        && ((want.sharp && m.sharp.is_none())
            || (want.stats && m.stats.is_none())
            || (want.blown && m.blown.is_none())
            || need_subjects
            || (want.tone && m.tone.is_none() && thumb.is_none()));
    if decode {
        #[cfg(test)]
        tests::DECODED.lock().unwrap().push(canon.clone());
        let decoded = crate::guarded_decode(&canon, crate::preview_full_rgb_inner);
        // Marked only when the file itself is readable and unchanged: a file
        // still being copied (its size or mtime moves) or locked by another
        // program (it won't open) is tried again next pass.
        m.undecodable = decoded.is_none() && fs::File::open(path).is_ok() && stamp(path) == Some((mtime, len));
        if let Some(rgb) = decoded {
            // Luma and stats first: the thumbnail takes the full image by value.
            if m.sharp.is_none() {
                m.sharp = crate::sharpness_of(&crate::luma_for_sharpness(&crate::full_luma(&canon, &rgb)));
            }
            if m.stats.is_none() || (want.blown && m.blown.is_none()) {
                let small = crate::rgb_for_stats(&rgb);
                if m.stats.is_none() {
                    m.stats = crate::stats_of(&small);
                }
                if want.blown && m.blown.is_none() {
                    m.blown = crate::blown::blown_of(&small);
                }
            }
            if need_subjects {
                if let Some(s) = crate::subjects::measure(&canon, &rgb) {
                    m.subjects = Some(s);
                }
            }
            thumb = thumb.or_else(|| storylight_ingest::thumbnail_cache_try(&canon, THUMB_PX));
            if thumb.is_none() {
                if let Ok(b) = storylight_ingest::thumbnail_jpeg_from_rgb(&canon, rgb, THUMB_PX) {
                    storylight_ingest::thumbnail_cache_put(&canon, THUMB_PX, &b);
                    thumb = Some(b);
                }
            }
        }
    }
    if m.tone.is_none() {
        m.tone = thumb.as_deref().and_then(crate::tone_of);
    }

    if m != before || moved {
        let _ = fs::create_dir_all(cache_dir());
        if let Ok(bytes) = serde_json::to_vec(&m) {
            let _ = storylight_ingest::write_atomic(&file, &bytes);
        }
    }
    m
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// Every frame `measure` decoded, by canonical path.
    pub(crate) static DECODED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    fn decodes_of(p: &Path) -> usize {
        let canon = storylight_ingest::pathkey::from_path(p);
        DECODED.lock().unwrap().iter().filter(|d| **d == canon).count()
    }

    /// A textured JPEG in its own folder, with the caches pointed at a
    /// throwaway folder too (never the app's).
    fn frame(name: &str) -> PathBuf {
        static ONCE: std::sync::Once = std::sync::Once::new();
        let root = std::env::temp_dir().join(format!("sl-analysis-test-{}", std::process::id()));
        ONCE.call_once(|| {
            std::env::set_var("LOCALAPPDATA", root.join("cache"));
            // No detector in these tests: a folder without the models.
            std::env::set_var("STORYLIGHT_MODELS", root.join("no-models"));
        });
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        let img = image::RgbImage::from_fn(1200, 800, |x, y| {
            let check = if (x / 40 + y / 40) % 2 == 0 { 200 } else { 40 };
            image::Rgb([check, (x % 256) as u8, (y % 256) as u8])
        });
        let p = dir.join(format!("{name}.jpg"));
        img.save(&p).unwrap();
        p
    }

    const ALL: Want = Want { sharp: true, stats: true, tone: true, blown: false, subjects: false };

    #[test]
    fn one_decode_gives_the_same_numbers_as_the_separate_passes() {
        let p = frame("same-numbers");
        let s = p.to_string_lossy();
        let m = measure(&p, ALL);
        assert_eq!(decodes_of(&p), 1);
        assert_eq!(m.sharp, crate::assess_sharpness(&s), "sharpness thresholds are calibrated: must match exactly");
        assert_eq!(m.stats, crate::analyze_image(&s));
        // Tone against the thumbnail the grid's own path makes, not the one
        // measure stored.
        let grid_thumb = storylight_ingest::thumbnail_jpeg(&s, THUMB_PX).unwrap();
        assert_eq!(m.tone, crate::tone_of(&grid_thumb));
        assert!(storylight_ingest::thumbnail_cache_try(&s, THUMB_PX).is_some(), "the decode stores the thumbnail");
    }

    /// The same, on a real raw: the raw branch of `full_luma` and the raw
    /// preview decode. Set STORYLIGHT_TEST_RAW to a CR3 (or other raw) and run
    /// with `--ignored`. Ignored by default: no raw is checked into the repo.
    #[test]
    #[ignore]
    fn one_decode_matches_the_separate_passes_on_a_real_raw() {
        let Ok(src) = std::env::var("STORYLIGHT_TEST_RAW") else {
            panic!("set STORYLIGHT_TEST_RAW to a raw file");
        };
        let p = frame("real-raw").with_file_name(Path::new(&src).file_name().unwrap());
        fs::copy(&src, &p).unwrap();
        let s = p.to_string_lossy();
        let m = measure(&p, ALL);
        assert!(m.sharp.is_some() && m.stats.is_some() && m.tone.is_some(), "{m:?}");
        assert_eq!(m.sharp, crate::assess_sharpness(&s));
        assert_eq!(m.stats, crate::analyze_image(&s));
        assert_eq!(m.tone, crate::tone_of(&storylight_ingest::thumbnail_jpeg(&s, THUMB_PX).unwrap()));
    }

    #[test]
    fn an_undecodable_frame_is_not_retried_until_it_changes() {
        let p = frame("undecodable").with_extension("cr3");
        fs::write(&p, vec![0u8; 4096]).unwrap();
        let m = measure(&p, ALL);
        assert!(m.undecodable && m.sharp.is_none());
        measure(&p, ALL);
        assert_eq!(decodes_of(&p), 1, "the second pass must trust the undecodable mark");
    }

    /// Search reaches a record through the catalog's lowercased key, the
    /// chores through the path as spelled on disk: both find the same record.
    /// One written under the old case-kept key is read, and moved to the key.
    #[test]
    fn a_record_is_found_by_any_case_of_the_path_and_an_old_one_is_moved() {
        let p = frame("Case-Spelled");
        let lower = PathBuf::from(storylight_ingest::pathkey::key_from_path(&p));
        assert_ne!(lower, p, "the test path has capitals");
        let first = measure(&p, ALL);
        assert_eq!(stored(&lower), Some(first.clone()), "the lowercased spelling finds it");
        measure(&lower, ALL);
        assert_eq!(decodes_of(&p) + decodes_of(&lower), 1, "and doesn't decode again");

        let (mtime, len) = stamp(&p).unwrap();
        fs::rename(record_file(&p, mtime, len), old_record_file(&p, mtime, len)).unwrap();
        assert_eq!(stored(&p), Some(first.clone()), "an old record is read by its own spelling");
        assert_eq!(measure(&p, ALL), first);
        assert_eq!(decodes_of(&p) + decodes_of(&lower), 1, "read, not decoded");
        assert_eq!(read_record(&record_file(&p, mtime, len)), Some(first), "and moved to the key");
    }

    #[test]
    fn a_record_from_another_version_is_measured_again() {
        let p = frame("old-version");
        let first = measure(&p, ALL);
        let (mtime, len) = stamp(&p).unwrap();
        let file = record_file(&p, mtime, len);
        let mut stale = first.clone();
        stale.v = ANALYSIS_VERSION + 1;
        stale.sharp = Some(Sharpness { overall: 1.0, best_region: 1.0 });
        fs::write(&file, serde_json::to_vec(&stale).unwrap()).unwrap();
        let again = measure(&p, ALL);
        assert_eq!(decodes_of(&p), 2);
        assert_eq!(again, first);
    }

    /// The analysis chores pause while a grouping scan runs (review of
    /// 5f1558f: on the shared pool they kept the scan waiting).
    #[test]
    fn chores_wait_for_a_grouping_scan() {
        let p = frame("waits-for-scan");
        let dir = p.parent().unwrap().to_string_lossy().into_owned();
        let scan = crate::ScanRunning::start();
        let chore = std::thread::spawn(move || crate::analyse_folder(&dir));
        std::thread::sleep(std::time::Duration::from_millis(400));
        assert_eq!(decodes_of(&p), 0, "measured while a scan was running");
        drop(scan);
        assert_eq!(chore.join().unwrap(), 1);
        assert_eq!(decodes_of(&p), 1);
    }

    /// A record written before blown area existed is filled in, with one more
    /// decode, by the first pass that wants it; a pass that doesn't want it
    /// never forces one.
    #[test]
    fn blown_area_is_measured_when_wanted_and_a_pass_that_does_not_want_it_never_redecodes() {
        let p = frame("blown-on-request");
        // A white block over a quarter of the frame, on mid grey.
        let img = image::RgbImage::from_fn(1200, 800, |x, y| if x < 600 && y < 400 { image::Rgb([255, 255, 255]) } else { image::Rgb([90, 90, 90]) });
        img.save(&p).unwrap();
        let first = measure(&p, ALL);
        assert!(first.blown.is_none(), "this pass did not ask for it");
        assert_eq!(decodes_of(&p), 1);
        measure(&p, ALL);
        assert_eq!(decodes_of(&p), 1, "nothing asked for it, so no re-decode");

        let with = measure(&p, Want { blown: true, ..ALL });
        assert_eq!(decodes_of(&p), 2);
        let b = with.blown.expect("blown measured");
        assert!((b.largest_blown - 0.25).abs() < 0.01, "{b:?}");
        // serde_json's float round trip can move the last digit of an f64, so
        // sharpness (read back from the stored record) is compared to 1e-9.
        let (a, b) = (with.sharp.unwrap(), first.sharp.unwrap());
        assert!((a.overall - b.overall).abs() < 1e-9 && (a.best_region - b.best_region).abs() < 1e-9, "sharpness is untouched");
        assert_eq!((with.stats, with.tone), (first.stats, first.tone), "the rest is untouched");

        measure(&p, Want { blown: true, ..ALL });
        assert_eq!(decodes_of(&p), 2, "stored after the first ask");
    }

    /// The standard background chore (`analyse_folder`) measures blown area in
    /// the decode it already makes, and costs no second one.
    #[test]
    fn the_standard_chore_measures_blown_area_in_its_one_decode() {
        let p = frame("chore-blown");
        let dir = p.parent().unwrap().to_string_lossy().into_owned();
        assert_eq!(crate::analyse_folder(&dir), 1);
        assert_eq!(decodes_of(&p), 1);
        let m = measure(&p, Want { blown: true, ..ALL });
        assert!(m.blown.is_some(), "the chore stored it");
        assert_eq!(decodes_of(&p), 1, "and nothing decoded again");
    }

    #[test]
    fn a_stored_record_without_the_blown_field_still_reads() {
        let old = r#"{"v":1,"undecodable":false,"sharp":null,"stats":null,"tone":null}"#;
        let m: Measured = serde_json::from_str(old).unwrap();
        assert!(m.blown.is_none());
    }

    #[test]
    fn a_stored_record_without_the_subjects_field_still_reads() {
        let old = r#"{"v":1,"undecodable":false,"sharp":null,"stats":null,"tone":null,"blown":null}"#;
        let m: Measured = serde_json::from_str(old).unwrap();
        assert!(m.subjects.is_none());
    }

    /// These tests run without the models (`frame` points STORYLIGHT_MODELS at
    /// an empty folder): asking for subjects must then cost no decode, store
    /// nothing, and say why.
    #[test]
    fn without_the_models_wanting_subjects_never_forces_a_decode() {
        let p = frame("no-models");
        let want = Want { subjects: true, ..ALL };
        let first = measure(&p, want);
        assert_eq!(decodes_of(&p), 1, "the first pass decodes for the rest");
        assert!(first.subjects.is_none());
        let again = measure(&p, want);
        assert_eq!(decodes_of(&p), 1, "a missing detector must not make every pass decode again");
        assert_eq!(again, first);
        let why = crate::subjects::availability().unwrap_err();
        assert!(why.contains("STORYLIGHT_MODELS") && why.contains(crate::subjects::YUNET_FILE), "{why}");
        assert!(crate::tags::FrameTags::stored(&p.to_string_lossy(), None, None).people.is_empty());
    }

    /// The detectors on a real photo of a person, through the analysis decode.
    /// Ignored by default: it needs the models (crates/vision/fetch-models.ps1)
    /// and a photo. Run alone:
    ///   STORYLIGHT_TEST_MODELS=<repo>\models [STORYLIGHT_TEST_PERSON=<a raw with a person>]
    ///   cargo test -p storylight-library real_models -- --ignored
    #[test]
    #[ignore]
    fn real_models_find_the_person_and_a_model_change_measures_again() {
        let models = std::env::var("STORYLIGHT_TEST_MODELS").expect("set STORYLIGHT_TEST_MODELS to the models folder");
        let src = std::env::var("STORYLIGHT_TEST_PERSON").unwrap_or_else(|_| "E:/Photography/2026/Witchy Photo Shoot with Jo/_T1A9103.CR3".into());
        let p = frame("real-models").with_file_name(Path::new(&src).file_name().unwrap());
        fs::copy(&src, &p).unwrap();
        std::env::set_var("STORYLIGHT_MODELS", &models);
        let id = crate::subjects::availability().expect("the models open");
        let want = Want { subjects: true, ..ALL };
        let m = measure(&p, want);
        let s = m.subjects.as_ref().expect("measured");
        assert_eq!(s.models, id);
        assert!(!s.persons.is_empty() && !s.faces.is_empty(), "{s:?}");
        let f = &s.faces[0];
        assert!(f.luma.is_some() && f.vs_rest_ev.is_some() && f.spread_ev.is_some() && f.sharp.is_some(), "{f:?}");
        assert!(s.persons[0].blown.is_some());
        assert_eq!(decodes_of(&p), 1);
        measure(&p, want);
        assert_eq!(decodes_of(&p), 1, "stored, so read back");
        assert!(crate::tags::FrameTags::stored(&p.to_string_lossy(), None, None).people.contains(&"person".to_string()));

        // A record from other models is measured again, not mixed.
        let (mtime, len) = stamp(&p).unwrap();
        let file = record_file(&p, mtime, len);
        let mut old = m.clone();
        old.subjects.as_mut().unwrap().models = "rtdetr_v2_r18vd@000000000000+yunet_2023mar@000000000000+rules0".into();
        fs::write(&file, serde_json::to_vec(&old).unwrap()).unwrap();
        let again = measure(&p, want);
        assert_eq!(decodes_of(&p), 2);
        assert_eq!(again.subjects.unwrap().models, id);
    }

    /// The face model alone, on a real photo: faces (and, with the eye models
    /// beside it, eyes) are measured, people are not looked for and not
    /// tagged. Ignored by default like the test above; run alone:
    ///   STORYLIGHT_TEST_MODELS=<repo>\models cargo test -p storylight-library real_face_model_alone -- --ignored
    #[test]
    #[ignore]
    fn real_face_model_alone_measures_faces_and_eyes_without_people() {
        let models = PathBuf::from(std::env::var("STORYLIGHT_TEST_MODELS").expect("set STORYLIGHT_TEST_MODELS to the models folder"));
        let src = std::env::var("STORYLIGHT_TEST_PERSON").unwrap_or_else(|_| "E:/Photography/2026/Witchy Photo Shoot with Jo/_T1A9103.CR3".into());
        let p = frame("real-face-alone").with_file_name(Path::new(&src).file_name().unwrap());
        fs::copy(&src, &p).unwrap();
        let only = p.parent().unwrap().join("models-face-only");
        fs::create_dir_all(&only).unwrap();
        for f in [crate::subjects::YUNET_FILE, crate::subjects::FACEMESH_FILE, crate::subjects::BLENDSHAPES_FILE] {
            fs::copy(models.join(f), only.join(f)).unwrap();
        }
        std::env::set_var("STORYLIGHT_MODELS", &only);
        let set = crate::subjects::model_set().expect("the face model alone opens");
        assert!(!set.person && set.eyes, "{set:?}");
        let id = crate::subjects::availability().unwrap();
        assert!(!id.contains("rtdetr"), "{id}");
        let m = measure(&p, Want { subjects: true, ..ALL });
        let s = m.subjects.as_ref().expect("measured");
        assert!(!s.persons_searched && s.persons.is_empty());
        assert!(!s.faces.is_empty(), "{s:?}");
        assert!(s.faces[0].sharp.is_some() && s.faces[0].eyes.is_some(), "{:?}", s.faces[0]);
        let tags = crate::tags::FrameTags::stored(&p.to_string_lossy(), None, None).people;
        assert_eq!(tags, ["face"]);
    }

    #[test]
    fn a_measured_frame_is_read_not_decoded() {
        let p = frame("read-back");
        let first = measure(&p, ALL);
        let again = measure(&p, ALL);
        assert_eq!(decodes_of(&p), 1, "the second pass must read the record");
        assert_eq!(first, again);
    }

    #[test]
    fn the_old_sharpness_cache_is_used_before_decoding() {
        let p = frame("old-cache");
        let (mtime, len) = stamp(&p).unwrap();
        // The old cache keyed on walkdir's spelling (dir + '\' + name), lowercased.
        let walkdir = format!("{}\\{}", p.parent().unwrap().to_string_lossy(), p.file_name().unwrap().to_string_lossy());
        let dir = cache_dir().with_file_name("sharpness");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{}.txt", key(&walkdir.to_ascii_lowercase(), mtime, len))), "11.5 222.25").unwrap();

        let m = measure(Path::new(&walkdir), Want { sharp: true, ..Default::default() });
        assert_eq!(m.sharp, Some(Sharpness { overall: 11.5, best_region: 222.25 }));
        assert_eq!(decodes_of(&p), 0);
    }

    #[test]
    fn passes_racing_for_one_cold_frame_decode_it_once() {
        let p = frame("race");
        let threads: Vec<_> = (0..4)
            .map(|i| {
                let p = p.clone();
                let want = if i % 2 == 0 { Want { stats: true, ..Default::default() } } else { Want { sharp: true, tone: true, ..Default::default() } };
                std::thread::spawn(move || measure(&p, want))
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(decodes_of(&p), 1);
    }
}
