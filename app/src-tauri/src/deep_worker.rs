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
    if std::thread::Builder::new().name("deep-denoise".into()).spawn(worker).is_err() {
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
}

impl Real {
    pub fn new() -> Self {
        Real { path: PathBuf::new(), model: None, cancel: CancelFlag::default(), decoded: None, vp: None, den: None }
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
            let raw = match self.decoded.take() {
                Some(r) => r,
                None => Viewport::decode_raw(&self.path, None, &self.cancel, false)?, // after a Red pause: the raw again (not held through it)
            };
            let loaded = vp.load_decoded(&raw);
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
        let permit = tauri::async_runtime::block_on(tasks::acquire_as(tasks::Resource::GpuDecode, "deep-denoise", Some(&path)));
        let out = self.vp.as_ref().expect("engine made").demosaic_strip(rect);
        drop(permit);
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
        den.denoise_tile(tile)
    }

    fn release(&mut self) {
        self.den = None;
        self.decoded = None;
        if let Some(vp) = self.vp.take() {
            export::park_engine(vp);
        }
    }
}

/// The cache key of a photo as it is now (path, modified time, size, model).
pub fn key_for(path: &Path) -> Result<String> {
    let md = std::fs::metadata(path)?;
    Ok(cache_key(&path.to_string_lossy(), md.modified()?, md.len(), MODEL_VERSION))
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
        let (mut off, mut offu, mut on) = ([0.0f64; 3], [0.0f64; 3], [0.0f64; 3]);
        for (bx, by, deep) in &picks {
            let strip = res.borrow_mut().strip([*bx as u32 - 32, *by as u32 - 32, 128, 128]).unwrap();
            let unfloored = res.borrow().vp.as_ref().unwrap().demosaic_strip_unfloored([*bx as u32 - 32, *by as u32 - 32, 128, 128]).unwrap();
            for y in 32..96 {
                for x in 32..96 {
                    for c in 0..3 {
                        off[c] += strip[(y * 128 + x) * 3 + c] as f64 / 4096.0 / picks.len() as f64;
                        offu[c] += unfloored[(y * 128 + x) * 3 + c] as f64 / 4096.0 / picks.len() as f64;
                    }
                }
            }
            for c in 0..3 {
                on[c] += deep[c] as f64 / picks.len() as f64;
            }
        }
        let wb = res.borrow().vp.as_ref().unwrap().as_shot_wb().unwrap();
        let code = |v: f64, c: usize| 255.0 * crate::deep_worker::tests::oetf((v as f32 * wb[c]).clamp(0.0, 1.0)) as f64;
        eprintln!("{} dark flat patches; white balance {wb:?}", picks.len());
        for (c, name) in ["red", "green", "blue"].into_iter().enumerate() {
            eprintln!(
                "{name}: sensor units: off floored {:.5}, off UNFLOORED {:.5}, on {:.5}; codes: off floored {:.2}, off unfloored {:.2}, on {:.2}; on - unfloored {:+.2}, on - floored {:+.2}",
                off[c], offu[c], on[c], code(off[c], c), code(offu[c], c), code(on[c], c), code(on[c], c) - code(offu[c], c), code(on[c], c) - code(off[c], c)
            );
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
}
