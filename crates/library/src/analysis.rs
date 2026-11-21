//! One preview decode per frame (#165).
//!
//! The thumbnail, sharpness, the tone measurement (the develop-state stats,
//! which the rank's exposure, contrast and colour read too), the blown area and
//! the subjects all start from the same embedded preview. On a CR3 that is a ~45 MP
//! JPEG, and decoding it is most of the cost of each measurement. So the first
//! of the sharpness or stats passes (or the post-import pass) to reach a frame
//! decodes it once and stores all of them: the thumbnail in the shared
//! thumbnail cache, everything else in a small per-frame record here. The
//! passes that come after find what they need on disk.
//!
//! The grouping scan is not one of them: it decodes for the thumbnail alone
//! (443 ms on a CR3, against 884 ms to measure everything), because the user is
//! waiting for its stacks.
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
    /// The tone measurement ([`ImageStats`]): the develop-state tags and the
    /// rank's exposure, contrast and colour. Read from the cached thumbnail,
    /// so it forces a decode only for a frame with no thumbnail cached.
    pub stats: bool,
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

/// Bump when `sharpness_of` or what feeds it changes, so records measured the
/// old way are measured again rather than trusted. Bumping it discards the
/// whole record (sharpness, blown area, subjects), so a measurement with its
/// own version is versioned on its own instead: the tone measurement carries
/// `crate::tone::STATS_VERSION`. A change to a rubric needs no bump: the record
/// holds measurements, and scores are judged from them on every read.
///
/// 2: sharpness and blown area are read from one shared box-averaged downscale of the preview instead of each from the
/// full-size picture with its own Triangle resize (#369), about 1.1 s a frame quicker; their values moved a little
/// (docs/design/analysis-shrink.md). It also ends the reading of the legacy `.txt` sharpness
/// ([`legacy_sharpness_applies`]), which was measured the old way.
const ANALYSIS_VERSION: u32 = 2;

fn current_version() -> u32 {
    ANALYSIS_VERSION
}

/// A frame's stored measurements. Any of them can be missing: the file failed
/// to decode, or no pass has wanted that one yet.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Measured {
    /// [`ANALYSIS_VERSION`] when written. A record from another version is
    /// ignored.
    #[serde(default = "current_version")]
    pub(crate) v: u32,
    /// The preview couldn't be decoded. Not retried until the file changes
    /// (its mtime or size is in the record's key).
    #[serde(default)]
    pub(crate) undecodable: bool,
    #[serde(default)]
    pub(crate) sharp: Option<Sharpness>,
    /// The tone measurement of the 320 px thumbnail ([`ImageStats`]): the
    /// one brightness, contrast and colour measurement the develop-state tags,
    /// the rank's exposure, contrast and colour sub-scores (judged by
    /// `crate::rubric::tone` on every read) and the Analysis view read. One
    /// that is not current (`ImageStats::is_current`: measured another way,
    /// such as on the 512 px stats image records held before) is measured
    /// again by the next pass that wants stats, from the cached thumbnail
    /// (decoding the preview only when no thumbnail is cached), and is kept
    /// until then.
    #[serde(default)]
    pub(crate) stats: Option<ImageStats>,
    /// Exposure, contrast, colour: the rank's 0..1 sub-scores, as records
    /// written before the measurement was stored kept them. Never written now;
    /// read (through [`Measured::tone_scores`]) only while `stats` is missing
    /// or not current, and dropped when a current measurement is stored.
    #[serde(default)]
    pub(crate) tone: Option<(f32, f32, f32)>,
    /// How much is blown out and in how big a piece. `ANALYSIS_VERSION` was not
    /// bumped for it: a record written without it is not out of date, it is
    /// filled in by the next decode that wants it, and a frame without it is not
    /// penalised for it.
    #[serde(default)]
    pub(crate) blown: Option<crate::blown::BlownArea>,
    /// What the person and face detectors found, and the measures inside their
    /// boxes. Like `blown`, added without bumping `ANALYSIS_VERSION`: a record
    /// without it is filled in by the next decode that wants it, and a frame
    /// without it is not penalised.
    #[serde(default)]
    pub(crate) subjects: Option<crate::subjects::Subjects>,
    /// The models id ([`crate::subjects::availability`]) whose detection
    /// failed on this frame, so it is not decoded again for them on every pass.
    /// Other models (a new id) try again.
    #[serde(default)]
    pub(crate) subjects_failed: Option<String>,
    /// What the region model says the picture is made of: the share in each scene family (#789, [`crate::scene`]). The scene
    /// tags are read from it on every read, so a cut moves without measuring again. Like `subjects`, added without bumping
    /// `ANALYSIS_VERSION`; a record without it is filled in by the next decode that wants subjects.
    #[serde(default)]
    pub(crate) scene: Option<crate::scene::SceneShares>,
    /// The scene models id ([`crate::scene::MODELS`]) whose measurement failed on this frame, so it is not run again on every pass.
    #[serde(default)]
    pub(crate) scene_failed: Option<String>,
    /// The picture's embedding by the image-text model (#790, [`crate::describe`]): the describe-the-photo words are read from it
    /// on every read. Filled in, with nothing else measured again, by the next pass that wants subjects once the model's file is in
    /// a models folder; added without bumping `ANALYSIS_VERSION` or the detectors' rules.
    #[serde(default)]
    pub(crate) clip: Option<crate::describe::Embedding>,
    /// The model id ([`crate::describe::MODEL`]) whose embedding failed on this frame, so it is not run again on every pass.
    #[serde(default)]
    pub(crate) clip_failed: Option<String>,
    /// The blown area in the raw ([`crate::rawcheck`]): counted on this
    /// frame's sensor data, inferred from a sibling, or unavailable. Written by
    /// the raw check chore and by Develop's decode, never by `measure`. Like
    /// `blown`, added without bumping `ANALYSIS_VERSION`.
    #[serde(default)]
    pub(crate) raw_blown: Option<crate::rawcheck::RawBlown>,
}

impl Default for Measured {
    fn default() -> Self {
        Measured {
            v: ANALYSIS_VERSION,
            undecodable: false,
            sharp: None,
            stats: None,
            tone: None,
            blown: None,
            subjects: None,
            subjects_failed: None,
            scene: None,
            scene_failed: None,
            clip: None,
            clip_failed: None,
            raw_blown: None,
        }
    }
}

impl Measured {
    /// The tone measurement, when the pass wanted it and the frame could be read.
    pub fn stats(&self) -> Option<&ImageStats> {
        self.stats.as_ref()
    }

    /// The rank's exposure, contrast and colour sub-scores (each 0..1): judged
    /// by `crate::rubric::tone` from the stored measurement when it is current,
    /// or, for a record that has none yet, the scores it stored.
    pub fn tone_scores(&self) -> Option<(f32, f32, f32)> {
        self.current_stats().map(crate::rubric::tone::sub_scores).or(self.tone)
    }

    /// Nothing could be measured of this frame (#373): its preview did not decode, or no measurement of any kind
    /// is stored. Such a frame is neither clean nor middling; it has no score and ranks below every measured
    /// frame, so a broken file cannot win a stack's trophy or cover.
    pub fn is_unmeasured(&self) -> bool {
        self.undecodable || (self.sharp.is_none() && self.tone_scores().is_none() && self.blown.is_none() && self.subjects.is_none())
    }

    /// The tone measurement, when it was measured the current way.
    pub fn current_stats(&self) -> Option<&ImageStats> {
        self.stats.as_ref().filter(|s| s.is_current())
    }
}

pub(crate) fn cache_dir() -> PathBuf {
    storylight_ingest::localdata::local_data_dir().join("analysis")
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

/// Where `path`'s record lives (#50): by the file's CONTENT key, so a copy of a photo finds the record its original has. A record
/// that exists only under the older path+mtime+size key ([`stamped_record_file`]) is linked under the content key the first time the
/// file is asked about (a link, never a delete: the old record stays), so the switch measures nothing again. A file that cannot be
/// read has no content key and keeps the older one.
fn record_file(path: &Path, mtime: u64, len: u64) -> PathBuf {
    let stamped = stamped_record_file(path, mtime, len);
    // The foreground never waits for a hash while the older record is valid: serve it, and queue the file for the background chore
    // that hashes it and links the record under the content key. A file with no older record hashes here (it is about to be measured).
    let content = match storylight_ingest::contentkey::peek(path) {
        Some(c) => c,
        None if stamped.exists() => {
            storylight_ingest::contentkey::queue(path);
            return stamped;
        }
        None => match storylight_ingest::contentkey::resolve(path) {
            Some(c) => c,
            None => return stamped,
        },
    };
    let mut h = blake3::Hasher::new();
    h.update(b"analysis-content-1");
    h.update(content.as_bytes());
    let file = cache_dir().join(format!("{}.json", h.finalize().to_hex()));
    link_or_copy(&stamped, &file);
    file
}

/// The background chore's half for the analysis record ([`storylight_ingest::contentkey::run_queue`]): with the key remembered,
/// `record_file` links the older record under it.
pub(crate) fn adopt(path: &Path) {
    if let Some((mtime, len)) = stamp(path) {
        let _ = record_file(path, mtime, len);
    }
}

/// Where the record was kept before #50: the path (one spelling), the modified time and the size.
fn stamped_record_file(path: &Path, mtime: u64, len: u64) -> PathBuf {
    cache_dir().join(format!("{}.json", key(&storylight_ingest::pathkey::key_from_path(path), mtime, len)))
}

/// `to` is `from` moved: give it the analysis record `from` has (#315). The
/// record is keyed by path, mtime and size, and a move keeps the last two.
/// Linked (copied where a link is not possible); `from`'s record stays, and a
/// record `to` already has is left alone.
pub(crate) fn carry(from: &Path, to: &Path) {
    // Each side by its own stamp: the key `to` will be read by.
    let (Some((mtime, len)), Some((to_mtime, to_len))) = (stamp(from), stamp(to)) else { return };
    link_or_copy(&record_file(from, mtime, len), &record_file(to, to_mtime, to_len));
}

/// `new` becomes another name for `old`'s bytes (a copy where a link is not
/// possible). Nothing is done when `old` is not there or `new` already is.
pub(crate) fn link_or_copy(old: &Path, new: &Path) {
    if old == new || new.exists() || !old.exists() {
        return;
    }
    if fs::hard_link(old, new).is_err() {
        let _ = fs::copy(old, new);
    }
}

/// Where a record for this spelling of `path` was written before records were
/// keyed case-insensitively.
fn old_record_file(path: &Path, mtime: u64, len: u64) -> PathBuf {
    cache_dir().join(format!("{}.json", key(&storylight_ingest::pathkey::from_path(path), mtime, len)))
}

/// `m` as the bytes a record file holds. A float that is not finite is written by serde_json as `null`, which no `f32` reads back, so one NaN
/// anywhere in a field made the whole record unreadable and the frame was decoded again on every pass (QLT-78). A measurement that would not
/// read back is left out here (the next pass that wants it measures it again) and the rest of the record is kept.
fn encode(m: &Measured) -> Option<Vec<u8>> {
    fn reads_back<T: Serialize + serde::de::DeserializeOwned>(x: &Option<T>) -> bool {
        x.as_ref().map_or(true, |v| serde_json::to_vec(v).ok().and_then(|b| serde_json::from_slice::<T>(&b).ok()).is_some())
    }
    let mut m = m.clone();
    if !reads_back(&m.sharp) {
        m.sharp = None;
    }
    if !reads_back(&m.stats) {
        m.stats = None;
    }
    if !reads_back(&m.tone) {
        m.tone = None;
    }
    if !reads_back(&m.blown) {
        m.blown = None;
    }
    if !reads_back(&m.subjects) {
        m.subjects = None;
    }
    if !reads_back(&m.raw_blown) {
        m.raw_blown = None;
    }
    serde_json::to_vec(&m).ok()
}

fn read_record(file: &Path) -> Option<Measured> {
    serde_json::from_slice::<Measured>(&fs::read(file).ok()?).ok().filter(|r| r.v == ANALYSIS_VERSION)
}

/// Whether the old per-pass sharpness cache may stand in for a measurement: only
/// while the records are still version 1, the version that cache's numbers were
/// measured under. After a bump a frame with no current record must be decoded
/// again; re-stamping its old `.txt` number under the new version would keep it
/// forever (#372).
fn legacy_sharpness_applies(version: u32) -> bool {
    version == 1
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
    let Some(bytes) = encode(&m) else { return false };
    storylight_ingest::write_atomic(&record_file(path, mtime, len), &bytes).is_ok()
}

/// Set the frame's raw verdict to `raw` (`None` clears an inferred one). A
/// verdict from the frame's own raw (measured, or unavailable) is replaced
/// only by another of those: an inference never overwrites a measurement.
/// `false` when the file can't be read.
pub(crate) fn put_raw_blown(path: &Path, raw: Option<crate::rawcheck::RawBlown>) -> bool {
    use crate::rawcheck::RawBlown;
    let Some((mtime, len)) = stamp(path) else { return false };
    let file = record_file(path, mtime, len);
    let _claim = Claim::take(&file.to_string_lossy());
    let mut m = read_record(&file).or_else(|| read_record(&old_record_file(path, mtime, len))).unwrap_or_default();
    let own = |r: &Option<RawBlown>| matches!(r, Some(RawBlown::Measured { .. } | RawBlown::Unavailable));
    if (own(&m.raw_blown) && !own(&raw)) || m.raw_blown == raw {
        return true;
    }
    m.raw_blown = raw;
    let _ = fs::create_dir_all(cache_dir());
    let Some(bytes) = encode(&m) else { return false };
    storylight_ingest::write_atomic(&file, &bytes).is_ok()
}

/// Put one frame's detection `outcome` in its record (#370). Only the models' own failure on this frame is remembered
/// (`subjects_failed`, so the same models do not decode it again every pass); detectors that could not be used just
/// now leave the record as it was, and a later pass tries again.
fn apply_outcome(m: &mut Measured, outcome: crate::subjects::Outcome, id: &Option<String>) {
    use crate::subjects::Outcome;
    match outcome {
        Outcome::Measured(s) => {
            m.subjects = Some(s);
            m.subjects_failed = None;
        }
        Outcome::Failed => m.subjects_failed = id.clone(),
        Outcome::Unavailable => {}
    }
}

/// Whether `m` lacks detections by the models `id`: none stored, or some from
/// other models, and these models haven't already failed on it.
fn needs_subjects(m: &Measured, id: &str) -> bool {
    m.subjects.as_ref().map_or(true, |s| s.models != id || s.eyes_capped()) && m.subjects_failed.as_deref() != Some(id)
}

/// Whether `m` lacks the scene shares of the current family table, the region model is there to measure them, and they
/// have not already failed on it (#789).
fn needs_scene(m: &Measured) -> bool {
    m.scene.as_ref().map_or(true, |s| !s.is_current()) && m.scene_failed.as_deref() != Some(crate::scene::MODELS) && crate::ai_mask::availability("sky").is_ok()
}

/// Whether `m` lacks the current image-text embedding, the model's file is there, and the embedding has not already failed on
/// this frame (#790).
fn needs_clip(m: &Measured) -> bool {
    needs_clip_with(m, crate::describe::model_present())
}

/// Whether the frame at `path` needs its embedding made, from its stored record (no decode): see [`crate::clip_embedding_needed`].
pub(crate) fn clip_needed_for(path: &Path, model_present: bool) -> bool {
    model_present && stored(path).map_or(true, |m| needs_clip_with(&m, model_present))
}

/// Why `path` does or does not need its embedding, in one word, for the log (#945: a launch queued every collection again and nobody could say why):
/// "ready", "no record", "no embedding", "old embedding", "failed", "undecodable", or "no model".
pub(crate) fn clip_state_of(path: &Path, model_present: bool) -> &'static str {
    if !model_present {
        return "no model";
    }
    let Some(m) = stored(path) else { return "no record" };
    match &m.clip {
        Some(e) if e.is_current() => "ready",
        _ if m.clip_failed.as_deref() == Some(crate::describe::MODEL) => "failed",
        Some(_) => "old embedding",
        None if m.undecodable => "undecodable",
        None => "no embedding",
    }
}

fn needs_clip_with(m: &Measured, model_present: bool) -> bool {
    model_present && m.clip.as_ref().map_or(true, |e| !e.is_current()) && m.clip_failed.as_deref() != Some(crate::describe::MODEL)
}

/// Whether the stored record `m` already holds everything `want` asks for, so
/// [`measure`] would change nothing and decode nothing. Conservative: a frame
/// that still needs the old sharpness cache or a thumbnail read is not
/// answered here, and goes through the full path.
fn answers(m: &Measured, want: Want) -> bool {
    (!want.sharp || m.sharp.is_some())
        && (!want.stats || m.current_stats().is_some())
        && (!want.blown || m.blown.is_some())
        && (!want.subjects || crate::subjects::availability().map_or(true, |id| !needs_subjects(m, &id)))
        && (!want.subjects || !needs_scene(m))
        && (!want.subjects || !needs_clip(m))
}

/// The stored measurements for `path`, decoding its preview only when
/// something in `want` is missing. A decode measures everything and stores the
/// thumbnail too. `path` may be any spelling.
///
/// A record that already answers `want` is returned **before** the frame's
/// claim is taken: a chore holds the claim across its whole decode and
/// detection at the lowest thread priority, and a user action (rank_stack, the
/// Analysis view) must not wait for that when the record has the answer (#270).
pub(crate) fn measure(path: &Path, want: Want) -> Measured {
    let Some((mtime, len)) = stamp(path) else { return Measured::default() };
    let file = record_file(path, mtime, len);
    if let Some(m) = read_record(&file).filter(|m| answers(m, want)) {
        return m;
    }
    let _claim = Claim::take(&file.to_string_lossy());
    // Everything under the claim runs off the caller's pool (#208): see
    // `off_pool_for_claim` for why a holder must never take other pool jobs.
    crate::off_pool_for_claim(|| measure_claimed(path, want, mtime, len, &file))
}

/// [`measure`]'s body, run with the frame's claim held.
fn measure_claimed(path: &Path, want: Want, mtime: u64, len: u64, file: &Path) -> Measured {
    let _span = storylight_flight::span("analysis.measure", "analysis"); // the flight recorder (#763)
    let spelled = path.to_string_lossy();
    let canon = storylight_ingest::pathkey::from_path(path);
    let (mut m, moved) = match read_record(file) {
        Some(m) => (m, false),
        None => match read_record(&old_record_file(path, mtime, len)) {
            Some(m) => (m, true),
            None => (Measured::default(), false),
        },
    };
    let before = m.clone();

    if want.sharp && m.sharp.is_none() && legacy_sharpness_applies(ANALYSIS_VERSION) {
        m.sharp = old_sharpness(&[&spelled, &canon], mtime, len);
    }
    // The tone measurement comes from the thumbnail, so a cached thumbnail
    // answers it without touching the file. One measured another way is
    // measured again.
    let need_stats = want.stats && m.current_stats().is_none();
    let mut thumb = if need_stats { storylight_ingest::thumbnail_cache_try(&canon, THUMB_PX) } else { None };

    // Subjects need measuring when the detectors are available and the record
    // has none, or has some from other models, unless these models already
    // failed on this frame.
    let subjects_id = if want.subjects { crate::subjects::availability().ok() } else { None };
    let need_subjects = subjects_id.as_ref().is_some_and(|id| needs_subjects(&m, id));
    // The scene shares ride on the subjects pass (the same low-priority chore, the same decoded preview).
    let need_scene = want.subjects && needs_scene(&m);
    // So does the image-text embedding, once the model's file is there (#790): no decode of its own on a machine without it.
    let need_clip = want.subjects && needs_clip(&m);
    let decode = !m.undecodable
        && ((want.sharp && m.sharp.is_none())
            || (want.blown && m.blown.is_none())
            || need_subjects
            || need_scene
            || need_clip
            || (need_stats && thumb.is_none()));
    if decode {
        #[cfg(test)]
        tests::DECODED.lock().unwrap().push(canon.clone());
        #[cfg(test)]
        tests::in_decode();
        let decoded = crate::guarded_decode(&canon, crate::preview_full_rgb_inner);
        // Marked only when the file itself is readable and unchanged: a file
        // still being copied (its size or mtime moves) or locked by another
        // program (it won't open) is tried again next pass.
        m.undecodable = decoded.is_none() && fs::File::open(path).is_ok() && stamp(path) == Some((mtime, len));
        if let Some(rgb) = decoded {
            // Luma and blown first: the thumbnail takes the full image by value.
            // One shared downscale (#369): sharpness and blown area are read from it, not each from the full frame.
            {
                let small = crate::analysis_small(&rgb);
                if m.sharp.is_none() {
                    m.sharp = crate::sharpness_shrunk(&crate::luma_for_sharpness(&crate::small_luma(&canon, &small)));
                }
                if want.blown && m.blown.is_none() {
                    m.blown = crate::blown::blown_of(&crate::rgb_for_blown(&small));
                }
            }
            if need_subjects {
                apply_outcome(&mut m, crate::subjects::measure_outcome(&canon, &rgb).0, &subjects_id);
            }
            if need_scene {
                match crate::ai_mask::scene_shares_of_decoded(&canon, &rgb) {
                    Ok((s, _ms)) => {
                        m.scene = Some(s);
                        m.scene_failed = None;
                    }
                    Err(_) => m.scene_failed = Some(crate::scene::MODELS.to_string()),
                }
            }
            if need_clip {
                match crate::describe::embed_of_decoded(&canon, &rgb) {
                    Ok(e) => {
                        m.clip = Some(e);
                        m.clip_failed = None;
                    }
                    Err(_) => m.clip_failed = Some(crate::describe::MODEL.to_string()),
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
    if m.current_stats().is_none() {
        if let Some(t) = thumb.as_deref().and_then(crate::tone::measure) {
            m.stats = Some(t);
            m.tone = None;
        }
    }

    if m != before || moved {
        let _ = fs::create_dir_all(cache_dir());
        if let Some(bytes) = encode(&m) {
            let _ = storylight_ingest::write_atomic(file, &bytes);
        }
    }
    m
}

#[cfg(test)]
pub(crate) mod tests {
    /// QLT-78: a measurement with a non-finite number in it is left out of the stored record; the record still reads back, with the rest.
    #[test]
    fn a_non_finite_number_costs_its_measurement_not_the_whole_record() {
        let m = Measured { tone: Some((f32::NAN, 0.5, 0.5)), undecodable: false, ..Measured::default() };
        // as it was written before: unreadable
        assert!(serde_json::from_slice::<Measured>(&serde_json::to_vec(&m).unwrap()).is_err(), "the premise: a NaN does not read back");
        let kept = Measured { raw_blown: Some(crate::rawcheck::RawBlown::Unavailable), ..m.clone() };
        let back: Measured = serde_json::from_slice(&super::encode(&kept).unwrap()).unwrap();
        assert!(back.tone.is_none(), "the bad measurement is dropped");
        assert_eq!(back.raw_blown, Some(crate::rawcheck::RawBlown::Unavailable), "the rest of the record is kept");
        // a record with nothing wrong is written as it is
        let fine = Measured { tone: Some((0.1, 0.2, 0.3)), ..Measured::default() };
        assert_eq!(super::encode(&fine).unwrap(), serde_json::to_vec(&fine).unwrap());
    }

    use super::*;

    /// #945, by hand: `PROBE_DIR=<a collection folder> cargo test -p storylight-library --lib -- --ignored --nocapture embedding_state_probe` prints, for each
    /// frame of that folder, why it does or does not need its image-text embedding (reads the real analysis cache; makes nothing).
    #[test]
    #[ignore]
    fn embedding_state_probe() {
        let Ok(dir) = std::env::var("PROBE_DIR") else { return };
        let mut counts: std::collections::BTreeMap<&str, usize> = std::collections::BTreeMap::new();
        for p in crate::media_files_under(&dir, &std::collections::HashSet::new()) {
            *counts.entry(clip_state_of(&p, true)).or_insert(0) += 1;
        }
        // where each of the first frames' records would be, and whether they are there (#953: which file name is looked at, and what is in it)
        for p in crate::media_files_under(&dir, &std::collections::HashSet::new()).into_iter().take(6) {
            let Some((mtime, len)) = stamp(&p) else {
                eprintln!("PROBE {}: NO STAMP (cannot read the file's size and time)", p.display());
                continue;
            };
            let stamped = stamped_record_file(&p, mtime, len);
            let old = old_record_file(&p, mtime, len);
            let content = storylight_ingest::contentkey::resolve(&p);
            let file = record_file(&p, mtime, len);
            let raw = fs::read(&file).ok();
            let parsed = raw.as_ref().map(|b| serde_json::from_slice::<Measured>(b).map(|m| (m.v, m.clip.is_some(), m.clip_failed.clone(), m.sharp.is_some(), m.stats.is_some())).map_err(|e| e.to_string()));
            eprintln!(
                "PROBE {}: stamp {mtime}/{len}; stamped record exists={} old-key exists={}; content key {:?}; record file {} exists={} bytes={:?}; parsed={:?}",
                p.display(), stamped.exists(), old.exists(), content.as_deref().map(|c| &c[..12.min(c.len())]), file.file_name().map(|f| f.to_string_lossy().to_string()).unwrap_or_default(), file.exists(), raw.as_ref().map(|b| b.len()), parsed
            );
        }
        if false {
            let p = std::path::PathBuf::new();
            let t = std::time::Instant::now();
            let m = measure(&p, Want { sharp: true, stats: true, blown: true, subjects: true, ..Default::default() });
            eprintln!("PROBE measure of {}: {:?} undecodable={} sharp={} stats={} subjects={} clip={} failed={:?}; then {}", p.display(), t.elapsed(), m.undecodable, m.sharp.is_some(), m.stats.is_some(), m.subjects.is_some(), m.clip.is_some(), m.clip_failed, clip_state_of(&p, true));
        }
        eprintln!("PROBE {dir}: {counts:?}; model_present={}; cache {} ({} files)", crate::describe::model_present(), cache_dir().display(), fs::read_dir(cache_dir()).map(|d| d.count()).unwrap_or(0));
    }

    /// Every frame `measure` decoded, by canonical path.
    pub(crate) static DECODED: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

    /// Test hook: run inside `measure`'s decode, standing in for a decoder that
    /// calls rayon on the current pool (a CR3's jpeg-decoder does).
    pub(crate) static IN_DECODE: std::sync::Mutex<Option<fn()>> = std::sync::Mutex::new(None);

    pub(crate) fn in_decode() {
        let hook = *IN_DECODE.lock().unwrap();
        if let Some(f) = hook {
            f();
        }
    }

    pub(crate) fn decodes_of(p: &Path) -> usize {
        let canon = storylight_ingest::pathkey::from_path(p);
        DECODED.lock().unwrap().iter().filter(|d| **d == canon).count()
    }

    /// This run's own folder: the process id and the moment it started, made empty. A folder left by an earlier run that had the same
    /// process id still held the moved copy, and copy_verified failed with "file already exists" (#703).
    fn root() -> PathBuf {
        static ROOT: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
        ROOT.get_or_init(|| {
            let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
            let dir = std::env::temp_dir().join(format!("sl-analysis-test-{}-{nanos}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            dir
        })
        .clone()
    }

    /// The folder every test in this binary caches into, held for the whole run
    /// (so no test here can take a redirect of its own).
    pub(crate) fn cache() -> &'static storylight_ingest::localdata::LocalDataRedirect {
        static CACHE: std::sync::OnceLock<storylight_ingest::localdata::LocalDataRedirect> = std::sync::OnceLock::new();
        CACHE.get_or_init(|| storylight_ingest::localdata::redirect_local_data(root().join("cache")))
    }

    /// A textured JPEG in its own folder, with the caches pointed at a
    /// throwaway folder too (never the app's).
    pub(crate) fn frame(name: &str) -> PathBuf {
        static ONCE: std::sync::Once = std::sync::Once::new();
        let root = root();
        cache();
        ONCE.call_once(|| {
            // No detector in these tests: a folder without the models.
            std::env::set_var("STORYLIGHT_MODELS", root.join("no-models"));
        });
        let dir = root.join(name);
        fs::create_dir_all(&dir).unwrap();
        // Every frame has pixels of its own: the caches key on content (#50), so two frames of one picture would share a record.
        let seed = name.bytes().fold(0u32, |a, b| a.wrapping_mul(31).wrapping_add(b as u32));
        let img = image::RgbImage::from_fn(1200, 800, |x, y| {
            let check = if (x / 40 + y / 40) % 2 == 0 { 200 } else { 40 };
            image::Rgb([check, ((x + seed) % 256) as u8, ((y + seed / 7) % 256) as u8])
        });
        let p = dir.join(format!("{name}.jpg"));
        img.save(&p).unwrap();
        p
    }

    /// `from` moved to a folder of its own, mtime kept.
    fn moved(from: &Path, folder: &str) -> PathBuf {
        let dir = root().join(folder);
        fs::create_dir_all(&dir).unwrap();
        let to = dir.join(from.file_name().unwrap());
        storylight_ingest::copy_verified(from, &to).unwrap();
        // copy_verified restores the original's time on a best-effort basis (a time that cannot be set is ignored, by ruling), and a file that
        // moves keeps its own: what these tests are about is the record following the file, so the moved file gets the time itself (#666).
        if stamp(from) != stamp(&to) {
            let when = fs::metadata(from).unwrap().modified().unwrap();
            fs::OpenOptions::new().write(true).open(&to).unwrap().set_modified(when).unwrap();
        }
        assert_eq!(stamp(from), stamp(&to), "the moved file keeps the mtime");
        to
    }

    #[test]
    fn a_moved_frame_keeps_its_analysis_record() {
        let from = frame("carry-an-from");
        let to = moved(&from, "carry-an-to");
        let (m, l) = stamp(&from).unwrap();
        fs::create_dir_all(cache_dir()).unwrap();
        fs::write(record_file(&from, m, l), b"{\"kept\":1}").unwrap();
        // (the record is keyed by content now: the moved file already has `from`'s record, and carry changes nothing)
        carry(&from, &to);
        assert_eq!(fs::read(record_file(&to, m, l)).unwrap(), b"{\"kept\":1}");
        assert!(record_file(&from, m, l).exists(), "the old record stays");
        // A record the new path already has is not replaced; a frame with none is a no-op.
        fs::write(record_file(&to, m, l), b"{\"newer\":2}").unwrap();
        carry(&from, &to);
        assert_eq!(fs::read(record_file(&to, m, l)).unwrap(), b"{\"newer\":2}");
        carry(&root().join("nope.jpg"), &root().join("nope2.jpg"));
    }

    /// The umbrella the move calls: thumbnails, analysis record and signature in one.
    #[test]
    fn carry_caches_moves_all_three_caches() {
        let from = frame("carry-all-from");
        let to = moved(&from, "carry-all-to");
        let (m, l) = stamp(&from).unwrap();
        let (f, t) = (storylight_ingest::pathkey::from_path(&from), storylight_ingest::pathkey::from_path(&to));
        storylight_ingest::thumbnail_cache_put(&f, THUMB_PX, b"thumb");
        fs::create_dir_all(cache_dir()).unwrap();
        fs::write(record_file(&from, m, l), b"{\"kept\":1}").unwrap();
        let sigs = crate::sig_cache_dir();
        fs::create_dir_all(&sigs).unwrap();
        let rec = crate::CachedRecord { sig: crate::Signature { dhash: 5, color: [2; 48] }, facts: Default::default() };
        fs::write(crate::record_file(&sigs, &f, m, l), crate::encode_record(&rec, false)).unwrap();

        crate::carry_caches(&from, &to);

        assert_eq!(storylight_ingest::thumbnail_cache_try(&t, THUMB_PX).as_deref(), Some(&b"thumb"[..]));
        assert_eq!(fs::read(record_file(&to, m, l)).unwrap(), b"{\"kept\":1}");
        assert_eq!(
            fs::read(crate::record_file(&sigs, &t, m, l)).unwrap(),
            crate::encode_record(&rec, false),
            "the signature came along"
        );
    }

    const ALL: Want = Want { sharp: true, stats: true, blown: false, subjects: false };

    /// #270: a chore holds a frame's claim across its decode and detection, and
    /// an action asking for the same frame must not wait for it when the stored
    /// record already holds the answer.
    #[test]
    fn measure_reads_the_record_before_taking_the_claim() {
        let p = frame("claim-first");
        let stored = measure(&p, ALL);
        assert!(stored.sharp.is_some() && stored.current_stats().is_some(), "{stored:?}");
        let (mtime, len) = stamp(&p).unwrap();
        // A chore mid-decode on this frame.
        let held = Claim::take(&record_file(&p, mtime, len).to_string_lossy());
        let (tx, rx) = std::sync::mpsc::channel();
        let q = p.clone();
        let worker = std::thread::spawn(move || {
            let _ = tx.send(measure(&q, ALL));
        });
        let got = rx.recv_timeout(std::time::Duration::from_secs(5));
        drop(held); // so the thread ends even when it was stuck behind the claim
        worker.join().unwrap();
        let got = got.expect("measure waited for the claim although the record already answered");
        assert_eq!(got.sharp, stored.sharp);
        assert_eq!(decodes_of(&p), 1, "no second decode");
    }

    /// What `measure` caches goes to the folder these tests share, and none of
    /// it to the app's own.
    #[test]
    fn what_measure_caches_goes_to_the_tests_folder_and_not_the_apps() {
        let p = frame("cache-folder");
        measure(&p, ALL);
        let files = cache().files();
        let in_dir = |d: &str| files.iter().filter(|f| f.starts_with(d)).count();
        assert!(in_dir("analysis") > 0 && in_dir("thumbs") > 0, "the record and the thumbnail are in the tests' folder: {files:?}");
        cache().assert_cached_only_here();
    }

    #[test]
    fn one_decode_gives_the_same_numbers_as_the_separate_passes() {
        let p = frame("same-numbers");
        let s = p.to_string_lossy();
        let m = measure(&p, ALL);
        assert_eq!(decodes_of(&p), 1);
        assert_eq!(m.sharp, crate::assess_sharpness(&s), "sharpness thresholds are calibrated: must match exactly");
        // Against the thumbnail the grid's own path makes, not the one measure
        // stored.
        assert_eq!(m.stats, crate::analyze_image(&s));
        assert!(m.current_stats().is_some(), "{m:?}");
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
        assert!(m.sharp.is_some() && m.current_stats().is_some(), "{m:?}");
        assert_eq!(m.sharp, crate::assess_sharpness(&s));
        assert_eq!(m.stats, crate::analyze_image(&s));
    }

    /// #208. `measure` holds a per-frame claim while it decodes, and a CR3's
    /// decoder uses rayon on the pool it runs on. A worker waiting in that join
    /// takes other queued jobs, and the stats and quality passes both queue every
    /// frame on the chore pool: so it could take a job for the SAME frame and wait
    /// on its own claim for ever. Here the decode yields to the pool, 64 jobs
    /// measure one frame, and everything must finish, decoding the frame once. The
    /// hook has the waiting worker run other queued pool jobs (rayon::yield_now),
    /// which is what a worker inside a decoder's join does, so the steal is certain.
    #[test]
    fn two_passes_measuring_one_frame_on_the_chore_pool_never_wait_on_their_own_claim() {
        use rayon::prelude::*;
        let p = frame("claim-deadlock");
        let ms = std::time::Duration::from_millis;
        *IN_DECODE.lock().unwrap() = Some(|| {
            for _ in 0..200 {
                // Runs one queued job of the pool this thread belongs to, if any.
                if matches!(rayon::yield_now(), Some(rayon::Yield::Idle) | None) {
                    break;
                }
            }
        });
        let (tx, rx) = std::sync::mpsc::channel();
        let worker_path = p.clone();
        let done_jobs = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = done_jobs.clone();
        std::thread::spawn(move || {
            crate::chore_pool().install(|| {
                (0..64).into_par_iter().for_each(|_| {
                    measure(&worker_path, ALL);
                    counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                });
            });
            let _ = tx.send(());
        });
        // A deadlock makes no progress at all; a loaded machine only makes it slowly. So
        // wait while jobs keep finishing, and call it hung only after a long stretch
        // with none (a fixed wall-clock limit failed at full CPU load, #582).
        let mut last = (0usize, std::time::Instant::now());
        let finished = loop {
            match rx.recv_timeout(ms(500)) {
                Ok(()) => break true,
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break false,
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                    let now = done_jobs.load(std::sync::atomic::Ordering::SeqCst);
                    if now != last.0 {
                        last = (now, std::time::Instant::now());
                    } else if last.1.elapsed() > ms(60_000) {
                        break false;
                    }
                }
            }
        };
        *IN_DECODE.lock().unwrap() = None;
        assert!(
            finished,
            "hung: a chore worker inside the decode's rayon join took a job for the same frame and waits on its own claim"
        );
        assert_eq!(decodes_of(&p), 1, "the frame is decoded once however many jobs measure it");
    }

    /// The thread that measures under a claim keeps the chore's lowest priority
    /// (principle 2: the machine's other apps come first), and reads in background mode
    /// (low I/O priority too, MSG-48): the plain thread `off_pool_for_claim` makes, and the
    /// pool its rayon work goes to. An action keeps its own priority and normal I/O.
    #[cfg(windows)]
    #[test]
    fn the_claimed_body_of_a_chore_runs_at_the_lowest_priority_and_an_actions_keeps_its_own() {
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL};
        let now = || unsafe { GetThreadPriority(GetCurrentThread()) };
        let (in_chore, in_chore_bg) = crate::chore_pool().install(|| crate::off_pool_for_claim(|| (now(), crate::in_background_mode())));
        assert!(in_chore <= THREAD_PRIORITY_LOWEST.0, "a chore's claimed body is at the lowest priority or below: {in_chore}");
        assert!(in_chore_bg, "...and its disk reads are in background mode");
        // Its rayon work, the decoder's join, runs in the decode pool: also lowest.
        let join_side = crate::chore_pool().install(|| {
            crate::off_pool_for_claim(|| {
                let (a, b) = rayon::join(now, now);
                a.min(b)
            })
        });
        assert!(join_side <= THREAD_PRIORITY_LOWEST.0, "the decoder's rayon work is at the lowest priority too: {join_side}");
        let (in_action, in_action_bg) = crate::off_pool_for_claim(|| (now(), crate::in_background_mode()));
        assert_eq!(in_action, THREAD_PRIORITY_NORMAL.0, "an action (not on a pool) keeps its priority");
        assert!(!in_action_bg, "...and its normal I/O");
    }

    /// #50: a record made under the older path+mtime+size key is linked under the content key on first ask: nothing is measured again,
    /// and the older record is still there. A copy of the file (another folder, a newer modified time) finds the record by content.
    #[test]
    fn a_record_under_the_older_key_is_adopted_and_a_copy_finds_it_by_content() {
        let p = frame("adopt-record");
        let first = measure(&p, ALL);
        assert_eq!(decodes_of(&p), 1);
        let (mtime, len) = stamp(&p).unwrap();
        // what the cache held before the switch: the record under the stamped key only
        let (stamped, content) = (stamped_record_file(&p, mtime, len), record_file(&p, mtime, len));
        assert_ne!(stamped, content);
        fs::rename(&content, &stamped).unwrap();
        assert!(!content.exists());
        storylight_ingest::contentkey::forget_memo(&p); // a process that has not seen the file yet
        crate::register_cache_adopters();
        let hashed = storylight_ingest::contentkey::hashed_here();
        assert_eq!(measure(&p, ALL), first, "the older record is found and served at once");
        assert_eq!(decodes_of(&p), 1, "not measured again");
        assert_eq!(storylight_ingest::contentkey::hashed_here(), hashed, "no hash in the foreground for a file with a valid older record");
        // the background chore hashes the file and links the record under its content key
        storylight_ingest::contentkey::run_queue(None);
        assert!(storylight_ingest::contentkey::hashed_here() > hashed);
        assert!(content.exists() && stamped.exists(), "linked under the content key, and the older record is never deleted");
        assert_eq!(measure(&p, ALL), first);
        assert_eq!(decodes_of(&p), 1);

        let copy = moved(&p, "adopt-record-copy");
        fs::OpenOptions::new().write(true).open(&copy).unwrap().set_modified(std::time::SystemTime::now()).unwrap();
        assert_eq!(measure(&copy, ALL), first, "a copy finds the original's record");
        assert_eq!(decodes_of(&copy), 0, "by content, with no decode of its own");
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
        // Read back from the stored record: serde_json's float_roundtrip
        // feature makes every f64 come back exactly.
        assert_eq!(with.sharp, first.sharp, "sharpness is untouched");
        assert_eq!(with.stats, first.stats, "the rest is untouched");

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
    fn a_failed_detection_is_not_retried_by_the_same_models() {
        let id = "rtdetr@a+yunet@b+rules1";
        let mut m = Measured::default();
        assert!(needs_subjects(&m, id), "never measured");
        m.subjects_failed = Some(id.into());
        assert!(!needs_subjects(&m, id), "these models failed on it: don't decode it again every pass");
        assert!(needs_subjects(&m, "rtdetr@c+yunet@b+rules1"), "new models try again");
        let old: Measured = serde_json::from_str(&serde_json::to_string(&Measured::default()).unwrap().replace(",\"subjects_failed\":null", "")).unwrap();
        assert!(old.subjects_failed.is_none(), "a record from before the field reads");
    }

    /// #370: only the models failing on the frame is remembered; a pool that could not lend a session is not.
    #[test]
    fn detectors_that_were_unavailable_leave_the_frame_to_be_tried_again() {
        use crate::subjects::Outcome;
        let id = Some("rtdetr@a+yunet@b+rules1".to_string());
        let mut m = Measured::default();
        apply_outcome(&mut m, Outcome::Unavailable, &id);
        assert!(m.subjects_failed.is_none() && needs_subjects(&m, id.as_deref().unwrap()), "retried by the next pass");
        apply_outcome(&mut m, Outcome::Failed, &id);
        assert_eq!(m.subjects_failed, id);
        assert!(!needs_subjects(&m, id.as_deref().unwrap()), "the models' own failure is remembered");
        apply_outcome(&mut m, Outcome::Unavailable, &id);
        assert_eq!(m.subjects_failed, id, "an unavailable pass does not clear or change it");
    }

    #[test]
    fn a_stored_record_without_the_subjects_field_still_reads() {
        let old = r#"{"v":1,"undecodable":false,"sharp":null,"stats":null,"tone":null,"blown":null}"#;
        let m: Measured = serde_json::from_str(old).unwrap();
        assert!(m.subjects.is_none());
    }

    /// #790: a record from before the embedding reads and gives no describe tag; with the model's file absent nothing needs
    /// embedding (no decode, no tags); with it present a record without the embedding (or with another model's) needs it, and
    /// nothing else; a failure is remembered per model; a stored embedding round-trips and gives its words.
    #[test]
    fn the_embedding_is_filled_in_only_where_the_model_is_and_nothing_else_is_measured_again() {
        let old = Measured::default();
        assert!(old.clip.is_none() && old.clip_failed.is_none());
        assert!(crate::tags::FrameTags::default().with_described(old.clip.as_ref()).look.is_empty());
        assert!(!needs_clip_with(&old, false), "no model file, no work");
        assert!(needs_clip_with(&old, true), "model present, no embedding");
        let word = storylight_vision::clip_words::VECTORS[0];
        let emb = crate::describe::Embedding { model: crate::describe::MODEL.into(), v: storylight_vision::clip::quantize(&word) };
        let done = Measured { clip: Some(emb.clone()), ..Measured::default() };
        assert!(!needs_clip_with(&done, true), "a current embedding is not made again");
        let other = Measured { clip: Some(crate::describe::Embedding { model: "older".into(), ..emb.clone() }), ..Measured::default() };
        assert!(needs_clip_with(&other, true), "another model's embedding is made again");
        let failed = Measured { clip_failed: Some(crate::describe::MODEL.into()), ..Measured::default() };
        assert!(!needs_clip_with(&failed, true), "a failure is not retried on every pass");
        let back: Measured = serde_json::from_slice(&serde_json::to_vec(&done).unwrap()).unwrap();
        assert_eq!(back.clip, Some(emb));
        assert!(crate::tags::FrameTags::default().with_described(back.clip.as_ref()).look.contains(&"waterfall".to_string()));
    }

    /// The backfill after the Words model is installed does the embedding and nothing else for a photo whose analysis is current: the
    /// subjects and the scene shares are not run again (JW's log 2026-11-15: a model install must not re-measure a photo). Of the three
    /// models a pass may run, exactly one is wanted.
    #[test]
    fn a_photo_current_except_its_embedding_wants_exactly_one_model() {
        let id = "models-x";
        let word = storylight_vision::clip_words::VECTORS[0];
        let current_but_clip = Measured {
            subjects_failed: Some(id.into()), // (done as far as a pass goes: not retried)
            scene: Some(crate::scene::SceneShares::of_classes(&vec![0.0f32; 150])),
            ..Measured::default()
        };
        let wanted = |m: &Measured| [needs_subjects(m, id), m.scene.as_ref().map_or(true, |s| !s.is_current()), needs_clip_with(m, true)];
        assert_eq!(wanted(&current_but_clip), [false, false, true], "subjects, scene, embedding: only the embedding");
        let with_clip = Measured { clip: Some(crate::describe::Embedding { model: crate::describe::MODEL.into(), v: storylight_vision::clip::quantize(&word) }), ..current_but_clip };
        assert_eq!(wanted(&with_clip), [false, false, false], "nothing at all once the embedding is there");
    }

    /// #790, the backfill after the Words model is installed: only a frame whose stored record has no current embedding is queued; one with
    /// its embedding, or whose embedding failed on this model, is not; nothing is while the model's file is absent.
    #[test]
    fn the_backfill_queues_only_frames_without_an_embedding() {
        let plain = frame("clip_backfill_plain");
        let done = frame("clip_backfill_done");
        let failed = frame("clip_backfill_failed");
        let other = frame("clip_backfill_other");
        let word = storylight_vision::clip_words::VECTORS[0];
        let emb = |model: &str| crate::describe::Embedding { model: model.into(), v: storylight_vision::clip::quantize(&word) };
        let store = |p: &Path, m: Measured| {
            let (mtime, len) = stamp(p).unwrap();
            fs::create_dir_all(cache_dir()).unwrap();
            storylight_ingest::write_atomic(&record_file(p, mtime, len), &encode(&m).unwrap()).unwrap();
        };
        store(&plain, Measured::default());
        store(&done, Measured { clip: Some(emb(crate::describe::MODEL)), ..Measured::default() });
        store(&failed, Measured { clip_failed: Some(crate::describe::MODEL.into()), ..Measured::default() });
        store(&other, Measured { clip: Some(emb("older")), ..Measured::default() });
        assert!(clip_needed_for(&plain, true), "analysed, no embedding yet");
        assert!(!clip_needed_for(&done, true), "has its embedding");
        assert!(!clip_needed_for(&failed, true), "failed on this model: not retried");
        assert!(clip_needed_for(&other, true), "another model's embedding");
        assert!(!clip_needed_for(&plain, false), "no model file, nothing queued");
        assert!(clip_needed_for(&frame("clip_backfill_never_analysed"), true), "no record at all: its analysis pass measures it");
    }

    /// #789: a record from before the scene shares reads, has none, and so gives no scene tag (not "no sky"); a stored one round-trips.
    #[test]
    fn a_stored_record_without_the_scene_field_reads_and_gives_no_scene_tag() {
        let old = r#"{"v":2,"undecodable":false,"sharp":null,"stats":null,"tone":null,"blown":null}"#;
        let m: Measured = serde_json::from_str(old).unwrap();
        assert!(m.scene.is_none() && m.scene_failed.is_none());
        assert!(crate::tags::FrameTags::default().with_scene(m.scene.as_ref()).look.is_empty());
        let mut c = vec![0.0f32; 150];
        c[2] = 0.4;
        let kept = Measured { scene: Some(crate::scene::SceneShares::of_classes(&c)), ..Measured::default() };
        let back: Measured = serde_json::from_slice(&encode(&kept).unwrap()).unwrap();
        assert_eq!(back.scene, kept.scene);
        assert_eq!(crate::tags::FrameTags::default().with_scene(back.scene.as_ref()).look, ["sky"]);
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
        assert!(crate::tags::FrameTags::stored(&p.to_string_lossy(), None, None, &Default::default()).people.is_empty());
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
        assert!(crate::tags::FrameTags::stored(&p.to_string_lossy(), None, None, &Default::default()).people.contains(&"person".to_string()));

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
        assert!(s.faces[0].sharp.is_some() && s.faces[0].eyes.as_ref().is_some_and(|e| e.pitch.is_some()), "{:?}", s.faces[0]);
        let tags = crate::tags::FrameTags::stored(&p.to_string_lossy(), None, None, &Default::default()).people;
        assert_eq!(tags, ["face"]);
    }

    /// Rewrite `p`'s record as one written before the tone measurement was
    /// the one measurement: `stats` measured on the 512 px stats image (no
    /// version, no spread or colourfulness) and the scored sub-scores in
    /// `tone`, as JW's records hold them.
    fn make_old_style(p: &Path, scores: (f32, f32, f32)) {
        let (mtime, len) = stamp(p).unwrap();
        let mut j = serde_json::to_value(stored(p).unwrap_or_default()).unwrap();
        let o = j.as_object_mut().unwrap();
        o.insert("stats".into(), serde_json::from_str(OLD_STATS).unwrap());
        o.insert("tone".into(), serde_json::json!([scores.0, scores.1, scores.2]));
        fs::create_dir_all(cache_dir()).unwrap();
        fs::write(record_file(p, mtime, len), serde_json::to_vec(&j).unwrap()).unwrap();
    }

    /// The 512 px stats as records stored them before.
    const OLD_STATS: &str = r#"{"luma_mean":61.5,"luma_std":41.0,"clip_low":0.0,"clip_high":0.0,"dark_frac":0.5,"bright_frac":0.1,"chroma_mean":0.2,"r_mean":70.0,"g_mean":60.0,"b_mean":50.0}"#;

    /// The record holds the measurement, not the scores; the scores are judged
    /// from it on every read.
    #[test]
    fn tone_is_stored_as_the_measurement_and_scored_on_read() {
        let p = frame("tone-measure");
        let m = measure(&p, ALL);
        let t = *m.current_stats().expect("measured");
        assert_eq!(m.tone, None, "no scores are written");
        let (mtime, len) = stamp(&p).unwrap();
        let on_disk: serde_json::Value = serde_json::from_slice(&fs::read(record_file(&p, mtime, len)).unwrap()).unwrap();
        assert!(on_disk["stats"]["colourfulness"].is_number() && on_disk["stats"]["v"] == crate::tone::STATS_VERSION, "{on_disk}");
        assert!(on_disk["tone"].is_null() && on_disk.get("tone_measure").is_none(), "{on_disk}");
        let want = crate::rubric::tone::sub_scores(&t);
        let got = stored(&p).unwrap().tone_scores().unwrap();
        assert_eq!((got.0.to_bits(), got.1.to_bits(), got.2.to_bits()), (want.0.to_bits(), want.1.to_bits(), want.2.to_bits()));
    }

    /// A record from before (512 px stats, old scores) keeps working from its
    /// scores; the first pass that wants stats measures the cached thumbnail
    /// (no decode) and stores the one measurement in place of both.
    #[test]
    fn an_old_record_gets_the_measurement_from_the_cached_thumbnail_without_a_decode() {
        let p = frame("tone-old-cached");
        let first = measure(&p, ALL);
        make_old_style(&p, (0.25, 0.5, 0.75));
        assert_eq!(decodes_of(&p), 1);

        let old = stored(&p).unwrap();
        assert!(old.stats.is_some() && old.current_stats().is_none(), "{old:?}");
        assert_eq!(old.tone_scores(), Some((0.25, 0.5, 0.75)), "the old scores read until it is measured");

        let not_stats = measure(&p, Want { sharp: true, ..Default::default() });
        assert_eq!(not_stats.stats, old.stats, "a pass that doesn't want stats leaves the record alone");

        let filled = measure(&p, ALL);
        assert_eq!(decodes_of(&p), 1, "the cached thumbnail answers it: no decode");
        assert_eq!(filled.stats, first.stats);
        assert_eq!(filled.tone, None, "the old scores are dropped once the measurement is stored");
        assert_eq!(stored(&p).unwrap(), filled);
        measure(&p, ALL);
        assert_eq!(decodes_of(&p), 1);
    }

    /// With no cached thumbnail, measuring it costs one decode, once.
    #[test]
    fn an_old_record_without_a_cached_thumbnail_is_decoded_once() {
        let p = frame("tone-old-uncached");
        // An old record for a frame whose thumbnail was never cached.
        make_old_style(&p, (0.5, 0.5, 0.5));
        let want = Want { stats: true, ..Default::default() };
        let m = measure(&p, want);
        assert_eq!(decodes_of(&p), 1);
        assert!(m.current_stats().is_some() && m.tone.is_none(), "{m:?}");
        measure(&p, want);
        assert_eq!(decodes_of(&p), 1, "measured once, then read");
    }

    /// A score judged when the frame is measured and the score judged from the
    /// stored measurement after it is read back are bit-identical.
    #[test]
    fn scores_from_the_stored_measurement_equal_the_ones_judged_at_measure_time() {
        fn noise(x: u32, y: u32, k: u32) -> u8 {
            let mut h = x.wrapping_mul(374761393) ^ y.wrapping_mul(668265263) ^ k.wrapping_mul(2246822519);
            h = (h ^ (h >> 13)).wrapping_mul(1274126177);
            ((h ^ (h >> 16)) & 0xff) as u8
        }
        let round_trip = |m: &Measured| serde_json::from_slice::<Measured>(&serde_json::to_vec(m).unwrap()).unwrap();
        for k in 0..60u32 {
            let rgb = image::RgbImage::from_fn(320, 213, |x, y| {
                let base = (k * 17 % 256) as u8;
                let spread = (k % 7 + 1) * 8;
                let v = |c: u32| base.saturating_add((noise(x, y, k * 3 + c) as u32 * spread / 255) as u8);
                image::Rgb([v(0), v(1).saturating_sub((k % 5) as u8 * 20), v(2)])
            });
            let mut jpeg = Vec::new();
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 85).encode_image(&rgb).unwrap();
            let t = crate::tone::measure(&jpeg).unwrap();
            let at_measure = crate::rubric::tone::sub_scores(&t);
            let back = round_trip(&Measured { stats: Some(t), ..Default::default() });
            let read = back.tone_scores().unwrap();
            assert_eq!(back.stats, Some(t), "frame {k}");
            assert_eq!(
                (at_measure.0.to_bits(), at_measure.1.to_bits(), at_measure.2.to_bits()),
                (read.0.to_bits(), read.1.to_bits(), read.2.to_bits()),
                "frame {k}: {t:?}"
            );
        }
    }

    #[test]
    fn a_stored_record_without_a_current_measurement_still_reads_its_scores() {
        let old = r#"{"v":1,"undecodable":false,"sharp":null,"stats":null,"tone":[0.25,0.5,0.75],"blown":null}"#;
        let m: Measured = serde_json::from_str(old).unwrap();
        assert_eq!((m.stats, m.tone_scores()), (None, Some((0.25, 0.5, 0.75))));
        // A record holding `tone_measure` (written by 1b8c0d1, never by a
        // released build) reads; the field is ignored and the stats are
        // measured again from the thumbnail.
        let t = r#"{"v":1,"stats":null,"tone":null,"tone_measure":{"hi_clip":0.0,"lo_clip":0.0,"mean":1.0,"spread":2.0,"colourfulness":3.0}}"#;
        let m: Measured = serde_json::from_str(t).unwrap();
        assert_eq!(m.tone_scores(), None);
    }

    /// The exposure, contrast and colour sub-scores as the code before the one
    /// measurement judged them (1b8c0d1 `tone::measure` + `rubric::tone`:
    /// clip lines at rounded luma 250 and 4, mean from the whole-step
    /// histogram), for the shift probe below, which checks this copy against
    /// the scores stored in real records.
    fn previous_tone_scores(thumb_jpeg: &[u8]) -> Option<(f32, f32, f32)> {
        let rgb = image::load_from_memory(thumb_jpeg).ok()?.to_rgb8();
        let n = (rgb.width() * rgb.height()) as f64;
        let mut hist = [0u32; 256];
        let (mut s_rg, mut s_rg2, mut s_yb, mut s_yb2) = (0f64, 0f64, 0f64, 0f64);
        for px in rgb.pixels() {
            let (r, g, b) = (px.0[0] as f64, px.0[1] as f64, px.0[2] as f64);
            hist[(0.2126 * r + 0.7152 * g + 0.0722 * b).round().clamp(0.0, 255.0) as usize] += 1;
            let (rg, yb) = (r - g, 0.5 * (r + g) - b);
            s_rg += rg;
            s_rg2 += rg * rg;
            s_yb += yb;
            s_yb2 += yb * yb;
        }
        let frac = |lo: usize, hi: usize| (lo..=hi).map(|i| hist[i]).sum::<u32>() as f64 / n;
        let mean = (0..256).map(|i| i as f64 * hist[i] as f64).sum::<f64>() / n;
        let pct = |q: f64| -> f64 {
            let target = (q * n) as u32;
            let mut acc = 0u32;
            for (i, &c) in hist.iter().enumerate() {
                acc += c;
                if acc >= target {
                    return i as f64;
                }
            }
            255.0
        };
        let std = |s: f64, s2: f64| ((s2 / n - (s / n).powi(2)).max(0.0)).sqrt();
        let colourfulness = (std(s_rg, s_rg2).powi(2) + std(s_yb, s_yb2).powi(2)).sqrt() + 0.3 * ((s_rg / n).powi(2) + (s_yb / n).powi(2)).sqrt();
        let t = ImageStats { v: crate::STATS_VERSION, clip_high: frac(250, 255), clip_low: frac(0, 4), luma_mean: mean, luma_spread: (pct(0.95) - pct(0.05)).max(0.0), colourfulness, ..Default::default() };
        Some(crate::rubric::tone::sub_scores(&t))
    }

    /// What moving to the one measurement changes on real frames, read-only.
    /// For each frame under STORYLIGHT_TEST_DIR with a cached thumbnail: the
    /// frame as it was (the 512 px stats from its analysis record, or from
    /// STORYLIGHT_TEST_STATS, a `path<TAB>stats_json` export of the catalog,
    /// for a frame with no record; the scores its record stored, or the
    /// previous formula's on the same thumbnail) against the thumbnail's one
    /// measurement. Writes one tab-separated line per frame to
    /// STORYLIGHT_TEST_OUT (path; old and new develop tags; letters of the
    /// exposure, contrast and colour grades; letters of the rank's capped
    /// sub-scores; rank score; mean brightness; brightness deviation; whether
    /// the frame had a record) for the stack comparison (a script outside the
    /// repo joins it with the catalog's stacks), and prints a summary,
    /// including how many stored scores the previous formula reproduces.
    /// Writes nothing to the caches. Run alone, against the app's caches:
    ///   STORYLIGHT_TEST_DIR=<folder> STORYLIGHT_TEST_OUT=<file.tsv> [STORYLIGHT_TEST_STATS=<file.tsv>] cargo test -p storylight-library one_measurement_shift -- --ignored --nocapture
    #[test]
    #[ignore]
    fn one_measurement_shift_on_real_records() {
        use std::fmt::Write as _;
        let dir = std::env::var("STORYLIGHT_TEST_DIR").expect("set STORYLIGHT_TEST_DIR to a shoot folder");
        let out_path = std::env::var("STORYLIGHT_TEST_OUT").expect("set STORYLIGHT_TEST_OUT to a .tsv to write");
        let catalog_stats: std::collections::HashMap<String, ImageStats> = std::env::var("STORYLIGHT_TEST_STATS")
            .ok()
            .map(|f| {
                fs::read_to_string(f)
                    .unwrap()
                    .lines()
                    .filter_map(|l| l.split_once('\t'))
                    .filter_map(|(p, j)| Some((p.to_lowercase(), serde_json::from_str(j).ok()?)))
                    .collect()
            })
            .unwrap_or_default();
        let letter = |x: f32| crate::rubric::Score::new(x * 4.0).letter();
        let letters = |t: (f32, f32, f32)| format!("{}{}{}", letter(t.0), letter(t.1), letter(t.2));
        let (mut frames, mut compared, mut no_thumb, mut no_old) = (0, 0, 0, 0);
        let (mut reproduced, mut not_reproduced) = (0, 0);
        let mut ms = 0f64;
        let mut out = String::new();
        for e in walkdir::WalkDir::new(&dir).max_depth(1).into_iter().filter_map(|e| e.ok()) {
            let p = e.path();
            if !e.file_type().is_file() || !crate::is_media(p) {
                continue;
            }
            frames += 1;
            let key = storylight_ingest::pathkey::key_from_path(p);
            let canon = storylight_ingest::pathkey::from_path(p);
            let t0 = std::time::Instant::now();
            let Some(thumb) = storylight_ingest::thumbnail_cache_try(&canon, THUMB_PX) else {
                no_thumb += 1;
                continue;
            };
            let Some(t) = crate::tone::measure(&thumb) else { continue };
            ms += t0.elapsed().as_secs_f64() * 1000.0;
            let previous = previous_tone_scores(&thumb);
            let record = stored(p);
            let old = match &record {
                Some(r) => {
                    if let (Some(stored_scores), Some(prev)) = (r.tone, previous) {
                        if stored_scores == prev {
                            reproduced += 1;
                        } else {
                            not_reproduced += 1;
                        }
                    }
                    Measured { tone: r.tone.or(previous), ..r.clone() }
                }
                None => match catalog_stats.get(&key) {
                    Some(s) => Measured { stats: Some(*s), tone: previous, ..Default::default() },
                    None => {
                        no_old += 1;
                        continue;
                    }
                },
            };
            compared += 1;
            let new = Measured { stats: Some(t), tone: None, ..old.clone() };
            let (o_rank, n_rank) = (crate::rank_parts(&old), crate::rank_parts(&new));
            let tags = |s: Option<&ImageStats>| s.map(crate::tags_from_stats).unwrap_or_default().join(",");
            let num = |s: Option<&ImageStats>, f: fn(&ImageStats) -> f64| s.map_or(String::new(), |s| format!("{:.2}", f(s)));
            let (os, ns) = (old.stats.as_ref(), new.stats.as_ref());
            writeln!(
                out,
                "{key}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.6}\t{:.6}\t{}\t{}\t{}\t{}\t{}",
                tags(os),
                tags(ns),
                old.tone_scores().map(letters).unwrap_or_default(),
                new.tone_scores().map(letters).unwrap_or_default(),
                letters((o_rank.1, o_rank.2, o_rank.3)),
                letters((n_rank.1, n_rank.2, n_rank.3)),
                o_rank.4,
                n_rank.4,
                num(os, |s| s.luma_mean),
                num(ns, |s| s.luma_mean),
                num(os, |s| s.luma_std),
                num(ns, |s| s.luma_std),
                record.is_some(),
            )
            .unwrap();
        }
        fs::write(&out_path, out).unwrap();
        eprintln!(
            "{frames} frames: {compared} compared, {no_old} with no old stats, {no_thumb} without a cached thumbnail; \
             the previous formula reproduces {reproduced} stored scores exactly, {not_reproduced} not. \
             Thumbnail read + measure {:.2} ms/frame. Lines in {out_path}",
            if compared > 0 { ms / compared as f64 } else { 0.0 }
        );
        assert!(compared > 0, "nothing was compared");
    }

    #[test]
    fn a_measured_frame_is_read_not_decoded() {
        let p = frame("read-back");
        let first = measure(&p, ALL);
        let again = measure(&p, ALL);
        assert_eq!(decodes_of(&p), 1, "the second pass must read the record");
        assert_eq!(first, again);
    }

    /// #372: the legacy `.txt` sharpness is read only at ANALYSIS_VERSION 1; a bump
    /// makes every frame without a current record decode again.
    #[test]
    fn the_old_sharpness_cache_stops_standing_in_after_a_version_bump() {
        assert!(legacy_sharpness_applies(1));
        assert!(!legacy_sharpness_applies(2));
        assert!(!legacy_sharpness_applies(ANALYSIS_VERSION + 1));
    }

    /// After the bump to 2 the old `.txt` number does not stand in: the frame is decoded and measured the new way.
    #[test]
    fn the_old_sharpness_cache_is_not_used_after_the_bump() {
        let p = frame("old-cache");
        let (mtime, len) = stamp(&p).unwrap();
        // The old cache keyed on walkdir's spelling (dir + '\' + name), lowercased.
        let walkdir = format!("{}\\{}", p.parent().unwrap().to_string_lossy(), p.file_name().unwrap().to_string_lossy());
        let dir = cache_dir().with_file_name("sharpness");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(format!("{}.txt", key(&walkdir.to_ascii_lowercase(), mtime, len))), "11.5 222.25").unwrap();

        let m = measure(Path::new(&walkdir), Want { sharp: true, ..Default::default() });
        assert_ne!(m.sharp, Some(Sharpness { overall: 11.5, best_region: 222.25 }), "the legacy number is not carried into version 2");
        assert!(m.sharp.is_some(), "the frame is measured");
        assert_eq!(decodes_of(&p), 1, "by decoding it");
    }

    #[test]
    fn passes_racing_for_one_cold_frame_decode_it_once() {
        let p = frame("race");
        let threads: Vec<_> = (0..4)
            .map(|i| {
                let p = p.clone();
                let want = if i % 2 == 0 { Want { stats: true, ..Default::default() } } else { Want { sharp: true, stats: true, ..Default::default() } };
                std::thread::spawn(move || measure(&p, want))
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(decodes_of(&p), 1);
    }
}
