//! The render thread (TODO #166(a)). One thread owns the Develop viewport —
//! the wgpu device, the swapchain and every texture — and everything that
//! draws into it reaches it as a message on one channel. Nothing else touches
//! the [`Viewport`], so there is no lock on it and the window thread never
//! waits for the GPU (CONTRIBUTING §6b).
//!
//! Sending never blocks (the channel is unbounded). Messages the UI needs no
//! answer to — the viewport's rectangle, the crop tool, the zoom panes, the
//! blanking clear before a decode — are sent and forgotten. Those whose answer
//! JS shows (`set_params`'s latency, `histogram`, an open's load stats) carry
//! a oneshot the async command awaits with [`await_reply`]: that parks no
//! thread, and it gives up loudly after [`REPLY_TIMEOUT`].
//!
//! The thread drains whatever has queued before it draws, applies it in
//! order, and renders once per batch. Within a batch only the last slider
//! edit, rectangle and pane list are applied (latest wins), so a drag that
//! outpaces the GPU costs one render, not one per tick. A histogram waits
//! until the queue is empty, so it never holds up a frame.
//!
//! A panic while handling a batch is caught and logged, and the thread carries
//! on: everyone waiting on that batch gets an error, not silence; the viewport
//! is replaced with a fresh one (the old one may be half-way through a load);
//! and the UI is told (`viewport://reset`) to reopen the photo it shows.
//!
//! Window moves from this thread go through `SetWindowPos` with
//! `SWP_ASYNCWINDOWPOS`, which posts to the window's own thread instead of
//! sending: a sent move from another thread hangs while the window thread is
//! busy (examples/thread_probe.rs).

use std::path::PathBuf;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::{Duration, Instant};

use storylight_pipeline::{DecodedRaw, HistogramData, LoadStats, Pane, Viewport};
use tokio::sync::oneshot;

use crate::{applog, apply_edit, DevelopEdit, CROP_TOOL_ACTIVE, OPEN_GEN, SUPERSEDED};

/// How long a command waits for the render thread's answer before it gives
/// up and logs it. A render is milliseconds and an open's GPU half ~100 ms;
/// this only trips on a wedged GPU or driver.
pub const REPLY_TIMEOUT: Duration = Duration::from_secs(10);

/// What the render thread does to the thing it draws into. [`Viewport`] in
/// the app; a recording fake in the tests, which have no GPU or window.
pub trait Target {
    type Stats: Send + 'static;
    type Hist: Send + 'static;
    fn resize(&mut self, w: u32, h: u32);
    fn render(&mut self) -> anyhow::Result<()>;
    fn clear(&mut self);
    fn showing_preview(&self) -> bool;
    fn load_preview(&mut self, rgba: &[u8], w: u32, h: u32);
    fn load(&mut self, decoded: Option<&DecodedRaw>, path: &str) -> anyhow::Result<Self::Stats>;
    fn apply(&mut self, edit: &DevelopEdit);
    fn crop_tool(&mut self, active: bool, guide: Option<u32>);
    /// A new photo opens with the crop tool closed and zoomed out: both are
    /// view state, not part of the edit.
    fn open_reset(&mut self);
    fn panes(&mut self, panes: Vec<Pane>);
    fn histogram(&mut self) -> anyhow::Result<Self::Hist>;
}

impl Target for Viewport {
    type Stats = LoadStats;
    type Hist = HistogramData;
    fn resize(&mut self, w: u32, h: u32) {
        Viewport::resize(self, w, h)
    }
    fn render(&mut self) -> anyhow::Result<()> {
        Viewport::render(self).map(|_| ())
    }
    fn clear(&mut self) {
        Viewport::clear(self)
    }
    fn showing_preview(&self) -> bool {
        Viewport::showing_preview(self)
    }
    fn load_preview(&mut self, rgba: &[u8], w: u32, h: u32) {
        Viewport::load_preview(self, rgba, w, h)
    }
    fn load(&mut self, decoded: Option<&DecodedRaw>, path: &str) -> anyhow::Result<LoadStats> {
        match decoded {
            Some(d) => self.load_decoded(d),
            None => self.load_rgb_image(&PathBuf::from(path)),
        }
    }
    fn apply(&mut self, edit: &DevelopEdit) {
        apply_edit(self, edit)
    }
    fn crop_tool(&mut self, active: bool, guide: Option<u32>) {
        self.params.crop_overlay = active;
        if let Some(g) = guide {
            self.params.crop_guide = g.min(3);
        }
    }
    fn open_reset(&mut self) {
        self.params.crop_overlay = false;
        self.panes.clear();
    }
    fn panes(&mut self, panes: Vec<Pane>) {
        self.panes = panes;
    }
    fn histogram(&mut self) -> anyhow::Result<HistogramData> {
        Viewport::histogram(self)
    }
}

/// An open's GPU half, as the render thread reports it back.
pub struct Loaded<S> {
    pub stats: S,
    /// From sending the load to the thread picking it up.
    pub queue_ms: u128,
    /// Upload, stored edit and first paint.
    pub gpu_ms: u128,
}

type Reply<T> = oneshot::Sender<Result<T, String>>;

pub enum Msg<T: Target> {
    /// Where the viewport sits, in the web page's CSS pixels. A zero size
    /// hides it behind the rest of the UI.
    Rect { x: f64, y: f64, w: f64, h: f64 },
    /// Blank the screen before a decode, unless the embedded preview of the
    /// photo being opened is already up.
    Blank,
    /// The camera's embedded preview, shown while the raw decodes.
    Preview { rgba: Vec<u8>, w: u32, h: u32 },
    /// An open's GPU half. Dropped as superseded when `gen` is no longer
    /// [`OPEN_GEN`]: a newer open owns the screen.
    Load {
        gen: u64,
        path: String,
        decoded: Option<Arc<DecodedRaw>>,
        edit: DevelopEdit,
        sent: Instant,
        reply: Reply<Loaded<T::Stats>>,
    },
    /// A slider edit; answered with the render's milliseconds.
    Params { edit: DevelopEdit, reply: Reply<f32> },
    CropTool { active: bool, guide: Option<u32> },
    Panes(Vec<Pane>),
    Histogram(Reply<T::Hist>),
    Quit,
}

/// The sending end, managed as Tauri state. Cloneable, `Send + Sync`.
pub struct Render<T: Target> {
    tx: Sender<Msg<T>>,
}

impl<T: Target> Render<T> {
    /// Never blocks. If the thread is gone the message is dropped, and any
    /// reply it carried fails at once.
    pub fn send(&self, msg: Msg<T>) {
        let _ = self.tx.send(msg);
    }
}

/// Wait for the render thread's answer without parking a thread. Gives up
/// after [`REPLY_TIMEOUT`] and logs it, so a wedged GPU shows up in the log
/// rather than as a command that never returns.
pub async fn await_reply<R>(what: &str, rx: oneshot::Receiver<Result<R, String>>) -> Result<R, String> {
    match tokio::time::timeout(REPLY_TIMEOUT, rx).await {
        Ok(Ok(r)) => r,
        Ok(Err(_)) => {
            applog::error("render", &format!("{what}: the render thread dropped the request (a panic above, or shutting down)"));
            Err("render failed".into())
        }
        Err(_) => {
            applog::error("render", &format!("{what}: no answer from the render thread in {REPLY_TIMEOUT:?}"));
            Err("render timed out".into())
        }
    }
}

/// Start the render thread for the viewport child window `hwnd`. The
/// [`Viewport`] is created on the thread as it starts, and never leaves it.
pub fn spawn_viewport(hwnd: isize, app: tauri::AppHandle) -> Render<Viewport> {
    use tauri::Emitter;
    spawn(move |w, h| {
        let t = Instant::now();
        let v = Viewport::new(hwnd, w, h)?;
        applog::sys(&format!("GPU adapter: {}", v.adapter_info));
        if v.is_software {
            applog::warn("perf", "GPU is a software/CPU adapter — the develop pipeline will be slow");
        }
        applog::perf("viewport init (wgpu device + swapchain)", t.elapsed().as_secs_f64() * 1000.0, 800.0);
        Ok(v)
    }, move |x, y, w, h| place_window(hwnd, x, y, w, h), move || {
        // The UI reopens the photo it is showing (develop.js).
        let _ = app.emit("viewport://reset", ());
    })
}

/// Start a render thread. `make` builds the target at a size in device
/// pixels: once as the thread starts, and again at a rectangle if that
/// failed. `place` positions the native window and returns its size.
/// `reset` is called after a panic has made a fresh target, which has no
/// photo in it.
pub fn spawn<T, M, P, R>(make: M, place: P, reset: R) -> Render<T>
where
    T: Target + 'static,
    M: FnMut(u32, u32) -> anyhow::Result<T> + Send + 'static,
    P: FnMut(f64, f64, f64, f64) -> (u32, u32) + Send + 'static,
    R: FnMut() + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("render".into())
        .spawn(move || run(rx, make, place, reset))
        .expect("spawn the render thread");
    Render { tx }
}

/// Move, size and raise the viewport's child window; returns its size in
/// device pixels. Posted, not sent (`SWP_ASYNCWINDOWPOS`), and the DPI comes
/// from `GetDpiForWindow`, which reads it without a message: nothing here
/// waits on the window thread.
fn place_window(hwnd: isize, x: f64, y: f64, w: f64, h: f64) -> (u32, u32) {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::HiDpi::GetDpiForWindow;
    use windows::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOP, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_SHOWWINDOW,
    };
    let hwnd = HWND(hwnd as *mut _);
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    let scale = if dpi == 0 { 1.0 } else { dpi as f64 / 96.0 };
    let (px, py, pw, ph) = (
        (x * scale).round() as i32,
        (y * scale).round() as i32,
        ((w * scale).round() as i32).max(1),
        ((h * scale).round() as i32).max(1),
    );
    // WebView2 hosts its own child HWND covering the client area. Ours must
    // sit above it in sibling z-order or the page paints over the GPU surface.
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            px,
            py,
            pw,
            ph,
            SWP_NOACTIVATE | SWP_SHOWWINDOW | SWP_ASYNCWINDOWPOS,
        );
    }
    (pw as u32, ph as u32)
}

/// What one batch leaves to do after it is applied.
struct Pending<T: Target> {
    params: Vec<Reply<f32>>,
    loads: Vec<(Reply<Loaded<T::Stats>>, T::Stats, u128, Instant)>,
    dirty: bool,
}

fn run<T, M, P, R>(rx: Receiver<Msg<T>>, mut make: M, mut place: P, mut reset: R)
where
    T: Target,
    M: FnMut(u32, u32) -> anyhow::Result<T>,
    P: FnMut(f64, f64, f64, f64) -> (u32, u32),
    R: FnMut(),
{
    // Made now, not on the first visit to Develop: creating it takes ~1 s.
    // The first rectangle sizes it; if this fails, every rectangle retries.
    let mut target: Option<T> = match make(1, 1) {
        Ok(t) => Some(t),
        Err(e) => {
            applog::warn("render", &format!("viewport init failed: {e:#}"));
            None
        }
    };
    let mut size = (1, 1);
    let mut histograms: Vec<Reply<T::Hist>> = Vec::new();
    let mut carry: Option<Msg<T>> = None;
    loop {
        let first = match carry.take() {
            Some(m) => m,
            None => match rx.recv() {
                Ok(m) => m,
                Err(_) => return,
            },
        };
        let mut batch = vec![first];
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
        }
        let mut quit = false;
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            apply_batch(batch, &mut target, &mut make, &mut place, &mut size, &mut histograms, &mut quit)
        }));
        if let Err(p) = outcome {
            let why = p
                .downcast_ref::<&str>()
                .map(|s| s.to_string())
                .or_else(|| p.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "unknown".into());
            applog::error("render", &format!("render thread panicked handling a batch ({why}); rebuilding the viewport"));
            // The rest of that batch went with the unwind: their waiters
            // were told (a dropped reply is an error to them).
            rebuild(&mut target, &mut make, &mut reset, size);
        }
        if quit {
            return;
        }
        if histograms.is_empty() {
            continue;
        }
        // A histogram never holds up a frame: anything queued meanwhile goes
        // first, and the histogram is read off whatever that leaves on screen.
        match rx.try_recv() {
            Ok(m) => carry = Some(m),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => {
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    match target.as_mut() {
                        Some(t) => t.histogram().map_err(|e| e.to_string()),
                        None => Err("viewport not ready".to_string()),
                    }
                }));
                let result: Result<T::Hist, String> = match outcome {
                    Ok(r) => r,
                    Err(_) => {
                        applog::error("render", "render thread panicked reading the histogram; rebuilding the viewport");
                        histograms.clear(); // dropping the senders fails the waits
                        rebuild(&mut target, &mut make, &mut reset, size);
                        continue;
                    }
                };
                // HistogramData is not Clone: the first waiter gets it, any
                // others (a burst the UI's throttle let through) are told to
                // ask again, which the UI's next refresh does.
                let mut waiters = std::mem::take(&mut histograms).into_iter();
                if let Some(first) = waiters.next() {
                    let _ = first.send(result);
                }
                for w in waiters {
                    let _ = w.send(Err("superseded".into()));
                }
            }
        }
    }
}

/// After a panic the target may be part-way through a change (a load half
/// uploaded), so it is replaced, not trusted: a fresh one at the current size,
/// and the UI is told to reopen its photo.
fn rebuild<T: Target>(
    target: &mut Option<T>,
    make: &mut impl FnMut(u32, u32) -> anyhow::Result<T>,
    reset: &mut impl FnMut(),
    size: (u32, u32),
) {
    *target = None; // the old device and textures go first
    match make(size.0, size.1) {
        Ok(t) => *target = Some(t),
        Err(e) => applog::warn("render", &format!("viewport rebuild failed: {e:#}")),
    }
    reset();
}

fn apply_batch<T, M, P>(
    batch: Vec<Msg<T>>,
    target: &mut Option<T>,
    make: &mut M,
    place: &mut P,
    size: &mut (u32, u32),
    histograms: &mut Vec<Reply<T::Hist>>,
    quit: &mut bool,
) where
    T: Target,
    M: FnMut(u32, u32) -> anyhow::Result<T>,
    P: FnMut(f64, f64, f64, f64) -> (u32, u32),
{
    // Latest wins within a batch for edits, rectangles and pane lists: only
    // the last of each is applied, at its own place in the order (so an edit
    // sent after an open still lands on the new photo).
    let last = |pred: fn(&Msg<T>) -> bool| batch.iter().rposition(pred);
    let last_params = last(|m| matches!(m, Msg::Params { .. }));
    let last_rect = last(|m| matches!(m, Msg::Rect { .. }));
    let last_panes = last(|m| matches!(m, Msg::Panes(_)));

    let mut p: Pending<T> = Pending { params: Vec::new(), loads: Vec::new(), dirty: false };
    let start = Instant::now();
    for (i, msg) in batch.into_iter().enumerate() {
        match msg {
            Msg::Quit => {
                *quit = true;
                *target = None;
                return;
            }
            Msg::Rect { x, y, w, h } => {
                if Some(i) != last_rect {
                    continue;
                }
                let (pw, ph) = place(x, y, w, h);
                *size = (pw, ph);
                match target.as_mut() {
                    Some(t) => t.resize(pw, ph),
                    None => match make(pw, ph) {
                        Ok(t) => *target = Some(t),
                        Err(e) => applog::warn("render", &format!("viewport init failed: {e:#}")),
                    },
                }
                p.dirty = true;
            }
            Msg::Blank => {
                if let Some(t) = target.as_mut() {
                    if !t.showing_preview() {
                        t.clear();
                        p.dirty = true;
                    }
                }
            }
            Msg::Preview { rgba, w, h } => {
                if let Some(t) = target.as_mut() {
                    t.clear(); // drop the previous photo + its edits first
                    t.load_preview(&rgba, w, h);
                    p.dirty = true;
                }
            }
            Msg::Load { gen, path, decoded, edit, sent, reply } => {
                if OPEN_GEN.load(SeqCst) != gen {
                    let _ = reply.send(Err(SUPERSEDED.into()));
                    continue;
                }
                let Some(t) = target.as_mut() else {
                    let _ = reply.send(Err("viewport not ready".into()));
                    continue;
                };
                let queue_ms = sent.elapsed().as_millis();
                let t0 = Instant::now();
                match t.load(decoded.as_deref(), &path) {
                    Ok(stats) => {
                        // The stored edit before the first visible paint, so
                        // the photo opens looking the way it was left. The UI
                        // mirrors the crop tool and zoom reset on the reply.
                        t.apply(&edit);
                        t.open_reset();
                        CROP_TOOL_ACTIVE.store(false, Relaxed);
                        p.loads.push((reply, stats, queue_ms, t0));
                        p.dirty = true;
                    }
                    Err(e) => {
                        applog::warn("open", &format!("open_image {} failed: {e:#}", applog::base(&path)));
                        let _ = reply.send(Err(e.to_string()));
                    }
                }
            }
            Msg::Params { edit, reply } => {
                if target.is_none() {
                    let _ = reply.send(Err("viewport not ready".into()));
                    continue;
                }
                p.params.push(reply);
                if Some(i) == last_params {
                    target.as_mut().unwrap().apply(&edit);
                    p.dirty = true;
                }
            }
            Msg::CropTool { active, guide } => {
                if let Some(t) = target.as_mut() {
                    t.crop_tool(active, guide);
                    p.dirty = true;
                }
            }
            Msg::Panes(panes) => {
                if Some(i) != last_panes {
                    continue;
                }
                if let Some(t) = target.as_mut() {
                    t.panes(panes);
                    p.dirty = true;
                }
            }
            Msg::Histogram(reply) => histograms.push(reply),
        }
    }

    let rendered: Result<(), String> = match (p.dirty, target.as_mut()) {
        (true, Some(t)) => t.render().map_err(|e| e.to_string()),
        _ => Ok(()),
    };
    if let Err(e) = &rendered {
        applog::warn("render", &format!("render failed: {e}"));
    }
    let ms = start.elapsed().as_secs_f32() * 1000.0;
    for r in p.params {
        let _ = r.send(rendered.clone().map(|_| ms));
    }
    for (reply, stats, queue_ms, t0) in p.loads {
        let _ = reply.send(match &rendered {
            Ok(()) => Ok(Loaded { stats, queue_ms, gpu_ms: t0.elapsed().as_millis() }),
            Err(e) => Err(e.clone()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    /// Records what the render thread did, in order.
    #[derive(Clone, Default)]
    struct Log(Arc<Mutex<Vec<String>>>);
    impl Log {
        fn push(&self, s: impl Into<String>) {
            self.0.lock().unwrap().push(s.into());
        }
        fn take(&self) -> Vec<String> {
            std::mem::take(&mut self.0.lock().unwrap())
        }
    }

    struct Fake {
        log: Log,
        /// Each render sleeps this long, standing in for the GPU.
        render_ms: u64,
    }

    impl Target for Fake {
        type Stats = u32;
        type Hist = u32;
        fn resize(&mut self, w: u32, h: u32) {
            self.log.push(format!("resize {w}x{h}"));
        }
        fn render(&mut self) -> anyhow::Result<()> {
            std::thread::sleep(Duration::from_millis(self.render_ms));
            self.log.push("render");
            Ok(())
        }
        fn clear(&mut self) {
            self.log.push("clear");
        }
        fn showing_preview(&self) -> bool {
            false
        }
        fn load_preview(&mut self, _: &[u8], w: u32, h: u32) {
            self.log.push(format!("preview {w}x{h}"));
        }
        fn load(&mut self, _: Option<&DecodedRaw>, path: &str) -> anyhow::Result<u32> {
            if path == "panic" {
                panic!("load panicked");
            }
            self.log.push(format!("load {path}"));
            Ok(7)
        }
        fn apply(&mut self, edit: &DevelopEdit) {
            self.log.push(format!("apply {}", edit.exposure));
        }
        fn crop_tool(&mut self, active: bool, _: Option<u32>) {
            self.log.push(format!("crop {active}"));
        }
        fn open_reset(&mut self) {
            self.log.push("open_reset");
        }
        fn panes(&mut self, panes: Vec<Pane>) {
            self.log.push(format!("panes {}", panes.len()));
        }
        fn histogram(&mut self) -> anyhow::Result<u32> {
            self.log.push("histogram");
            Ok(42)
        }
    }

    fn start(render_ms: u64) -> (Render<Fake>, Log) {
        start_with(render_ms, false)
    }

    /// `fail_first`: the first attempt to make the target fails, as a GPU
    /// that isn't up yet would.
    fn start_with(render_ms: u64, fail_first: bool) -> (Render<Fake>, Log) {
        let log = Log::default();
        let l = log.clone();
        let mut fail = fail_first;
        let r = spawn(
            move |w, h| {
                if std::mem::take(&mut fail) {
                    l.push("make failed");
                    anyhow::bail!("no GPU yet");
                }
                l.push(format!("make {w}x{h}"));
                Ok(Fake { log: l.clone(), render_ms })
            },
            |_, _, w, h| (w as u32, h as u32),
            {
                let l = log.clone();
                move || l.push("reset")
            },
        );
        (r, log)
    }

    fn edit(exposure: f32) -> DevelopEdit {
        DevelopEdit { exposure, ..Default::default() }
    }

    fn params(r: &Render<Fake>, exposure: f32) -> oneshot::Receiver<Result<f32, String>> {
        let (tx, rx) = oneshot::channel();
        r.send(Msg::Params { edit: edit(exposure), reply: tx });
        rx
    }

    fn histogram(r: &Render<Fake>) -> oneshot::Receiver<Result<u32, String>> {
        let (tx, rx) = oneshot::channel();
        r.send(Msg::Histogram(tx));
        rx
    }

    fn rect(r: &Render<Fake>, w: f64, h: f64) {
        r.send(Msg::Rect { x: 0.0, y: 0.0, w, h });
    }

    fn wait<R>(rx: oneshot::Receiver<R>) -> R {
        rx.blocking_recv().expect("a reply")
    }

    /// The target is made as the thread starts, before anything is sent;
    /// the first rectangle only sizes it.
    #[test]
    fn made_at_start_and_sized_by_the_first_rect() {
        let (r, log) = start(0);
        rect(&r, 800.0, 600.0);
        assert!(wait(params(&r, 1.0)).is_ok());
        let l = log.take();
        assert_eq!(l[0], "make 1x1");
        assert_eq!(l[1], "resize 800x600");
    }

    /// If making it fails, a command is told so rather than left waiting,
    /// and the next rectangle tries again.
    #[test]
    fn not_ready_is_an_answer_and_a_rect_retries() {
        let (r, log) = start_with(0, true);
        assert_eq!(wait(params(&r, 1.0)), Err::<f32, _>("viewport not ready".into()));
        rect(&r, 800.0, 600.0);
        assert!(wait(params(&r, 1.0)).is_ok());
        let l = log.take();
        assert_eq!(l[..2], ["make failed", "make 800x600"]);
        assert!(l.contains(&"apply 1".to_string()), "{l:?}");
    }

    /// A drag that outpaces the GPU: every tick queued behind a slow render
    /// is answered, but only the latest edit is applied, with one render.
    #[test]
    fn queued_slider_edits_coalesce_to_the_latest() {
        let (r, log) = start(200);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, -1.0)).is_ok());
        log.take();
        // Hold the thread on a slow render while the drag queues up.
        let first = params(&r, 0.0);
        std::thread::sleep(Duration::from_millis(50)); // the first render is under way
        let ticks: Vec<_> = (1..=20).map(|i| params(&r, i as f32)).collect();
        assert!(wait(first).is_ok());
        for t in ticks {
            assert!(wait(t).is_ok(), "every tick is answered");
        }
        assert_eq!(log.take(), ["apply 0", "render", "apply 20", "render"]);
    }

    /// An edit sent after an open lands on the new photo, even when both are
    /// in the same batch; an open overtaken by a newer one leaves the screen
    /// alone.
    #[test]
    fn opens_keep_their_order_and_stale_ones_are_dropped() {
        let (r, log) = start(0);
        rect(&r, 10.0, 10.0);
        let gen = OPEN_GEN.fetch_add(1, SeqCst) + 1;
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "b".into(), decoded: None, edit: edit(5.0), sent: Instant::now(), reply: tx });
        let p = params(&r, 6.0);
        let loaded = wait(load).expect("loaded");
        assert_eq!(loaded.stats, 7);
        assert!(wait(p).is_ok());
        let l = log.take();
        let i = l.iter().position(|s| s == "load b").unwrap();
        assert!(l[i..].iter().position(|s| s == "apply 6") > l[i..].iter().position(|s| s == "apply 5"));

        let (tx, stale) = oneshot::channel();
        r.send(Msg::Load { gen: gen.wrapping_sub(1), path: "a".into(), decoded: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
        assert_eq!(wait(stale).err().as_deref(), Some(SUPERSEDED));
        assert!(!log.take().iter().any(|s| s == "load a"));
    }

    /// A histogram waits for the queue to empty, then reads what is on
    /// screen after everything sent before it.
    #[test]
    fn a_histogram_goes_after_queued_renders() {
        let (r, log) = start(20);
        rect(&r, 10.0, 10.0);
        let h = histogram(&r);
        let p = params(&r, 3.0);
        assert_eq!(wait(h), Ok(42));
        assert!(wait(p).is_ok());
        let l = log.take();
        let applied = l.iter().position(|s| s == "apply 3").unwrap();
        let hist = l.iter().position(|s| s == "histogram").unwrap();
        assert!(applied < hist, "{l:?}");
    }

    /// A panic fails everyone waiting in its batch, replaces the target with
    /// a fresh one at the current size, tells the UI, and the thread lives on.
    #[test]
    fn a_panic_fails_its_batch_and_the_viewport_is_rebuilt() {
        let (r, log) = start(300);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 0.0)).is_ok());
        // Queue the panicking load and a slider edit behind a slow render, so
        // both land in one batch.
        let busy = params(&r, 0.5);
        std::thread::sleep(Duration::from_millis(50));
        let gen = OPEN_GEN.load(SeqCst);
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "panic".into(), decoded: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
        let after = params(&r, 2.0);
        assert!(wait(busy).is_ok());
        let failed = load.blocking_recv();
        assert!(failed.is_err() || failed.unwrap().is_err(), "the panicking open's waiter hears about it");
        assert!(after.blocking_recv().is_err(), "so does the edit queued behind it in the same batch");
        assert!(wait(params(&r, 1.0)).is_ok(), "the next message is handled");
        let l = log.take();
        assert!(l.windows(2).any(|w| w == ["make 10x10", "reset"]), "{l:?}");
    }

    /// Quit stops the thread without anyone waiting on it; later sends are
    /// dropped and their waiters fail at once.
    #[test]
    fn quit_stops_the_thread_and_later_waits_fail_fast() {
        let (r, _log) = start(0);
        rect(&r, 10.0, 10.0);
        r.send(Msg::Quit);
        let t = Instant::now();
        let rx = params(&r, 1.0);
        assert!(rx.blocking_recv().is_err());
        assert!(t.elapsed() < Duration::from_secs(1));
    }

    /// The cost of going through the thread instead of calling directly:
    /// message there, render, answer back. Printed for the record (§6b:
    /// measured, not assumed); asserted only loosely.
    #[test]
    fn round_trip_cost() {
        let (r, _log) = start(0);
        rect(&r, 10.0, 10.0);
        let _ = wait(params(&r, 0.0));
        let n = 2000;
        let t = Instant::now();
        for i in 0..n {
            let _ = wait(params(&r, i as f32));
        }
        let us = t.elapsed().as_secs_f64() * 1e6 / n as f64;
        eprintln!("render thread round trip: {us:.1} µs per message (fake render, no GPU)");
        assert!(us < 2000.0);
    }
}
