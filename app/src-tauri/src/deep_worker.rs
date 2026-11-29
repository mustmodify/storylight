#![allow(dead_code)] // started by the setting and the paste (S7); until then only its tests and the ignored real-raw run call it
//! The deep-denoise worker (#933 S4c part 2): the queue, the one thread that works it, and the real engine, model, health and stop flag
//! behind [`crate::deep_denoise`]'s traits.
//!
//! One thread, one photo at a time, ordered by the ONE call [`crate::work::render_rank`] (made once per pick, never per tile: the section-11
//! A1 function replaces it there). A photo starts only when the machine is clear ([`crate::deep_denoise::may_start`]). The result goes to the
//! cache ([`cache`]); nothing here touches a window, the page or the render thread. The graphics engine is the export engine's (taken and
//! parked through [`crate::export`]), the model is DirectML's; both are let go when a Red pause begins and the model also when the queue runs
//! dry. The quit path calls [`stop_all`] (one atomic) and does not join the thread.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{anyhow, Result};
use storylight_ingest::deepcache::{cache_key, DeepCache, MAX_BYTES, MODEL_VERSION};
use storylight_library::work::Lane;
use storylight_metrics::Band;
use storylight_pipeline::{CancelFlag, DecodedRaw, Viewport};
use storylight_vision::denoise::Denoiser;
use storylight_vision::provider::{OpenOptions, Want};
use storylight_vision::scunet::{Scunet, SensorDenoiser, FILE};

use crate::deep_denoise::{may_start, run_photo, Env, Outcome, Pressure, Resources, POLL_MS};
use crate::{develop_input, export, tasks, work};

/// A photo to denoise.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Job {
    pub photo: String,
    pub collection: String,
    /// Its place in the collection's shooting order, for the rank.
    pub order: u64,
}

/// The waiting jobs. Pure, so its rules are tested without a thread.
#[derive(Default)]
pub struct Queue {
    todo: Vec<Job>,
}

impl Queue {
    /// Queue a job; a photo already waiting keeps its place (and its first collection/order). False if it was already there.
    pub fn enqueue(&mut self, job: Job) -> bool {
        if self.todo.iter().any(|j| j.photo == job.photo) {
            return false;
        }
        self.todo.push(job);
        true
    }

    /// Take a waiting photo off the queue. True if it was there.
    pub fn cancel(&mut self, photo: &str) -> bool {
        let n = self.todo.len();
        self.todo.retain(|j| j.photo != photo);
        self.todo.len() != n
    }

    pub fn len(&self) -> usize {
        self.todo.len()
    }

    /// Is the photo waiting?
    pub fn contains(&self, photo: &str) -> bool {
        self.todo.iter().any(|j| j.photo == photo)
    }

    /// The next job: the best by `rank` (lower is better; ONE call per waiting job), the first queued on a tie. No ordering logic of its own.
    pub fn pick(&mut self, rank: &dyn Fn(&Job) -> (Lane, u64)) -> Option<Job> {
        let i = self.todo.iter().enumerate().min_by_key(|(i, j)| {
            let (lane, order) = rank(j);
            (lane, order, *i)
        })?
        .0;
        Some(self.todo.remove(i))
    }
}

/// What the health says to a running photo: Red (or a full disk) pauses, Orange spaces, anything else goes on. The photo the person is on
/// (`in_front`: work.rs's Open lane) is not paused by Red alone: it goes on at Orange's pace (Tech Lead, 2026-11-21); a full disk stops it too.
pub fn pressure_of(band: Band, disk_full: bool, in_front: bool) -> Pressure {
    if disk_full || (band == Band::Red && !in_front) {
        Pressure::Red
    } else if band == Band::Red {
        Pressure::Orange
    } else if band == Band::Orange {
        Pressure::Orange
    } else {
        Pressure::Clear
    }
}

struct Shared {
    queue: Queue,
    /// The photo being worked and its stop flag.
    running: Option<(String, CancelFlag)>,
}

static STATE: Mutex<Shared> = Mutex::new(Shared { queue: Queue { todo: Vec::new() }, running: None });
static WAKE: Condvar = Condvar::new();
static STOP: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);

fn lock() -> std::sync::MutexGuard<'static, Shared> {
    STATE.lock().unwrap_or_else(|e| e.into_inner())
}

/// The cache, in the deep-denoise folder of the local data, capped at [`MAX_BYTES`].
pub fn cache() -> &'static DeepCache {
    static CACHE: OnceLock<DeepCache> = OnceLock::new();
    CACHE.get_or_init(|| {
        let c = DeepCache::new(storylight_ingest::deepcache::folder(&storylight_ingest::localdata::local_data_dir()), MAX_BYTES);
        c.sweep_leftovers(); // a crash's .tmp files; before any writer exists
        c
    })
}

/// What Settings shows beside the Clear button: the bytes the results hold and the cap they are kept under.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct CacheInfo {
    pub bytes: u64,
    pub max_bytes: u64,
}

/// A walk of the cache folder: call it off the UI thread.
pub fn cache_info() -> CacheInfo {
    CacheInfo { bytes: cache().size(), max_bytes: cache().max_bytes() }
}

/// What Clear did.
#[derive(serde::Serialize, Debug, PartialEq)]
pub struct Cleared {
    pub removed: usize,
    pub bytes: u64,
}

/// The Clear button: every result goes to the Recycle Bin (never deleted for good, AGENTS 1.4) except the photo being made now. The shell's
/// recycle takes its time: call it off the UI thread.
pub fn clear_cache() -> Cleared {
    let running = lock().running.as_ref().and_then(|(p, _)| key_for(Path::new(p)).ok());
    clear_into(cache(), &running.iter().map(String::as_str).collect::<Vec<_>>(), &|p| crate::commands::photo_export::bin(p).map_err(std::io::Error::other))
}

/// [`clear_cache`] on a given cache with a given way to bin a file, for the test.
fn clear_into(cache: &DeepCache, protect: &[&str], bin: &dyn Fn(&Path) -> std::io::Result<()>) -> Cleared {
    let (removed, bytes) = cache.clear_with(protect, bin);
    Cleared { removed, bytes }
}

/// Queue a photo for deep denoising and wake the worker (started on first use).
pub fn enqueue(job: Job) -> bool {
    let added = lock().queue.enqueue(job);
    if added {
        ensure_worker();
        WAKE.notify_all();
    }
    added
}

/// Stop working on a photo: off the queue if it waits, its stop flag set if it runs.
pub fn cancel(photo: &str) -> bool {
    let mut s = lock();
    let mut hit = s.queue.cancel(photo);
    if let Some((p, flag)) = &s.running {
        if p == photo {
            flag.set();
            hit = true;
        }
    }
    hit
}

/// Where a photo's trained denoise stands, for the Develop checkbox's line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Nothing queued, nothing cached.
    Idle,
    /// Waiting its turn.
    Waiting,
    /// The worker is on it.
    Working,
    /// The result is in the cache.
    Ready,
}

/// The state of `photo`: cached first (a result is a result however it got there), then running, then waiting.
pub fn state_of(photo: &str) -> State {
    if key_for(Path::new(photo)).map(|k| cache().has(&k)).unwrap_or(false) {
        return State::Ready;
    }
    let s = lock();
    if s.running.as_ref().is_some_and(|(p, _)| p == photo) {
        State::Working
    } else if s.queue.contains(photo) {
        State::Waiting
    } else {
        State::Idle
    }
}

/// The photo's edit now says Trained denoise is `on` or off: bring the work in line. Idempotent, so any number of sources may say it (a tick,
/// a paste, an undo, a tool): on queues the photo unless it is done, working or waiting (a JPEG or a missing model queues nothing), and gives the
/// open photo its feed; off stops the photo's work (a result already made stays in the cache) and takes the feed away. Does file IO: call it off
/// the bus's and the UI's threads.
pub fn reconcile(photo: &str, on: bool) {
    if on {
        if storylight_ingest::is_raw_path(Path::new(photo)) && model_path().is_some() && state_of(photo) == State::Idle {
            enqueue(Job { photo: photo.to_string(), collection: String::new(), order: 0 });
        }
    } else {
        cancel(photo);
    }
    crate::deep_feed::set_wanted(photo, on);
}

/// The photos whose edit has been seen saying on (so the same save, repeated by every slider, is acted on once).
fn on_now() -> std::sync::MutexGuard<'static, std::collections::HashSet<String>> {
    static ON: OnceLock<Mutex<std::collections::HashSet<String>>> = OnceLock::new();
    ON.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Follow every saved or changed Develop edit (a tick in Develop, a paste on a stack, an undo, a tool): [`reconcile`] the photo with what the edit
/// says. Called once at start. The bus callback only hands the work to the blocking pool.
pub fn watch_edits() {
    use storylight_bus::{bus, Filter};
    for topic in ["develop.saved", "develop.changed"] {
        let sub = bus().subscribe(Filter::exact(topic), |m| {
            let Some((path, on)) = edit_says(&m.payload) else { return };
            if first_say(&mut on_now(), &path, on) {
                tauri::async_runtime::spawn_blocking(move || reconcile(&path, on));
            }
        });
        std::mem::forget(sub);
    }
}

/// What a saved or changed edit's message says about Trained denoise: the photo and the switch. A message that does not say (no path, an edit
/// without the key) says nothing.
fn edit_says(payload: &serde_json::Value) -> Option<(String, bool)> {
    let path = payload.get("path")?.as_str()?.to_string();
    let on = payload.get("trained_denoise").or_else(|| payload.get("edit")?.get("trained_denoise"))?.as_bool()?;
    Some((path, on))
}

/// Is this saying new? On is acted on once per photo until it has been off again (every slider's save repeats it); off is always acted on (it
/// is cheap, and the photo may have been on before this run began).
fn first_say(on_now: &mut std::collections::HashSet<String>, path: &str, on: bool) -> bool {
    if on {
        on_now.insert(path.to_string())
    } else {
        on_now.remove(path);
        true
    }
}

/// The app is quitting: everything stops within a tile or a poll. One atomic and a wake; the thread is not joined.
pub fn stop_all() {
    STOP.store(true, SeqCst);
    if let Some((_, flag)) = &lock().running {
        flag.set();
    }
    WAKE.notify_all();
}

fn ensure_worker() {
    if STARTED.swap(true, SeqCst) {
        return;
    }
    if crate::spawn::spawn_named("deep-denoise", crate::spawn::Kind::Worker, crate::spawn::Prio::Normal, worker).is_err() {
        STARTED.store(false, SeqCst);
    }
}

/// The real world behind [`Env`].
struct LiveEnv {
    cancel: CancelFlag,
    /// The photo being worked, if any (a new photo's start has none).
    photo: Option<String>,
}

impl Env for LiveEnv {
    fn stop(&self) -> bool {
        STOP.load(SeqCst) || self.cancel.is_set()
    }
    fn wait_for_quiet(&self) -> bool {
        develop_input::wait_for_quiet(&|| self.stop())
    }
    fn pressure(&self) -> Pressure {
        let in_front = self.photo.as_deref().is_some_and(|p| work::render_rank(p, "", 0).0 == Lane::Open);
        pressure_of(tasks::band_for(tasks::Resource::GpuDecode), tasks::disk_full(), in_front)
    }
    fn trickle(&self) {
        tasks::trickle_for_item(tasks::Resource::GpuDecode);
    }
    fn pause_step(&self) {
        std::thread::sleep(Duration::from_millis(POLL_MS));
    }
}

/// Where the model file is: `STORYLIGHT_DEEP_MODEL` (a path), else the models folders' `scunet_dml_fp16.onnx` (the hosting is JW's question 217).
pub fn model_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("STORYLIGHT_DEEP_MODEL") {
        return Some(PathBuf::from(p));
    }
    storylight_library::subjects::model_dirs().into_iter().map(|d| d.join(FILE)).find(|p| p.exists())
}

/// The engine, the model and the raw behind [`Resources`], for one photo at a time.
pub struct Real {
    path: PathBuf,
    model: Option<PathBuf>,
    cancel: CancelFlag,
    decoded: Option<DecodedRaw>,
    vp: Option<Viewport>,
    /// Kept between photos of a batch (opening a session takes seconds and ~220 MB); dropped at a Red pause and when the queue runs dry.
    den: Option<SensorDenoiser<Scunet>>,
    /// The mean restore's sigma in pixels ([`RESTORE_SIGMA`]; a test sets it directly), and where the tile being
    /// done comes from, and how many photosites the reference left out as hot on this photo.
    restore_sigma: Option<f32>,
    map: Option<storylight_vision::restore::TileMap>,
    pub hot_left_out: usize,
}

impl Real {
    pub fn new() -> Self {
        Real { path: PathBuf::new(), model: None, cancel: CancelFlag::default(), decoded: None, vp: None, den: None, restore_sigma: Some(RESTORE_SIGMA), map: None, hot_left_out: 0 }
    }

    /// Start a photo: its raw (already decoded, for its size) and its stop flag.
    pub fn begin(&mut self, path: &Path, decoded: DecodedRaw, model: PathBuf, cancel: CancelFlag) {
        self.path = path.to_path_buf();
        self.decoded = Some(decoded);
        self.model = Some(model);
        self.cancel = cancel;
    }

    fn engine(&mut self) -> Result<&mut Viewport> {
        if self.vp.is_none() {
            let mut vp = export::engine_for_task().map_err(|e| anyhow!(e))?;
            if self.decoded.is_none() {
                self.decoded = Some(Viewport::decode_raw(&self.path, None, &self.cancel, false)?); // after a Red pause: the raw again (not held through it)
            }
            // the decoded raw stays: the mean restore reads its signed mosaic (about 90 MB on a 45 MP frame; gone with the photo or at a Red pause)
            let loaded = vp.load_decoded(self.decoded.as_ref().expect("made above"));
            if let Err(e) = loaded {
                export::park_engine(vp);
                return Err(e);
            }
            self.vp = Some(vp);
        }
        Ok(self.vp.as_mut().expect("made above"))
    }

    /// Let the model go as well (the queue is dry).
    pub fn drop_model(&mut self) {
        self.den = None;
    }

    /// Hand the engine back (the photo is done or stopped); the model stays for the next photo.
    pub fn end_photo(&mut self) {
        self.decoded = None;
        if let Some(vp) = self.vp.take() {
            export::park_engine(vp);
        }
    }
}

impl Resources for Real {
    fn strip(&mut self, rect: [u32; 4]) -> Result<Vec<f32>> {
        let path = self.path.to_string_lossy().to_string();
        self.engine()?;
        // the GPU permit is held around the demosaic and the readback only, never across a tile
        let raised = storylight_threads::normal_while_held(); // normal from before it asks for the GPU permit to after it lets go (#1005)
        let permit = tauri::async_runtime::block_on(tasks::acquire_as(tasks::Resource::GpuDecode, "deep-denoise", Some(&path)));
        let out = self.vp.as_ref().expect("engine made").demosaic_strip(rect);
        drop(permit);
        drop(raised);
        out.ok_or_else(|| anyhow!("the graphics card could not make a strip of the raw"))
    }

    fn denoise(&mut self, tile: &[f32]) -> Result<Vec<f32>> {
        if self.den.is_none() {
            let wb = self.engine()?.as_shot_wb().ok_or_else(|| anyhow!("the raw has no white balance"))?;
            let model = self.model.clone().ok_or_else(|| anyhow!("no model file"))?;
            let scunet = Scunet::open(&model, Want::Gpu, OpenOptions::default())?;
            self.den = Some(SensorDenoiser::new(scunet, wb)?);
        }
        let wb = self.vp.as_ref().and_then(|v| v.as_shot_wb());
        let den = self.den.as_mut().expect("opened above");
        if let Some(wb) = wb {
            den.wb = wb; // this photo's, when the model was kept from the last one
        }
        // the mean restore: the tile's own low-frequency level, from the signed mosaic (a float or non-Bayer raw has none: no restore)
        den.restore_sigma = None;
        if let (Some(sigma), Some(map), Some(m)) = (self.restore_sigma, self.map, self.decoded.as_ref().and_then(|d| d.signed_mosaic())) {
            let mosaic = storylight_vision::restore::Mosaic { data: m.0, w: m.1, h: m.2, black: m.3, inv_range: m.4, red: m.5, blue: m.6 };
            let (reference, hot) = storylight_vision::restore::reference_levels(&mosaic, &map, sigma);
            self.hot_left_out += hot;
            den.reference = Some(reference);
            den.restore_sigma = Some(sigma);
        }
        den.denoise_tile(tile)
    }

    fn tile_origin(&mut self, map: &storylight_vision::restore::TileMap) {
        self.map = Some(*map);
    }

    fn release(&mut self) {
        self.den = None;
        self.decoded = None;
        if let Some(vp) = self.vp.take() {
            export::park_engine(vp);
        }
    }
}

/// The mean restore's Gaussian sigma in pixels (on for everyone). Was 32 (Tech Lead, 2026-11-22); 16 since the halo study (12-12): masked, 16 had the
/// smaller dark bias on both real raws (Biltmore night -0.07/-0.03/-0.01 codes against 32's -0.14/-0.08/-0.03; the high-ISO raw +0.04/+0.01/+0.01)
/// and the narrower blur leaves less to spread at an edge. See the masked restore in `storylight_vision::restore`.
pub const RESTORE_SIGMA: f32 = 16.0;

/// What a result is made with beyond the file: the model, and the mean restore's recipe (its version and sigma). This is what goes into the key's
/// version part, so an entry made without the restore, or with another sigma or another restore, is a different key and is made again; raise
/// [`RESTORE_VERSION`] with any change to `storylight_vision::restore`.
pub fn recipe(sigma: Option<f32>) -> String {
    match sigma {
        Some(s) => format!("{MODEL_VERSION}+restore{RESTORE_VERSION}-s{s}"),
        None => MODEL_VERSION.to_string(),
    }
}

/// The version of the mean restore's method (the blur, the reference, the hot-site rule).
pub const RESTORE_VERSION: u32 = 2;

/// The cache key of a photo as it is now (path, modified time, size, and the recipe: model + restore).
pub fn key_for(path: &Path) -> Result<String> {
    let md = std::fs::metadata(path)?;
    Ok(cache_key(&path.to_string_lossy(), md.modified()?, md.len(), &recipe(Some(RESTORE_SIGMA))))
}

/// One photo, start to finish, on this thread: decode (for its size), run, hand the engine back. `progress(done, total)` after each tile.
pub fn run_one(res: &RefCell<Real>, path: &Path, model: PathBuf, cancel: &CancelFlag, progress: impl FnMut(usize, usize) -> bool) -> Result<Outcome> {
    let key = key_for(path)?;
    if cache().has(&key) {
        return Ok(Outcome::Done);
    }
    let raw = Viewport::decode_raw(path, None, cancel, false)?;
    let (w, h) = raw.frame_extent();
    res.borrow_mut().begin(path, raw, model, cancel.clone());
    let env = LiveEnv { cancel: cancel.clone(), photo: Some(path.to_string_lossy().into_owned()) };
    let out = run_photo(cache(), &key, w, h, res, &env, progress);
    res.borrow_mut().end_photo();
    out
}

fn worker() {
    let res = RefCell::new(Real::new());
    loop {
        let job = {
            let mut s = lock();
            loop {
                if STOP.load(SeqCst) {
                    return;
                }
                if s.queue.len() == 0 {
                    res.borrow_mut().drop_model(); // dry: the model's graphics memory is free
                    s = WAKE.wait(s).unwrap_or_else(|e| e.into_inner());
                    continue;
                }
                // a NEW photo starts only when the machine is clear
                if !may_start(&LiveEnv { cancel: CancelFlag::default(), photo: None }) {
                    s = WAKE.wait_timeout(s, Duration::from_millis(1500)).unwrap_or_else(|e| e.into_inner()).0;
                    continue;
                }
                let rank = |j: &Job| work::render_rank(&j.photo, &j.collection, j.order);
                match s.queue.pick(&rank) {
                    Some(job) => break job,
                    None => continue,
                }
            }
        };
        let cancel = CancelFlag::default();
        lock().running = Some((job.photo.clone(), cancel.clone()));
        let started = Instant::now();
        let Some(model) = model_path() else {
            crate::applog::warn("deep-denoise", "no model file: nothing denoised");
            lock().running = None;
            continue;
        };
        let active = tasks::Active::start(&tasks::Spec {
            kind: "deep-denoise",
            label: "Trained denoise".to_string(),
            resource: tasks::Resource::GpuDecode,
            class: tasks::Class::Chore,
            total: 0,
            writes_disk: true,
        });
        tasks::register_cancel(active.id(), cancel.clone());
        let id = active.id();
        let mut total_set = false;
        let result = run_one(&res, Path::new(&job.photo), model, &cancel, |done, total| {
            if !total_set {
                tasks::set_total(id, total);
                total_set = true;
            }
            tasks::progress(id, done);
            true
        });
        lock().running = None;
        match result {
            Ok(Outcome::Done) => {
                active.finish(&format!("done in {:.0} s", started.elapsed().as_secs_f64()));
                crate::bus_bridge::publish("deep-denoise/ready", serde_json::json!({ "path": job.photo }));
                crate::deep_feed::ready(&job.photo);
            }
            Ok(Outcome::Stopped) => active.fail("stopped"),
            Err(e) => {
                crate::applog::warn("deep-denoise", &format!("{}: {e:#}", crate::applog::base(&job.photo)));
                active.fail("could not be denoised");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn job(p: &str, c: &str, o: u64) -> Job {
        Job { photo: p.into(), collection: c.into(), order: o }
    }

    /// The key includes the restore: results made without it, with another sigma or another restore version are other entries, so one is
    /// never served as another (the Code Reviewer's standing rule, before any restored entry is written).
    #[test]
    fn an_edits_message_says_the_switch_only_when_it_has_it_and_on_is_acted_on_once() {
        use serde_json::json;
        assert_eq!(edit_says(&json!({"path": "a", "trained_denoise": true})), Some(("a".to_string(), true)), "a save");
        assert_eq!(edit_says(&json!({"path": "a", "edit": {"trained_denoise": false}})), Some(("a".to_string(), false)), "a change");
        assert_eq!(edit_says(&json!({"path": "a"})), None, "no key: no word");
        assert_eq!(edit_says(&json!({"edit": {"trained_denoise": true}})), None, "no path");
        assert_eq!(edit_says(&json!({"path": "a", "trained_denoise": 1})), None, "not a switch");
        let mut set = Default::default();
        assert!(first_say(&mut set, "a", true) && !first_say(&mut set, "a", true), "on once");
        assert!(first_say(&mut set, "b", true), "another photo");
        assert!(first_say(&mut set, "a", false) && first_say(&mut set, "a", false), "off is always acted on");
        assert!(first_say(&mut set, "a", true), "on again after off");
    }

    /// S6: Clear sends every result to the bin it is given (here a folder of the test's own) and removes nothing for good; the photo being made
    /// now is kept; the size is what the files hold; a file that is not the cache's own is left alone.
    #[test]
    fn clear_bins_every_result_but_the_running_ones_and_never_deletes() {
        let dir = std::env::temp_dir().join(format!("storylight-clear-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let cache = DeepCache::new(dir.join("cache"), 1 << 30);
        for key in ["aaaa", "bbbb", "cccc"] {
            let mut w = cache.writer(key, 4, 4).unwrap();
            w.write_rows(&[0.25; 4 * 4 * 3]).unwrap();
            w.finish().unwrap();
        }
        std::fs::write(dir.join("cache").join("notes.txt"), b"not ours").unwrap();
        let size = cache.size();
        assert!(size > 0 && size == 3 * (size / 3), "the size is what the three files hold: {size}");
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let moved = std::cell::RefCell::new(Vec::new());
        let to_bin = |p: &Path| {
            moved.borrow_mut().push(p.file_name().unwrap().to_string_lossy().to_string());
            std::fs::rename(p, bin.join(p.file_name().unwrap()))
        };
        let out = clear_into(&cache, &["bbbb"], &to_bin);
        assert_eq!(out, Cleared { removed: 2, bytes: size / 3 * 2 });
        assert!(cache.has("bbbb") && !cache.has("aaaa") && !cache.has("cccc"), "the running photo's result stays");
        assert_eq!(std::fs::read_dir(&bin).unwrap().count(), 2, "the two went to the bin: they were moved, not deleted");
        assert_eq!(moved.borrow().len(), 2, "only through the bin function");
        assert!(dir.join("cache").join("notes.txt").exists(), "a file that is not the cache's own is left alone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_queue_knows_which_photos_wait() {
        let mut q = Queue::default();
        assert!(!q.contains("a"));
        q.enqueue(job("a", "c", 0));
        assert!(q.contains("a") && !q.contains("b"));
        q.cancel("a");
        assert!(!q.contains("a"));
    }

    #[test]
    fn the_key_includes_the_restore_recipe() {
        assert_ne!(recipe(Some(32.0)), recipe(None));
        assert_ne!(recipe(Some(32.0)), recipe(Some(16.0)));
        assert!(recipe(Some(RESTORE_SIGMA)).contains(&format!("restore{RESTORE_VERSION}")));
        let dir = std::env::temp_dir().join(format!("sl-deepkey-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let f = dir.join("a.cr3");
        std::fs::write(&f, b"x").unwrap();
        let md = std::fs::metadata(&f).unwrap();
        let (p, m, n) = (f.to_string_lossy().to_string(), md.modified().unwrap(), md.len());
        assert_eq!(key_for(&f).unwrap(), cache_key(&p, m, n, &recipe(Some(RESTORE_SIGMA))), "key_for is the one function and uses the recipe");
        assert_ne!(key_for(&f).unwrap(), cache_key(&p, m, n, MODEL_VERSION), "not the key of an unrestored entry");
        assert_ne!(key_for(&f).unwrap(), cache_key(&p, m, n, &recipe(Some(RESTORE_SIGMA * 2.0))), "not the key of another sigma");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The next photo is the best the ONE rank call says, the first queued on a tie, and rank is asked once per waiting job per pick.
    #[test]
    fn the_next_photo_is_the_best_by_the_one_rank_call() {
        let mut q = Queue::default();
        for j in [job("a", "c1", 3), job("b", "c2", 1), job("c", "c1", 2), job("d", "c2", 1)] {
            assert!(q.enqueue(j));
        }
        let asked = std::cell::Cell::new(0);
        let rank = |j: &Job| {
            asked.set(asked.get() + 1);
            // the open photo first, then the visible ones, then the rest, each by shooting order
            let lane = match j.photo.as_str() {
                "c" => Lane::Open,
                "a" => Lane::Visible,
                _ => Lane::Collection,
            };
            (lane, j.order)
        };
        assert_eq!(q.pick(&rank).map(|j| j.photo), Some("c".into()), "Open first");
        assert_eq!(asked.get(), 4, "rank asked once for each of the 4 waiting");
        assert_eq!(q.pick(&rank).map(|j| j.photo), Some("a".into()), "then Visible");
        assert_eq!(q.pick(&rank).map(|j| j.photo), Some("b".into()), "then the Collection lane: order 1, first queued");
        assert_eq!(q.pick(&rank).map(|j| j.photo), Some("d".into()));
        assert!(q.pick(&rank).is_none());
    }

    #[test]
    fn a_photo_waiting_keeps_its_place_and_cancel_takes_it_off() {
        let mut q = Queue::default();
        assert!(q.enqueue(job("a", "c", 1)));
        assert!(!q.enqueue(job("a", "other", 9)), "already waiting");
        assert!(q.enqueue(job("b", "c", 2)));
        assert_eq!(q.len(), 2);
        assert!(q.cancel("a"));
        assert!(!q.cancel("a"));
        assert_eq!(q.pick(&|_| (Lane::Collection, 0)).map(|j| j.photo), Some("b".into()));
    }

    /// The whole chain on a real raw (a copy on E:, read only): STORYLIGHT_DEEP_RAW the raw, STORYLIGHT_DEEP_MODEL the model, STORYLIGHT_DEEP_OUT an
    /// empty folder on E: for the cache. Runs the worker's own `run_one` (the real engine, DirectML, the permit), checks the entry verifies, then
    /// the Tech Lead's colour check: the mean colour of flat dark patches, deep denoise on against off, per channel (LightCraft #2355 lost 6 to 9
    /// levels of red). Prints the numbers; a measurement: nobody has set a limit, so it only prints (the entry's hash is the one hard check).
    #[test]
    #[ignore = "GPU, DirectML model and a real raw on E:"]
    fn a_real_raw_goes_through_the_worker_and_keeps_the_dark_colours() {
        let _lock = export::engine_test_lock();
        let (raw_path, out_dir) = (PathBuf::from(std::env::var("STORYLIGHT_DEEP_RAW").expect("STORYLIGHT_DEEP_RAW")), PathBuf::from(std::env::var("STORYLIGHT_DEEP_OUT").expect("STORYLIGHT_DEEP_OUT")));
        let _redirect = storylight_ingest::localdata::redirect_local_data(out_dir);
        let model = model_path().expect("STORYLIGHT_DEEP_MODEL");
        let res = RefCell::new(Real::new());
        let cancel = CancelFlag::default();
        let t = Instant::now();
        let outcome = run_one(&res, &raw_path, model.clone(), &cancel, |d, total| {
            if d % 25 == 0 || d == total {
                eprintln!("tile {d}/{total} after {:.0} s", t.elapsed().as_secs_f32());
            }
            true
        })
        .expect("the run");
        assert_eq!(outcome, Outcome::Done);
        eprintln!("whole photo: {:.1} s", t.elapsed().as_secs_f32());
        let key = key_for(&raw_path).unwrap();
        let mut r = cache().open(&key).unwrap().expect("the entry");
        assert!(r.verify().unwrap(), "the entry's hash holds");
        let (w, h) = r.size();
        let (w, h) = (w as usize, h as usize);
        // dark, flat patches of the DEEP frame: 64 x 64 blocks, mean 0.002..0.03, small spread, away from the edges
        let mut found: Vec<(usize, usize, [f32; 3])> = Vec::new();
        for y0 in (0..h).step_by(512) {
            let rows = 512.min(h - y0);
            let d = r.read_rows(y0 as u32, rows as u32).unwrap();
            for by in (0..rows.saturating_sub(63)).step_by(64) {
                for bx in (0..w.saturating_sub(63)).step_by(64) {
                    let (mut sum, mut sq, mut ch) = (0.0f64, 0.0f64, [0.0f64; 3]);
                    for y in by..by + 64 {
                        for x in bx..bx + 64 {
                            let i = (y * w + x) * 3;
                            let l = ((d[i] + d[i + 1] + d[i + 2]) / 3.0) as f64;
                            sum += l;
                            sq += l * l;
                            for c in 0..3 {
                                ch[c] += d[i + c] as f64;
                            }
                        }
                    }
                    let n = 4096.0;
                    let (mean, sd) = (sum / n, (sq / n - (sum / n).powi(2)).max(0.0).sqrt());
                    let (gy, gx) = (y0 + by, bx);
                    if mean > 0.002 && mean < 0.03 && sd < 0.004 && gy >= 40 && gx >= 40 && gy + 104 <= h && gx + 104 <= w {
                        found.push((gx, gy, [(ch[0] / n) as f32, (ch[1] / n) as f32, (ch[2] / n) as f32]));
                    }
                }
            }
        }
        assert!(found.len() >= 8, "dark flat patches in the frame: {}", found.len());
        let step = (found.len() / 60).max(1);
        let picks: Vec<_> = found.iter().step_by(step).take(60).collect();
        // the same patches OFF: the demosaic of the raw, the model's input
        let decoded = Viewport::decode_raw(&raw_path, None, &cancel, false).unwrap();
        res.borrow_mut().begin(&raw_path, decoded, model, cancel.clone());
        let (mut off, mut on) = ([0.0f64; 3], [0.0f64; 3]);
        for (bx, by, deep) in &picks {
            let strip = res.borrow_mut().strip([*bx as u32 - 32, *by as u32 - 32, 128, 128]).unwrap();
            for y in 32..96 {
                for x in 32..96 {
                    for c in 0..3 {
                        off[c] += strip[(y * 128 + x) * 3 + c] as f64 / 4096.0 / picks.len() as f64;
                    }
                }
            }
            for c in 0..3 {
                on[c] += deep[c] as f64 / picks.len() as f64;
            }
        }
        let wb = res.borrow().vp.as_ref().unwrap().as_shot_wb().unwrap();
        let code = |v: f64, c: usize| 255.0 * oetf((v as f32 * wb[c]).clamp(0.0, 1.0)) as f64;
        eprintln!("{} dark flat patches; white balance {wb:?}", picks.len());
        for (c, name) in ["red", "green", "blue"].into_iter().enumerate() {
            eprintln!("{name}: off {:.5} on {:.5} (sensor units); codes off {:.2} on {:.2}, change {:+.2}", off[c], on[c], code(off[c], c), code(on[c], c), code(on[c], c) - code(off[c], c));
        }
        res.borrow_mut().end_photo();
    }

    /// #933 the mean restore on a real raw (Tech Lead's ruling): STORYLIGHT_DEEP_RAW (a copy on E:, read only), STORYLIGHT_DEEP_MODEL. For 60
    /// dark flat 64 x 64 patches chosen on the SIGNED mosaic (the model blind), a 512 tile around each is run through the model with no restore
    /// and with sigma 16, 32 and 64; per channel the remaining bias against the sensor's true mean (8-bit codes, after white balance and the sRGB curve),
    /// the blotchiness (the spread of the 32 x 32 block means over the patches) for the input, the model's answer and each restore, how many
    /// photosites the reference left out as hot, and a dark/bright edge's profile (a restore must not overshoot it by a code). Prints only.
    #[test]
    #[ignore = "GPU, DirectML model and a real raw on E:"]
    fn the_mean_restore_on_a_real_raw_bias_blotches_and_halo() {
        use storylight_vision::restore::{Mosaic, TileMap};
        let _lock = export::engine_test_lock();
        let raw_path = PathBuf::from(std::env::var("STORYLIGHT_DEEP_RAW").expect("STORYLIGHT_DEEP_RAW"));
        let model = model_path().expect("STORYLIGHT_DEEP_MODEL");
        let cancel = CancelFlag::default();
        let res = RefCell::new(Real::new());
        let decoded = Viewport::decode_raw(&raw_path, None, &cancel, false).unwrap();
        let (fw, fh) = decoded.frame_extent();
        let (fw, fh) = (fw as usize, fh as usize);
        res.borrow_mut().begin(&raw_path, decoded, model, cancel.clone());
        res.borrow_mut().strip([0, 0, 64, 64]).unwrap(); // makes the engine
        let wb = res.borrow().vp.as_ref().unwrap().as_shot_wb().unwrap();
        let code = |v: f64, c: usize| 255.0 * crate::deep_worker::tests::oetf((v as f32 * wb[c]).clamp(0.0, 1.0)) as f64;
        // the mosaic's own view (copied out of the borrow so the engine can be used meanwhile)
        let (m_data, m_w, m_h, black, inv, red, blue) = {
            let r = res.borrow();
            let m = r.decoded.as_ref().unwrap().signed_mosaic().expect("a plain Bayer raw");
            (m.0.to_vec(), m.1, m.2, m.3, m.4, m.5, m.6)
        };
        let mosaic = Mosaic { data: &m_data, w: m_w, h: m_h, black, inv_range: inv, red, blue };
        let all_mean = |x: usize, y: usize, w: usize, h: usize| (0..3).map(|c| mosaic.true_mean([x, y, w, h], c)).sum::<f64>() / 3.0;
        // patches: dark and flat, the tile around them inside the frame
        let mut found: Vec<(usize, usize)> = Vec::new();
        let mut edge: Option<(usize, usize)> = None;
        for by in (288..fh.saturating_sub(352)).step_by(64) {
            for bx in (288..fw.saturating_sub(352)).step_by(64) {
                let blocks: Vec<f64> = (0..64).map(|i| all_mean(bx + (i % 8) * 8, by + (i / 8) * 8, 8, 8)).collect();
                let mean = blocks.iter().sum::<f64>() / 64.0;
                let sd = (blocks.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / 64.0).sqrt();
                if mean > 0.002 && mean < 0.03 && sd < 0.004 {
                    found.push((bx, by));
                }
                // a dark/bright vertical edge: this patch dark, the one to its right at least 8x brighter and bright in absolute terms
                if edge.is_none() && mean < 0.01 && sd < 0.004 && bx + 128 <= fw {
                    let right = all_mean(bx + 64, by, 64, 64);
                    if right > 0.15 && right > 8.0 * mean.max(0.002) {
                        edge = Some((bx + 64, by));
                    }
                }
            }
        }
        assert!(found.len() >= 60, "dark flat patches: {}", found.len());
        let step = found.len() / 60;
        let picks: Vec<(usize, usize)> = found.iter().step_by(step).take(60).copied().collect();
        eprintln!("{} candidate patches, 60 used; white balance {wb:?}; edge at {edge:?}", found.len());
        let sigmas: [Option<f32>; 4] = [None, Some(16.0), Some(32.0), Some(64.0)];
        let names = ["no restore", "sigma 16", "sigma 32", "sigma 64"];
        // sums over the patches: [variant][channel] of the centre's mean, and the block means of each variant, plus the input's
        let mut centre = vec![[0.0f64; 3]; 4];
        let mut truth = [0.0f64; 3];
        let mut blocks_in: Vec<[f64; 3]> = Vec::new();
        let mut blocks_unfloored: Vec<[f64; 3]> = Vec::new();
        let mut blocks_v: Vec<Vec<[f64; 3]>> = vec![Vec::new(); 4];
        res.borrow_mut().hot_left_out = 0;
        for (bx, by) in &picks {
            let (x0, y0) = (bx + 32 - 256, by + 32 - 256);
            let tile = res.borrow_mut().strip([x0 as u32, y0 as u32, 512, 512]).unwrap();
            for c in 0..3 {
                truth[c] += mosaic.true_mean([*bx, *by, 64, 64], c) / picks.len() as f64;
            }
            let block_means = |t: &[f32]| -> Vec<[f64; 3]> {
                let mut out = Vec::new();
                for (qx, qy) in [(224usize, 224usize), (256, 224), (224, 256), (256, 256)] {
                    let mut s = [0.0f64; 3];
                    for y in qy..qy + 32 {
                        for x in qx..qx + 32 {
                            for c in 0..3 {
                                s[c] += t[(y * 512 + x) * 3 + c] as f64 / 1024.0;
                            }
                        }
                    }
                    out.push(s);
                }
                out
            };
            blocks_in.extend(block_means(&tile));
            // the same blocks off the SIGNED mosaic (no floor), centre 64 x 64 of the patch's tile, 32 x 32 photosites each, sensor units
            for (qx, qy) in [(224usize, 224usize), (256, 224), (224, 256), (256, 256)] {
                let (fx, fy) = (x0 + qx, y0 + qy);
                blocks_unfloored.push([mosaic.true_mean([fx, fy, 32, 32], 0), mosaic.true_mean([fx, fy, 32, 32], 1), mosaic.true_mean([fx, fy, 32, 32], 2)]);
            }
            for (k, sigma) in sigmas.iter().enumerate() {
                res.borrow_mut().restore_sigma = *sigma;
                res.borrow_mut().tile_origin(&TileMap { x0, y0, w: fw, rows: 512 });
                let out = res.borrow_mut().denoise(&tile).unwrap();
                let bm = block_means(&out);
                for b in &bm {
                    for c in 0..3 {
                        centre[k][c] += b[c] / 4.0 / picks.len() as f64;
                    }
                }
                blocks_v[k].extend(bm);
            }
        }
        let hot = res.borrow().hot_left_out;
        eprintln!("photosites left out as hot, over {} tiles x 3 sigmas: {hot}", picks.len());
        for (k, name) in names.iter().enumerate() {
            let line: Vec<String> = ["red", "green", "blue"]
                .iter()
                .enumerate()
                .map(|(c, n)| format!("{n} {:+.2}", code(centre[k][c], c) - code(truth[c], c)))
                .collect();
            eprintln!("bias against the sensor's true mean (codes): {name}: {}", line.join(", "));
        }
        let spread = |b: &[[f64; 3]], c: usize| {
            let m = b.iter().map(|x| x[c]).sum::<f64>() / b.len() as f64;
            (b.iter().map(|x| (x[c] - m).powi(2)).sum::<f64>() / b.len() as f64).sqrt()
        };
        let base: Vec<f64> = (0..3).map(|c| spread(&blocks_v[0], c)).collect();
        eprintln!("blotchiness (spread of {} 32x32 block means, sensor units x 1e-4): input {:.2}/{:.2}/{:.2}", blocks_in.len(), spread(&blocks_in, 0) * 1e4, spread(&blocks_in, 1) * 1e4, spread(&blocks_in, 2) * 1e4);
        // the input above is the FLOORED strip, which squeezes the negative noise of a dark channel (most of all blue): the unfloored figure is
        // the sensor's own, the one a restored output should be compared with (Tech Lead 2026-11-22)
        eprintln!("  UNFLOORED input (the sensor's own, 32x32 photosites): {:.2}/{:.2}/{:.2}", spread(&blocks_unfloored, 0) * 1e4, spread(&blocks_unfloored, 1) * 1e4, spread(&blocks_unfloored, 2) * 1e4);
        for (k, name) in names.iter().enumerate() {
            let s: Vec<f64> = (0..3).map(|c| spread(&blocks_v[k], c)).collect();
            eprintln!("  {name}: {:.2}/{:.2}/{:.2}  (against the model's own: {:+.1}% / {:+.1}% / {:+.1}%)", s[0] * 1e4, s[1] * 1e4, s[2] * 1e4, 100.0 * (s[0] / base[0] - 1.0), 100.0 * (s[1] / base[1] - 1.0), 100.0 * (s[2] / base[2] - 1.0));
        }
        // the edge: a 1-D profile across it, the restore against the model's own answer, green channel in codes
        if let Some((ex, ey)) = edge {
            let (x0, y0) = (ex.saturating_sub(256).min(fw - 512), (ey + 32).saturating_sub(256).min(fh - 512));
            let tile = res.borrow_mut().strip([x0 as u32, y0 as u32, 512, 512]).unwrap();
            let profile = |t: &[f32]| -> Vec<f64> { (0..512).map(|x| (200..264).map(|y| t[(y * 512 + x) * 3 + 1] as f64).sum::<f64>() / 64.0).collect() };
            let mut plain = Vec::new();
            for sigma in sigmas {
                res.borrow_mut().restore_sigma = sigma;
                res.borrow_mut().tile_origin(&TileMap { x0, y0, w: fw, rows: 512 });
                let out = res.borrow_mut().denoise(&tile).unwrap();
                let p = profile(&out);
                if sigma.is_none() {
                    plain = p;
                    continue;
                }
                let (lo, hi) = (plain.iter().copied().fold(f64::MAX, f64::min), plain.iter().copied().fold(f64::MIN, f64::max));
                let over_env = p.iter().map(|v| (code(*v - hi, 1) + 0.0).max(code(lo - *v, 1))).fold(0.0f64, f64::max);
                let near: f64 = (0..512).filter(|x| (*x as isize - (ex - x0) as isize).abs() < 48).map(|x| (code(p[x].max(0.0), 1) - code(plain[x].max(0.0), 1)).abs()).fold(0.0, f64::max);
                let far: f64 = (0..512).filter(|x| (*x as isize - (ex - x0) as isize).abs() > 128).map(|x| (code(p[x].max(0.0), 1) - code(plain[x].max(0.0), 1)).abs()).fold(0.0, f64::max);
                let overshoot = (0..512)
                    .map(|x| {
                        let (a, b) = (code(p[x].max(0.0), 1), code(plain[x].max(0.0), 1));
                        let d = (a - b).abs();
                        if (ex as isize - x0 as isize - x as isize).abs() < 48 { d } else { 0.0 }
                    })
                    .fold(0.0, f64::max);
                eprintln!("edge at x {ex}, y {ey} (green, codes): sigma {:?}: the restore moves the profile by at most {near:.2} within 48 px of the edge, {far:.2} beyond 128 px; past the model's own envelope {over_env:.2}; local max change {overshoot:.2}", sigma.unwrap());
            }
        } else {
            eprintln!("no dark/bright vertical edge found in this frame");
        }
        res.borrow_mut().end_photo();
    }

    pub(super) fn oetf(l: f32) -> f32 {
        storylight_vision::scunet::oetf(l)
    }

    #[test]
    fn health_maps_to_what_a_running_photo_does() {
        for front in [false, true] {
            assert_eq!(pressure_of(Band::Green, false, front), Pressure::Clear);
            assert_eq!(pressure_of(Band::Yellow, false, front), Pressure::Clear);
            assert_eq!(pressure_of(Band::Unknown, false, front), Pressure::Clear);
            assert_eq!(pressure_of(Band::Orange, false, front), Pressure::Orange);
            assert_eq!(pressure_of(Band::Green, true, front), Pressure::Red, "a full disk pauses like Red");
            assert_eq!(pressure_of(Band::Red, true, front), Pressure::Red, "and stops the photo in front too");
        }
        assert_eq!(pressure_of(Band::Red, false, false), Pressure::Red);
        assert_eq!(pressure_of(Band::Red, false, true), Pressure::Orange, "the photo in front goes on at Orange's pace");
    }

    /// #1005: the thread that blocks on a GPU permit runs at normal while it holds it (`normal_while_held` before the acquire, dropped after the permit).
    #[test]
    fn the_deep_denoise_thread_is_normal_while_it_holds_the_gpu_permit() {
        let src = include_str!("deep_worker.rs").replace("\r\n", "\n");
        let at = src.find("normal_while_held()").expect("the holder is raised");
        let acquire = src.find("acquire_as(").expect("takes a permit");
        assert!(at < acquire, "raised before it asks for the permit, so a lowest thread is never switched out right after getting it");
        let tail = &src[acquire..];
        assert!(tail.find("drop(permit)").unwrap() < tail.find("drop(raised)").unwrap(), "the permit goes first, then the thread is lowered");
    }
}
