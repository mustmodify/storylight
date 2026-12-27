//! Export: the developed photo, full size, as a JPEG file (docs/design/export.md).
//!
//! The picture is drawn by the Develop pipeline itself, tile by tile, on an offscreen viewport
//! of its own (`Viewport::new_offscreen`): never Develop's window viewport, which the render
//! thread owns. That viewport's device takes about a second to make, so one is kept for
//! [`IDLE`] after an export and dropped then; the photo it held is unloaded as soon as the
//! export ends, so an idle engine costs a few MB of the graphics memory, not the 400 MB an
//! export of a 45 MP raw holds while it runs.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use storylight_catalog::Catalog;
use storylight_ingest::export_file::{encode_jpeg, write_new, ExportMeta};
use storylight_pipeline::{CancelFlag, Cancelled, Decoded, Viewport, EXPORT_TILE_MARGIN};

/// Pixels on a side of a tile (an export of 45 MP is 12 of them: measured 0.6 s in all, the
/// slowest tile 0.19 s, so far from the driver's 2 s limit).
const TILE: u32 = 2048;

/// How long the offscreen viewport is kept after an export.
const IDLE: Duration = Duration::from_secs(10 * 60);

/// JPEG quality: 100, JW's answer to item 143 (docs/design/export.md section 6). Not a setting.
pub const JPEG_QUALITY: u8 = 100;

/// What the user is told when the graphics device cannot be made.
const NO_GRAPHICS: &str = "Not enough graphics memory to export while Develop is open";

struct Parked {
    vp: Viewport,
    since: Instant,
}

static ENGINE: Mutex<Option<Parked>> = Mutex::new(None);
/// How many offscreen engines this process has made (#996: the target is one a session).
static ENGINES_MADE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// #996: the ONE gate on the offscreen engine. At most one engine exists; whoever has it in hand is named here, and a second taker waits
/// (on its own thread, never longer than [`GATE_WAIT_CAP`]) instead of making another device (0.7-2.3 s each, JW 12-13: five in 25 minutes).
struct Gate {
    /// Who has the engine in hand: the thread and what it is doing.
    held: Option<(std::thread::ThreadId, &'static str)>,
    /// Which take this is, so a guard given up on ([`abandon_engine_of`]) knows the gate is no longer its own.
    token: u64,
    /// The holder has had it so long that it may never give it back (#1165): a waiter that runs out of patience
    /// makes an extra engine instead of failing.
    suspect: bool,
}
static GATE: Mutex<Gate> = Mutex::new(Gate { held: None, token: 0, suspect: false });
static GATE_FREE: Condvar = Condvar::new();
/// A taker that has waited this long gets a plain "busy" error, never an endless wait.
const GATE_WAIT_CAP: Duration = Duration::from_secs(30);
/// The shared command lane (every bus command is served by one thread, "lane:...") must not stall behind a long holder: flag presses and undo wait
/// behind it. A lane taker (Auto on up to 3 photos, the WB eyedropper, a look match) waits this long, then gets an EXTRA engine that is dropped, not
/// parked, when it is done, so the steady state stays one.
#[cfg(not(test))]
const LANE_PATIENCE: Duration = Duration::from_secs(3);
#[cfg(test)]
const LANE_PATIENCE: Duration = Duration::from_millis(400);
/// What JW is waiting on in front of him (Develop's 1:1 window, Auto on the open photo: place 1) waits this long for the engine, then gets an extra one
/// (#996 step 2c: "two only when JW is waiting"). Anything else waits for the gate up to [`GATE_WAIT_CAP`].
#[cfg(not(test))]
const PLACE1_PATIENCE: Duration = Duration::from_secs(1);
#[cfg(test)]
const PLACE1_PATIENCE: Duration = Duration::from_millis(300);
/// A wait for the gate over this is a log line naming the waiter and the holder.
const GATE_LOG_MS: u128 = 100;

/// The offscreen engine in a taker's hands. It derefs to the [`Viewport`]; when it is dropped, whatever the way out (an error, a panic, a
/// cancel), the engine is parked again and the gate opens, so a taker can never leave it shut.
pub(crate) struct EngineGuard {
    vp: Option<Viewport>,
    /// Whether this guard holds the gate. A lane taker that ran out of patience holds an extra engine and not the gate.
    owns: bool,
    /// The gate's token when it was taken (0 for an extra engine).
    token: u64,
    /// Says so in the log if the engine is not given back (#1165).
    watch: Option<crate::draw_watch::Held>,
}

impl std::ops::Deref for EngineGuard {
    type Target = Viewport;
    fn deref(&self) -> &Viewport {
        self.vp.as_ref().expect("an engine in hand")
    }
}
impl std::ops::DerefMut for EngineGuard {
    fn deref_mut(&mut self) -> &mut Viewport {
        self.vp.as_mut().expect("an engine in hand")
    }
}
impl Drop for EngineGuard {
    fn drop(&mut self) {
        self.watch = None;
        let mine = self.still_mine();
        match self.vp.take() {
            Some(vp) if mine => park(vp),
            Some(vp) if self.owns => dropped("it was given up on: its draw did not come back in time (#1165)", &vp),
            Some(vp) => dropped("an extra engine made beside the held one, for a taker that could not wait", &vp),
            None => {}
        }
        if mine {
            open_gate();
        }
    }
}
impl EngineGuard {
    /// Whether the gate is still held by this take.
    fn still_mine(&self) -> bool {
        self.owns && {
            let g = GATE.lock().unwrap_or_else(|e| e.into_inner());
            g.held.is_some() && g.token == self.token
        }
    }

    /// Hand the engine, still holding the photo `key`, to the window's keeper (full-view's next window reuses it); then the gate opens.
    fn keep_for_window(mut self, key: String) {
        let mine = self.still_mine();
        if let Some(vp) = self.vp.take() {
            if mine {
                keep_window_engine(key, vp);
            } else {
                dropped("an extra engine made beside the held one, for a taker that could not wait", &vp);
            }
        }
    }
}

/// The draw on `thread` may never come back (#1165): waiters stop counting on getting the engine from it.
pub(crate) fn suspect_engine_of(thread: std::thread::ThreadId) {
    let mut g = GATE.lock().unwrap_or_else(|e| e.into_inner());
    if g.held.is_some_and(|h| h.0 == thread) {
        g.suspect = true;
    }
}

/// Give up on the draw on `thread` (#1165): if it holds the engine, the gate opens and the next taker makes a new one.
/// The thread keeps its engine and drops it if it ever comes back. True when it held the engine.
pub(crate) fn abandon_engine_of(thread: std::thread::ThreadId) -> bool {
    let mut g = GATE.lock().unwrap_or_else(|e| e.into_inner());
    if !g.held.is_some_and(|h| h.0 == thread) {
        return false;
    }
    g.held = None;
    g.suspect = false;
    drop(g);
    GATE_FREE.notify_all();
    true
}

fn open_gate() {
    GATE.lock().unwrap_or_else(|e| e.into_inner()).held = None;
    GATE_FREE.notify_one();
}

/// Wait for the engine to be free, then be its holder. A taker that already holds it on this thread (Auto Texture inside Auto, an export inside a
/// render) would wait on itself forever, so it is refused by name instead. A wait over [`GATE_LOG_MS`] is logged with both names.
fn acquire(kind: &'static str) -> Result<Option<u64>, String> {
    let me = std::thread::current().id();
    let t = Instant::now();
    let mut g = GATE.lock().unwrap_or_else(|e| e.into_inner());
    let mut last_holder = "";
    let lane = std::thread::current().name().is_some_and(|n| n.starts_with("lane:"));
    // JW is waiting on place-1 work (the 1:1 window, Auto on the open photo) and the command lane serves everyone: neither waits long for a holder
    let place1 = matches!(kind, "window" | "Auto");
    let patience = if place1 { PLACE1_PATIENCE } else if lane { LANE_PATIENCE } else { GATE_WAIT_CAP };
    let on_lane = lane;
    let lane = lane || place1; // both fall back to an extra engine instead of an error
    loop {
        match g.held {
            None => break,
            Some((owner, held_kind)) => {
                if owner == me {
                    return Err(format!("the graphics engine is already held by {held_kind} on this thread; {kind} asked for it again (a nested take would wait on itself)"));
                }
                last_holder = held_kind;
                let Some(left) = patience.checked_sub(t.elapsed()) else {
                    if lane || g.suspect {
                        crate::applog::sys(&format!("offscreen engine: {kind}{} waited {} ms for {held_kind} and makes an extra engine rather than make JW wait", if on_lane { " (on the command lane)" } else { "" }, t.elapsed().as_millis()));
                        return Ok(None);
                    }
                    crate::applog::sys(&format!("offscreen engine: {kind} gave up after {} s waiting for {held_kind}", GATE_WAIT_CAP.as_secs()));
                    // #1172: a picture on screen is not an export, and memory is not the reason
                    if std::thread::current().name() == Some(crate::draw_watch::DRAW_THREAD) {
                        return Err("the graphics engine is busy with another picture".to_string());
                    }
                    return Err(format!("{NO_GRAPHICS}: the graphics engine is busy with {held_kind}"));
                };
                g = GATE_FREE.wait_timeout(g, left).unwrap_or_else(|e| e.into_inner()).0;
            }
        }
    }
    g.held = Some((me, kind));
    g.token += 1;
    g.suspect = false;
    let token = g.token;
    drop(g);
    let waited = t.elapsed();
    if waited.as_millis() >= GATE_LOG_MS {
        crate::applog::sys(&format!("offscreen engine: {kind} waited {} ms for {last_holder}", waited.as_millis()));
    }
    Ok(Some(token))
}

/// MB the engine's device holds, for the log ("?" when the driver does not say).
fn held_mb(vp: &Viewport) -> String {
    vp.gpu_memory_bytes().map_or("?".to_string(), |b| format!("{}", b / (1024 * 1024)))
}

/// An engine goes: the reason and what it held, in the log (#996).
fn dropped(why: &str, vp: &Viewport) {
    crate::applog::sys(&format!("offscreen engine dropped: {why} (held {} MB)", held_mb(vp)));
}

/// The health tick says graphics memory is nearly full (Red): a parked or kept engine gives way (the next taker remakes one, once). An engine in
/// a taker's hands is not touched. Logged with the MB it held.
pub(crate) fn drop_engines_for_pressure() {
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    let mut parked = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = kept.take() {
        KEPT_GEN.fetch_add(1, SeqCst);
        dropped("graphics memory is nearly full; the window's engine and its photo go", &k.vp);
    }
    if let Some(p) = parked.take() {
        dropped("graphics memory is nearly full", &p.vp);
    }
}
static REAPER: AtomicBool = AtomicBool::new(false);

/// How long full-view's window engine keeps its photo after the last window it drew.
const KEEP: Duration = Duration::from_secs(30);

/// The engine of full-view's windows (#636), still holding the photo it drew: the sensor plane on
/// the GPU with the edit applied, so the next window of the same photo (a pan, a deeper zoom) is
/// one draw, not a raw decode and an upload (0.7 s each on a 45 MP R5). One at a time, and the
/// only place a photo stays loaded: [`take_engine`] takes it over for anything else, a window of
/// another photo or an edit that changed reloads it, [`release_window_engine`] and [`KEEP`] drop
/// the photo, and the engine then parks like any other.
struct Kept {
    /// The photo and the edit it was loaded with.
    key: String,
    vp: Viewport,
    since: Instant,
}

static KEPT: Mutex<Option<Kept>> = Mutex::new(None);
static KEPT_REAPER: AtomicBool = AtomicBool::new(false);
/// Bumped by each release: a window drawn across one is not kept (its photo was let go of).
static KEPT_GEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// How many photos have been loaded into the window engine (for the tests).
#[cfg(test)]
pub(crate) static WINDOW_LOADS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// #826: who touched the process-wide engine, newest last: (thread name, what, ms since the first), for a failing test to print.
#[cfg(test)]
static TRACE: Mutex<Vec<String>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(crate) fn trace(what: &str) {
    static T0: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let ms = T0.get_or_init(Instant::now).elapsed().as_millis();
    let name = std::thread::current().name().unwrap_or("?").to_string();
    let mut t = TRACE.lock().unwrap_or_else(|e| e.into_inner());
    t.push(format!("{ms:>7} ms  {name}: {what}"));
    if t.len() > 200 {
        t.remove(0);
    }
}

/// The last `n` entries of [`trace`], joined.
#[cfg(test)]
pub(crate) fn trace_tail(n: usize) -> String {
    let t = TRACE.lock().unwrap_or_else(|e| e.into_inner());
    t[t.len().saturating_sub(n)..].join("\n")
}

/// Full-view moved to another photo or closed: let go of the window engine's photo (its memory
/// is the 400 MB a 45 MP raw holds). The engine itself parks, as after an export.
pub fn release_window_engine() {
    #[cfg(test)]
    trace("release_window_engine");
    KEPT_GEN.fetch_add(1, SeqCst);
    // KEPT stays locked while the engine moves to the parked slot, so a taker never finds both empty and makes another (#996)
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(k) = kept.take() {
        park(k.vp);
    }
}

/// Keep `vp` (holding the photo `key`) for the next window, and make sure something lets go of
/// it once nobody has asked for [`KEEP`].
fn keep_window_engine(key: String, vp: Viewport) {
    #[cfg(test)]
    trace("keep_window_engine");
    *KEPT.lock().unwrap_or_else(|e| e.into_inner()) = Some(Kept { key, vp, since: Instant::now() });
    if !KEPT_REAPER.swap(true, SeqCst) {
        let _ = crate::spawn::spawn_named("window-engine-idle", crate::spawn::Kind::Place(crate::spawn::Place::Upkeep), crate::spawn::Prio::Normal, || loop {
            std::thread::sleep(Duration::from_secs(5));
            let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
            match kept.as_ref() {
                Some(k) if k.since.elapsed() >= KEEP => {
                    let k = kept.take().expect("checked above");
                    KEPT_REAPER.store(false, SeqCst);
                    park(k.vp); // under the KEPT lock, as release_window_engine does
                    return;
                }
                Some(_) => {}
                None => {
                    KEPT_REAPER.store(false, SeqCst);
                    return;
                }
            }
        });
    }
}

/// The offscreen engine: the parked one, else a new one, once nobody else has it in hand (#996). `kind` names the taker in the log. A failure
/// is a plain message, never a panic, and never a fall back to Develop's device. Give it back by dropping the guard.
fn take_engine(kind: &'static str) -> Result<EngineGuard, String> {
    take_for(kind, None).map(|(g, _)| g)
}

/// [`take_engine`] for a window of the photo `key`: when the window engine still holds that photo (same edit) it comes back untouched and the
/// answer is true; else the engine comes back cleared.
fn take_for(kind: &'static str, key: Option<&str>) -> Result<(EngineGuard, bool), String> {
    #[cfg(test)]
    assert_engine_lock_held();
    #[cfg(test)]
    trace("take_engine");
    crate::draw_watch::stage("waiting for the graphics engine");
    let taken = acquire(kind)?;
    let owns = taken.is_some();
    // opens the gate again on any way out below
    let mut guard = EngineGuard { vp: None, owns, token: taken.unwrap_or(0), watch: crate::draw_watch::held(kind) };
    crate::draw_watch::stage("making the graphics engine");
    // both slots under both locks (KEPT first, as everywhere): a move from one to the other cannot be seen half done
    let (kept, parked) = if !owns {
        (None, None) // an extra engine: the held one stays where it is
    } else {
        let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
        let mut parked = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
        (kept.take(), parked.take())
    };
    let mut found: Option<(Viewport, bool)> = None;
    if let Some(k) = kept {
        if k.vp.lost().is_some() {
            dropped("lost", &k.vp);
        } else {
            let same = key == Some(k.key.as_str());
            let mut vp = k.vp;
            if !same {
                vp.clear(); // the window engine's device is reused rather than a second one made beside it: its photo goes
            }
            found = Some((vp, same));
        }
    }
    if let Some(p) = parked {
        if found.is_some() {
            dropped("a second engine existed (it should not)", &p.vp);
        } else if p.vp.lost().is_some() {
            dropped("lost", &p.vp);
        } else {
            found = Some((p.vp, false));
        }
    }
    if let Some((vp, same)) = found {
        guard.vp = Some(vp);
        return Ok((guard, same));
    }
    // A second graphics engine: its whole making is logged under its own name, so it is not mistaken for the window's viewport init (#996).
    let t = Instant::now();
    let made = std::panic::catch_unwind(|| Viewport::new_offscreen(TILE, TILE, wgpu_rgba8()));
    match made {
        Ok(Ok(vp)) => {
            let n = ENGINES_MADE.fetch_add(1, SeqCst) + 1;
            crate::applog::sys(&format!("{} · made for {kind}, number {n} this session", engine_made_line(&vp.init_stages, vp.init_total_ms)));
            crate::applog::perf("offscreen engine (a second wgpu device)", t.elapsed().as_secs_f64() * 1000.0, ENGINE_INIT_BUDGET_MS);
            guard.vp = Some(vp);
            Ok((guard, false))
        }
        Ok(Err(e)) => Err(format!("{NO_GRAPHICS} ({e:#})")),
        Err(_) => Err(format!("{NO_GRAPHICS} (the graphics driver failed)")),
    }
}

/// Over this a second engine's making is a warning in the log: #996's step 1 says under 0.5 s needs no parked engine.
const ENGINE_INIT_BUDGET_MS: f64 = 500.0;

/// The log line for a second engine's making: its stages as the window's viewport init reports them, under its own name (#996).
fn engine_made_line(stages: &[storylight_pipeline::InitStage], total_ms: f64) -> String {
    let line = storylight_pipeline::init_report(stages, total_ms);
    format!("offscreen engine · {}", line.strip_prefix("viewport init: ").unwrap_or(&line))
}

/// The deep-denoise task's engine (#933): the parked one or a new one, exactly as an export takes it. Give it back by dropping the guard.
pub(crate) fn engine_for_task() -> Result<EngineGuard, String> {
    take_engine("trained denoise")
}

/// The demosaic of an export that is drawn at full size (every one over [`FIT_MAX`], and, when the person chose High quality (#1066), a raw's under it): Settings > Image quality's
/// choice for exports, whatever the size asked for (#1001). Until then (#711) a size under the frame's own was pinned to Malvar-He-Cutler so
/// that it "came out as it always did", and that band kept MHC's green and cyan rims round small bright lights; JW's answer 238 moved it to
/// RCD with the rest. `frame` is the full frame's size once the photo is loaded.
fn full_draw_demosaic(rcd: bool, _long_edge: Option<u32>, _frame: Option<(u32, u32)>) -> storylight_pipeline::DemosaicMethod {
    demosaic_for(rcd)
}

/// Does this edit make the fit draw reach the full-size demosaic window? A crop (or a straighten, which crops in effect) magnifies the working image
/// at fit sizes; an uncropped photo is drawn from the working image and never reads the demosaic. Decides whether the rendered key carries the setting.
pub(crate) fn fit_reaches_the_demosaic(edit: &crate::DevelopEdit) -> bool {
    edit.crop_left > 0.0 || edit.crop_top > 0.0 || edit.crop_right > 0.0 || edit.crop_bottom > 0.0 || edit.straighten != 0.0
}

/// The demosaic a 100% window or a full-size export uses when its setting is `on` (#711).
fn demosaic_for(on: bool) -> storylight_pipeline::DemosaicMethod {
    if on {
        storylight_pipeline::DemosaicMethod::Rcd
    } else {
        storylight_pipeline::DemosaicMethod::Mhc
    }
}

/// 8-bit RGBA, what an 8-bit export draws into (Phase 2's 16-bit TIFF passes another).
fn wgpu_rgba8() -> storylight_pipeline::TextureFormat {
    storylight_pipeline::TextureFormat::Rgba8Unorm
}

/// Put the viewport back with no photo in it, and make sure something will drop it.
fn park(mut vp: Viewport) {
    #[cfg(test)]
    trace("park");
    if vp.lost().is_some() {
        return; // a lost device is not worth keeping
    }
    // an overlay drawn for one call (a mask shown red or as its alpha) must not stay on for the next render of this engine
    vp.show_mask(0);
    vp.mask_overlay_style = 0;
    vp.clear();
    crate::applog::sys(&format!("offscreen engine parked (holds {} MB)", held_mb(&vp)));
    if let Some(old) = ENGINE.lock().unwrap_or_else(|e| e.into_inner()).replace(Parked { vp, since: Instant::now() }) {
        dropped("overwritten by another engine being parked (it should not happen)", &old.vp);
    }
    if !REAPER.swap(true, SeqCst) {
        let _ = crate::spawn::spawn_named("export-engine-idle", crate::spawn::Kind::Place(crate::spawn::Place::Upkeep), crate::spawn::Prio::Normal, || loop {
            std::thread::sleep(Duration::from_secs(30));
            let mut engine = ENGINE.lock().unwrap_or_else(|e| e.into_inner());
            match engine.as_ref() {
                Some(p) if p.since.elapsed() >= IDLE => {
                    if let Some(p) = engine.take() {
                        dropped("idle for 10 minutes", &p.vp);
                    }
                    REAPER.store(false, SeqCst);
                    return;
                }
                Some(_) => {}
                None => {
                    REAPER.store(false, SeqCst);
                    return;
                }
            }
        });
    }
}

/// Every test that takes or parks the process-wide engine (an export, or `gpu_or_skip`, or a
/// render through them) holds this for its whole run, so they run one at a time: another test's
/// export empties `ENGINE` while it runs, and `engine_parked()` would read that (#609).
///
/// It is STRUCTURAL (#889): `take_engine` (test builds) refuses, with a panic naming the test, a test thread that does not hold it, so a new
/// GPU test cannot forget it (#609's five forgetters were found by hand, #888). It is re-entrant: a thread that holds it and asks again (a helper
/// of a test that already holds it) is let through, and only the outermost guard locks and unlocks.
#[cfg(test)]
pub(crate) fn engine_test_lock() -> EngineTestGuard {
    let depth = LOCK_DEPTH.with(|d| d.get());
    let guard = if depth == 0 {
        let g = ENGINE_TEST.lock().unwrap_or_else(|e| e.into_inner());
        LOCK_HELD.store(true, SeqCst);
        Some(g)
    } else {
        None
    };
    LOCK_DEPTH.with(|d| d.set(depth + 1));
    EngineTestGuard { _lock: guard }
}

#[cfg(test)]
static ENGINE_TEST: Mutex<()> = Mutex::new(());
/// Some test holds [`ENGINE_TEST`] now (a helper thread of that test takes the engine under it).
#[cfg(test)]
static LOCK_HELD: AtomicBool = AtomicBool::new(false);
#[cfg(test)]
thread_local! {
    /// How many [`engine_test_lock`] guards this thread holds.
    static LOCK_DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The hold [`engine_test_lock`] gives; the outermost one releases the lock when it drops.
#[cfg(test)]
pub(crate) struct EngineTestGuard {
    _lock: Option<std::sync::MutexGuard<'static, ()>>,
}

#[cfg(test)]
impl Drop for EngineTestGuard {
    fn drop(&mut self) {
        let depth = LOCK_DEPTH.with(|d| {
            d.set(d.get() - 1);
            d.get()
        });
        if depth == 0 {
            LOCK_HELD.store(false, SeqCst); // before `_lock` drops (a field drops after this)
        }
    }
}

/// `take_engine`'s check in test builds (#889): a test thread (its name is the test's path, with a `::`) must hold [`engine_test_lock`] itself;
/// any other thread (a pool or job thread a test started) is let through while some test holds it, and refused when none does.
#[cfg(test)]
fn assert_engine_lock_held() {
    let me = std::thread::current();
    let name = me.name().unwrap_or("(unnamed)");
    let is_test = name.contains("::");
    let ok = if is_test { LOCK_DEPTH.with(|d| d.get()) > 0 } else { LOCK_HELD.load(SeqCst) };
    if !ok {
        panic!(
            "the GPU engine is taken by {} `{name}` without engine_test_lock (#609, #889): the process-wide engine is shared, so take `let _own = crate::export::engine_test_lock();` at the top of the test (or of the test that starts this thread)
{}",
            if is_test { "the test" } else { "a thread of no test, or of a test that does not hold the lock:" },
            std::backtrace::Backtrace::force_capture()
        );
    }
}

/// Whether the parked viewport exists (for the tests).
#[cfg(test)]
fn engine_parked() -> bool {
    ENGINE.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// Whether the window engine holds a photo (for the tests).
#[cfg(test)]
pub(crate) fn window_engine_kept() -> bool {
    KEPT.lock().unwrap_or_else(|e| e.into_inner()).is_some()
}

/// A photo exported.
#[derive(Debug)]
pub struct Exported {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub bytes: usize,
    pub tiles: usize,
}

/// Why an export did not produce a file.
#[derive(Debug)]
pub enum Failure {
    /// Stopped on request. Nothing was written.
    Cancelled,
    Failed(String),
}

impl Failure {
    pub fn message(&self) -> String {
        match self {
            Failure::Cancelled => "cancelled".into(),
            Failure::Failed(m) => m.clone(),
        }
    }
}

fn failed<E: std::fmt::Display>(e: E) -> Failure {
    Failure::Failed(e.to_string())
}

/// The file's name without its extension, spelled as the disk has it: the catalog keys paths in
/// lower case, and an export named `img_0001.jpg` for `IMG_0001.CR3` would not be the file the
/// photographer expects.
fn file_stem_as_stored(src: &str) -> String {
    let real = std::fs::canonicalize(src).ok();
    let p = real.as_deref().unwrap_or(Path::new(src));
    p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "photo".into())
}

/// A long edge up to this is drawn in one pass from the working image (Develop's fit view); a
/// bigger one, or none, goes through the full-resolution tiles. The working image is half the
/// sensor: 4096 for a 45 MP R5.
pub(crate) const FIT_MAX: u32 = 4096;

/// Does this draw go through the full-size tiles (and so take the RCD setting, then shrink)? One decision for every band (#1066): a size over
/// [`FIT_MAX`] or no size always does; below it, only the quality step `full_size_draw` ([`crate::export_quality`]) does, for a raw, when the person
/// chose High quality. Every other draw (Develop's fit view, stills, rendered://, frame_render, the histogram) and every export with the choice off
/// keeps the one pass up to [`FIT_MAX`], as before.
pub(crate) fn draws_full_size(high_quality: bool, raw: bool, long_edge: Option<u32>) -> bool {
    long_edge.is_none_or(|le| le > FIT_MAX) || (high_quality && raw)
}

/// A photo developed: its pixels and what goes into the file besides them.
pub struct Developed {
    pub image: storylight_pipeline::ExportImage,
    pub meta: ExportMeta,
}

/// Develop `src` with its stored edit (the defaults when it has none), as Develop shows it:
/// at full size through the tiles when `long_edge` is None, else shrunk to fit that many pixels
/// on its long side (never enlarged). Up to [`FIT_MAX`] the picture is drawn from the working
/// image in one pass (about a Develop frame), except a raw exported with High quality on (#1066: [`draws_full_size`]); a longer edge takes the tiles and is shrunk
/// afterwards. `progress` is asked before each tile with (done, in all) and says whether to go
/// on; `cancel` stops a raw decode at its next stop point.
pub fn develop_photo(
    cat: &Catalog,
    src: &str,
    long_edge: Option<u32>,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Developed, Failure> {
    develop_photo_as(cat, src, long_edge, cancel, progress, true)
}

/// [`develop_photo`], with the stored edit left off when `with_edit` is false: the photo as an
/// untouched one of its kind (a raw gets its capture sharpening and colour noise reduction), for
/// a before/after (`histogram_get`, #623).
pub fn develop_photo_as(
    cat: &Catalog,
    src: &str,
    long_edge: Option<u32>,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(usize, usize) -> bool,
    with_edit: bool,
) -> Result<Developed, Failure> {
    let how = if with_edit { crate::deep_export::Use::IfReady } else { crate::deep_export::Use::Off };
    develop_photo_edit(cat, src, long_edge, cancel, progress, if with_edit { None } else { Some(Default::default()) }, None, how, false)
}

/// [`develop_photo`] (or, with `settings`, [`develop_photo_settings`]) with the photo's mask `mask` = (id, alpha only) drawn over it as Develop's
/// overlay does: red where it selects, or its grey alpha (#935). An id the photo lacks is an Err before anything is drawn.
pub fn develop_photo_masked(
    cat: &Catalog,
    src: &str,
    long_edge: Option<u32>,
    cancel: &CancelFlag,
    settings: Option<&serde_json::Map<String, serde_json::Value>>,
    mask: (&str, bool),
) -> Result<Developed, Failure> {
    let slot = mask_slot(cat, src, mask.0)?;
    let edit = match settings {
        Some(s) => Some(edit_with_settings(cat, src, s)?),
        None => None,
    };
    develop_photo_edit(cat, src, long_edge, cancel, &mut |_, _| true, edit, Some((slot, mask.1)), crate::deep_export::Use::Off, false)
}

/// The photo with its stored edit and `settings` on top (the same keys as `develop.set`), as a dry run: nothing is
/// written to the catalog (#646). The settings must have been through `commands::develop::check_settings`.
pub fn develop_photo_settings(
    cat: &Catalog,
    src: &str,
    long_edge: Option<u32>,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(usize, usize) -> bool,
    settings: &serde_json::Map<String, serde_json::Value>,
) -> Result<Developed, Failure> {
    let edit = edit_with_settings(cat, src, settings)?;
    develop_photo_edit(cat, src, long_edge, cancel, progress, Some(edit), None, crate::deep_export::Use::Off, false)
}

/// The photo's stored edit with `settings` merged on top (a dry run: nothing is written).
fn edit_with_settings(cat: &Catalog, src: &str, settings: &serde_json::Map<String, serde_json::Value>) -> Result<crate::DevelopEdit, Failure> {
    let stored: serde_json::Value = cat.develop_get(src).ok().flatten().and_then(|(j, _)| serde_json::from_str(&j).ok()).unwrap_or(serde_json::Value::Null);
    let mut merged = match stored {
        serde_json::Value::Object(m) => m,
        _ => serde_json::Map::new(),
    };
    for (k, v) in settings {
        merged.insert(k.clone(), v.clone());
    }
    serde_json::from_value(serde_json::Value::Object(merged)).map_err(|e| failed(format!("the settings do not make an edit: {e}")))
}

/// The photo developed with `edit_override` in place of its stored edit (`None`: the stored one).
fn develop_photo_edit(
    cat: &Catalog,
    src: &str,
    long_edge: Option<u32>,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(usize, usize) -> bool,
    edit_override: Option<crate::DevelopEdit>,
    overlay: Option<(u32, bool)>,
    how: crate::deep_export::Use,
    high_quality: bool,
) -> Result<Developed, Failure> {
    let rcd = cat.settings().rcd_export;
    let full_size = draws_full_size(high_quality, crate::decodes_as_raw(Path::new(src)), long_edge);
    // Trained denoise (#933 S5): a raw whose edit says so is drawn from its denoised frame. Asked for BEFORE the engine is taken: making the
    // result takes an engine of its own, and an export that cannot have it fails or goes on without it as crate::deep_export::WHEN_IT_CANT_RUN says.
    let on = match &edit_override {
        Some(e) => e.trained_denoise,
        None => crate::stored_edit(cat, src).map_err(failed)?.is_some_and(|e| e.trained_denoise),
    };
    let deep = crate::deep_export::prepare(src, on, how, cancel, &mut *progress)?;
    let mut developed = develop_with_deep(cat, src, cancel, edit_override, deep, &mut |vp| {
        if let Some((which, alpha)) = overlay {
            vp.show_mask(which);
            vp.mask_overlay_style = if alpha { storylight_pipeline::masks::OVERLAY_ALPHA_ONLY } else { 0 };
        }
        match long_edge {
        Some(le) if !full_size => {
            // a cropped photo's fit draw reaches the full-size demosaic window: it takes the setting like every other draw there (#1040 e)
            vp.demosaic_method = demosaic_for(rcd);
            vp.export_fit_rgb8(le)
        }
        _ => {
            vp.demosaic_method = full_draw_demosaic(rcd, long_edge, vp.export_frame_size());
            vp.export_rgb8(TILE, EXPORT_TILE_MARGIN, progress)
        }
        }
    })?;
    refuse_black(src, &developed.image)?;
    if let Some(le) = long_edge.filter(|le| full_size && *le < developed.image.w.max(developed.image.h)) {
        developed.image = shrink(developed.image, le).map_err(|e| failed(format!("{e:#}")))?;
    }
    Ok(developed)
}

/// A developed picture that is entirely black is an Err (the GPU did not draw it; nothing is written), unless the photo itself is
/// black: a lens-cap frame, whose own thumbnail is black too (mean under 2 levels), exports as it is with a line in the log (#858).
fn refuse_black(src: &str, img: &storylight_pipeline::ExportImage) -> Result<(), Failure> {
    if img.ensure_drawn().is_ok() {
        return Ok(());
    }
    if source_thumbnail_is_black(src) {
        crate::applog::warn("export", &format!("{src}: the developed picture is black and so is the photo's thumbnail; kept as it is"));
        return Ok(());
    }
    Err(failed("the picture came back entirely black but the photo is not: the GPU did not draw it, so nothing was written"))
}

/// Whether the photo's own small preview is black (every channel's mean under 2 levels). False when it cannot be read: a doubt
/// refuses the export rather than writing a black file.
fn source_thumbnail_is_black(src: &str) -> bool {
    let Ok(jpeg) = storylight_ingest::thumbnail_cached(src, 64) else { return false };
    let Ok(img) = image::load_from_memory(&jpeg) else { return false };
    let rgb = img.to_rgb8();
    let n = rgb.as_raw().len().max(1) as u64;
    rgb.as_raw().iter().map(|&v| v as u64).sum::<u64>() as f64 / n as f64 <= 2.0
}

/// One window of the developed photo at 1:1 (`win`: x, y, w, h as fractions of the frame; see
/// `Viewport::export_window_rgb8`), the full-resolution pixels of that part with the stored edit.
/// Larger than `max_edge` on its long side, it is shrunk to that. #636.
///
/// The engine keeps the photo between windows ([`Kept`]): a window of the photo the last one drew,
/// with the same stored edit, skips the raw decode and the upload.
pub fn develop_window(cat: &Catalog, src: &str, win: [f32; 4], max_edge: u32, cancel: &CancelFlag) -> Result<storylight_pipeline::ExportImage, Failure> {
    let ready = crate::stored_edit(cat, src).map_err(failed)?.is_some_and(|e| e.trained_denoise) && crate::decodes_as_raw(Path::new(src)) && crate::deep_export::is_ready(src);
    develop_window_with(
        cat,
        src,
        win,
        max_edge,
        cancel,
        ready,
        // a window never MAKES the denoise (a 1:1 peek must not start a model run): a result that is there, else the picture as before
        &mut |s, on, cancel| crate::deep_export::prepare(s, on, crate::deep_export::Use::IfReady, cancel, &mut |_, _| true),
        &mut |s, removals, vp| crate::fills_job::apply_to_export(s, removals, vp),
    )
}

/// [`develop_window`] with its two steps handed in (the app's own, or a test's stand-ins): `deep_ready` says the photo's Trained-denoise frame is in
/// the cache (it is part of what the kept engine's key says), `deep_of` fetches it, `fills` puts the photo's Remove fills on the engine. A window
/// has what the full render has (#1039): the denoised frame first, then the fills made from and drawn on it, as [`develop_with_deep`] orders them.
pub(crate) fn develop_window_with(
    cat: &Catalog,
    src: &str,
    win: [f32; 4],
    max_edge: u32,
    cancel: &CancelFlag,
    deep_ready: bool,
    deep_of: &mut dyn FnMut(&str, bool, &CancelFlag) -> Result<Option<Arc<dyn storylight_pipeline::deep::DeepSource>>, Failure>,
    fills: &mut dyn FnMut(&str, &[serde_json::Value], &mut storylight_pipeline::Viewport) -> anyhow::Result<()>,
) -> Result<storylight_pipeline::ExportImage, Failure> {
    let gen = KEPT_GEN.load(SeqCst);
    let edit = crate::stored_edit(cat, src).map_err(failed)?.unwrap_or_default();
    // the denoised frame being there or not is part of what is on the engine: a window drawn before it existed is not the one after
    let key = format!("{}\n{}|deep={}", storylight_ingest::pathkey::canon(src), serde_json::to_string(&edit).map_err(failed)?, if deep_ready { "ready" } else { "none" });
    // What the last window left: this photo as it is now (draw on it, no decode), or not. The decode below runs BEFORE the engine is taken, so a
    // window waiting for the engine has its pixels ready and the engine is held only for the draw.
    let reusable_guess = KEPT.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|k| k.key == key && k.vp.lost().is_none());
    let raw_photo = crate::decodes_as_raw(Path::new(src));
    let decode = || {
        let profile = edit.profile.clone().filter(|_| raw_photo);
        crate::decode_guarded(src, profile.as_deref(), cancel, true).map_err(|e| match e.downcast_ref::<Cancelled>() {
            Some(_) => Failure::Cancelled,
            None => failed(format!("{e:#}")),
        })
    };
    let mut decoded = if reusable_guess { None } else { Some(decode()?) };
    let (mut vp, reusable) = take_for("window", Some(&key)).map_err(Failure::Failed)?;
    if reusable && decoded.is_some() {
        vp.clear(); // the photo was decoded after all (the kept one changed meanwhile): load it fresh
    }
    if !reusable && decoded.is_none() {
        decoded = Some(decode()?); // the kept photo went while this waited: the guard parks the engine on this early return
    }
    let drawn = (|| -> anyhow::Result<storylight_pipeline::ExportImage> {
        if let Some(decoded) = &decoded {
            #[cfg(test)]
            WINDOW_LOADS.fetch_add(1, SeqCst);
            match decoded {
                Decoded::Raw(d) => vp.load_decoded(d)?,
                Decoded::Image(d) => vp.load_decoded_image(d)?,
            };
            // As Develop shows it: a raw's lens correction goes on too.
            vp.set_lens_profile(raw_photo.then(|| crate::lens::profile_for_choice(cat, src, edit.lens_correction)).flatten());
            crate::apply_edit(&mut vp, &edit);
            // The denoised frame first (the fills are made from it), then the fills. Neither may take the 100% view away: a frame that cannot come in
            // or a fill that cannot be made is logged and the window is drawn without it (an export keeps its hard error).
            if deep_ready {
                match deep_of(src, edit.trained_denoise, cancel) {
                    Ok(Some(source)) => {
                        vp.set_deep_source(Some(source));
                        let settled = vp.settle_deep().and_then(|_| if vp.deep_base_applied() { Ok(()) } else { Err(anyhow::anyhow!("the denoised picture is not this photo's (its size differs)")) });
                        if let Err(e) = settled {
                            vp.set_deep_source(None);
                            crate::applog::warn("export", &format!("{src}: the 100% window is drawn without the Trained denoise: {e:#}"));
                        }
                    }
                    Ok(None) => {}
                    Err(Failure::Cancelled) => return Err(anyhow::Error::new(Cancelled)),
                    Err(Failure::Failed(why)) => crate::applog::warn("export", &format!("{src}: the 100% window is drawn without the Trained denoise: {why}")),
                }
            }
            if !edit.removals.is_empty() {
                if let Err(e) = fills(src, &edit.removals, &mut vp) {
                    crate::applog::warn("export", &format!("{src}: the 100% window is drawn without the Remove fills: {e:#}"));
                }
            }
        }
        // the 100% window of preview-view and full-view (#711): RCD when Settings > Image quality says so
        vp.demosaic_method = demosaic_for(cat.settings().rcd_preview_view);
        vp.export_window_rgb8(win)
    })();
    let mut image = match drawn {
        Ok(image) => {
            if KEPT_GEN.load(SeqCst) == gen {
                vp.keep_for_window(key);
            } // else released while it drew: the guard parks it
            image
        }
        Err(e) => {
            drop(vp);
            return Err(match e.downcast_ref::<Cancelled>() {
                Some(_) => Failure::Cancelled,
                None => failed(format!("{e:#}")),
            });
        }
    };
    if image.w.max(image.h) > max_edge {
        image = shrink(image, max_edge).map_err(|e| failed(format!("{e:#}")))?;
    }
    Ok(image)
}

/// The 1-based slot of the photo's mask `id`, which is how the viewport is told which mask to show.
pub fn mask_slot(cat: &Catalog, src: &str, id: &str) -> Result<u32, Failure> {
    let stored = crate::stored_edit(cat, src).map_err(failed)?.unwrap_or_default();
    let at = stored.masks.iter().position(|m| m.id == id).ok_or_else(|| failed(format!("this photo has no mask '{id}'")))?;
    Ok(at as u32 + 1)
}

/// A square of `size` px at 100% from the developed photo, centred at (`cx`, `cy`) as fractions of
/// the frame and clamped inside it like [`storylight_ingest::crop_rgb`]; with the developed frame's
/// size and the square's top-left corner. One shot: the engine is parked afterwards, never kept
/// as full-view's window engine, so a tool call and the full view do not trade photos (#646).
pub fn develop_crop(
    cat: &Catalog,
    src: &str,
    cx: f32,
    cy: f32,
    size: u32,
    overlay: Option<(&str, bool)>,
    cancel: &CancelFlag,
    original: bool,
) -> Result<(storylight_pipeline::ExportImage, (u32, u32), (u32, u32)), Failure> {
    let mut geometry = ((0, 0), (0, 0));
    // #935: overlay = (a mask's id, alpha only): the mask drawn red where it selects, or as its grey alpha, as Develop shows it
    let shown = match overlay {
        Some((id, alpha)) => Some((mask_slot(cat, src, id)?, alpha)),
        None => None,
    };
    // `original`: the raw with no edits at all (an empty edit through this same path, #1091)
    let developed = develop_with(cat, src, cancel, original.then(Default::default), &mut |vp| {
        if let Some((which, alpha)) = shown {
            vp.show_mask(which);
            vp.mask_overlay_style = if alpha { storylight_pipeline::masks::OVERLAY_ALPHA_ONLY } else { 0 };
        }
        let (fw, fh) = vp.export_frame_size().ok_or_else(|| anyhow::anyhow!("no image is loaded"))?;
        let side = size.max(64).min(fw.min(fh));
        let left = ((cx.clamp(0.0, 1.0) * fw as f32) as i64 - side as i64 / 2).clamp(0, (fw - side) as i64) as u32;
        let top = ((cy.clamp(0.0, 1.0) * fh as f32) as i64 - side as i64 / 2).clamp(0, (fh - side) as i64) as u32;
        geometry = ((fw, fh), (left, top));
        // Whole photosites on both ends, so the window is exactly `side` square.
        let win = [(left as f32 + 0.25) / fw as f32, (top as f32 + 0.25) / fh as f32, (side as f32 - 0.5) / fw as f32, (side as f32 - 0.5) / fh as f32];
        vp.export_window_rgb8(win)
    })?;
    Ok((developed.image, geometry.0, geometry.1))
}

/// A small patch of the photo for the white balance picker (#648): the mean linear RGB of the
/// pixels around (`x`, `y`), fractions of the developed frame (the crop and turns applied), drawn
/// with the photo's own geometry and profile but no other edit, Temp and Tint at 0: the colour the
/// patch has before any white balance. Clipped and black pixels are left out of the mean.
pub struct Patch {
    pub mean: [f32; 3],
    /// Pixels in the mean, and in the patch.
    pub used: usize,
    pub of: usize,
    /// The mean of the screen's encoded (sRGB) colour, 0..1, of the pixels that are neither blown nor black,
    /// and how many those are ([`develop_patch_shown`] reads a hue from it).
    pub encoded: [f32; 3],
    pub encoded_used: usize,
}


/// The colours inside a box, as the range masks read them (#935): a histogram of the screen's encoded colour in the box
/// (`[x0, y0, x1, y1]`, fractions of the upright, uncropped photo), 12 hue bins of 30 degrees (bin 0 is 345 to 15, red) by 4
/// saturation bins (0-25%, 25-50%, 50-75%, 75-100%). The photo's own global White Balance and Exposure are on, the crop and turns off,
/// so the box is in the same place the pixels unit names. Blown and black pixels are left out. Returns the counts and the pixels in the box.
pub fn develop_hue_histogram(cat: &Catalog, src: &str, rect: [f32; 4], mask: Option<&str>, cancel: &CancelFlag) -> Result<([[u32; 4]; 12], u32, u32), Failure> {
    // With a mask (#935): the pixels it selects (alpha 128 or more) are the ones counted. Its alpha is drawn the way Develop's overlay draws it, from a
    // second render with the stored masks and nothing else of the edit, at the same size and place as the colours.
    let slot = match mask {
        Some(id) => Some(mask_slot(cat, src, id)?),
        None => None,
    };
    let stored = crate::stored_edit(cat, src).map_err(failed)?.unwrap_or_default();
    let flat = crate::DevelopEdit {
        profile: stored.profile.clone(),
        lens_correction: stored.lens_correction,
        exposure: stored.exposure,
        temp: stored.temp,
        tint: stored.tint,
        sharpen_amount: Some(0.0),
        noise_color: Some(0.0),
        ..Default::default()
    };
    let alpha = match slot {
        Some(which) => {
            let stored = crate::stored_edit(cat, src).map_err(failed)?.unwrap_or_default();
            let only_masks = crate::DevelopEdit { masks: stored.masks.clone(), profile: stored.profile.clone(), lens_correction: stored.lens_correction, exposure: stored.exposure, temp: stored.temp, tint: stored.tint, sharpen_amount: Some(0.0), noise_color: Some(0.0), ..Default::default() };
            let shown = develop_with(cat, src, cancel, Some(only_masks), &mut |vp| {
                vp.show_mask(which);
                vp.mask_overlay_style = storylight_pipeline::masks::OVERLAY_ALPHA_ONLY;
                vp.export_fit_rgb8(1600)
            })?;
            Some(shown.image)
        }
        None => None,
    };
    let developed = develop_with(cat, src, cancel, Some(flat), &mut |vp| vp.export_fit_rgb8(1600))?;
    let img = developed.image;
    if alpha.as_ref().is_some_and(|a| (a.w, a.h) != (img.w, img.h)) {
        return Err(failed("the mask and the colours were drawn at different sizes"));
    }
    let (w, h) = (img.w as usize, img.h as usize);
    let (x0, x1) = (((rect[0].min(rect[2]) * w as f32) as usize).min(w), ((rect[0].max(rect[2]) * w as f32).ceil() as usize).min(w));
    let (y0, y1) = (((rect[1].min(rect[3]) * h as f32) as usize).min(h), ((rect[1].max(rect[3]) * h as f32).ceil() as usize).min(h));
    let mut bins = [[0u32; 4]; 12];
    let (mut used, mut of) = (0u32, 0u32);
    for y in y0..y1 {
        for x in x0..x1 {
            let i = (y * w + x) * 3;
            if alpha.as_ref().is_some_and(|a| a.rgb[i] < 128) {
                continue;
            }
            of += 1;
            let (r, g, b) = (img.rgb[i] as f32, img.rgb[i + 1] as f32, img.rgb[i + 2] as f32);
            let (hi, lo) = (r.max(g).max(b), r.min(g).min(b));
            if hi >= 250.0 || hi < 4.0 {
                continue;
            }
            let sat = (hi - lo) / hi;
            let d = hi - lo;
            let hue = if d == 0.0 { 0.0 } else if hi == r { 60.0 * (((g - b) / d).rem_euclid(6.0)) } else if hi == g { 60.0 * ((b - r) / d + 2.0) } else { 60.0 * ((r - g) / d + 4.0) };
            let hb = (((hue + 15.0) / 30.0) as usize) % 12;
            let sb = ((sat * 4.0) as usize).min(3);
            bins[hb][sb] += 1;
            used += 1;
        }
    }
    Ok((bins, used, of))
}
pub fn develop_patch(cat: &Catalog, src: &str, x: f32, y: f32, cancel: &CancelFlag) -> Result<Patch, Failure> {
    develop_patch_as(cat, src, x, y, cancel, false)
}

/// The patch as a range mask reads it (#151): the photo's own global White Balance and Exposure on, as the
/// screen's encoded colour (`Patch::encoded`), so a hue picked from it is the hue the mask will see. Nothing
/// else of the edit (tone, contrast, the other masks) is in it, which is what a range mask ignores too.
pub fn develop_patch_shown(cat: &Catalog, src: &str, x: f32, y: f32, cancel: &CancelFlag) -> Result<Patch, Failure> {
    develop_patch_as(cat, src, x, y, cancel, true)
}

fn develop_patch_as(cat: &Catalog, src: &str, x: f32, y: f32, cancel: &CancelFlag, global_colour: bool) -> Result<Patch, Failure> {
    let stored = crate::stored_edit(cat, src).map_err(failed)?.unwrap_or_default();
    // Not the edit's tone or colour: only what places the pixels (and the profile that reads them).
    let flat = crate::DevelopEdit {
        crop_left: stored.crop_left,
        crop_top: stored.crop_top,
        crop_right: stored.crop_right,
        crop_bottom: stored.crop_bottom,
        straighten: stored.straighten,
        flip_h: stored.flip_h,
        flip_v: stored.flip_v,
        rotate_quarters: stored.rotate_quarters,
        profile: stored.profile.clone(),
        lens_correction: stored.lens_correction,
        sharpen_amount: Some(0.0),
        noise_color: Some(0.0),
        ..Default::default()
    };
    let flat = if global_colour { crate::DevelopEdit { exposure: stored.exposure, temp: stored.temp, tint: stored.tint, ..flat } } else { flat };
    let developed = develop_with(cat, src, cancel, Some(flat), &mut |vp| {
        let (fw, fh) = vp.export_frame_size().ok_or_else(|| anyhow::anyhow!("no image is loaded"))?;
        let side = (fw.min(fh) / 200).clamp(5, 41);
        let left = ((x.clamp(0.0, 1.0) * fw as f32) as i64 - side as i64 / 2).clamp(0, (fw - side.min(fw)) as i64) as u32;
        let top = ((y.clamp(0.0, 1.0) * fh as f32) as i64 - side as i64 / 2).clamp(0, (fh - side.min(fh)) as i64) as u32;
        let (sw, sh) = (side.min(fw), side.min(fh));
        let win = [(left as f32 + 0.25) / fw as f32, (top as f32 + 0.25) / fh as f32, (sw as f32 - 0.5) / fw as f32, (sh as f32 - 0.5) / fh as f32];
        vp.export_window_rgb8(win)
    })?;
    let img = developed.image;
    let lin = |v: u8| {
        let c = v as f32 / 255.0;
        if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
    };
    let (mut sum, mut used) = ([0.0f32; 3], 0usize);
    let (mut enc, mut enc_used) = ([0.0f32; 3], 0usize);
    let of = (img.w * img.h) as usize;
    for px in img.rgb.chunks_exact(3) {
        let (hi, lo) = (px[0].max(px[1]).max(px[2]), px[0].min(px[1]).min(px[2]));
        // A hue is fine with a channel at zero (a saturated colour has one); a blown or black pixel has none.
        if hi < 250 && hi >= 4 {
            for c in 0..3 {
                enc[c] += px[c] as f32 / 255.0;
            }
            enc_used += 1;
        }
        if hi >= 250 || hi < 4 || lo == 0 {
            continue;
        }
        for c in 0..3 {
            sum[c] += lin(px[c]);
        }
        used += 1;
    }
    let mean = if used == 0 { [0.0; 3] } else { [sum[0] / used as f32, sum[1] / used as f32, sum[2] / used as f32] };
    let encoded = if enc_used == 0 { [0.0; 3] } else { [enc[0] / enc_used as f32, enc[1] / enc_used as f32, enc[2] / enc_used as f32] };
    Ok(Patch { mean, used, of, encoded, encoded_used: enc_used })
}

/// The decode, the engine and the stored edit (or none, when `with_edit` is false), then `draw`
/// on the engine; what [`develop_photo_as`] and [`develop_window`] do before they differ.
fn develop_with(
    cat: &Catalog,
    src: &str,
    cancel: &CancelFlag,
    edit_override: Option<crate::DevelopEdit>,
    draw: &mut dyn FnMut(&mut storylight_pipeline::Viewport) -> anyhow::Result<storylight_pipeline::ExportImage>,
) -> Result<Developed, Failure> {
    develop_with_deep(cat, src, cancel, edit_override, None, draw)
}

/// [`develop_with`] drawn from the photo's denoised frame (`deep`, from `deep_export::prepare`), when there is one: the working image is the
/// denoised one BEFORE the spots are filled, so a fill is made from, and drawn on, the denoised picture (the Tech Lead's 3699), and the
/// tiles then take their 100 % windows from it ([`storylight_pipeline::Viewport::export_rgb8`]).
fn develop_with_deep(
    cat: &Catalog,
    src: &str,
    cancel: &CancelFlag,
    edit_override: Option<crate::DevelopEdit>,
    deep: Option<Arc<dyn storylight_pipeline::deep::DeepSource>>,
    draw: &mut dyn FnMut(&mut storylight_pipeline::Viewport) -> anyhow::Result<storylight_pipeline::ExportImage>,
) -> Result<Developed, Failure> {
    // the spots of Remove are filled on this engine before it draws, so an export has what Develop shows
    let image = with_photo_edit(cat, src, cancel, edit_override, &mut |vp, edit| {
        if let Some(source) = &deep {
            vp.set_deep_source(Some(source.clone()));
            let settled = vp.settle_deep().and_then(|_| if vp.deep_base_applied() { Ok(()) } else { Err(anyhow::anyhow!("the denoised picture is not this photo's (its size differs)")) });
            if let Err(e) = settled {
                vp.set_deep_source(None);
                return Err(e);
            }
        }
        let drawn = crate::fills_job::apply_to_export(src, &edit.removals, vp).and_then(|_| draw(vp));
        vp.set_deep_source(None); // the engine goes back to the pool without the photo's frame
        drawn
    })?;
    let meta = ExportMeta {
        facts: storylight_ingest::capture::read_exif(Path::new(src)).unwrap_or_default(),
        flag: storylight_ingest::location::File::parse(src).ok().and_then(|f| cat.transaction(|tx| tx.flag_of(&f)).ok()).unwrap_or(0),
    };
    Ok(Developed { image, meta })
}

/// `work` on the engine with `src` decoded, loaded and developed as Develop shows it (`edit_override`, else the
/// stored edit; a raw's lens correction on). The engine goes back to the pool after.
fn with_photo<T>(
    cat: &Catalog,
    src: &str,
    cancel: &CancelFlag,
    edit_override: Option<crate::DevelopEdit>,
    work: &mut dyn FnMut(&mut storylight_pipeline::Viewport) -> anyhow::Result<T>,
) -> Result<T, Failure> {
    with_photo_edit(cat, src, cancel, edit_override, &mut |vp, _| work(vp))
}

/// How one decode of Auto's was served (#1017), for `auto.timing`: out of Develop's pool (`held`), or read from the file (`read`); and whether the
/// photo's own decode was still being made in the pool when it was asked for (a press right after opening: it reads the file twice), and how long it
/// waited for its ranked permit.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DecodeNote {
    pub held: bool,
    pub in_flight: bool,
    pub permit_wait_ms: f64,
}

thread_local! {
    /// The notes of this thread's Auto decodes since the last [`take_decode_notes`]. Thread-local is enough because an Auto task is one sequential
    /// loop on its own blocking thread: `read_all` and `texture_all` (commands/auto.rs, auto_texture.rs) visit the photos one after another with no
    /// rayon or spawned thread, and `decode_with` pushes its note on the thread that asked for the decode (whatever the decoder does inside, the call
    /// returns here). A photo read on another thread would lose its note from the log line, nothing else.
    static DECODE_NOTES: std::cell::RefCell<Vec<DecodeNote>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// The notes of this thread's Auto decodes since the last call, and none after.
pub fn take_decode_notes() -> Vec<DecodeNote> {
    DECODE_NOTES.with(|n| std::mem::take(&mut *n.borrow_mut()))
}

/// One decode as `who` asks for it (#1017). `who` None is every other caller: just `read`, as it always was. Some (Auto): first what Develop's pool
/// already holds (`peek`: no file is read at all); if it is not held, a ranked permit is taken first (`permit`: None while the ranked gate is off,
/// so with the switch off Auto is unthrottled as before), held across the read only, and dropped when it is done. Returns the note for the log.
fn decode_with<D, P>(
    who: Option<&str>,
    peek: impl FnOnce() -> crate::decodes::Peek<D>,
    permit: impl FnOnce() -> Option<P>,
    read: impl FnOnce() -> anyhow::Result<D>,
) -> (anyhow::Result<D>, Option<DecodeNote>) {
    use crate::decodes::Peek;
    if who.is_none() {
        return (read(), None);
    }
    let mut note = DecodeNote::default();
    match peek() {
        Peek::Held(d) => {
            note.held = true;
            return (Ok(d), Some(note));
        }
        Peek::InFlight => note.in_flight = true,
        Peek::Absent => {}
    }
    let asked = Instant::now();
    let held = permit();
    if held.is_some() {
        note.permit_wait_ms = asked.elapsed().as_secs_f64() * 1000.0;
    }
    let decoded = read();
    drop(held);
    (decoded, Some(note))
}

/// [`with_photo`] whose `work` is also given the edit that was loaded (the override, else the stored one), so a caller that needs it
/// does not read the catalog again.
fn with_photo_edit<T>(
    cat: &Catalog,
    src: &str,
    cancel: &CancelFlag,
    edit_override: Option<crate::DevelopEdit>,
    work: &mut dyn FnMut(&mut storylight_pipeline::Viewport, &crate::DevelopEdit) -> anyhow::Result<T>,
) -> Result<T, Failure> {
    with_photo_as(None, cat, src, cancel, edit_override, work)
}

/// The photos whose next draw stops inside the engine until its sender is dropped or sends: a driver call that does
/// not come back (#1165).
#[cfg(test)]
pub(crate) static HANG: Mutex<Vec<(String, std::sync::mpsc::Receiver<()>)>> = Mutex::new(Vec::new());

#[cfg(test)]
fn test_hang(src: &str) {
    let held = {
        let mut hang = HANG.lock().unwrap_or_else(|e| e.into_inner());
        hang.iter().position(|(p, _)| p == src).map(|i| hang.remove(i))
    };
    if let Some((_, rx)) = held {
        let _ = rx.recv();
    }
}

/// [`with_photo_edit`] for `who` (#1017): Auto passes `Some("auto")` and so reuses Develop's decode and, with ranked permits on, waits for its permit as
/// the photo in Develop (place Now, ahead of every thumbnail). The permit is taken on this thread (Auto's own blocking thread, as `fill.rs` does), never
/// on the window's or the page's.
fn with_photo_as<T>(
    who: Option<&'static str>,
    cat: &Catalog,
    src: &str,
    cancel: &CancelFlag,
    edit_override: Option<crate::DevelopEdit>,
    work: &mut dyn FnMut(&mut storylight_pipeline::Viewport, &crate::DevelopEdit) -> anyhow::Result<T>,
) -> Result<T, Failure> {
    let mut edit = match edit_override {
        Some(e) => e,
        None => crate::stored_edit(cat, src).map_err(failed)?.unwrap_or_default(),
    };
    // what reads a photo reads it without its art filter (#1144), or Auto and a look match would cancel the filter
    edit.art_filter = None;
    // A profile only means something to a raw.
    let raw_photo = crate::decodes_as_raw(Path::new(src));
    let profile = edit.profile.clone().filter(|_| raw_photo);
    crate::draw_watch::stage("decoding the photo");
    let (decoded, note) = decode_with(
        who,
        || crate::decodes::app_peek(src, profile.as_deref()),
        || who.and_then(|w| tauri::async_runtime::block_on(crate::tasks::acquire_as(crate::tasks::Resource::GpuDecode, w, Some(src)))),
        || crate::decode_guarded(src, profile.as_deref(), cancel, true),
    );
    if let Some(note) = note {
        DECODE_NOTES.with(|n| n.borrow_mut().push(note));
    }
    let decoded = decoded.map_err(|e| match e.downcast_ref::<Cancelled>() {
        Some(_) => Failure::Cancelled,
        None => failed(format!("{e:#}")),
    })?;
    let mut vp = take_engine(if who.is_some() { "Auto" } else { "photo" }).map_err(Failure::Failed)?;
    vp.demosaic_method = storylight_pipeline::DemosaicMethod::Mhc; // a crop or a patch is measured as it always was
    crate::draw_watch::stage("loading it on the graphics card");
    #[cfg(test)]
    test_hang(src);
    let done = (|| -> anyhow::Result<T> {
        match &decoded {
            Decoded::Raw(d) => vp.load_decoded(d)?,
            Decoded::Image(d) => vp.load_decoded_image(d)?,
        };
        // As Develop shows it: a raw's lens correction goes on too.
        vp.set_lens_profile(raw_photo.then(|| crate::lens::profile_for_choice(cat, src, edit.lens_correction)).flatten());
        crate::apply_edit(&mut vp, &edit);
        crate::draw_watch::stage("drawing");
        work(&mut vp, &edit)
    })();
    drop(vp);
    done.map_err(|e| match e.downcast_ref::<Cancelled>() {
        Some(_) => Failure::Cancelled,
        None => failed(format!("{e:#}")),
    })
}

/// The long edge the look is measured and solved at (#685): 256 px, so a solve's ~140 renders and measures take
/// about half a second (512 px took 1.5 s; the measure, not the render, is the cost). Targets and solves use the same size.
const LOOK_EDGE: u32 = 256;

/// A photo's look as numbers (`look::measure` on its developed 512 px picture), developed with `edit_override` or
/// its stored edit.
pub fn measure_look(cat: &Catalog, src: &str, cancel: &CancelFlag, edit_override: Option<crate::DevelopEdit>) -> Result<storylight_pipeline::look::LookTargets, Failure> {
    with_photo(cat, src, cancel, edit_override, &mut |vp| {
        let img = vp.export_fit_rgb8(LOOK_EDGE)?;
        Ok(storylight_pipeline::look::measure(&img.rgb, img.w, img.h, None))
    })
}

/// The Light and Colour sliders that make `src` measure like `targets`, as an absolute look (what `develop_look_run`
/// uses: look like another picture; a vibe does not, see [`solve_for_vibe`]): its stored edit with the matched groups
/// reset, solved on the small render (`look::solve`). One decode and one upload for all the renders.
pub fn solve_look(cat: &Catalog, src: &str, cancel: &CancelFlag, targets: &storylight_pipeline::look::LookTargets, groups: storylight_pipeline::look::Groups) -> Result<storylight_pipeline::look::Solved, Failure> {
    with_photo(cat, src, cancel, None, &mut |vp| {
        let start = vp.params;
        let mut render = |p: &storylight_pipeline::PipelineParams| {
            vp.params = *p;
            let img = vp.export_fit_rgb8(LOOK_EDGE)?;
            Ok((img.rgb, img.w, img.h))
        };
        storylight_pipeline::look::solve_groups(&mut render, &start, targets, None, groups)
    })
}

/// What a spot of a developed photo looks like (#1095): the mean of the screen's encoded colour of the pixels in the patch the white balance
/// picker reads (the same patch size), as R/G and B/G, with the photo as Develop shows it now (every slider of the stored edit on).
#[derive(Clone, Copy, Debug)]
pub struct SpotColour {
    pub rg: f32,
    pub bg: f32,
}

/// The patch at (`x`, `y`) (fractions of the developed frame) of what `vp` draws now, as R/G and B/G, or why it cannot be judged.
fn spot_of(vp: &mut storylight_pipeline::Viewport, x: f32, y: f32) -> anyhow::Result<Result<SpotColour, String>> {
    let (fw, fh) = vp.export_frame_size().ok_or_else(|| anyhow::anyhow!("no image is loaded"))?;
    let side = (fw.min(fh) / 200).clamp(5, 41);
    let left = ((x.clamp(0.0, 1.0) * fw as f32) as i64 - side as i64 / 2).clamp(0, (fw - side.min(fw)) as i64) as u32;
    let top = ((y.clamp(0.0, 1.0) * fh as f32) as i64 - side as i64 / 2).clamp(0, (fh - side.min(fh)) as i64) as u32;
    let (sw, sh) = (side.min(fw), side.min(fh));
    let win = [(left as f32 + 0.25) / fw as f32, (top as f32 + 0.25) / fh as f32, (sw as f32 - 0.5) / fw as f32, (sh as f32 - 0.5) / fh as f32];
    let img = vp.export_window_rgb8(win)?;
    let (mut sum, mut used) = ([0.0f32; 3], 0usize);
    for px in img.rgb.chunks_exact(3) {
        let hi = px[0].max(px[1]).max(px[2]);
        if hi >= 250 || hi < 4 || px.iter().any(|&v| v == 0) {
            continue; // blown or black: its colour is not known
        }
        for c in 0..3 {
            sum[c] += px[c] as f32 / 255.0;
        }
        used += 1;
    }
    let of = (img.w * img.h) as usize;
    if used * 2 < of || sum[1] <= 0.0 {
        return Ok(Err(format!("{} of the {} pixels there are clipped (pure white) or black, so the colour cannot be judged", of - used, of)));
    }
    Ok(Ok(SpotColour { rg: sum[0] / sum[1], bg: sum[2] / sum[1] }))
}

/// The colour of a spot of `src` as developed now (its stored edit). Refused with the reason when it cannot be judged.
pub fn spot_colour(cat: &Catalog, src: &str, x: f32, y: f32, cancel: &CancelFlag) -> Result<SpotColour, Failure> {
    let r = with_photo(cat, src, cancel, None, &mut |vp| spot_of(vp, x, y))?;
    r.map_err(Failure::Failed)
}

/// What [`solve_spot_wb`] found.
#[derive(Clone, Copy, Debug)]
pub struct SpotWb {
    /// Temp and Tint, -1..1 (Develop shows them x100).
    pub temp: f32,
    pub tint: f32,
    /// The spot's colour with them.
    pub got: SpotColour,
    pub renders: u32,
}

/// The Temp and Tint that make the spot at (`x`, `y`) of `src`, as developed with its OWN stored edit (every other slider as it is), have the colour
/// `target` (#1095): Newton on the two log ratios, the Jacobian from finite differences, a few small renders of the one patch. Nothing is written.
pub fn solve_spot_wb(cat: &Catalog, src: &str, x: f32, y: f32, target: SpotColour, cancel: &CancelFlag) -> Result<SpotWb, Failure> {
    let r = with_photo(cat, src, cancel, None, &mut |vp| {
        let (start_t, start_n) = (vp.params.temp, vp.params.tint);
        let mut renders = 0u32;
        let mut at = |vp: &mut storylight_pipeline::Viewport, t: f32, n: f32| -> anyhow::Result<Result<SpotColour, String>> {
            vp.params.temp = t.clamp(-1.0, 1.0);
            vp.params.tint = n.clamp(-1.0, 1.0);
            renders += 1;
            spot_of(vp, x, y)
        };
        let want = [target.rg.max(1e-4).ln(), target.bg.max(1e-4).ln()];
        let ln = |c: &SpotColour| [c.rg.max(1e-4).ln(), c.bg.max(1e-4).ln()];
        let (mut t, mut n) = (start_t, start_n);
        let mut cur = match at(vp, t, n)? {
            Ok(c) => c,
            Err(why) => return Ok(Err(why)),
        };
        for _ in 0..6 {
            let e = [ln(&cur)[0] - want[0], ln(&cur)[1] - want[1]];
            if e[0].abs() < 0.002 && e[1].abs() < 0.002 {
                break;
            }
            let h = 0.05;
            let (ht, hn) = (if t + h > 1.0 { -h } else { h }, if n + h > 1.0 { -h } else { h });
            let ct = match at(vp, t + ht, n)? { Ok(c) => c, Err(why) => return Ok(Err(why)) };
            let cn = match at(vp, t, n + hn)? { Ok(c) => c, Err(why) => return Ok(Err(why)) };
            let (lt, lc, ln_) = (ln(&ct), ln(&cur), ln(&cn));
            let j = [[(lt[0] - lc[0]) / ht, (ln_[0] - lc[0]) / hn], [(lt[1] - lc[1]) / ht, (ln_[1] - lc[1]) / hn]];
            let det = j[0][0] * j[1][1] - j[0][1] * j[1][0];
            if det.abs() < 1e-6 {
                break;
            }
            let step = [(j[1][1] * e[0] - j[0][1] * e[1]) / det, (-j[1][0] * e[0] + j[0][0] * e[1]) / det];
            t = (t - step[0]).clamp(-1.0, 1.0);
            n = (n - step[1]).clamp(-1.0, 1.0);
            // Develop's sliders are in tenths: land on a value a slider can hold, and judge that
            t = (t * 1000.0).round() / 1000.0;
            n = (n * 1000.0).round() / 1000.0;
            cur = match at(vp, t, n)? { Ok(c) => c, Err(why) => return Ok(Err(why)) };
        }
        Ok(Ok(SpotWb { temp: t, tint: n, got: cur, renders }))
    })?;
    r.map_err(Failure::Failed)
}

/// A photo's NEUTRAL look: its stored edit with the sliders a look decides (Light and Colour) at zero, so the white
/// balance is as shot and nothing of the edit's tone is in it. What a vibe keeps of its source beside the developed
/// look, and what applying it measures on each target to decide how to treat it (#685).
pub fn measure_neutral_look(cat: &Catalog, src: &str, cancel: &CancelFlag) -> Result<storylight_pipeline::look::LookTargets, Failure> {
    let stored = crate::stored_edit(cat, src).map_err(failed)?.unwrap_or_default();
    let flat = crate::DevelopEdit { exposure: 0.0, contrast: 0.0, temp: 0.0, tint: 0.0, highlights: 0.0, shadows: 0.0, whites: 0.0, blacks: 0.0, vibrance: 0.0, saturation: 0.0, ..stored };
    measure_look(cat, src, cancel, Some(flat))
}

/// How one photo was treated when a vibe with a look was applied (#685, the Tech Lead's ruling).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum How {
    /// In the source's light: Light and Colour were solved to reach what the source's edit changed.
    Matched,
    /// In other light: the vibe's saved values are copied (scaled by the strength).
    Copied,
}

/// What [`solve_for_vibe`] decided for a photo.
#[derive(Clone, Copy, Debug)]
pub struct Treatment {
    pub how: How,
    /// The gap between this photo's neutral cast and the source's, which decided it.
    pub gap: f32,
    /// The solve, when it matched.
    pub solved: Option<storylight_pipeline::look::Solved>,
    /// The result's tonal range (L* at the 95th percentile less the 5th) as a share of the source's developed look's
    /// (the solve, or the copied values at full strength). Under `look::FLATTER_THAN_SOURCE` the photo is left unchanged.
    pub spread_ratio: f32,
}

impl Treatment {
    /// Whether the result is much flatter than the source's look ("dull"), so it is not put on the photo.
    pub fn too_flat(&self) -> bool {
        self.spread_ratio < storylight_pipeline::look::FLATTER_THAN_SOURCE
    }
}

/// `p` with the Light and Colour sliders a vibe's saved values name (Develop's units: stops, and -100..100 sliders).
fn with_saved_values(mut p: storylight_pipeline::PipelineParams, values: &serde_json::Map<String, serde_json::Value>) -> storylight_pipeline::PipelineParams {
    let get = |k: &str| values.get(k).and_then(serde_json::Value::as_f64).map(|v| v as f32);
    if let Some(v) = get("exposure") {
        p.exposure_ev = v;
    }
    for (k, slot) in [("contrast", &mut p.contrast), ("highlights", &mut p.highlights), ("shadows", &mut p.shadows), ("whites", &mut p.whites), ("blacks", &mut p.blacks), ("temp", &mut p.temp), ("tint", &mut p.tint), ("vibrance", &mut p.vibrance), ("saturation", &mut p.saturation)] {
        if let Some(v) = get(k) {
            *slot = v / 100.0;
        }
    }
    p
}

/// Decide how to treat `src` for a vibe made from a photo whose neutral and developed looks are given, and solve it
/// when it is in the source's light. Only what exists now decides: the cast gap of the two NEUTRAL renders, never an
/// edit. One decode and one upload for the neutral render and every solve render. `always_relative` skips the light test: the photo is always solved
pub fn solve_for_vibe(
    cat: &Catalog,
    src: &str,
    cancel: &CancelFlag,
    source_neutral: &storylight_pipeline::look::LookTargets,
    source_developed: &storylight_pipeline::look::LookTargets,
    saved: &serde_json::Map<String, serde_json::Value>,
) -> Result<Treatment, Failure> {
    use storylight_pipeline::look;
    with_photo(cat, src, cancel, None, &mut |vp| {
        let start = vp.params;
        let mut render = |p: &storylight_pipeline::PipelineParams| {
            vp.params = *p;
            let img = vp.export_fit_rgb8(LOOK_EDGE)?;
            Ok((img.rgb, img.w, img.h))
        };
        let mut flat = start;
        look::reset_matched(&mut flat);
        let (rgb, w, h) = render(&flat)?;
        let neutral = look::measure(&rgb, w, h, None);
        let gap = look::cast_gap(&neutral, source_neutral);
        // The result, as it would be put on the photo at full strength: is it as wide in tone as the source?
        let (how, solved, result) = if gap >= look::SAME_LIGHT_CAST_GAP {
            (How::Copied, None, with_saved_values(flat, saved))
        } else {
            let target = look::relative_targets(&neutral, source_neutral, source_developed);
            let solved = look::solve(&mut render, &start, &target, None)?;
            (How::Matched, Some(solved), solved.params)
        };
        let (rgb, w, h) = render(&result)?;
        let spread_ratio = look::tonal_spread(&look::measure(&rgb, w, h, None)) / look::tonal_spread(source_developed).max(1.0);
        Ok(Treatment { how, gap, solved, spread_ratio })
    })
}

/// What one tile of the look browser shows the photo under (#791).
pub enum TileLook {
    /// A look solved to the photo: a vibe saved with its look (the sliders that make this photo measure like it).
    /// (the vibe's colour mixer and grading values, put on as they are after the solve: they are creative intent, not matched, #828 slice 2)
    Solve(storylight_pipeline::look::LookTargets, storylight_pipeline::look::LookTargets, serde_json::Map<String, serde_json::Value>),
    /// Sliders put on the photo's own edit: a vibe that copies values, or Auto at a share of its proposal (the same rule the click applies).
    Values(serde_json::Map<String, serde_json::Value>),
    /// Auto at this percent of its proposal as the click applies it: its sliders from the photo's own reading (the `parts` of the request that are on, and White
    /// balance on a frame the gate takes) and, with `texture`, the Auto Texture mask (made last: it takes the region model and several renders).
    Auto { share: f64, parts: serde_json::Value, texture: bool },
    /// A camera profile: a different decode of the raw (the heavy tile, a few hundred ms).
    Profile(String),
}

/// One tile: the key the card puts the picture under, and its look.
pub struct Tile {
    pub key: String,
    pub look: TileLook,
}

fn jpeg_of(rgb: &[u8], w: u32, h: u32) -> anyhow::Result<Vec<u8>> {
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 82).encode(rgb, w, h, image::ExtendedColorType::Rgb8).map_err(|e| anyhow::anyhow!("{e}"))?;
    Ok(jpeg)
}

fn render_params(vp: &mut storylight_pipeline::Viewport, p: &storylight_pipeline::PipelineParams) -> anyhow::Result<(Vec<u8>, u32, u32)> {
    vp.params = *p;
    let img = vp.export_fit_rgb8(LOOK_EDGE)?;
    Ok((img.rgb, img.w, img.h))
}

/// The look browser's pictures of a photo (#791, from #828 1b's built-in previews): each tile's look put on the photo as Develop shows it, rendered at
/// [`LOOK_EDGE`] and as a JPEG. `on_one` gets each (key, JPEG) as it is made, so the card fills in as it goes; `cancel` ends the run between two tiles.
/// Measured on three R5 frames: a slider tile is 1 to 3 ms, a solved tile 200 to 300 ms (~140 renders), a profile
/// tile 370 to 470 ms (a decode, a load and a render). So the tiles go in that order: the instant ones, the solved ones, then the profiles last (a
/// profile replaces the decode, and the engine is reloaded for nothing after it). One decode, one upload and one neutral render for all but the profiles.
pub fn look_previews(cat: &Catalog, src: &str, cancel: &CancelFlag, tiles: &[Tile], on_one: &mut dyn FnMut(&str, Vec<u8>)) -> Result<(), Failure> {
    use storylight_pipeline::look;
    let edit = crate::stored_edit(cat, src).map_err(failed)?.unwrap_or_default();
    let raw_photo = crate::decodes_as_raw(Path::new(src));
    // Auto's sliders for each Auto tile, read before the engine is taken (the reading takes it)
    let mut auto_values: std::collections::HashMap<usize, serde_json::Map<String, serde_json::Value>> = std::collections::HashMap::new();
    let autos: Vec<(usize, f64)> = tiles.iter().enumerate().filter_map(|(i, t)| if let TileLook::Auto { share, .. } = &t.look { Some((i, *share)) } else { None }).collect();
    if let Some((first, _)) = autos.first() {
        if let TileLook::Auto { parts, .. } = &tiles[*first].look {
            let shares: Vec<f64> = autos.iter().map(|(_, s)| *s).collect();
            match crate::commands::auto::tile_values(cat, src, &shares, &serde_json::json!({ "parts": parts }), cancel) {
                Ok(list) => auto_values.extend(autos.iter().map(|(i, _)| *i).zip(list)),
                Err(e) if e == "cancelled" => return Err(Failure::Cancelled),
                Err(e) => crate::applog::warn("look", &format!("{src}: Auto's tiles could not be read: {e}")),
            }
        }
    }
    let stopped = |c: &CancelFlag| if c.is_set() { Err(anyhow::Error::new(Cancelled)) } else { Ok(()) };
    // the edit with some sliders set: the stored one is the base, as a click would leave every other slider
    let with_values = |values: &serde_json::Map<String, serde_json::Value>| -> anyhow::Result<crate::DevelopEdit> {
        let mut v = serde_json::to_value(&edit)?;
        if let serde_json::Value::Object(o) = &mut v {
            for (k, x) in values {
                o.insert(k.clone(), x.clone());
            }
        }
        Ok(serde_json::from_value(v)?)
    };
    with_photo(cat, src, cancel, None, &mut |vp| {
        let mut flat = vp.params;
        look::reset_matched(&mut flat);
        // the neutral picture: what solves are relative to
        let neutral_look = if tiles.iter().any(|t| matches!(t.look, TileLook::Solve(..))) {
            let (rgb, w, h) = render_params(vp, &flat)?;
            Some(look::measure(&rgb, w, h, None))
        } else {
            None
        };
        // 1. the instant tiles: sliders on the stored edit (Auto at a share, a vibe that copies values)
        for (i, t) in tiles.iter().enumerate() {
            stopped(cancel)?;
            let values = match &t.look {
                TileLook::Values(m) => Some(m.clone()),
                TileLook::Auto { .. } => auto_values.get(&i).cloned(),
                _ => None,
            };
            if let Some(values) = values {
                let e = with_values(&values)?;
                crate::apply_edit(vp, &e);
                let img = vp.export_fit_rgb8(LOOK_EDGE)?;
                on_one(&t.key, jpeg_of(&img.rgb, img.w, img.h)?);
            }
        }
        // 2. the solved tiles, from the stored edit's own sliders
        crate::apply_edit(vp, &edit);
        let start = vp.params;
        if let Some(neutral) = &neutral_look {
            for t in tiles {
                let TileLook::Solve(source_neutral, source_developed, colour) = &t.look else { continue };
                stopped(cancel)?;
                let target = look::relative_targets(neutral, source_neutral, source_developed);
                let solved = look::solve(&mut |p: &storylight_pipeline::PipelineParams| render_params(vp, p), &start, &target, None)?;
                // the tone and colour solved first, then the colour mixer and grading numbers on top
                let mut params = solved.params;
                if !colour.is_empty() {
                    crate::apply_colour_edit(&mut params, &with_values(colour)?);
                }
                let (rgb, w, h) = render_params(vp, &params)?;
                on_one(&t.key, jpeg_of(&rgb, w, h)?);
            }
        }
        Ok(())
    })?;
    // 3. the profile tiles: each a decode of its own, last
    if raw_photo {
        let mut vp = take_engine("look previews").map_err(Failure::Failed)?;
        vp.demosaic_method = storylight_pipeline::DemosaicMethod::Mhc;
        let done = (|| -> anyhow::Result<()> {
            for t in tiles {
                let TileLook::Profile(name) = &t.look else { continue };
                stopped(cancel)?;
                let decoded = crate::decode_guarded(src, Some(name), cancel, true)?;
                let Decoded::Raw(d) = &decoded else { continue };
                vp.load_decoded(d)?;
                vp.set_lens_profile(crate::lens::profile_for_choice(cat, src, edit.lens_correction));
                let mut e = edit.clone();
                e.profile = Some(name.clone());
                crate::apply_edit(&mut vp, &e);
                let img = vp.export_fit_rgb8(LOOK_EDGE)?;
                on_one(&t.key, jpeg_of(&img.rgb, img.w, img.h)?);
            }
            Ok(())
        })();
        drop(vp);
        done.map_err(|e| match e.downcast_ref::<Cancelled>() {
            Some(_) => Failure::Cancelled,
            None => failed(format!("{e:#}")),
        })?;
    }
    // 4. Auto's tiles again with their Auto Texture mask, last: the picture the click makes (the first one, without the mask, stands until this one lands)
    for (i, t) in tiles.iter().enumerate() {
        let TileLook::Auto { share, texture: true, .. } = &t.look else { continue };
        let Some(values) = auto_values.get(&i) else { continue };
        if cancel.is_set() {
            return Err(Failure::Cancelled);
        }
        // a photo Auto Texture leaves out (no region model, no stored size, nothing to treat) keeps the tile it has
        let Ok(treated) = crate::commands::auto_texture::treat(cat, src, values, *share, cancel, true) else { continue };
        let mut m = values.clone();
        m.insert("masks".into(), serde_json::Value::Array(treated.masks));
        with_photo(cat, src, cancel, None, &mut |vp| {
            let e = with_values(&m)?;
            crate::apply_edit(vp, &e);
            let img = vp.export_fit_rgb8(LOOK_EDGE)?;
            on_one(&t.key, jpeg_of(&img.rgb, img.w, img.h)?);
            Ok(())
        })?;
    }
    Ok(())
}

/// What Auto reads off a photo (#71): `auto::log_mean` of its developed picture at [`LOOK_EDGE`], with the lens
/// correction and the white balance it has (ORDER: Auto comes after both) and the sliders Auto sets at zero.
pub fn auto_reading(cat: &Catalog, src: &str, cancel: &CancelFlag) -> Result<f32, Failure> {
    auto_reading_wb(cat, src, cancel).map(|(stat, _)| stat)
}

/// [`auto_reading`] and, from the same decode, the raw's as-shot and grey-world light in Kelvin (None for a picture that is not a raw, or a camera or frame that cannot
/// tell both): what Auto WB blends (#1069).
pub fn auto_reading_wb(cat: &Catalog, src: &str, cancel: &CancelFlag) -> Result<(f32, Option<(f32, f32)>), Failure> {
    let stored = crate::stored_edit(cat, src).map_err(failed)?.unwrap_or_default();
    let flat = crate::DevelopEdit { exposure: 0.0, contrast: 0.0, highlights: 0.0, shadows: 0.0, whites: 0.0, blacks: 0.0, vibrance: 0.0, saturation: 0.0, ..stored };
    with_photo_as(Some("auto"), cat, src, cancel, Some(flat), &mut |vp, _| {
        let img = vp.export_fit_rgb8(LOOK_EDGE)?;
        let stat = storylight_pipeline::auto::log_mean(&img.rgb).ok_or_else(|| anyhow::anyhow!("the picture has no pixels to read"))?;
        Ok((stat, vp.wb_lights()))
    })
}

/// One developed picture's luma (0..255, row by row; OpenCV's 0.299 / 0.587 / 0.114, what the research measured).
pub struct Luma {
    pub w: usize,
    pub h: usize,
    pub v: Vec<f32>,
}

impl Luma {
    fn of(img: &storylight_pipeline::ExportImage) -> Luma {
        let v = img.rgb.chunks_exact(3).map(|p| 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32).collect();
        Luma { w: img.w as usize, h: img.h as usize, v }
    }
}

/// The renders Auto Texture reads (#749): the picture at the working size for the noise model, and at the fit size at Texture 0, +100, +300 and +500
/// (the halo cap), the first of those also as the colour picture the region model reads. Milliseconds of each are kept so the cost is on the record.
pub struct TextureShots {
    pub big: Luma,
    /// Texture 0, 100, 150, 200 at [`TEXTURE_FIT`].
    pub fit: [Luma; 4],
    pub fit_rgb: image::RgbImage,
    /// (the working-size render, the four fit renders), ms, the decode and the engine not counted.
    pub ms: (f64, f64),
}

/// The working size the noise is read at (the research read 4096) and the fit size everything else is made at.
pub const TEXTURE_BIG: u32 = 4096;
pub const TEXTURE_FIT: u32 = 1700;

/// Render `src` as Auto Texture reads it: `edit` (the photo's stored edit with the sliders Auto has just set, and without the Auto Texture mask it
/// made before), the whole upright picture (no crop, straighten, quarter turn or flip: the raster lives in the picture's own space), Texture at 0.
/// One decode for all five renders.
pub fn auto_texture_shots(cat: &Catalog, src: &str, edit: crate::DevelopEdit, cancel: &CancelFlag) -> Result<TextureShots, Failure> {
    with_photo_as(Some("auto"), cat, src, cancel, Some(edit), &mut |vp, _| {
        vp.params.crop_x = 0.0;
        vp.params.crop_y = 0.0;
        vp.params.crop_w = 1.0;
        vp.params.crop_h = 1.0;
        vp.params.straighten = 0.0;
        vp.params.rotate_quarters = 0;
        vp.params.flip_h = false;
        vp.params.flip_v = false;
        vp.params.texture = 0.0;
        let t = Instant::now();
        let big = Luma::of(&vp.export_fit_rgb8(TEXTURE_BIG)?);
        let big_ms = t.elapsed().as_secs_f64() * 1000.0;
        let t = Instant::now();
        let mut fit = Vec::new();
        let mut fit_rgb = None;
        for texture in [0.0f32, 1.0, 3.0, 5.0] {
            vp.params.texture = texture;
            let img = vp.export_fit_rgb8(TEXTURE_FIT)?;
            if fit_rgb.is_none() {
                fit_rgb = image::RgbImage::from_raw(img.w, img.h, img.rgb.clone());
            }
            fit.push(Luma::of(&img));
        }
        let fit_ms = t.elapsed().as_secs_f64() * 1000.0;
        let fit: [Luma; 4] = fit.try_into().map_err(|_| anyhow::anyhow!("four fit renders"))?;
        Ok(TextureShots { big, fit, fit_rgb: fit_rgb.ok_or_else(|| anyhow::anyhow!("the fit picture's size does not match its pixels"))?, ms: (big_ms, fit_ms) })
    })
}

/// The photo as Develop draws it at `long_edge` with `edit`, the masks' rasters (each `(id, w, h, alpha)`, layer `i` for the `i`th) put on the engine
/// by hand instead of read from the catalog: what a test or a page of the app's own renders needs (#749).
#[cfg(test)]
pub fn render_fit_with_rasters(cat: &Catalog, src: &str, edit: crate::DevelopEdit, rasters: &[(String, u32, u32, Vec<u8>)], long_edge: u32, cancel: &CancelFlag) -> Result<storylight_pipeline::ExportImage, Failure> {
    with_photo(cat, src, cancel, Some(edit), &mut |vp| {
        for (i, (id, w, h, alpha)) in rasters.iter().enumerate() {
            vp.set_mask_raster(i, id, *w, *h, alpha);
        }
        vp.export_fit_rgb8(long_edge)
    })
}

/// `image` scaled down (Lanczos) so its long side is `long_edge`.
fn shrink(image: storylight_pipeline::ExportImage, long_edge: u32) -> anyhow::Result<storylight_pipeline::ExportImage> {
    let scale = long_edge as f64 / image.w.max(image.h) as f64;
    let (w, h) = (((image.w as f64 * scale).round() as u32).max(1), ((image.h as f64 * scale).round() as u32).max(1));
    let src = image::RgbImage::from_raw(image.w, image.h, image.rgb).ok_or_else(|| anyhow::anyhow!("the picture's size does not match its pixels"))?;
    let small = image::imageops::resize(&src, w, h, image::imageops::FilterType::Lanczos3);
    Ok(storylight_pipeline::ExportImage { w, h, rgb: small.into_raw(), times: image.times })
}

/// Export `src` with its stored Develop edit into `dest` as `<name>.jpg` (or the next free
/// `<name>-2.jpg`...), at full size or, with `long_edge`, shrunk so its long side is that many pixels (never enlarged). Nothing is written unless the whole picture was made.
/// See [`develop_photo`] for `cancel` and `progress`.
pub fn export_photo(
    cat: &Catalog,
    src: &str,
    dest: &Path,
    quality: u8,
    long_edge: Option<u32>,
    cancel: &CancelFlag,
    progress: &mut dyn FnMut(usize, usize) -> bool,
) -> Result<Exported, Failure> {
    let r = render_export(cat, src, quality, long_edge, false, cancel, progress)?;
    let path = write_new(dest, &r.stem, "jpg", &r.jpeg).map_err(|e| failed(format!("could not write the file: {e}")))?;
    Ok(Exported { path, width: r.width, height: r.height, bytes: r.jpeg.len(), tiles: r.tiles })
}

/// One photo, rendered and encoded, with the name it wants: step 1 of an export (render), before any destination is involved (#1071).
pub struct Rendered {
    /// What the export ran with (#1066), for its receipt: the steps that ran, the frame's megapixels (thousandths), and the milliseconds drawing took.
    pub steps: Vec<&'static str>,
    pub mp_milli: u32,
    pub render_ms: u32,
    pub jpeg: Vec<u8>,
    pub stem: String,
    pub width: u32,
    pub height: u32,
    pub tiles: usize,
}

pub fn render_export(cat: &Catalog, src: &str, quality: u8, long_edge: Option<u32>, high_quality: bool, cancel: &CancelFlag, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<Rendered, Failure> {
    // an export may MAKE the Trained denoise result when the cache has none (a sheet or a tool's render only uses one that is there)
    let t = std::time::Instant::now();
    let facts = crate::export_quality::facts_of(cat, src);
    let steps = crate::export_quality::steps_run(crate::export_quality::STEPS, high_quality, &facts, long_edge);
    let Developed { image, meta } = develop_photo_edit(cat, src, long_edge, cancel, progress, None, None, crate::deep_export::Use::Make, high_quality)?;
    let jpeg = encode_jpeg(&image.rgb, image.w, image.h, quality, &meta).map_err(|e| failed(format!("{e:#}")))?;
    let render_ms = t.elapsed().as_millis().min(u32::MAX as u128) as u32;
    Ok(Rendered { steps, mp_milli: (facts.megapixels * 1000.0).round() as u32, render_ms, jpeg, stem: file_stem_as_stored(src), width: image.w, height: image.h, tiles: image.times.tiles })
}

/// The picture an export makes (what [`export_photo`] draws, before it is encoded), with the Trained denoise made if the edit says so: for the
/// measurement in `deep_export`'s tests.
#[cfg(test)]
pub fn develop_photo_for_measurement(cat: &Catalog, src: &str, cancel: &CancelFlag, progress: &mut dyn FnMut(usize, usize) -> bool) -> Result<storylight_pipeline::ExportImage, Failure> {
    develop_photo_edit(cat, src, None, cancel, progress, None, None, crate::deep_export::Use::Make, false).map(|d| d.image)
}

/// Whether an export can run here (a GPU device can be made); for tests that need one.
#[cfg(test)]
pub fn gpu_or_skip(what: &str) -> bool {
    match take_engine("a test") {
        Ok(vp) => {
            drop(vp);
            true
        }
        Err(e) => {
            eprintln!("skipping {what}: {e}");
            false
        }
    }
}

/// The cancel flag of each running export task, by task id, for [`cancel`].
static RUNNING: Mutex<Vec<(u64, CancelFlag)>> = Mutex::new(Vec::new());

/// Ask a running export to stop: its raw decode at the next stop point, its drawing before the
/// next tile. False when no export has that task id. (The generic task cancel is Dev-3's
/// #588 4b; it calls this for an export until it owns the flag itself.)
#[allow(dead_code)] // the generic task cancel (#588 4b) is its caller
pub fn cancel(task: u64) -> bool {
    let running = RUNNING.lock().unwrap_or_else(|e| e.into_inner());
    match running.iter().find(|(id, _)| *id == task) {
        Some((_, flag)) => {
            flag.set();
            true
        }
        None => false,
    }
}

/// Where the running (or last) export has got to, for the Export screen (#954), which asks every few tenths of a second: no bus topic, so the screen
/// polls this. `index` is the photo being made (1-based), `current` its path; `written` and `problems` (path, why) fill as photos end; `done` is set when the
/// task has ended (cancelled or not).
#[derive(Clone, Default, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportStatus {
    pub task: u64,
    pub index: usize,
    pub total: usize,
    pub current: String,
    pub written: Vec<String>,
    pub problems: Vec<(String, String)>,
    pub done: bool,
    pub cancelled: bool,
}

static STATUS: Mutex<Option<ExportStatus>> = Mutex::new(None);

fn status_edit(task: u64, f: impl FnOnce(&mut ExportStatus)) {
    let mut g = STATUS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = g.as_mut().filter(|s| s.task == task) {
        f(s);
    }
}

/// The last export's progress, or None before any (#954).
#[tauri::command]
pub async fn export_status() -> Option<ExportStatus> {
    STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// The long edge an export may ask for, px (the Export screen's Custom size, #954); no long edge is the original size.
pub const EXPORT_LONG_EDGE_MIN: u32 = 100;
pub const EXPORT_LONG_EDGE_MAX: u32 = 20_000;

/// The folder Export writes to: `out_dir` (Claude's tool may name one), else the `export_folder` setting, made if it is missing. Refused
/// when it is unset or relative ("Choose a folder to export into.": the UI asks for one first)
/// or inside the photo library (an export never lands among the originals).
pub(crate) fn export_dest(cat: &Catalog, out_dir: Option<&str>) -> Result<PathBuf, String> {
    let dest = export_dest_path(cat, out_dir)?;
    std::fs::create_dir_all(&dest).map_err(|e| format!("Could not create the folder {}: {e}", dest.display()))?;
    Ok(dest)
}

/// [`export_dest`]'s checks without making the folder (the room check reads the volume before anything is made, #1050).
pub(crate) fn export_dest_path(cat: &Catalog, out_dir: Option<&str>) -> Result<PathBuf, String> {
    let dest = PathBuf::from(out_dir.map(str::trim).filter(|d| !d.is_empty()).unwrap_or(cat.settings().export_folder.trim()));
    if !dest.is_absolute() {
        return Err("Choose a folder to export into.".into());
    }
    crate::mcp::refuse_library_dir(cat, &dest).map_err(|_| {
        format!("The export folder {} is inside the photo library. Choose a folder outside it: an export could replace an original.", dest.display())
    })?;
    Ok(dest)
}

pub fn name_clashes(dir: &Path, paths: &[String]) -> usize {
    // two photos with one name in this export: the second is -2 inside the export itself, so a name counts once per photo that will find it taken
    let mut taken: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut n = 0;
    for p in paths {
        let stem = file_stem_as_stored(p);
        let name = format!("{stem}.jpg").to_lowercase();
        if dir.join(format!("{stem}.jpg")).exists() || !taken.insert(name) {
            n += 1;
        }
    }
    n
}

/// What the catalog keeps of a receipt.
fn receipt_row(r: &storylight_export::Receipt, task: u64, long_edge: Option<u32>, ran: &Ran) -> storylight_catalog::receipts::ExportReceipt {
    storylight_catalog::receipts::ExportReceipt {
        long_edge,
        mp_milli: ran.mp_milli,
        steps: ran.steps.join(","),
        render_ms: ran.render_ms,
        write_ms: ran.write_ms,
        photo: r.photo.clone(),
        destination: r.destination.to_string(),
        location: r.location.key(),
        bytes: r.bytes,
        fingerprint: format!("{:016x}", r.fingerprint),
        at_ms: r.at_ms,
        task,
    }
}

/// What one photo of an export ran with and how long each stage took (#1066): the part of its receipt that is not the destination's.
#[derive(Clone, Debug, Default)]
struct Ran {
    steps: Vec<&'static str>,
    mp_milli: u32,
    render_ms: u32,
    write_ms: u32,
}

/// An export's way to this computer's folder: the batch, and the staging area the rendered files wait in.
struct LocalExport {
    batch: Option<Box<dyn storylight_export::Batch>>,
    staging: storylight_export::Staging,
    receipts: Vec<storylight_export::Receipt>,
    /// One per receipt, in the same order.
    ran: Vec<Ran>,
}

/// Where staged files wait: the app's own temporary area, never a folder of the person's.
fn staging_root() -> Result<storylight_export::Folder, String> {
    let dir = std::env::temp_dir().join("Storylight").join("export-staging");
    std::fs::create_dir_all(&dir).map_err(|e| format!("Could not make the export's staging folder: {e}"))?;
    storylight_export::Folder::parse(&dir.to_string_lossy()).map_err(|e| e.to_string())
}

fn open_local_export(dest_dir: &Path, task: u64) -> Result<LocalExport, String> {
    use storylight_export::Destination;
    let root = staging_root()?;
    // what a crash left: staging folders of ours nothing has touched for an hour
    storylight_export::Staging::sweep(&root, std::time::Duration::from_secs(3600));
    let folder = storylight_export::Folder::parse(&dest_dir.to_string_lossy()).map_err(|e| e.to_string())?;
    let batch = storylight_export::local::Local::new(&folder).start().map_err(|e| e.to_string())?;
    let staging = storylight_export::Staging::new(&root, task).map_err(|e| e.to_string())?;
    Ok(LocalExport { batch: Some(batch), staging, receipts: Vec::new(), ran: Vec::new() })
}

impl LocalExport {
    /// Stage one rendered photo and send it; the name it got in the folder.
    fn send(&mut self, src: &str, r: Rendered) -> Result<String, Failure> {
        let t = std::time::Instant::now();
        let ran = Ran { steps: r.steps.clone(), mp_milli: r.mp_milli, render_ms: r.render_ms, write_ms: 0 };
        let staged = self.staging.stage("jpg", "image/jpeg", &r.jpeg).map_err(|e| failed(e))?;
        drop(r.jpeg);
        let item = storylight_export::Item { photo: src.to_string(), stem: r.stem };
        let sent = self.batch.as_mut().expect("the batch is open until it ends").add(&staged, &item);
        self.staging.release(&staged);
        let receipt = sent.map_err(|e| failed(e))?;
        let name = receipt.location.name().to_string();
        self.receipts.push(receipt);
        self.ran.push(Ran { write_ms: t.elapsed().as_millis().min(u32::MAX as u128) as u32, ..ran });
        Ok(name)
    }

    /// The end of the batch: finished when the export ran out, given up when it was cancelled. What the check at the end found is logged.
    fn end(&mut self, cancelled: bool) {
        let Some(batch) = self.batch.take() else { return };
        if cancelled {
            batch.abandon();
            return;
        }
        for (photo, why) in batch.finish().problems {
            crate::applog::warn("export", &format!("{}: {why}", crate::applog::base(&photo)));
        }
    }
}

/// The work of the row `photo.export.run`, for the user's Export control and for Claude. What Claude exported is
/// recorded as one library history step when the task has written its files (undo sends them to the Recycle Bin, #55);
/// the user's own exports are not history.
pub fn start_export(cat: Arc<Catalog>, paths: Vec<String>, out_dir: Option<&str>, long_edge: Option<u32>, actor: storylight_catalog::Actor) -> Result<u64, String> {
    start_export_with(cat, paths, out_dir, long_edge, false, actor)
}

/// [`start_export`] with the quality choice (#1066): `high_quality` runs the quality steps that apply ([`crate::export_quality::STEPS`]).
pub fn start_export_with(cat: Arc<Catalog>, paths: Vec<String>, out_dir: Option<&str>, long_edge: Option<u32>, high_quality: bool, actor: storylight_catalog::Actor) -> Result<u64, String> {
    use crate::tasks::{Active, Class, Resource, Spec};
    if let Some(le) = long_edge {
        if !(EXPORT_LONG_EDGE_MIN..=EXPORT_LONG_EDGE_MAX).contains(&le) {
            return Err(format!("The long edge is {le} px: choose between {EXPORT_LONG_EDGE_MIN} and {EXPORT_LONG_EDGE_MAX}, or leave it out for the original size."));
        }
    }
    if paths.is_empty() {
        return Err("Choose at least one photo to export.".into());
    }
    // #1156: a bracket is one picture. Idempotent, so a list the screen or the tool already folded passes through.
    let paths = crate::export_items::fold(&cat, &paths, crate::export_items::Asked::Files).paths;
    // Is there room? Asked before the folder is made or a task started, by the user's Export and Claude's alike (#1050): the same sentence both ways.
    crate::export_room::refuse_if_no_room(&cat, &paths, &export_dest_path(&cat, out_dir)?, long_edge)?;
    let dest_dir = export_dest(&cat, out_dir)?;
    let label = match paths.as_slice() {
        [one] => format!("Export {}", crate::applog::base(one)),
        many => format!("Export {} photos", many.len()),
    };
    let active = Active::start(&Spec { kind: "export", label, resource: Resource::GpuDecode, class: Class::Action, total: 0, writes_disk: false, });
    let task = active.id();
    *STATUS.lock().unwrap_or_else(|e| e.into_inner()) = Some(ExportStatus { task, total: paths.len(), ..Default::default() });
    let cancel = CancelFlag::default();
    RUNNING.lock().unwrap_or_else(|e| e.into_inner()).push((task, cancel.clone()));
    crate::tasks::register_cancel(task, cancel.clone());
    tauri::async_runtime::spawn_blocking(move || {
        let (mut written, mut problems) = (Vec::<String>::new(), Vec::<(String, String)>::new());
        let (mut base_done, mut base_total) = (0usize, 0usize);
        // render -> stage -> send -> finish -> tidy (#1071): the destination is this computer's folder; the staging area is the app's own (never in the
        // person's folder) and is cleared when it drops, whatever ends the export
        let mut sent = match open_local_export(&dest_dir, task) {
            Ok(s) => s,
            Err(why) => {
                RUNNING.lock().unwrap_or_else(|e| e.into_inner()).retain(|(id, _)| *id != task);
                status_edit(task, |s| {
                    s.done = true;
                    s.problems.push((String::new(), why.clone()));
                });
                active.fail(&why);
                return;
            }
        };
        for (i, src) in paths.iter().enumerate() {
            status_edit(task, |s| {
                s.index = i + 1;
                s.current = src.clone();
            });
            let mut last = (0usize, 0usize);
            let result = render_export(&cat, src, JPEG_QUALITY, long_edge, high_quality, &cancel, &mut |done, total| {
                crate::tasks::set_total(task, base_total + total);
                crate::tasks::progress(task, base_done + done);
                last = (done, total);
                !cancel.is_set()
            })
            .and_then(|r| sent.send(src, r));
            base_done += last.1;
            base_total += last.1;
            match result {
                Ok(name) => {
                    let p = dest_dir.join(name).to_string_lossy().into_owned();
                    status_edit(task, |s| s.written.push(p.clone()));
                    written.push(p);
                }
                Err(Failure::Cancelled) => {
                    problems.push((src.clone(), "cancelled".into()));
                    status_edit(task, |s| s.cancelled = true);
                    break;
                }
                Err(Failure::Failed(why)) => {
                    crate::applog::warn("export", &format!("{}: {why}", crate::applog::base(src)));
                    status_edit(task, |s| s.problems.push((src.clone(), why.clone())));
                    problems.push((src.clone(), why));
                }
            }
        }
        RUNNING.lock().unwrap_or_else(|e| e.into_inner()).retain(|(id, _)| *id != task);
        status_edit(task, |s| {
            s.done = true;
            s.cancelled |= cancel.is_set();
        });
        sent.end(cancel.is_set());
        let n = written.len();
        let receipts: Vec<storylight_catalog::receipts::ExportReceipt> = sent.receipts.iter().zip(sent.ran.iter()).map(|(r, ran)| receipt_row(r, task, long_edge, ran)).collect();
        // What Claude wrote is one history step, so it can be undone; the files of a cancelled export are in it too. The receipts go with it (one undo
        // takes both); a person's export has no step, so its receipts are written alone. A receipt that cannot be written never fails the export.
        let unrecorded = actor == storylight_catalog::Actor::Assistant
            && n > 0
            && crate::commands::photo_export::record_with(&cat, task, &written.iter().map(PathBuf::from).collect::<Vec<_>>(), receipts.clone()).is_err();
        if actor != storylight_catalog::Actor::Assistant {
            if let Err(e) = crate::commands::photo_export::record_receipts(&cat, task, &receipts) {
                crate::applog::warn("export", &format!("could not write the export's receipts: {e}"));
            }
        }
        if unrecorded {
            active.finish(&format!("{n} exported, but the step could not be recorded, so history_undo cannot remove them"));
        } else if cancel.is_set() && n == 0 {
            active.fail("cancelled");
        } else if cancel.is_set() {
            active.finish(&format!("{n} exported, then cancelled"));
        } else if n == 0 {
            active.fail(&problems.first().map(|(_, why)| why.clone()).unwrap_or_else(|| "nothing was exported".into()));
        } else if problems.is_empty() {
            active.finish(&format!("{n} exported"));
        } else {
            active.finish(&format!("{n} exported, {} failed", problems.len()));
        }
    });
    Ok(task)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #1001 (JW 238): a full-size draw uses RCD when the setting is on, in every size band: under the frame's own size (4097 to the frame:
    /// MHC until now, which kept the green and cyan rims round small lights), at it, over it and with no size. Off means MHC everywhere.
    #[test]
    fn every_full_size_export_band_takes_the_rcd_setting() {
        use storylight_pipeline::DemosaicMethod::{Mhc, Rcd};
        let frame = Some((8192, 5464)); // a 45 MP R5 frame
        for long_edge in [None, Some(4097), Some(6000), Some(8191), Some(8192), Some(12000)] {
            assert_eq!(full_draw_demosaic(true, long_edge, frame), Rcd, "setting on, size {long_edge:?}");
            assert_eq!(full_draw_demosaic(false, long_edge, frame), Mhc, "setting off, size {long_edge:?}");
        }
        assert_eq!(full_draw_demosaic(true, Some(5000), None), Rcd, "and before the frame's size is known");
    }
    /// #1066: the one decision for every size band. Over the fit limit, or no size: full size, whatever the choice. Under it: the one pass, unless High
    /// quality is on and the photo is a raw (the quality step full_size_draw). A non-raw never draws at full size by choice (nothing to demosaic).
    #[test]
    fn a_small_export_draws_at_full_size_only_for_a_raw_with_high_quality_on() {
        let edges = [Some(64), Some(256), Some(2048), Some(FIT_MAX - 1), Some(FIT_MAX), Some(FIT_MAX + 1), Some(6000), Some(8192), Some(12000)];
        for le in edges {
            let over = le.is_some_and(|le| le > FIT_MAX);
            assert_eq!(draws_full_size(false, true, le), over, "a raw, High quality off, at {le:?}: today's draw");
            assert_eq!(draws_full_size(false, false, le), over, "a non-raw, off, at {le:?}");
            assert!(draws_full_size(true, true, le), "a raw with High quality at {le:?} draws at full size");
            assert_eq!(draws_full_size(true, false, le), over, "a non-raw with it on at {le:?} is unchanged");
        }
        assert!(draws_full_size(false, true, None) && draws_full_size(false, false, None), "no size: full size");
    }

    /// #996: a taker that asks again while it holds the engine is refused by name (it would wait on itself), and the first still works.
    #[test]
    fn a_nested_take_is_refused_by_name_not_deadlocked() {
        let _own = engine_test_lock();
        if !gpu_or_skip("a nested take") {
            return;
        }
        let first = take_engine("outer taker").expect("an engine");
        let err = take_engine("inner taker").err().expect("the nested take is refused");
        assert!(err.contains("outer taker") && err.contains("inner taker") && err.contains("nested"), "{err}");
        drop(first);
        drop(take_engine("after").expect("the gate is open again"));
    }

    /// #996: a taker that panics or errors still gives the engine back: the gate opens and the engine is parked, not lost.
    #[test]
    fn a_taker_that_panics_still_parks_the_engine_and_opens_the_gate() {
        let _own = engine_test_lock();
        if !gpu_or_skip("a panicking taker") {
            return;
        }
        let made0 = ENGINES_MADE.load(SeqCst);
        let t = std::thread::Builder::new().name("engine-panicker".into()).spawn(|| {
            let _g = take_engine("panicker").expect("an engine");
            panic!("a taker fails while it holds the engine");
        }).unwrap();
        assert!(t.join().is_err());
        assert!(engine_parked(), "the engine was parked by the guard's drop");
        drop(take_engine("next").expect("the gate is open"));
        assert_eq!(ENGINES_MADE.load(SeqCst), made0, "and no engine was made again");
    }

    /// #996: under graphics-memory pressure the parked engine goes; the next taker remakes ONE (lazily).
    #[test]
    fn graphics_memory_pressure_drops_the_parked_engine_and_the_next_taker_remakes_one() {
        let _own = engine_test_lock();
        if !gpu_or_skip("a pressure drop") {
            return;
        }
        assert!(engine_parked());
        drop_engines_for_pressure();
        assert!(!engine_parked() && !window_engine_kept(), "nothing is kept under pressure");
        let made0 = ENGINES_MADE.load(SeqCst);
        drop(take_engine("after pressure").expect("remade"));
        assert_eq!(ENGINES_MADE.load(SeqCst) - made0, 1, "one engine remade, once");
        drop(take_engine("again").expect("reused"));
        assert_eq!(ENGINES_MADE.load(SeqCst) - made0, 1, "and then reused");
    }

    /// #996: the shared command lane never stalls behind a long holder: after its patience it gets an EXTRA engine, which is dropped (not parked)
    /// when it is done, so one engine is parked at the end and the holder is untouched.
    #[test]
    fn a_taker_on_the_command_lane_does_not_wait_forever_and_leaves_one_engine() {
        let _own = engine_test_lock();
        if !gpu_or_skip("a lane taker") {
            return;
        }
        let holder = take_engine("long holder").expect("an engine");
        let lane = std::thread::Builder::new().name("lane:test".into()).spawn(|| {
            let t = Instant::now();
            let extra = take_engine("lane taker").expect("an extra engine, not an error");
            let waited = t.elapsed();
            drop(extra);
            waited
        }).unwrap();
        let waited = lane.join().unwrap();
        assert!(waited >= LANE_PATIENCE && waited < Duration::from_secs(10), "it waited its patience, not the 30 s: {waited:?}");
        assert!(!engine_parked(), "the extra engine was not parked beside the held one");
        drop(holder);
        assert!(engine_parked(), "the holder's engine is the one parked");
    }

    /// #996 step 2c: a place-1 taker (Develop's 1:1 window, Auto) behind a long holder gets an engine after about a second, not after 30 s; the extra one is
    /// dropped when it is done and the holder's is the one parked.
    #[test]
    fn a_place_1_taker_behind_a_long_holder_gets_an_engine_in_about_a_second() {
        let _own = engine_test_lock();
        if !gpu_or_skip("a place-1 taker") {
            return;
        }
        let holder = take_engine("export").expect("an engine");
        for kind in ["window", "Auto"] {
            let w = std::thread::Builder::new().name(format!("engine-{kind}")).spawn(move || {
                let t = Instant::now();
                let extra = take_engine(kind).expect("an extra engine, not an error");
                let waited = t.elapsed();
                drop(extra);
                waited
            }).unwrap();
            let waited = w.join().unwrap();
            assert!(waited >= PLACE1_PATIENCE && waited < Duration::from_secs(10), "{kind} waited its patience, not the 30 s: {waited:?}");
        }
        assert!(!engine_parked(), "the extra engines were dropped, not parked beside the held one");
        drop(holder);
        assert!(engine_parked(), "the holder's engine is the one parked");
    }

    /// #996: two takers at once make ONE engine; the second waits for the first to give it back and then reuses it.
    #[test]
    fn two_takers_at_once_make_one_engine_and_the_second_waits() {
        let _own = engine_test_lock();
        if !gpu_or_skip("two takers at once") {
            return;
        }
        let made0 = ENGINES_MADE.load(SeqCst);
        let first = take_engine("test first").expect("an engine");
        let waiter = std::thread::Builder::new().name("engine-waiter".into()).spawn(|| {
            let got = take_engine("test second").expect("an engine for the second taker");
            drop(got);
        }).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        assert!(!waiter.is_finished(), "the second taker waits while the first holds the engine");
        drop(first);
        waiter.join().unwrap();
        assert_eq!(ENGINES_MADE.load(SeqCst) - made0, 0, "no engine was made beside the parked one");
        assert!(engine_parked(), "one engine is parked at the end");
    }


    struct Fixture {
        dir: PathBuf,
        cat: Catalog,
        src: String,
        dest: PathBuf,
    }

    /// A 1200x800 JPEG in a folder of its own, a throwaway catalog and an empty destination.
    fn fixture(name: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("sl-export-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("dest")).unwrap();
        let img = image::RgbImage::from_fn(1200, 800, |x, y| image::Rgb([(x / 5) as u8, (y / 4) as u8, 90]));
        let src = dir.join("IMG_0001.jpg");
        img.save(&src).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("c.slcat"), None).unwrap();
        Fixture { src: storylight_ingest::pathkey::canon(&src.to_string_lossy()), dest: dir.join("dest"), cat, dir }
    }

    fn no_progress() -> impl FnMut(usize, usize) -> bool {
        |_, _| true
    }

    fn skip_without_gpu() -> bool {
        !gpu_or_skip("the export test")
    }

    /// #889: the engine lock is structural. A test thread that takes the engine without holding `engine_test_lock` is refused with a panic that
    /// names it; a holder is let through, asking again (re-entrant) does not deadlock, and a helper thread of no test is let through while a test
    /// holds the lock. (`assert_engine_lock_held` is `take_engine`'s check; it needs no GPU.)
    #[test]
    fn the_engine_test_lock_is_structural_and_re_entrant() {
        let refused = |name: &str| {
            std::thread::Builder::new()
                .name(name.into())
                .spawn(|| std::panic::catch_unwind(assert_engine_lock_held).err().map(|e| e.downcast_ref::<String>().cloned().unwrap_or_default()))
                .unwrap()
                .join()
                .unwrap()
        };
        let why = refused("some::test_that_forgot").expect("a test thread without the lock is refused");
        assert!(why.contains("some::test_that_forgot") && why.contains("engine_test_lock"), "the panic names the test: {why}");
        let own = engine_test_lock();
        assert_engine_lock_held(); // the holder
        let again = engine_test_lock(); // re-entrant: no deadlock
        assert_engine_lock_held();
        drop(again);
        assert_engine_lock_held(); // the outer hold is still there
        assert!(refused("another::test").is_some(), "the lock is this thread's own: another test thread still needs its own");
        let helper = std::thread::Builder::new().name("a-pool-thread".into()).spawn(|| std::panic::catch_unwind(assert_engine_lock_held).is_ok()).unwrap().join().unwrap();
        assert!(helper, "a thread of no test is let through while a test holds the lock");
        drop(own);
    }

    /// The look fingerprint of the cache's own path (#1038): synthetic pictures made in code, each developed through `develop_photo` (a stored edit,
    /// the fit branch) at 256 px as the rendered-picture cache draws them, hashed at 8 bits and compared with `LOOK_TABLE` beside `RENDER_VERSION`
    /// (`crates/ingest/src/rendered.rs`). A difference means the look changed: raise `RENDER_VERSION` and update the table. The raw path has its
    /// own (`crates/pipeline/src/tests/look_fingerprint.rs`).
    #[test]
    fn the_cache_path_look_matches_the_fingerprint_table() {
        let _own = engine_test_lock();
        if skip_without_gpu() {
            return;
        }
        let f = fixture("look");
        let ramp = f.dir.join("ramp.png");
        image::RgbImage::from_fn(600, 400, |x, y| {
            let v = (x * 255 / 599) as u8;
            image::Rgb([v, (v as u32 * (400 - y) / 400) as u8, v / 2])
        })
        .save(&ramp)
        .unwrap();
        let chart = f.dir.join("chart.png");
        image::RgbImage::from_fn(600, 400, |x, y| {
            let (px, py) = (x * 8 / 600, y * 8 / 400);
            image::Rgb([((px * 37 + py * 11) % 8 * 36) as u8, ((px * 5 + py * 29) % 8 * 36) as u8, ((px * 13 + py * 3) % 8 * 36) as u8])
        })
        .save(&chart)
        .unwrap();
        let edits: &[(&str, &str)] = &[
            ("defaults", ""),
            ("exposure+1", r#"{"exposure":1.0}"#),
            ("hsl", r#"{"hsl_hue_red":50,"hsl_sat_green":40,"hsl_lum_blue":-30}"#),
            ("mask", r#"{"masks":[{"id":"m1","name":"m","amount":100,"components":[{"op":"add","kind":"linear","x0":0,"y0":0,"x1":100,"y1":0}],"local":{"exposure":1.0}}]}"#),
            ("crop", r#"{"crop_left":0.1,"crop_right":0.3,"crop_top":0.2,"crop_bottom":0.1}"#),
        ];
        let mut rows = Vec::new();
        for (frame, path) in [("ramp", &ramp), ("chart", &chart)] {
            let src = storylight_ingest::pathkey::canon(&path.to_string_lossy());
            for (name, json) in edits {
                if json.is_empty() {
                    let _ = f.cat.develop_set(&src, "{}");
                } else {
                    f.cat.develop_set(&src, json).unwrap();
                }
                let dev = develop_photo(&f.cat, &src, Some(256), &CancelFlag::default(), &mut no_progress()).unwrap_or_else(|e| panic!("{frame}/{name}: {}", e.message()));
                rows.push((format!("app/{frame}/{name}"), storylight_ingest::rendered::look_hash(dev.image.w, dev.image.h, &dev.image.rgb)));
            }
        }
        // the edits really move the picture: every row of a frame differs from the others, or the test would pass whatever the shaders did
        for frame in ["ramp", "chart"] {
            let mine: Vec<&String> = rows.iter().filter(|(n, _)| n.starts_with(&format!("app/{frame}/"))).map(|(_, h)| h).collect();
            let mut unique = mine.clone();
            unique.sort();
            unique.dedup();
            assert_eq!(unique.len(), mine.len(), "{frame}: two edits drew the same picture, so one of them does nothing here");
        }
        if let Some(why) = storylight_ingest::rendered::look_mismatch(storylight_pipeline::dxc::choice().id, &rows, "cache path") {
            panic!("{why}");
        }
    }

    /// The whole path on a JPEG source: the stored edit's crop sets the size, the flag is in the
    /// file, the engine is kept for the next export, and a second export never replaces the first.
    #[test]
    fn an_export_writes_the_developed_photo_and_never_replaces_a_file() {
        let _own = engine_test_lock();
        if skip_without_gpu() {
            return;
        }
        let f = fixture("whole");
        f.cat.develop_set(&f.src, r#"{"crop_left":0.25,"crop_right":0.25}"#).unwrap();
        f.cat.set_flag(&storylight_ingest::location::File::parse(&f.src).unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
        let cancel = CancelFlag::default();
        let a = export_photo(&f.cat, &f.src, &f.dest, JPEG_QUALITY, None, &cancel, &mut no_progress()).expect("exported");
        assert_eq!(a.path.file_name().unwrap(), "IMG_0001.jpg");
        assert_eq!((a.width, a.height), (600, 800), "the crop is half the width");
        let bytes = std::fs::read(&a.path).unwrap();
        let img = image::load_from_memory_with_format(&bytes, image::ImageFormat::Jpeg).expect("a JPEG");
        assert_eq!((img.width(), img.height()), (600, 800));
        let has = |needle: &[u8]| bytes.windows(needle.len()).any(|w| w == needle);
        assert!(has(b"xmpDM:pick=\"1\"") && has(b"ICC_PROFILE\0") && has(b"Exif\0\0"), "pick flag, profile and EXIF are in the file");
        assert!(engine_parked(), "the device is kept for the next export");
        let b = export_photo(&f.cat, &f.src, &f.dest, JPEG_QUALITY, None, &cancel, &mut no_progress()).expect("exported again");
        assert_eq!(b.path.file_name().unwrap(), "IMG_0001-2.jpg", "the first file is left alone");
        assert_eq!(std::fs::read(&a.path).unwrap(), bytes);
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    /// #1050's measurement, not a check: `STORYLIGHT_1050_PHOTOS` names copies (a ";"-separated list of files, copies of test raws), `STORYLIGHT_1050_OUT` a folder for the
    /// CSV. Each photo is exported with its default edit at the original size, 2048 and 1024; one line per export: name, kind, width, height, bytes. Run it with
    /// `--ignored`; it needs the GPU and writes only into the temp folder and the CSV.
    #[test]
    #[ignore]
    fn measure_export_bytes_per_pixel_1050() {
        let _own = engine_test_lock();
        if skip_without_gpu() {
            return;
        }
        let (Ok(list), Ok(out)) = (std::env::var("STORYLIGHT_1050_PHOTOS"), std::env::var("STORYLIGHT_1050_OUT")) else { return };
        let f = fixture("measure1050");
        let mut csv = String::from("photo,edge,width,height,bytes\n");
        for p in list.split(';').filter(|p| !p.is_empty()) {
            let src = storylight_ingest::pathkey::canon(p);
            for edge in [None, Some(2048u32), Some(1024u32)] {
                let _ = std::fs::remove_dir_all(&f.dest);
                std::fs::create_dir_all(&f.dest).unwrap();
                let name = Path::new(p).file_name().unwrap().to_string_lossy().into_owned();
                match export_photo(&f.cat, &src, &f.dest, JPEG_QUALITY, edge, &CancelFlag::default(), &mut no_progress()) {
                    Ok(e) => csv.push_str(&format!("{name},{},{},{},{}\n", edge.map_or("original".to_string(), |e| e.to_string()), e.width, e.height, e.bytes)),
                    Err(_) => csv.push_str(&format!("{name},{},failed,,\n", edge.map_or("original".to_string(), |e| e.to_string()))),
                }
            }
        }
        std::fs::write(Path::new(&out).join("bytes-per-pixel.csv"), csv).unwrap();
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    /// #1071 step (i): what `start_export` makes today, pinned on main's code BEFORE the export moves onto the `export` crate, so "no visible change" is a
    /// test and not a promise. Three photos in one export (two different pictures that share the file name `IMG_0001.jpg`, and one that is not there), then
    /// the same two at a long edge of 600 into a second folder, then the first again into the first folder (a name already taken). Pinned: the file
    /// names written (the second picture of a name gets `-2`, the third `-3`, nothing is overwritten), the bytes of each (fingerprint), the status the
    /// Export screen reads (written, problems, done, cancelled), and that nothing else is left in the destination.
    #[test]
    fn start_export_makes_these_names_and_these_bytes() {
        let _own = engine_test_lock();
        if skip_without_gpu() {
            return;
        }
        let f = fixture("pin1071");
        let cat = std::sync::Arc::new(f.cat);
        let make = |sub: &str, seed: u8| -> String {
            let d = f.dir.join(sub);
            std::fs::create_dir_all(&d).unwrap();
            let img = image::RgbImage::from_fn(1200, 800, |x, y| image::Rgb([(x / 5) as u8 ^ seed, (y / 4) as u8, 90u8.wrapping_add(seed)]));
            let p = d.join("IMG_0001.jpg");
            img.save(&p).unwrap();
            storylight_ingest::pathkey::canon(&p.to_string_lossy())
        };
        let (a, b) = (make("a", 0), make("b", 40));
        let gone = storylight_ingest::pathkey::canon(&f.dir.join("c").join("IMG_0002.jpg").to_string_lossy());
        let run = |paths: Vec<String>, dest: &Path, long_edge: Option<u32>| -> ExportStatus {
            let task = start_export(cat.clone(), paths, Some(&dest.to_string_lossy()), long_edge, storylight_catalog::Actor::User).expect("started");
            for _ in 0..600 {
                if let Some(s) = STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|s| s.task == task && s.done) {
                    // the task's own end (its line) is written just after `done`: let the worker finish before the folder is read
                    std::thread::sleep(std::time::Duration::from_millis(300));
                    return s;
                }
                std::thread::sleep(std::time::Duration::from_millis(100));
            }
            panic!("the export did not finish in 60 s");
        };
        let listing = |dir: &Path| -> Vec<(String, u64)> {
            let mut v: Vec<(String, u64)> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap()).map(|e| (e.file_name().to_string_lossy().into_owned(), fingerprint(&std::fs::read(e.path()).unwrap()))).collect();
            v.sort();
            v
        };
        let base = |p: &String| Path::new(p).file_name().unwrap().to_string_lossy().into_owned();
        let one = run(vec![a.clone(), gone.clone(), b.clone()], &f.dest, None);
        let second = f.dir.join("dest2");
        let small = run(vec![a.clone(), b.clone()], &second, Some(600));
        let again = run(vec![a.clone()], &f.dest, None);
        let (l1, l2) = (listing(&f.dest), listing(&second));
        // #1071: a receipt for every file made (a person's export: receipts, no history step), where it went, how big, its fingerprint
        let key_of = |dir: &Path, name: &str| storylight_ingest::location::File::parse(&dir.join(name).to_string_lossy()).unwrap().key();
        let mine = cat.export_receipts_of(&a).unwrap();
        assert_eq!(mine.iter().map(|r| r.location.clone()).collect::<Vec<_>>(), [key_of(&f.dest, "IMG_0001.jpg"), key_of(&second, "IMG_0001.jpg"), key_of(&f.dest, "IMG_0001-3.jpg")], "photo a: three exports, three receipts");
        assert!(mine.iter().all(|r| r.destination == "local" && r.task != 0 && r.bytes > 0 && r.at_ms > 0));
        assert_eq!(mine[0].fingerprint, format!("{:016x}", l1[2].1), "the receipt's fingerprint is the file's");
        assert_eq!(mine[0].bytes, std::fs::metadata(f.dest.join("IMG_0001.jpg")).unwrap().len());
        assert_eq!(cat.export_receipts_of(&b).unwrap().len(), 2, "photo b: two");
        assert!(cat.export_receipts_of(&gone).unwrap().is_empty(), "the photo that was not there has none");
        assert_eq!(cat.history_list(crate::commands::history::LIBRARY, 10).unwrap().len(), 0, "a person's export is not history");
        eprintln!("PIN1071 one written={:?} problems={} cancelled={} files={l1:x?}", one.written.iter().map(base).collect::<Vec<_>>(), one.problems.len(), one.cancelled);
        eprintln!("PIN1071 small written={:?} files={l2:x?}", small.written.iter().map(base).collect::<Vec<_>>());
        eprintln!("PIN1071 again written={:?}", again.written.iter().map(base).collect::<Vec<_>>());
        let staging_left = |why: &str| {
            let root = std::env::temp_dir().join("Storylight").join("export-staging");
            let ours: Vec<String> = std::fs::read_dir(&root).map(|d| d.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.starts_with(&format!("export-{}-", std::process::id()))).collect()).unwrap_or_default();
            assert!(ours.is_empty(), "{why}: the staging area is tidied, left {ours:?}");
        };
        staging_left("after three exports, one with a failure");
        // a cancel: asked at once, whatever it got to, the task ends cancelled with no staging left and only whole files in the folder
        let third = f.dir.join("dest3");
        let task = start_export(cat.clone(), vec![a.clone(), b.clone(), a.clone()], Some(&third.to_string_lossy()), None, storylight_catalog::Actor::User).expect("started");
        assert!(cancel(task), "the running export is found");
        let stopped = (0..600)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                STATUS.lock().unwrap_or_else(|e| e.into_inner()).clone().filter(|s| s.task == task && s.done)
            })
            .expect("a cancelled export still ends");
        std::thread::sleep(std::time::Duration::from_millis(300));
        assert!(stopped.cancelled, "the status says cancelled");
        staging_left("after a cancel");
        for (name, h) in listing(&third) {
            assert!([0xbfa3e98ea6dfed82, 0x572bca23e00e35dd].contains(&h), "{name} is a whole file, never half of one");
        }
        let _ = std::fs::remove_dir_all(&f.dir);
        let names = |l: &[(String, u64)]| l.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>();
        assert_eq!(one.written.iter().map(base).collect::<Vec<_>>(), ["IMG_0001.jpg", "IMG_0001-2.jpg"]);
        assert_eq!((one.problems.len(), one.problems[0].0.as_str(), one.total, one.done, one.cancelled), (1, gone.as_str(), 3, true, false));
        assert_eq!(small.written.iter().map(base).collect::<Vec<_>>(), ["IMG_0001.jpg", "IMG_0001-2.jpg"]);
        assert_eq!(again.written.iter().map(base).collect::<Vec<_>>(), ["IMG_0001-3.jpg"]);
        assert_eq!(names(&l1), ["IMG_0001-2.jpg", "IMG_0001-3.jpg", "IMG_0001.jpg"], "nothing else is in the folder");
        assert_eq!(names(&l2), ["IMG_0001-2.jpg", "IMG_0001.jpg"]);
        // the bytes, recorded by running this test on main's code (2d09a5cc): the moved export must write these very files
        assert_eq!(l1.iter().map(|(_, h)| *h).collect::<Vec<_>>(), [0xbfa3e98ea6dfed82, 0x572bca23e00e35dd, 0x572bca23e00e35dd], "the original-size files");
        assert_eq!(l2.iter().map(|(_, h)| *h).collect::<Vec<_>>(), [0xfe989b28b3941158, 0xb5481899f9021223], "the 600 px files");
        assert_eq!(l1[2].1, l1[1].1, "the third file is the first picture again, byte for byte");
        assert_ne!(l1[0].1, l1[2].1, "the second picture is a different file");
    }

    /// FNV-1a over the bytes: a stable fingerprint for the pins below (no dependency; the same on every machine).
    fn fingerprint(bytes: &[u8]) -> u64 {
        bytes.iter().fold(0xcbf29ce484222325u64, |h, b| (h ^ *b as u64).wrapping_mul(0x100000001b3))
    }

    /// #933 S5, the Code Reviewer's condition 3: with Trained denoise OFF an export is byte for byte what MAIN's code made before the feature
    /// (these fingerprints were recorded by running this test on main's export code, 70c03628). It holds for a photo whose edit has the flag
    /// off, and for a stray flag on a photo that is not a raw (the checkbox is disabled there; a paste may still carry it).
    #[test]
    fn with_trained_denoise_off_the_export_is_the_picture_main_made() {
        let _own = engine_test_lock();
        if skip_without_gpu() {
            return;
        }
        const MAINS: u64 = 0x7046fdda7da7b7e5;
        let f = fixture("pin");
        let cancel = CancelFlag::default();
        let rgb = |f: &Fixture| develop_photo(&f.cat, &f.src, None, &cancel, &mut no_progress()).expect("developed").image.rgb;
        let off = fingerprint(&rgb(&f));
        f.cat.develop_set(&f.src, r#"{"trained_denoise":true}"#).unwrap();
        let stray = fingerprint(&rgb(&f));
        let _ = std::fs::remove_dir_all(&f.dir);
        eprintln!("PIN off={off:#018x} stray={stray:#018x}");
        assert_eq!(off, MAINS, "the flag-off export is main's picture");
        assert_eq!(stray, off, "a stray flag on a JPEG changes nothing");
    }

    /// #954: a Small export's long edge is what was asked for, the original's is the crop's, and a photo smaller than the ask is not enlarged.
    #[test]
    fn a_sized_export_has_the_asked_long_edge_and_is_never_enlarged() {
        let _own = engine_test_lock();
        if skip_without_gpu() {
            return;
        }
        let f = fixture("sized");
        let cancel = CancelFlag::default();
        let small = export_photo(&f.cat, &f.src, &f.dest, JPEG_QUALITY, Some(600), &cancel, &mut no_progress()).expect("exported small");
        assert_eq!(small.width.max(small.height), 600, "the long edge is the one asked for");
        assert_eq!((small.width, small.height), (600, 400), "the shape is kept");
        let huge = export_photo(&f.cat, &f.src, &f.dest, JPEG_QUALITY, Some(5000), &cancel, &mut no_progress()).expect("exported at 5000");
        assert_eq!((huge.width, huge.height), (1200, 800), "a photo smaller than the ask stays as it is");
        let orig = export_photo(&f.cat, &f.src, &f.dest, JPEG_QUALITY, None, &cancel, &mut no_progress()).expect("exported original");
        assert_eq!((orig.width, orig.height), (1200, 800), "the original size is the photo's");
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    /// #954: the Export screen counts the names that are already taken in the folder (those are written as -2, -3), a folder that is not there has none,
    /// and two photos of one name in the same export count the second.
    #[test]
    fn the_name_clash_count_matches_what_is_in_the_folder() {
        let dir = std::env::temp_dir().join(format!("sl-export-clash-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("A.jpg"), b"x").unwrap();
        std::fs::write(dir.join("B.jpg"), b"x").unwrap();
        let p = |n: &str| format!("C:/shoot/{n}");
        assert_eq!(name_clashes(&dir, &[p("A.cr2"), p("B.cr2"), p("C.cr2")]), 2);
        assert_eq!(name_clashes(&dir, &[p("C.cr2")]), 0);
        assert_eq!(name_clashes(&dir, &[p("C.cr2"), p("c.jpg")]), 1, "the second C of this export is -2 on its own");
        assert_eq!(name_clashes(&dir.join("not-there"), &[p("A.cr2")]), 0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Stopped between tiles: the typed outcome and no file.
    #[test]
    fn the_export_folder_is_the_setting_and_an_unset_or_library_one_is_refused() {
        let f = fixture("folder");
        let save = |folder: &str| {
            let mut s = f.cat.settings();
            s.export_folder = folder.into();
            f.cat.save_settings(&s).unwrap();
        };
        assert!(export_dest(&f.cat, None).unwrap_err().contains("Choose a folder"), "unset: the UI is to ask first");
        save("relative/out");
        assert!(export_dest(&f.cat, None).is_err(), "a relative folder is refused");
        let out = f.dir.join("out").join("deeper");
        save(&out.to_string_lossy());
        assert_eq!(export_dest(&f.cat, None).unwrap(), out);
        assert!(out.is_dir(), "a missing folder is made");
        // Changing the setting (what the Export control does) is the next export's folder.
        let other = f.dir.join("other");
        save(&other.to_string_lossy());
        assert_eq!(export_dest(&f.cat, None).unwrap(), other);
        // A collection's own folder is never an export destination.
        let coll = f.dir.join("coll");
        std::fs::create_dir_all(&coll).unwrap();
        f.cat.collection_add(&storylight_ingest::pathkey::canon_keep_case(&coll.to_string_lossy()), "Coll", "registered").unwrap();
        save(&coll.to_string_lossy());
        assert!(export_dest(&f.cat, None).unwrap_err().contains("inside the photo library"), "a collection's folder is refused");
    }

    #[test]
    fn a_cancelled_export_leaves_no_file() {
        let _own = engine_test_lock();
        if skip_without_gpu() {
            return;
        }
        let f = fixture("cancel");
        let r = export_photo(&f.cat, &f.src, &f.dest, JPEG_QUALITY, None, &CancelFlag::default(), &mut |_, _| false);
        assert!(matches!(r, Err(Failure::Cancelled)), "{r:?}");
        assert_eq!(std::fs::read_dir(&f.dest).unwrap().count(), 0, "nothing was written");
        assert!(engine_parked(), "the engine is still usable after a cancel");
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    #[test]
    fn a_missing_or_unreadable_photo_is_a_plain_failure() {
        let _own = engine_test_lock();
        let f = fixture("missing");
        let r = export_photo(&f.cat, "C:/nope/none.jpg", &f.dest, JPEG_QUALITY, None, &CancelFlag::default(), &mut no_progress());
        assert!(matches!(r, Err(Failure::Failed(_))), "{r:?}");
        let _ = std::fs::remove_dir_all(&f.dir);
    }

    /// #791 (from #828 1b): each tile's picture of a photo comes as a small JPEG, one per tile, as it is made, instant ones first, and the pictures look
    /// like what the words say (Low key darker than Bright and open, Auto 100 moves the picture more than Auto 50 does); a stop ends the run.
    /// #1144: what reads a photo (Auto, a vibe's look) reads it with its art filter off, or it would cancel the filter.
    #[test]
    fn a_reading_of_the_photo_sees_its_art_filter_off() {
        let _own = engine_test_lock();
        if !gpu_or_skip("the art filter and the readers") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-artread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("a.jpg");
        image::RgbImage::from_fn(160, 120, |x, y| image::Rgb([40 + x as u8, 60 + y as u8, 90])).save(&file).unwrap();
        let cat = Catalog::open_at(&root.join("c.slcat"), None).unwrap().0;
        let src = file.to_string_lossy().into_owned();
        let cancel = CancelFlag::default();
        let read = || {
            let auto = auto_reading(&cat, &src, &cancel).unwrap_or_else(|f| panic!("{}", f.message()));
            let look = measure_look(&cat, &src, &cancel, None).unwrap_or_else(|f| panic!("{}", f.message()));
            let neutral = measure_neutral_look(&cat, &src, &cancel).unwrap_or_else(|f| panic!("{}", f.message()));
            format!("{auto} {look:?} {neutral:?}")
        };
        let without = read();
        cat.transaction(|tx| tx.develop_write(&storylight_ingest::location::File::parse(&src).unwrap(), r#"{"art_filter":{"id":"noir","strength":100}}"#)).unwrap();
        assert_eq!(read(), without);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1144: a filter square on a real engine differs from the live picture and leaves the live edit as it was.
    #[test]
    fn a_filter_square_is_drawn_and_the_engine_keeps_the_live_edit() {
        let _own = engine_test_lock();
        if !gpu_or_skip("the filter squares") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-artsquare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("a.jpg");
        image::RgbImage::from_fn(160, 120, |x, y| image::Rgb([40 + x as u8, 60 + y as u8, 90])).save(&file).unwrap();
        let cat = Catalog::open_at(&root.join("c.slcat"), None).unwrap().0;
        let live: crate::DevelopEdit = serde_json::from_str(r#"{"exposure":0.4,"masks":[{"id":"m","components":[{"kind":"luminance","lo":50}],"local":{"exposure":1}}]}"#).unwrap();
        let noir: crate::DevelopEdit = serde_json::from_str(r#"{"exposure":0.4,"art_filter":{"id":"noir","strength":100}}"#).unwrap();
        with_photo(&cat, &file.to_string_lossy(), &CancelFlag::default(), Some(live), &mut |vp| {
            let before = vp.export_fit_rgb8(64)?;
            let square = crate::render::filter_tile(vp, &noir, 64)?;
            assert_ne!(square.rgb, before.rgb, "the filter shows");
            assert_eq!(vp.export_fit_rgb8(64)?.rgb, before.rgb, "and the live edit, its mask included, is back");
            Ok(())
        })
        .unwrap_or_else(|f| panic!("{}", f.message()));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1146: on a chart of colours and greys, no two filters (nor a filter and no filter) give nearly the same picture, the
    /// black-and-white ones have no colour anywhere, and the ones that darken the edges darken the corners.
    #[test]
    fn the_art_filters_differ_from_each_other_and_keep_their_promises() {
        let _own = engine_test_lock();
        if !gpu_or_skip("the art filters' chart") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-artchart-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let file = root.join("chart.png");
        // 6 columns x 4 rows of patches: skin, sky, leaf and strong hues at three brightnesses, and a grey ramp
        let hues: [[u8; 3]; 6] = [[200, 150, 120], [90, 140, 210], [80, 130, 60], [200, 50, 45], [225, 200, 60], [150, 80, 170]];
        image::RgbImage::from_fn(360, 240, |x, y| {
            let (i, j) = ((x / 60) as usize, (y / 60) as usize);
            let c = match j {
                0 => hues[i],
                1 => hues[i].map(|v| v / 4),
                2 => hues[i].map(|v| v / 2 + 127),
                _ => [(x * 255 / 359) as u8; 3],
            };
            image::Rgb(c)
        })
        .save(&file)
        .unwrap();
        let cat = Catalog::open_at(&root.join("c.slcat"), None).unwrap().0;
        let mut pictures: Vec<(&str, Vec<u8>)> = Vec::new();
        with_photo(&cat, &file.to_string_lossy(), &CancelFlag::default(), Some(crate::DevelopEdit::default()), &mut |vp| {
            pictures.push(("none", vp.export_fit_rgb8(360)?.rgb));
            for f in crate::art_filters::ALL {
                let edit: crate::DevelopEdit = serde_json::from_value(serde_json::json!({ "art_filter": { "id": f.id, "strength": 100 } }))?;
                pictures.push((f.id, crate::render::filter_tile(vp, &edit, 360)?.rgb));
            }
            Ok(())
        })
        .unwrap_or_else(|f| panic!("{}", f.message()));
        let mean = |a: &[u8], b: &[u8]| a.iter().zip(b).map(|(x, y)| x.abs_diff(*y) as f64).sum::<f64>() / a.len() as f64;
        let mut close = Vec::new();
        for (i, (a, pa)) in pictures.iter().enumerate() {
            for (b, pb) in &pictures[i + 1..] {
                let d = mean(pa, pb);
                // 8 and not 9 for one pair: No filter and Autumn are 9.0 apart on this chart, a warm but light touch.
                if d < 8.0 {
                    close.push(format!("{a}/{b} {d:.1}"));
                }
            }
        }
        assert!(close.is_empty(), "too alike (mean levels apart): {close:?}");
        let of = |id: &str| &pictures.iter().find(|(n, _)| *n == id).unwrap().1;
        for id in ["black_white", "silver", "noir"] {
            let colour = of(id).chunks(3).map(|p| p.iter().max().unwrap() - p.iter().min().unwrap()).max().unwrap();
            assert!(colour <= 2, "{id} has {colour} levels of colour");
        }
        // ...and on a JPEG, which does not go through the raw's path (#1146): not one level of colour
        let jpeg = root.join("chart.jpg");
        image::open(&file).unwrap().to_rgb8().save(&jpeg).unwrap();
        with_photo(&cat, &jpeg.to_string_lossy(), &CancelFlag::default(), Some(crate::DevelopEdit::default()), &mut |vp| {
            for id in ["black_white", "silver", "noir"] {
                let edit: crate::DevelopEdit = serde_json::from_value(serde_json::json!({ "art_filter": { "id": id, "strength": 100 } }))?;
                let tile = crate::render::filter_tile(vp, &edit, 360)?.rgb;
                let colour = tile.chunks(3).map(|p| p.iter().max().unwrap() - p.iter().min().unwrap()).max().unwrap();
                assert!(colour == 0, "{id} on a JPEG has {colour} levels of colour");
            }
            Ok(())
        })
        .unwrap_or_else(|f| panic!("{}", f.message()));
        let sepia = of("sepia");
        assert!(sepia.chunks(3).all(|p| p[0] >= p[2]), "sepia is brown-toned everywhere");
        // the chart is darker or lighter from place to place, so a corner is compared with the same filter without its vignette
        for f in crate::art_filters::ALL.iter().filter(|f| f.values.iter().any(|(k, v)| *k == "vignette_amount" && *v < 0.0)) {
            let with = of(f.id);
            let corner = |p: &[u8]| {
                let mut sum = 0u32;
                for y in 0..12 {
                    for x in 0..12 {
                        for (cx, cy) in [(x, y), (359 - x, y), (x, 239 - y), (359 - x, 239 - y)] {
                            sum += p[(cy * 360 + cx) * 3..][..3].iter().map(|v| *v as u32).sum::<u32>();
                        }
                    }
                }
                sum
            };
            let mut plain: crate::DevelopEdit = crate::art_filters::composed(&serde_json::from_value(serde_json::json!({ "art_filter": { "id": f.id, "strength": 100 } })).unwrap()).into_owned();
            plain.vignette_amount = 0.0;
            let mut without = Vec::new();
            with_photo(&cat, &file.to_string_lossy(), &CancelFlag::default(), Some(crate::DevelopEdit::default()), &mut |vp| {
                without = crate::render::filter_tile(vp, &plain, 360)?.rgb;
                Ok(())
            })
            .unwrap_or_else(|f| panic!("{}", f.message()));
            assert!((corner(with) as f64) < corner(&without) as f64 * 0.9, "{}: the corners are not darker ({} against {})", f.id, corner(with), corner(&without));
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// #1146: the squares of real photos as JPEG files, for the sheets JW judges. `STORYLIGHT_ART_SHEET_PHOTOS` names the
    /// photos (`;` between them, only read), `STORYLIGHT_ART_SHEET_OUT` the folder the pictures go to; run with `--ignored`.
    #[test]
    #[ignore = "makes pictures: needs STORYLIGHT_ART_SHEET_PHOTOS and STORYLIGHT_ART_SHEET_OUT"]
    fn art_filter_sheet_pictures() {
        let _own = engine_test_lock();
        let photos = std::env::var("STORYLIGHT_ART_SHEET_PHOTOS").expect("STORYLIGHT_ART_SHEET_PHOTOS");
        let out = std::path::PathBuf::from(std::env::var("STORYLIGHT_ART_SHEET_OUT").expect("STORYLIGHT_ART_SHEET_OUT"));
        std::fs::create_dir_all(&out).unwrap();
        let cat = Catalog::open_at(&out.join(format!("c{}.slcat", std::process::id())), None).unwrap().0;
        let base: crate::DevelopEdit = serde_json::from_str(r#"{"sharpen_amount":40,"noise_color":25}"#).unwrap();
        for (n, photo) in photos.split(';').filter(|p| !p.is_empty()).enumerate() {
            with_photo(&cat, photo, &CancelFlag::default(), Some(base.clone()), &mut |vp| {
                let ids = std::iter::once("none").chain(crate::art_filters::ALL.iter().map(|f| f.id));
                for id in ids {
                    let mut edit = base.clone();
                    edit.art_filter = (id != "none").then(|| crate::art_filters::ArtFilterEdit { id: id.to_string(), strength: 100.0 });
                    let tile = crate::render::filter_tile(vp, &edit, 720)?;
                    let img = image::RgbImage::from_raw(tile.w, tile.h, tile.rgb).ok_or_else(|| anyhow::anyhow!("bad tile"))?;
                    img.save(out.join(format!("{n}-{id}.jpg")))?;
                }
                Ok(())
            })
            .unwrap_or_else(|f| panic!("photo {n}: {}", f.message()));
        }
    }

    /// #1145: how long the screen's 24 squares take on this machine. `STORYLIGHT_ART_TIMING_PHOTO` names a photo (only read);
    /// run with `--ignored --nocapture`.
    #[test]
    #[ignore = "a measurement: needs STORYLIGHT_ART_TIMING_PHOTO"]
    fn art_filter_squares_timing() {
        let _own = engine_test_lock();
        let photo = std::env::var("STORYLIGHT_ART_TIMING_PHOTO").expect("STORYLIGHT_ART_TIMING_PHOTO");
        let root = std::env::temp_dir().join(format!("sl-arttime-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let cat = Catalog::open_at(&root.join("c.slcat"), None).unwrap().0;
        let ids = std::iter::once(None).chain(crate::art_filters::ALL.iter().map(|f| Some(f.id.to_string())));
        let wanted: Vec<crate::art_filter_tiles::Want> = ids.enumerate().map(|(i, id)| crate::art_filter_tiles::Want { key: i.to_string(), id, strength: 100.0 }).collect();
        let edit = crate::DevelopEdit::default();
        with_photo(&cat, &photo, &CancelFlag::default(), Some(edit.clone()), &mut |vp| {
            for pass in 1..=3 {
                let cancel = CancelFlag::default();
                let draw = |e: crate::DevelopEdit| std::future::ready(crate::render::filter_tile(vp, &e, 576).map_err(|e| e.to_string()));
                let mut bytes = 0;
                let mut emit = |_: &str, t: crate::render::TilePixels| bytes += crate::art_filter_tiles::jpeg_url(t).map_or(0, |u| u.len());
                let (s, end) = tauri::async_runtime::block_on(crate::art_filter_tiles::run(&edit, &wanted, &cancel, draw, &mut emit));
                assert_eq!(end, Ok(()));
                println!("pass {pass}: {} draws at 576 px, first {:.0} ms, all {:.0} ms, {} KB sent", s.draws, s.first_ms.unwrap_or(0.0), s.all_ms, bytes / 1024);
            }
            Ok(())
        })
        .unwrap_or_else(|f| panic!("{}", f.message()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_look_previews_are_small_jpegs_that_look_like_their_words() {
        let _own = engine_test_lock(); // one engine taker at a time (#609, #888)
        if !gpu_or_skip("the look previews") {
            return;
        }
        let root = std::env::temp_dir().join(format!("sl-vprev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let mut img = image::RgbImage::new(160, 120);
        for (x, y, px) in img.enumerate_pixels_mut() {
            let g = 30.0 + 160.0 * x as f32 / 159.0;
            *px = image::Rgb(if y < 60 { [g as u8; 3] } else { [(g * 0.9) as u8, (g * 0.75) as u8, (g * 0.6) as u8] });
        }
        let file = root.join("a.jpg");
        img.save(&file).unwrap();
        let cat = Catalog::open_at(&root.join("t.slcat"), None).unwrap().0;
        let path = file.to_string_lossy().into_owned();
        let neutral = measure_neutral_look(&cat, &path, &CancelFlag::default()).unwrap_or_else(|f| panic!("{}", f.message()));
        let solve = |k: &str, ev: f32| {
            let edit: crate::DevelopEdit = serde_json::from_value(serde_json::json!({ "exposure": ev })).unwrap();
            let developed = measure_look(&cat, &path, &CancelFlag::default(), Some(edit)).unwrap_or_else(|f| panic!("{}", f.message()));
            Tile { key: k.to_string(), look: TileLook::Solve(neutral, developed, serde_json::Map::new()) }
        };
        // given in the order a card draws them; the instant tiles come out first
        let items = vec![solve("low", -1.0), solve("bright", 0.8), Tile { key: "a100".into(), look: TileLook::Auto { share: 100.0, parts: serde_json::json!({}), texture: false } }, Tile { key: "a0".into(), look: TileLook::Auto { share: 0.0, parts: serde_json::json!({}), texture: false } }];
        let mut got: Vec<(String, Vec<u8>)> = Vec::new();
        look_previews(&cat, &file.to_string_lossy(), &CancelFlag::default(), &items, &mut |n, j| got.push((n.to_string(), j))).unwrap_or_else(|f| panic!("{}", f.message()));
        let keys: Vec<&str> = got.iter().map(|(n, _)| n.as_str()).collect();
        assert_eq!(keys, ["a100", "a0", "low", "bright"], "one picture each, the instant ones first");
        let pic = |k: &str| &got.iter().find(|(n, _)| n == k).unwrap().1;
        let mean = |j: &[u8]| {
            let d = image::load_from_memory(j).expect("a JPEG").to_luma8();
            assert!(d.width().max(d.height()) <= 256, "a small picture: {}x{}", d.width(), d.height());
            d.pixels().map(|p| p.0[0] as f32).sum::<f32>() / (d.width() * d.height()) as f32
        };
        assert!(mean(pic("low")) + 15.0 < mean(pic("bright")), "the darker look draws darker: {} against {}", mean(pic("low")), mean(pic("bright")));
        assert!(pic("a100") != pic("a0"), "Auto at 100 is not the photo as it is");
        // the Auto tiles are what the click puts on the photo: its sliders at the share, no proposal in them, parts left out left alone (#892)
        let both = crate::commands::auto::tile_values(&cat, &file.to_string_lossy(), &[100.0, 50.0], &serde_json::json!({ "parts": { "exposure": true, "tone": false, "colour": true, "wb": false } }), &CancelFlag::default()).unwrap();
        assert!(!both[0].contains_key("auto") && !both[0].contains_key("contrast") && !both[0].contains_key("temp"), "only the parts that are on: {:?}", both[0].keys().collect::<Vec<_>>());
        for (k, v) in &both[0] {
            assert_eq!(both[1][k].as_f64().unwrap(), crate::commands::auto::applied(k, v.as_f64().unwrap(), 50.0), "{k} at 50 percent is the rule the click uses");
        }
        // a flag set at the start stops the run before its first picture
        let stop = CancelFlag::default();
        stop.set();
        let mut none = 0;
        let r = look_previews(&cat, &file.to_string_lossy(), &stop, &items, &mut |_, _| none += 1);
        assert!(r.is_err() && none == 0, "a stopped run makes nothing: {r:?}");
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[cfg(test)]
mod engine_log_tests {
    use super::*;
    use storylight_pipeline::InitStage;

    /// #996: the second engine's making is logged as 'offscreen engine · ...' with every stage and the wall total, and never as 'viewport init'.
    #[test]
    fn a_second_engines_making_is_logged_under_its_own_name() {
        let stages = [InitStage { name: "device".into(), ms: 127.0 }, InitStage { name: "display pipeline".into(), ms: 3126.0 }];
        let line = engine_made_line(&stages, 3400.4);
        assert_eq!(line, "offscreen engine · device 127 ms / display pipeline 3126 ms / total 3400 ms (wall, the passes run side by side)");
        assert!(!line.contains("viewport init"), "{line}");
    }
}

/// #1017: Auto's decode is Develop's when Develop holds it, and otherwise waits for its permit before it reads, as the photo in Develop.
#[cfg(test)]
mod decode_with_tests {
    use super::*;
    use crate::decodes::Peek;
    use std::cell::RefCell;

    /// A permit that says, in the shared log, when it was taken and when it was let go.
    struct Held<'a>(&'a RefCell<Vec<&'static str>>);
    impl Drop for Held<'_> {
        fn drop(&mut self) {
            self.0.borrow_mut().push("permit dropped");
        }
    }

    #[test]
    fn a_decode_develop_holds_is_used_without_a_permit_or_a_read() {
        let log = RefCell::new(Vec::new());
        let (got, note) = decode_with(
            Some("auto"),
            || Peek::Held(7u32),
            || {
                log.borrow_mut().push("permit");
                Some(Held(&log))
            },
            || {
                log.borrow_mut().push("read");
                Ok(1)
            },
        );
        assert_eq!(got.unwrap(), 7, "Develop's decode, not a new read");
        assert!(log.borrow().is_empty(), "no permit asked for and no file read: {:?}", log.borrow());
        assert_eq!(note, Some(DecodeNote { held: true, in_flight: false, permit_wait_ms: 0.0 }));
    }

    #[test]
    fn a_miss_takes_the_permit_before_it_reads_and_holds_it_across_the_read_only() {
        let log = RefCell::new(Vec::new());
        let (got, note) = decode_with(
            Some("auto"),
            || Peek::Absent,
            || {
                log.borrow_mut().push("permit");
                std::thread::sleep(Duration::from_millis(15));
                Some(Held(&log))
            },
            || {
                log.borrow_mut().push("read");
                Ok(1u32)
            },
        );
        assert_eq!(got.unwrap(), 1);
        assert_eq!(*log.borrow(), ["permit", "read", "permit dropped"], "permit, then read, then let go");
        let note = note.unwrap();
        assert!(!note.held && !note.in_flight && note.permit_wait_ms >= 10.0, "the wait for the permit is counted: {note:?}");
    }

    #[test]
    fn with_the_ranked_gate_off_no_permit_is_taken_and_a_photo_still_being_decoded_is_noted() {
        let log = RefCell::new(Vec::new());
        let (got, note) = decode_with(Some("auto"), || Peek::InFlight, || None::<Held>, || {
            log.borrow_mut().push("read");
            Ok(3u32)
        });
        assert_eq!(got.unwrap(), 3);
        assert_eq!(*log.borrow(), ["read"]);
        assert_eq!(note, Some(DecodeNote { held: false, in_flight: true, permit_wait_ms: 0.0 }), "the double read is on the record");
    }

    #[test]
    fn every_other_caller_reads_as_it_always_did() {
        let log = RefCell::new(Vec::new());
        let (got, note) = decode_with(
            None,
            || {
                log.borrow_mut().push("peek");
                Peek::Held(9u32)
            },
            || {
                log.borrow_mut().push("permit");
                Some(Held(&log))
            },
            || {
                log.borrow_mut().push("read");
                Ok(2)
            },
        );
        assert_eq!(got.unwrap(), 2);
        assert_eq!(*log.borrow(), ["read"], "no look in the pool, no permit");
        assert_eq!(note, None);
    }

    #[test]
    fn a_failed_read_still_lets_the_permit_go() {
        let log = RefCell::new(Vec::new());
        let (got, _) = decode_with(Some("auto"), || Peek::<u32>::Absent, || Some(Held(&log)), || anyhow::bail!("bad file"));
        assert!(got.is_err());
        assert_eq!(*log.borrow(), ["permit dropped"]);
    }
}

#[cfg(test)]
mod before_after_tests {
    /// #1142: Before sends an empty edit and After the real one; the engine draws two different pictures.
    #[test]
    fn the_empty_edit_of_before_draws_another_picture_than_the_edit() {
        let _own = super::engine_test_lock();
        if !super::gpu_or_skip("before_after") {
            return;
        }
        let dir = std::env::temp_dir().join(format!("sl-before-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let photo = dir.join("a.jpg");
        image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * 4) as u8, (y * 5) as u8, 90])).save(&photo).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap().0;
        let draw = |edit: serde_json::Value| {
            super::develop_photo_settings(&cat, &photo.to_string_lossy(), None, &Default::default(), &mut |_, _| true, edit.as_object().unwrap())
                .unwrap_or_else(|e| panic!("{}", e.message()))
                .image
                .rgb
        };
        assert_ne!(draw(serde_json::json!({})), draw(serde_json::json!({ "exposure": 1.0, "saturation": 40.0 })));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
