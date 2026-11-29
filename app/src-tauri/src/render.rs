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
//! thread, logs a slow answer after [`REPLY_SLOW`] and gives up after
//! [`REPLY_GIVE_UP`].
//!
//! The thread drains whatever has queued before it draws, applies it in
//! order, and renders once per batch. Within a batch only the last slider
//! edit, rectangle and pane list are applied (latest wins), so a drag that
//! outpaces the GPU costs one render, not one per tick. A histogram waits
//! until the queue is empty, so it never holds up a frame.
//!
//! Nothing ends the thread but Quit. A panic while handling a batch is caught
//! and logged: everyone waiting on that batch gets an error, not silence, and
//! the viewport is replaced with a fresh one (the old one may be half-way
//! through a load). A lost GPU device (a driver reset) or a GPU error
//! replaces it too, noticed within 2 s even while nothing is drawn. Making a
//! viewport is guarded the same way; if it fails, or a replacement comes
//! within 30 s of the last one, the next try waits, backing off from 1 s to
//! 30 s. Whenever a viewport is made after such trouble, the UI is told
//! (`viewport://reset`) and reopens the photo it shows.
//!
//! Window moves from this thread go through `SetWindowPos` with
//! `SWP_ASYNCWINDOWPOS`, which posts to the window's own thread instead of
//! sending: a sent move from another thread hangs while the window thread is
//! busy (examples/thread_probe.rs).

use std::sync::atomic::AtomicU32;
use std::sync::atomic::Ordering::{Relaxed, SeqCst};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::time::{Duration, Instant};

use storylight_pipeline::lensfun::LensProfile;
use storylight_pipeline::{Decoded, HistogramData, LoadStats, Pane, Viewport};
use tokio::sync::oneshot;

use crate::{applog, apply_edit, DevelopEdit, CROP_TOOL_ACTIVE, OPEN_GEN, SUPERSEDED, VIEWPORT_CURSOR};

/// The most pixels a texture of the GPU may have along a side, as the viewport
/// reported it when it was made (16384 until there is one, what a DX12 adapter
/// gives). The decode runs off this thread and has no viewport, but must shrink
/// a non-raw that is wider than this ([`Viewport::decode_rgb_image`]).
static MAX_TEXTURE_SIDE: AtomicU32 = AtomicU32::new(16384);

/// Settings > Image quality > Demosaic, for Develop's own viewport (`rcd_develop`, #711): the settings save keeps it, and
/// the viewport reads it before each frame, so a change rebuilds an open 100% window at once.
static DEVELOP_RCD: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Note the demosaic settings in force: at startup and whenever Settings is saved.
pub fn note_settings(s: &storylight_ingest::Settings) {
    DEVELOP_RCD.store(s.rcd_develop, Relaxed);
}

/// See [`MAX_TEXTURE_SIDE`].
pub fn max_texture_side() -> u32 {
    MAX_TEXTURE_SIDE.load(Relaxed)
}

/// A render is milliseconds and an open's GPU half ~100 ms. An answer this
/// late is logged and still waited for (a first shader compile, or a software
/// GPU, can take this long)...
pub const REPLY_SLOW: Duration = Duration::from_secs(10);
/// ...and this late, the command gives up: the GPU or driver is wedged.
pub const REPLY_GIVE_UP: Duration = Duration::from_secs(60);

/// What the render thread does to the thing it draws into. [`Viewport`] in
/// the app; a recording fake in the tests, which have no GPU or window.
pub trait Target {
    type Stats: Send + 'static;
    type Hist: Send + 'static;
    /// What an open decoded the photo to, off this thread.
    type Decoded: Send + 'static;
    fn resize(&mut self, w: u32, h: u32);
    /// Draw a frame; answers how its time split (#920).
    fn render(&mut self) -> anyhow::Result<crate::frame_spans::DrawSplit>;
    fn clear(&mut self);
    fn showing_preview(&self) -> bool;
    fn load_preview(&mut self, rgba: &[u8], w: u32, h: u32);
    fn load(&mut self, decoded: &Self::Decoded, path: &str) -> anyhow::Result<Self::Stats>;
    /// The lens correction for the photo just loaded (a load clears the last one).
    fn set_lens(&mut self, lens: Option<LensProfile>);
    fn apply(&mut self, edit: &DevelopEdit);
    fn crop_tool(&mut self, active: bool, guide: Option<u32>);
    /// Draw mask `which` (counting from 1; 0 = none) red over the photo: view state (#147).
    fn mask_overlay(&mut self, which: u32);
    /// How the overlay is drawn: the heat-map and desaturate bits (`storylight_pipeline::masks::OVERLAY_*`), 0 = plain red (#855).
    fn mask_overlay_style(&mut self, style: u32);
    /// What the shown mask selects: (strongest alpha, share of the frame over half), 0..1 (#855).
    fn mask_coverage(&mut self) -> anyhow::Result<(f32, f32)>;
    /// The masks `which` (counting from 1) each drawn small for its thumbnail: (which, w, h, alpha), white = selected (#865).
    fn mask_thumbs(&mut self, which: &[u32]) -> anyhow::Result<Vec<MaskThumb>>;
    /// A new photo opens with the crop tool closed and zoomed out: both are
    /// view state, not part of the edit.
    fn open_reset(&mut self);
    fn panes(&mut self, panes: Vec<Pane>);
    fn histogram(&mut self) -> anyhow::Result<Self::Hist>;
    /// The photo as it is now, drawn to fit at `long_edge` pixels on its longest side and read back (#699): the
    /// picture Develop is showing, at tile size, from the image already on the GPU.
    fn tile(&mut self, long_edge: u32) -> anyhow::Result<TilePixels>;
    /// Why the target can no longer draw (a lost GPU device), if it can't.
    fn lost(&self) -> Option<String>;
    /// Remove (#913): write these fills into the working image, replacing the last list (an empty list takes them all back). Cheap: a
    /// few copies and blends and the mips again, never a wait on the GPU. Answers how many were drawn.
    fn set_fills(&mut self, key: u64, patches: Vec<storylight_pipeline::fills::FillPatch>) -> usize;
    /// Remove (#913): the working image's size, orientation and photosites per pixel, for the job that plans the fills.
    fn working_frame(&self) -> Option<(u32, u32, u32, f32)>;
    /// Remove (#913): a part of the working image as developed, before any fill, read without waiting on this thread: `done` is called
    /// from another thread. An error when there is no picture or the rectangle misses it (`done` is dropped uncalled).
    fn crop_unedited(&mut self, rect: [u32; 4], done: Box<dyn FnOnce(anyhow::Result<(u32, u32, Vec<f32>)>) + Send>) -> Result<(), String>;
    /// Deep denoise (#933): where the denoised camera frame comes from for the photo now loaded (`None` takes it back). One call, no read:
    /// the viewport asks the source for its bands a frame at a time and the source never waits.
    fn set_deep_source(&mut self, source: Option<std::sync::Arc<dyn storylight_pipeline::deep::DeepSource>>);
    /// Deep denoise (#933): the working image is now the denoised one (so the photo's fills are made again from it).
    fn deep_base_applied(&self) -> bool {
        false
    }
}

impl Target for Viewport {
    type Stats = LoadStats;
    type Hist = HistogramData;
    type Decoded = Decoded;
    fn resize(&mut self, w: u32, h: u32) {
        Viewport::resize(self, w, h)
    }
    fn render(&mut self) -> anyhow::Result<crate::frame_spans::DrawSplit> {
        self.demosaic_method = if DEVELOP_RCD.load(Relaxed) { storylight_pipeline::DemosaicMethod::Rcd } else { storylight_pipeline::DemosaicMethod::Mhc };
        Viewport::render(self).map(|s| crate::frame_spans::DrawSplit::from_stats(&s))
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
    fn load(&mut self, decoded: &Decoded, _path: &str) -> anyhow::Result<LoadStats> {
        match decoded {
            Decoded::Raw(d) => self.load_decoded(d),
            Decoded::Image(d) => self.load_decoded_image(d),
        }
    }
    fn set_lens(&mut self, lens: Option<LensProfile>) {
        self.set_lens_profile(lens)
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
    fn mask_overlay(&mut self, which: u32) {
        self.show_mask(which);
    }
    fn mask_overlay_style(&mut self, style: u32) {
        self.mask_overlay_style = style;
    }
    fn mask_coverage(&mut self) -> anyhow::Result<(f32, f32)> {
        let c = Viewport::mask_coverage(self)?;
        Ok((c.max, c.share_over_half))
    }
    fn mask_thumbs(&mut self, which: &[u32]) -> anyhow::Result<Vec<MaskThumb>> {
        Viewport::mask_thumbs(self, which)
    }
    fn open_reset(&mut self) {
        self.params.crop_overlay = false;
        self.mask_overlay = 0;
        self.panes.clear();
    }
    fn panes(&mut self, panes: Vec<Pane>) {
        self.panes = panes;
    }
    fn histogram(&mut self) -> anyhow::Result<HistogramData> {
        Viewport::histogram(self)
    }
    fn tile(&mut self, long_edge: u32) -> anyhow::Result<TilePixels> {
        let img = self.export_fit_rgb8(long_edge)?;
        // a tile or a still of the photo on screen that is entirely black is the GPU not drawing, never the photo (#858)
        img.ensure_drawn()?;
        Ok(TilePixels { rgb: img.rgb, w: img.w, h: img.h })
    }
    fn lost(&self) -> Option<String> {
        Viewport::lost(self)
    }
    fn set_fills(&mut self, key: u64, patches: Vec<storylight_pipeline::fills::FillPatch>) -> usize {
        Viewport::set_fills(self, key, patches)
    }
    fn working_frame(&self) -> Option<(u32, u32, u32, f32)> {
        Viewport::working_frame(self)
    }
    fn crop_unedited(&mut self, rect: [u32; 4], done: Box<dyn FnOnce(anyhow::Result<(u32, u32, Vec<f32>)>) + Send>) -> Result<(), String> {
        Viewport::crop_unedited(self, rect, done).ok_or_else(|| "no picture there to read".to_string())
    }
    fn set_deep_source(&mut self, source: Option<std::sync::Arc<dyn storylight_pipeline::deep::DeepSource>>) {
        Viewport::set_deep_source(self, source)
    }
    fn deep_base_applied(&self) -> bool {
        Viewport::deep_base_applied(self)
    }
}

/// A small picture of the photo on screen, 8-bit RGB (#699).
pub struct TilePixels {
    pub rgb: Vec<u8>,
    pub w: u32,
    pub h: u32,
}

/// An open's GPU half, as the render thread reports it back.
pub struct Loaded<S> {
    pub stats: S,
    /// From sending the load to the thread picking it up.
    pub queue_ms: u128,
    /// Upload, stored edit and first paint.
    pub gpu_ms: u128,
    /// How long a blank frame (the clear an open sends first) was on screen
    /// before this photo's first frame replaced it; `None` when none was
    /// presented on its own (the clear and the load shared a frame). #338.
    pub blank_ms: Option<u128>,
}

/// One mask thumbnail: (which, width, height, alpha bytes), white = selected (#865).
pub type MaskThumb = (u32, u32, u32, Vec<u8>);

type Reply<T> = oneshot::Sender<Result<T, String>>;

pub enum Msg<T: Target> {
    /// Where the viewport sits, in the web page's CSS pixels. A zero size hides the window
    /// (`place` answers 0 x 0): nothing is resized or drawn, and the size it had is kept, so a
    /// target made while it is hidden is not 1 x 1.
    Rect { x: f64, y: f64, w: f64, h: f64 },
    /// Blank the screen before a decode, unless the embedded preview of the
    /// photo being opened is already up.
    Blank,
    /// The camera's embedded preview, shown while the raw decodes. `gen` is
    /// [`OPEN_GEN`] when the preview was asked for; it is dropped if an open
    /// newer than that has already loaded (it would cover the full render).
    Preview { gen: u64, rgba: Vec<u8>, w: u32, h: u32 },
    /// Draw again as it is: the native window has taken the size the last
    /// rectangle gave it (its move is posted, so it lands after that frame).
    Redraw,
    /// An open's GPU half. Dropped as superseded when `gen` is no longer
    /// [`OPEN_GEN`]: a newer open owns the screen.
    Load {
        gen: u64,
        path: String,
        decoded: T::Decoded,
        /// What the photo's lens does, from the lensfun database, if it has a profile there.
        lens: Option<LensProfile>,
        edit: DevelopEdit,
        sent: Instant,
        reply: Reply<Loaded<T::Stats>>,
    },
    /// A slider edit; answered with the render's milliseconds. `sent` is when the command handed it over (the queue wait is read from
    /// it) and `slider` the control that moved, for the slow-frame line (#920).
    Params { edit: DevelopEdit, reply: Reply<f32>, sent: Instant, slider: String },
    CropTool { active: bool, guide: Option<u32> },
    /// The photo's lens correction on or off (#688): the profile to correct with, or none.
    Lens { lens: Option<LensProfile> },
    /// The mask to draw red over the photo, counting from 1 (0 = none).
    MaskOverlay(u32),
    /// How the overlay is drawn (#855): heat-map and desaturate bits; 0 = plain red.
    MaskOverlayStyle(u32),
    /// What the shown mask selects, measured after every message before this one (#855).
    MaskCoverage(Reply<(f32, f32)>),
    /// The thumbnails of these masks (counting from 1), drawn after every message before this one (#865).
    MaskThumbs { which: Vec<u32>, reply: Reply<Vec<MaskThumb>> },
    Panes(Vec<Pane>),
    Histogram(Reply<T::Hist>),
    /// A tile-size picture of the photo on screen as it is after every edit sent before this (#699).
    Tile { long_edge: u32, reply: Reply<TilePixels> },
    /// Remove (#913): the finished fills of the photo's spots, written into the working image where this message falls in the batch;
    /// answered with how many were drawn. `key` names the list, so the same list again does nothing.
    Fills { key: u64, patches: Vec<storylight_pipeline::fills::FillPatch>, reply: Reply<usize> },
    /// Remove (#913): a rectangle `[x, y, w, h]` of the working image's stored frame as developed, before any fill, for the model: the
    /// answer (linear rgb floats) comes from the crop worker, so this thread only records the copies.
    Crop { rect: [u32; 4], reply: Reply<(u32, u32, Vec<f32>)> },
    /// Remove (#913): the working image's `(width, height, orientation, photosites per pixel)`, for planning the fills.
    Frame(Reply<(u32, u32, u32, f32)>),
    /// Deep denoise (#933): the photo's denoised frame is ready to be shown (or, `None`, is no longer). Dropped when `gen` is not [`OPEN_GEN`]:
    /// it was made for a photo that is no longer the open one. A load clears the source, so this follows every load that has one.
    DeepSource { gen: u64, source: Option<std::sync::Arc<dyn storylight_pipeline::deep::DeepSource>> },
    Quit,
}

/// The sending end, managed as Tauri state. `Send + Sync`.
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

/// What [`await_reply`] fails with when it gives up.
pub const TIMED_OUT: &str = "render timed out";

/// Wait for the render thread's answer without parking a thread. Logs a
/// warning after [`REPLY_SLOW`] and keeps waiting; gives up after
/// [`REPLY_GIVE_UP`] with an error in the log, so a wedged GPU shows up there
/// rather than as a command that never returns (CONTRIBUTING §6b).
pub async fn await_reply<R>(what: &str, rx: oneshot::Receiver<Result<R, String>>) -> Result<R, String> {
    await_reply_within(what, rx, REPLY_SLOW, REPLY_GIVE_UP).await
}

async fn await_reply_within<R>(
    what: &str,
    mut rx: oneshot::Receiver<Result<R, String>>,
    slow: Duration,
    give_up: Duration,
) -> Result<R, String> {
    let answer = match tokio::time::timeout(slow, &mut rx).await {
        Ok(a) => Some(a),
        Err(_) => {
            applog::warn("render", &format!("{what}: no answer from the render thread after {slow:?}; still waiting"));
            tokio::time::timeout(give_up.saturating_sub(slow), &mut rx).await.ok()
        }
    };
    match answer {
        Some(Ok(r)) => r,
        Some(Err(_)) => {
            applog::error("render", &format!("{what}: the render thread dropped the request (a panic above, or shutting down)"));
            Err("render failed".into())
        }
        None => {
            applog::error("render", &format!("{what}: no answer from the render thread in {give_up:?}; giving up"));
            Err(TIMED_OUT.into())
        }
    }
}

/// Start the render thread for the viewport child window `hwnd`. The
/// [`Viewport`] is created on the thread as it starts, and never leaves it.
pub fn spawn_viewport(hwnd: isize, app: tauri::AppHandle) -> Render<Viewport> {
    use tauri::Emitter;
    spawn(move |w, h| {
        // The device, swapchain and passes are seconds of work (4.6 s at JW's 12-11 launch, much of it shader compiling). It is
        // load work, so it runs during the splash ("the entire point of the splash screen is to do any work needed to load so that
        // the app will be ready to go when the splash screen is over", JW 2026-11-21), below normal priority so the splash's
        // animation is drawn first, and the splash stays up until it is done (splash.rs `loaded`, 14 s at most).
        let low = crate::splash::LowWhileSplash::new();
        let work = crate::splash::LoadWork::new();
        // #969: one perf line per start-up stage as it ends (the histogram's compile ends later, on its own thread), then the whole as one line
        storylight_pipeline::set_init_worker_hook(|| Box::new(crate::splash::LowWhileSplash::new())); // each pass's thread, below normal while the splash is up
        storylight_pipeline::set_init_stage_hook(|s| applog::perf(&format!("viewport init · {}", s.name), s.ms, 0.0));
        let t = Instant::now();
        let made = Viewport::new(hwnd, w, h);
        drop(low);
        work.done(made.is_ok());
        let v = made?;
        MAX_TEXTURE_SIDE.store(v.max_texture_side(), Relaxed);
        applog::sys(&format!("GPU adapter: {}", v.adapter_info));
        if v.is_software {
            applog::warn("perf", "GPU is a software/CPU adapter — the develop pipeline will be slow");
        }
        applog::sys(&storylight_pipeline::dxc::choice().note); // which shader compiler, and why (#969)
        applog::sys(&storylight_pipeline::init_report(&v.init_stages, v.init_total_ms));
        applog::perf("viewport init (wgpu device + swapchain)", t.elapsed().as_secs_f64() * 1000.0, 800.0);
        Ok(v)
    }, move |x, y, w, h| place_window(hwnd, x, y, w, h), move || {
        // The UI reopens the photo it is showing (develop.js).
        let _ = app.emit("viewport://reset", ());
    })
}

/// Start a render thread. `make` builds the target at a size in device
/// pixels: as the thread starts, and again whenever there is none (it failed,
/// or a panic or a lost device threw the old one away), at most once per
/// back-off interval. `place` positions the native window and returns its
/// size. `reset` is called when a target is made after there was trouble: it
/// has no photo in it, and the UI reopens the one it shows.
pub fn spawn<T, M, P, R>(make: M, place: P, reset: R) -> Render<T>
where
    T: Target + 'static,
    M: FnMut(u32, u32) -> anyhow::Result<T> + Send + 'static,
    P: FnMut(f64, f64, f64, f64) -> (u32, u32) + Send + 'static,
    R: FnMut() + Send + 'static,
{
    let (tx, rx) = mpsc::channel();
    crate::spawn::spawn_named("render", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || run(rx, make, place, reset))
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
        SetWindowPos, HWND_TOP, SWP_ASYNCWINDOWPOS, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER,
        SWP_SHOWWINDOW,
    };
    let hwnd = HWND(hwnd as *mut _);
    // A zero size is "hide it": the window goes away where it is, instead of becoming a 1 x 1 window raised
    // over the page with its swapchain reconfigured and redrawn (SHL-21). 0 x 0 tells the caller.
    if w <= 0.0 || h <= 0.0 {
        unsafe {
            let _ = SetWindowPos(
                hwnd,
                None,
                0,
                0,
                0,
                0,
                SWP_HIDEWINDOW | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
            );
        }
        return (0, 0);
    }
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

/// The first wait before trying again to make a target that failed, or to
/// replace one again soon after the last replacement; it doubles each time up
/// to [`MAKE_BACKOFF_MAX`].
const MAKE_BACKOFF_MIN: Duration = Duration::from_secs(1);
const MAKE_BACKOFF_MAX: Duration = Duration::from_secs(30);
/// A replacement this soon after the previous one waits out the back-off
/// instead of happening at once: something keeps breaking new viewports (a
/// persistent GPU error), and remaking one costs ~1 s of GPU work each time.
const REPLACED_RECENTLY: Duration = Duration::from_secs(30);
/// How often an idle thread checks for a lost device (a driver reset while
/// nothing was being drawn) and retries a failed make.
const IDLE_CHECK: Duration = Duration::from_secs(2);

/// The thing drawn into, and how to get a new one. Making it, and dropping a
/// broken one, can panic too (a driver in trouble); both are caught here, so
/// nothing can end the thread.
struct Keeper<T, M, R> {
    target: Option<T>,
    make: M,
    reset: R,
    /// The size the next target is made at: the last rectangle's.
    size: (u32, u32),
    next_try: Instant,
    backoff: Duration,
    last_replace: Option<Instant>,
    /// There was trouble since the UI last had a target: tell it (`reset`)
    /// once a new one is made.
    tell: bool,
}

impl<T, M, R> Keeper<T, M, R>
where
    T: Target,
    M: FnMut(u32, u32) -> anyhow::Result<T>,
    R: FnMut(),
{
    /// Make a target if there is none and the back-off allows.
    fn ensure(&mut self) {
        if self.target.is_some() || Instant::now() < self.next_try {
            return;
        }
        let (w, h) = self.size;
        let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (self.make)(w, h)));
        match made {
            // Broken from the start (an error while configuring it).
            Ok(Ok(t)) if t.lost().is_some() => {
                let why = t.lost().unwrap_or_default();
                drop_guarded(t);
                self.failed(&why);
            }
            Ok(Ok(t)) => {
                self.target = Some(t);
                if std::mem::take(&mut self.tell) {
                    let reset = &mut self.reset;
                    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| reset())).is_err() {
                        applog::error("render", "telling the UI about the new viewport panicked");
                    }
                }
            }
            Ok(Err(e)) => self.failed(&format!("{e:#}")),
            Err(p) => self.failed(&format!("panicked: {}", panic_text(&*p))),
        }
    }

    fn failed(&mut self, why: &str) {
        applog::warn("render", &format!("viewport init failed ({why}); trying again in {:?}", self.backoff));
        self.next_try = Instant::now() + self.backoff;
        self.backoff = (self.backoff * 2).min(MAKE_BACKOFF_MAX);
        self.tell = true;
    }

    /// Throw the target away (it may be half-way through a change after a
    /// panic, or its device is gone or erroring) and make a fresh one: at
    /// once, unless the last replacement was recent, in which case after the
    /// back-off.
    fn replace(&mut self) {
        if let Some(old) = self.target.take() {
            // The old device and textures go before the new ones are made.
            drop_guarded(old);
        }
        self.tell = true;
        let now = Instant::now();
        if self.last_replace.is_some_and(|t| now.duration_since(t) < REPLACED_RECENTLY) {
            applog::warn("render", &format!("viewport replaced again within {REPLACED_RECENTLY:?}; next try in {:?}", self.backoff));
            self.next_try = now + self.backoff;
            self.backoff = (self.backoff * 2).min(MAKE_BACKOFF_MAX);
        } else {
            self.backoff = MAKE_BACKOFF_MIN;
            self.next_try = now;
        }
        self.last_replace = Some(now);
        self.ensure();
    }

    /// Replace the target if it can no longer draw.
    fn check(&mut self) {
        if let Some(why) = self.target.as_ref().and_then(|t| t.lost()) {
            applog::error("render", &format!("{why}; replacing the viewport"));
            self.replace();
        }
    }
}

fn drop_guarded<T>(t: T) {
    if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| drop(t))).is_err() {
        applog::error("render", "dropping a broken viewport panicked");
    }
}

fn panic_text(p: &(dyn std::any::Any + Send)) -> String {
    p.downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| p.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown".into())
}

/// What one batch leaves to do after it is applied.
struct Pending<T: Target> {
    params: Vec<Reply<f32>>,
    loads: Vec<(Reply<Loaded<T::Stats>>, T::Stats, u128, Instant)>,
    dirty: bool,
}

/// What the thread remembers between batches, besides the target.
struct State<T: Target> {
    histograms: Vec<Reply<T::Hist>>,
    /// The newest open whose GPU half has loaded.
    loaded_gen: u64,
    /// When a blank frame (`Msg::Blank`) finished presenting on its own, until
    /// the next photo's first frame replaces it.
    blank_shown: Option<Instant>,
    /// The deep-denoised working image has been announced to the fills job for the photo now open (once per photo; reset when it is not in use).
    deep_announced: bool,
}

fn run<T, M, P, R>(rx: Receiver<Msg<T>>, make: M, mut place: P, reset: R)
where
    T: Target,
    M: FnMut(u32, u32) -> anyhow::Result<T>,
    P: FnMut(f64, f64, f64, f64) -> (u32, u32),
    R: FnMut(),
{
    // Made now, not on the first visit to Develop: creating it takes ~1 s.
    // The first rectangle sizes it.
    let mut k = Keeper {
        target: None,
        make,
        reset,
        size: (1, 1),
        next_try: Instant::now(),
        backoff: MAKE_BACKOFF_MIN,
        last_replace: None,
        tell: false,
    };
    crate::frame_spans::calibrate_cycles(); // before the first message, so none pays for it (#1006)
    k.ensure();
    let mut s: State<T> = State { histograms: Vec::new(), loaded_gen: 0, blank_shown: None, deep_announced: false };
    let mut carry: Option<Msg<T>> = None;
    loop {
        let first = match carry.take() {
            Some(m) => m,
            None => match rx.recv_timeout(IDLE_CHECK) {
                Ok(m) => m,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    // Nothing to draw: still notice a driver reset, and retry
                    // a failed make, so the UI is told without waiting for
                    // someone to touch a slider.
                    k.check();
                    k.ensure();
                    continue;
                }
                Err(mpsc::RecvTimeoutError::Disconnected) => return,
            },
        };
        let mut batch = vec![first];
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
        }
        // Shutting down: don't build a device on the way out.
        if !batch.iter().any(|m| matches!(m, Msg::Quit)) {
            k.check();
            k.ensure();
        }
        let mut quit = false;
        let painting = storylight_flight::span("viewport.batch", "render"); // the flight recorder (#763)
        let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            apply_batch(batch, &mut k.target, &mut place, &mut k.size, &mut s, &mut quit)
        }));
        drop(painting);
        crate::frame_spans::sample_render_cpu();
        if let Err(p) = outcome {
            applog::error(
                "render",
                &format!("render thread panicked handling a batch ({}); replacing the viewport", panic_text(&*p)),
            );
            // The rest of that batch went with the unwind, and so do earlier
            // histogram requests (the new viewport is blank): each waiter
            // gets an error, as a dropped reply is one.
            s.histograms.clear();
            k.replace();
        }
        if quit {
            return;
        }
        if s.histograms.is_empty() {
            continue;
        }
        // A histogram never holds up a frame: anything queued meanwhile goes
        // first, and the histogram is read off whatever that leaves on screen.
        match rx.try_recv() {
            Ok(m) => carry = Some(m),
            Err(TryRecvError::Empty) | Err(TryRecvError::Disconnected) => {
                let _held = crate::frame_spans::MsgTimer::new(msg_kind_named("histogram"));
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match k.target.as_mut() {
                    Some(t) => t.histogram().map_err(|e| e.to_string()),
                    None => Err("viewport not ready".to_string()),
                }));
                let result: Result<T::Hist, String> = match outcome {
                    Ok(r) => r,
                    Err(p) => {
                        applog::error(
                            "render",
                            &format!("render thread panicked reading the histogram ({}); replacing the viewport", panic_text(&*p)),
                        );
                        s.histograms.clear(); // dropping the senders fails the waits
                        k.replace();
                        continue;
                    }
                };
                // HistogramData is not Clone: the first waiter gets it, any
                // others (a burst the UI's throttle let through) are told to
                // ask again, which the UI's next refresh does.
                let mut waiters = std::mem::take(&mut s.histograms).into_iter();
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

/// The index of a message's kind in `frame_spans::MSG_KINDS` (#1006).
fn msg_kind<T: Target>(m: &Msg<T>) -> usize {
    msg_kind_named(match m {
        Msg::Rect { .. } => "rect",
        Msg::Blank => "blank",
        Msg::Preview { .. } => "preview",
        Msg::Redraw => "redraw",
        Msg::Load { .. } => "load",
        Msg::Params { .. } => "params",
        Msg::CropTool { .. } => "crop_tool",
        Msg::Lens { .. } => "lens",
        Msg::MaskOverlay(_) => "mask_overlay",
        Msg::MaskOverlayStyle(_) => "mask_overlay_style",
        Msg::MaskCoverage(_) => "mask_coverage",
        Msg::MaskThumbs { .. } => "mask_thumbs",
        Msg::Panes(_) => "panes",
        Msg::Histogram(_) => "histogram",
        Msg::Tile { .. } => "tile",
        Msg::Fills { .. } => "fills",
        Msg::Crop { .. } => "crop",
        Msg::Frame(_) => "frame",
        Msg::DeepSource { .. } => "deep_source",
        Msg::Quit => "frame",
    })
}

fn msg_kind_named(name: &str) -> usize {
    crate::frame_spans::MSG_KINDS.iter().position(|k| *k == name).unwrap_or(0)
}

fn apply_batch<T, P>(
    batch: Vec<Msg<T>>,
    target: &mut Option<T>,
    place: &mut P,
    size: &mut (u32, u32),
    s: &mut State<T>,
    quit: &mut bool,
) where
    T: Target,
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
    let mut tiles: Vec<(u32, Reply<TilePixels>)> = Vec::new();
    let mut coverages: Vec<Reply<(f32, f32)>> = Vec::new();
    let mut mask_thumbs: Vec<(Vec<u32>, Reply<Vec<MaskThumb>>)> = Vec::new();
    let start = Instant::now();
    // the oldest edit of the batch has waited longest; the last one's slider names the frame (#920)
    let mut oldest_sent: Option<Instant> = None;
    let mut slider = String::new();
    let mut blanked = false;
    for (i, msg) in batch.into_iter().enumerate() {
        // #1006: how long each kind of message holds this thread (a drop at the end of the turn, `continue` and the early return included)
        let _held = crate::frame_spans::MsgTimer::new(msg_kind(&msg));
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
                if pw == 0 || ph == 0 {
                    continue; // hidden: nothing to size or draw, and the last size stays (SHL-21)
                }
                *size = (pw, ph);
                if let Some(t) = target.as_mut() {
                    t.resize(pw, ph);
                    p.dirty = true;
                }
            }
            Msg::Redraw => p.dirty = true,
            Msg::Blank => {
                if let Some(t) = target.as_mut() {
                    if !t.showing_preview() {
                        t.clear();
                        p.dirty = true;
                        blanked = true;
                    }
                }
            }
            Msg::Preview { gen, rgba, w, h } => {
                if s.loaded_gen > gen {
                    continue; // a newer open's full render is already up
                }
                if let Some(t) = target.as_mut() {
                    t.clear(); // drop the previous photo + its edits first
                    t.load_preview(&rgba, w, h);
                    p.dirty = true;
                }
            }
            Msg::Load { gen, path, decoded, lens, edit, sent, reply } => {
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
                match t.load(&decoded, &path) {
                    // Overtaken while loading: a newer open, or the command
                    // gave up waiting (a load that slow is why it gives up).
                    // The UI has moved on without this photo's edit, so it
                    // must not paint it.
                    Ok(_) if OPEN_GEN.load(SeqCst) != gen => {
                        t.clear();
                        p.dirty = true;
                        let _ = reply.send(Err(SUPERSEDED.into()));
                    }
                    Ok(stats) => {
                        // The stored edit before the first visible paint, so
                        // the photo opens looking the way it was left. The UI
                        // mirrors the crop tool and zoom reset on the reply.
                        t.set_lens(lens);
                        t.apply(&edit);
                        t.open_reset();
                        CROP_TOOL_ACTIVE.store(false, Relaxed);
                        s.loaded_gen = s.loaded_gen.max(gen);
                        p.loads.push((reply, stats, queue_ms, t0));
                        p.dirty = true;
                    }
                    Err(e) => {
                        applog::warn("open", &format!("open_image {} failed: {e:#}", applog::base(&path)));
                        let _ = reply.send(Err(e.to_string()));
                    }
                }
            }
            Msg::Params { edit, reply, sent, slider: name } => {
                let Some(t) = target.as_mut() else {
                    let _ = reply.send(Err("viewport not ready".into()));
                    continue;
                };
                p.params.push(reply);
                oldest_sent = Some(oldest_sent.map_or(sent, |o| o.min(sent)));
                if Some(i) == last_params {
                    slider = name;
                    t.apply(&edit);
                    p.dirty = true;
                }
            }
            Msg::Fills { key, patches, reply } => {
                let _ = reply.send(match target.as_mut() {
                    Some(t) => {
                        let n = t.set_fills(key, patches);
                        p.dirty = true;
                        Ok(n)
                    }
                    None => Err("viewport not ready".to_string()),
                });
            }
            Msg::Crop { rect, reply } => match target.as_mut() {
                Some(t) => {
                    // the answer is made on the crop worker; a refusal drops the closure and with it the reply, which the asker reads as no picture
                    let _ = t.crop_unedited(rect, Box::new(move |r| {
                        let _ = reply.send(r.map_err(|e| e.to_string()));
                    }));
                }
                None => {
                    let _ = reply.send(Err("viewport not ready".into()));
                }
            },
            Msg::Frame(reply) => {
                let _ = reply.send(target.as_ref().and_then(|t| t.working_frame()).ok_or_else(|| "no picture is open".to_string()));
            }
            Msg::Lens { lens } => {
                if let Some(t) = target.as_mut() {
                    t.set_lens(lens);
                    p.dirty = true;
                }
            }
            Msg::CropTool { active, guide } => {
                // Here, not in the command: an open queued ahead of this
                // closes the tool, and this must land after it.
                CROP_TOOL_ACTIVE.store(active, Relaxed);
                if !active {
                    VIEWPORT_CURSOR.store(0, Relaxed);
                }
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
            Msg::MaskOverlay(which) => {
                if let Some(t) = target.as_mut() {
                    t.mask_overlay(which);
                    p.dirty = true;
                }
            }
            Msg::MaskOverlayStyle(style) => {
                if let Some(t) = target.as_mut() {
                    t.mask_overlay_style(style);
                    p.dirty = true;
                }
            }
            Msg::MaskCoverage(reply) => coverages.push(reply),
            Msg::DeepSource { gen, source } => {
                if source.is_none() || OPEN_GEN.load(SeqCst) == gen {
                    if let Some(t) = target.as_mut() {
                        t.set_deep_source(source);
                        p.dirty = true;
                    }
                }
            }
            Msg::MaskThumbs { which, reply } => mask_thumbs.push((which, reply)),
            Msg::Histogram(reply) => s.histograms.push(reply),
            Msg::Tile { long_edge, reply } => tiles.push((long_edge, reply)),
        }
    }

    // After the frame, so the tile shows every edit of this batch; it never makes a frame of its own.
    let answer_tiles = |target: &mut Option<T>, tiles: Vec<(u32, Reply<TilePixels>)>| {
        let _held = (!tiles.is_empty()).then(|| crate::frame_spans::MsgTimer::new(msg_kind_named("tile")));
        for (long_edge, reply) in tiles {
            let _ = reply.send(match target.as_mut() {
                Some(t) => t.tile(long_edge).map_err(|e| e.to_string()),
                None => Err("viewport not ready".to_string()),
            });
        }
    };
    let draw_start = Instant::now();
    let mut draw = crate::frame_spans::DrawSplit::default();
    let rendered: Result<(), String> = match (p.dirty, target.as_mut()) {
        (true, Some(t)) => t.render().map(|d| draw = d).map_err(|e| e.to_string()),
        _ => Ok(()),
    };
    if let Err(e) = &rendered {
        applog::warn("render", &format!("render failed: {e}"));
    }
    // #933: once the denoised working image is in, the photo's spots are filled again from it (a spawn; nothing waits here)
    if rendered.is_ok() {
        let applied = target.as_ref().is_some_and(|t| t.deep_base_applied());
        if applied && !s.deep_announced {
            s.deep_announced = true;
            crate::fills_job::base_changed();
        } else if !applied {
            s.deep_announced = false;
        }
    }
    // A blank frame that went out alone stays on screen until a later batch's
    // load presents (#338: how long that is, measured in use).
    if rendered.is_ok() && blanked && p.loads.is_empty() && s.blank_shown.is_none() {
        s.blank_shown = Some(Instant::now());
    }
    let blank_ms = if rendered.is_ok() && !p.loads.is_empty() { s.blank_shown.take().map(|b| b.elapsed().as_millis()) } else { None };
    let ms = start.elapsed().as_secs_f32() * 1000.0;
    // the event log (#818): a slow render after an edit is an event (a fast one is the norm and would be sixty lines a second while a
    // slider moves); each photo load that drew is an event, below
    // #920: every edit's frame is counted by stage (Instant reads and relaxed atomics, nothing allocated here); one at or over
    // SLOW_MS also gets this line, with its split and the slider's name
    if rendered.is_ok() && !p.params.is_empty() {
        let frame = crate::frame_spans::ThreadFrame {
            queue_ms: oldest_sent.map_or(0.0, |o| start.saturating_duration_since(o).as_secs_f32() * 1000.0),
            apply_ms: draw_start.saturating_duration_since(start).as_secs_f32() * 1000.0,
            draw,
            total_ms: ms,
        };
        crate::frame_spans::spans().record_thread(&frame);
        if ms >= crate::frame_spans::SLOW_MS {
            crate::page_events::event(
                crate::applog::Event::new("render.slow").ms(f64::from(ms)).n(p.params.len() as u64).extra(crate::frame_spans::slow_extra(&frame, &slider)),
            );
        }
    }
    crate::frame_spans::stamp_reply();
    for r in p.params {
        let _ = r.send(rendered.clone().map(|_| ms));
    }
    answer_tiles(target, tiles);
    // after the frame too: the coverage is of the mask as every edit of this batch leaves it (#855)
    let _held = (!coverages.is_empty()).then(|| crate::frame_spans::MsgTimer::new(msg_kind_named("mask_coverage")));
    for reply in coverages {
        let _ = reply.send(match target.as_mut() {
            Some(t) => t.mask_coverage().map_err(|e| e.to_string()),
            None => Err("viewport not ready".to_string()),
        });
    }
    // and the thumbnails of the rule masks likewise: each is the mask as every edit of this batch leaves it (#865)
    drop(_held);
    let _held = (!mask_thumbs.is_empty()).then(|| crate::frame_spans::MsgTimer::new(msg_kind_named("mask_thumbs")));
    for (which, reply) in mask_thumbs {
        let _ = reply.send(match target.as_mut() {
            Some(t) => t.mask_thumbs(&which).map_err(|e| e.to_string()),
            None => Err("viewport not ready".to_string()),
        });
    }
    drop(_held);
    for (reply, stats, queue_ms, t0) in p.loads {
        // the event log (#818): a photo's picture drawn in Develop: how long it waited for the render thread and how long it took
        crate::page_events::event(crate::applog::Event::new("develop.photo.drawn").ms(t0.elapsed().as_secs_f64() * 1000.0).extra(serde_json::json!({
            "queue_ms": queue_ms as u64,
            "blank_ms": blank_ms.map(|b| b as u64),
            "ok": rendered.is_ok(),
        })));
        let _ = reply.send(match &rendered {
            Ok(()) => Ok(Loaded { stats, queue_ms, gpu_ms: t0.elapsed().as_millis(), blank_ms }),
            Err(e) => Err(e.clone()),
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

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
        /// Set by a test to stand in for a driver reset.
        lost: Arc<std::sync::atomic::AtomicBool>,
    }

    impl Target for Fake {
        type Stats = u32;
        type Hist = u32;
        type Decoded = ();
        fn resize(&mut self, w: u32, h: u32) {
            self.log.push(format!("resize {w}x{h}"));
        }
        fn render(&mut self) -> anyhow::Result<crate::frame_spans::DrawSplit> {
            std::thread::sleep(Duration::from_millis(self.render_ms));
            self.log.push("render");
            Ok(Default::default())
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
        fn set_lens(&mut self, _: Option<LensProfile>) {}
        fn load(&mut self, _: &(), path: &str) -> anyhow::Result<u32> {
            if path == "panic" {
                panic!("load panicked");
            }
            if path == "overtaken" {
                // A newer open, or the command giving up, while this loads.
                OPEN_GEN.fetch_add(1, SeqCst);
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
        fn mask_overlay(&mut self, which: u32) {
            self.log.push(format!("mask_overlay {which}"));
        }
        fn mask_overlay_style(&mut self, style: u32) {
            self.log.push(format!("mask_overlay_style {style}"));
        }
        fn set_deep_source(&mut self, source: Option<std::sync::Arc<dyn storylight_pipeline::deep::DeepSource>>) {
            self.log.push(format!("deep_source {}", source.is_some()));
        }
        fn mask_coverage(&mut self) -> anyhow::Result<(f32, f32)> {
            self.log.push("mask_coverage");
            Ok((1.0, 0.25))
        }
        fn mask_thumbs(&mut self, which: &[u32]) -> anyhow::Result<Vec<MaskThumb>> {
            self.log.push(format!("mask_thumbs {which:?}"));
            Ok(which.iter().map(|&i| (i, 2, 1, vec![0, 255])).collect())
        }
        fn open_reset(&mut self) {
            self.log.push("open_reset");
        }
        fn set_fills(&mut self, key: u64, patches: Vec<storylight_pipeline::fills::FillPatch>) -> usize {
            self.log.push(format!("set_fills {key} {}", patches.len()));
            patches.len()
        }
        fn working_frame(&self) -> Option<(u32, u32, u32, f32)> {
            Some((40, 30, 6, 2.0))
        }
        fn crop_unedited(&mut self, rect: [u32; 4], done: Box<dyn FnOnce(anyhow::Result<(u32, u32, Vec<f32>)>) + Send>) -> Result<(), String> {
            self.log.push(format!("crop {rect:?}"));
            done(Ok((rect[2], rect[3], vec![0.5; (rect[2] * rect[3] * 3) as usize])));
            Ok(())
        }
        fn panes(&mut self, panes: Vec<Pane>) {
            self.log.push(format!("panes {}", panes.len()));
        }
        fn tile(&mut self, long_edge: u32) -> anyhow::Result<TilePixels> {
            self.log.push(format!("tile {long_edge}"));
            Ok(TilePixels { rgb: vec![0; 3], w: 1, h: 1 })
        }
        fn histogram(&mut self) -> anyhow::Result<u32> {
            self.log.push("histogram");
            Ok(42)
        }
        fn lost(&self) -> Option<String> {
            self.lost.load(SeqCst).then(|| "test reset".to_string())
        }
    }

    fn start(render_ms: u64) -> (Render<Fake>, Log) {
        start_with(render_ms, &[]).0
    }

    /// `plan`: how the first attempts to make the target go, in order
    /// ("fail" or "panic"); every attempt after them succeeds. Also returns
    /// the flag that makes the current target report a lost device.
    fn start_with(
        render_ms: u64,
        plan: &[&'static str],
    ) -> ((Render<Fake>, Log), Arc<std::sync::atomic::AtomicBool>) {
        let log = Log::default();
        let l = log.clone();
        let lost = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let lost2 = lost.clone();
        let mut plan: std::collections::VecDeque<&str> = plan.iter().copied().collect();
        let r = spawn(
            move |w, h| {
                match plan.pop_front() {
                    Some("fail") => {
                        l.push("make failed");
                        anyhow::bail!("no GPU yet");
                    }
                    Some("panic") => {
                        l.push("make panicked");
                        panic!("make panicked");
                    }
                    Some("broken") => {
                        // Made, but already erroring (a failed configure).
                        l.push(format!("make broken {w}x{h}"));
                        lost2.store(true, SeqCst);
                        return Ok(Fake { log: l.clone(), render_ms, lost: lost2.clone() });
                    }
                    _ => {}
                }
                l.push(format!("make {w}x{h}"));
                lost2.store(false, SeqCst);
                Ok(Fake { log: l.clone(), render_ms, lost: lost2.clone() })
            },
            |_, _, w, h| (w as u32, h as u32),
            {
                let l = log.clone();
                move || l.push("reset")
            },
        );
        ((r, log), lost)
    }

    /// Held by every test that opens a photo: they share the global OPEN_GEN,
    /// and one bumping it would supersede another's open. The lock is the
    /// crate's, as main.rs's open tests bump it too.
    fn gen_lock() -> std::sync::MutexGuard<'static, ()> {
        crate::open_gen_lock()
    }

    fn after_backoff() {
        std::thread::sleep(MAKE_BACKOFF_MIN + Duration::from_millis(100));
    }

    fn edit(exposure: f32) -> DevelopEdit {
        DevelopEdit { exposure, ..Default::default() }
    }

    fn params(r: &Render<Fake>, exposure: f32) -> oneshot::Receiver<Result<f32, String>> {
        let (tx, rx) = oneshot::channel();
        r.send(Msg::Params { edit: edit(exposure), reply: tx, sent: Instant::now(), slider: "exposure".into() });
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

    /// #913 3b-2a: the fills, the crop and the frame are served in order with the edits, each answered; the crop's answer arrives
    /// through the target's callback (the real target answers from its crop worker, not this thread), and a fill list draws a frame.
    #[test]
    fn fills_crops_and_the_frame_are_served_in_order_with_the_edits() {
        let (r, log) = start(0);
        rect(&r, 800.0, 600.0);
        assert!(wait(params(&r, 1.0)).is_ok());
        log.take();
        let (tx, rx) = oneshot::channel();
        r.send(Msg::Frame(tx));
        assert_eq!(wait(rx), Ok((40, 30, 6, 2.0)));
        let (tx, rx) = oneshot::channel();
        r.send(Msg::Crop { rect: [2, 3, 4, 5], reply: tx });
        let (w, h, rgb) = wait(rx).expect("a crop");
        assert_eq!((w, h, rgb.len()), (4, 5, 4 * 5 * 3));
        let (tx, rx) = oneshot::channel();
        let patch = storylight_pipeline::fills::FillPatch { rect: [0.1, 0.1, 0.2, 0.2], w: 2, h: 2, rgb: vec![0.5; 12], alpha: vec![1.0; 4], seed: 1 };
        r.send(Msg::Fills { key: 77, patches: vec![patch], reply: tx });
        assert_eq!(wait(rx), Ok(1));
        assert!(wait(params(&r, 2.0)).is_ok());
        let l = log.take();
        let at = |what: &str| l.iter().position(|e| e.starts_with(what)).unwrap_or_else(|| panic!("{what} is not in {l:?}"));
        assert!(at("crop [2, 3, 4, 5]") < at("set_fills 77 1") && at("set_fills 77 1") < at("apply"), "in the order sent: {l:?}");
        assert!(l.iter().any(|e| e == "render"), "a fill list draws a frame: {l:?}");
    }

    /// #933 S4d: a deep source made for a photo that is no longer the open one is dropped; taking the source back (`None`) always applies,
    /// and it lands in order with the edits.
    #[test]
    fn a_deep_source_for_an_old_photo_is_dropped_and_taking_it_back_is_not() {
        struct Nothing;
        impl storylight_pipeline::deep::DeepSource for Nothing {
            fn window(&self, _: [u32; 4]) -> Option<Arc<Vec<u16>>> {
                None
            }
            fn base(&self) -> Option<(u32, u32, Arc<Vec<u16>>)> {
                None
            }
        }
        let (r, log) = start(0);
        rect(&r, 100.0, 100.0);
        assert!(wait(params(&r, 1.0)).is_ok());
        log.take();
        r.send(Msg::DeepSource { gen: u64::MAX, source: Some(Arc::new(Nothing)) });
        r.send(Msg::DeepSource { gen: u64::MAX, source: None });
        assert!(wait(params(&r, 2.0)).is_ok());
        let l = log.take();
        assert!(!l.iter().any(|e| e == "deep_source true"), "the old photo's source is not set: {l:?}");
        let at = |what: &str| l.iter().position(|e| e == what).unwrap_or_else(|| panic!("{what} is not in {l:?}"));
        assert!(at("deep_source false") < at("apply 2"), "in order with the edits: {l:?}");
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

    /// SHL-21: a zero rectangle hides the viewport: nothing is resized or drawn for it, and the size
    /// before it is kept.
    #[test]
    fn a_zero_rect_hides_without_resizing_and_keeps_the_size() {
        let (r, log) = start(0);
        rect(&r, 800.0, 600.0);
        assert!(wait(params(&r, 1.0)).is_ok());
        log.take();
        rect(&r, 0.0, 0.0);
        assert!(wait(params(&r, 2.0)).is_ok());
        let l = log.take();
        assert!(!l.iter().any(|e| e.starts_with("resize")), "a hidden viewport is not resized: {l:?}");
        // Shown again at the same place: it is resized to the new rectangle.
        rect(&r, 800.0, 600.0);
        assert!(wait(params(&r, 3.0)).is_ok());
        assert!(log.take().contains(&"resize 800x600".to_string()));
    }

    /// If making it fails, a command is told so rather than left waiting;
    /// the next message after the back-off tries again, at the last
    /// rectangle's size, and the UI is told to reopen its photo.
    #[test]
    fn not_ready_is_an_answer_and_a_later_message_retries() {
        let ((r, log), _) = start_with(0, &["fail"]);
        assert_eq!(wait(params(&r, 1.0)), Err::<f32, _>("viewport not ready".into()));
        rect(&r, 800.0, 600.0);
        assert_eq!(wait(params(&r, 1.0)), Err::<f32, _>("viewport not ready".into()), "within the back-off");
        after_backoff();
        assert!(wait(params(&r, 1.0)).is_ok());
        let l = log.take();
        assert_eq!(l[..3], ["make failed", "make 800x600", "reset"], "{l:?}");
        assert!(l.contains(&"apply 1".to_string()), "{l:?}");
    }

    /// Making the target can panic too (a driver in trouble). That must not
    /// end the thread: it is logged and tried again later (review of c6e3b72 #1).
    #[test]
    fn a_panicking_make_does_not_end_the_thread() {
        let ((r, log), _) = start_with(0, &["panic", "panic"]);
        assert!(wait(params(&r, 1.0)).is_err());
        after_backoff();
        assert!(wait(params(&r, 1.0)).is_err(), "the second attempt panics too");
        std::thread::sleep(Duration::from_millis(2 * MAKE_BACKOFF_MIN.as_millis() as u64 + 100));
        assert!(wait(params(&r, 1.0)).is_ok(), "the third makes one, after a longer back-off");
        let l = log.take();
        assert_eq!(l[..4], ["make panicked", "make panicked", "make 1x1", "reset"], "{l:?}");
    }

    /// A rebuild that fails tells the UI nothing yet: there is nothing to
    /// reopen into. It tells it when a later attempt succeeds (review of
    /// c6e3b72 #2).
    #[test]
    fn the_ui_is_told_only_when_a_new_target_exists() {
        let _g = gen_lock();
        let ((r, log), _) = start_with(0, &["ok", "fail"]);
        rect(&r, 10.0, 10.0);
        let gen = OPEN_GEN.load(SeqCst);
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "panic".into(), decoded: (), lens: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
        let _ = load.blocking_recv();
        assert!(wait(params(&r, 1.0)).is_err(), "the rebuild failed");
        assert!(!log.take().contains(&"reset".to_string()), "nothing to reopen into yet");
        after_backoff();
        assert!(wait(params(&r, 1.0)).is_ok());
        let l = log.take();
        assert_eq!(l[..2], ["make 10x10", "reset"], "{l:?}");
    }

    /// An open overtaken while its load runs (a newer open, or the command
    /// giving up at 60 s) doesn't apply its stored edit or paint: the UI has
    /// moved on without it.
    #[test]
    fn a_load_overtaken_while_loading_does_not_paint() {
        let _g = gen_lock();
        let (r, log) = start(0);
        rect(&r, 10.0, 10.0);
        let gen = OPEN_GEN.load(SeqCst);
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "overtaken".into(), decoded: (), lens: None, edit: edit(5.0), sent: Instant::now(), reply: tx });
        assert_eq!(wait(load).err().as_deref(), Some(SUPERSEDED), "review of d3cb479 #1");
        let l = log.take();
        let i = l.iter().position(|s| s == "load overtaken").unwrap();
        assert!(!l[i..].contains(&"apply 5".to_string()), "its stored edit is not applied: {l:?}");
        assert!(l[i..].contains(&"clear".to_string()), "{l:?}");
    }

    /// A target that is broken from the start is not used: it counts as a
    /// failed make (review of 83d23dd #3).
    #[test]
    fn a_target_broken_from_the_start_is_not_used() {
        let ((r, log), _) = start_with(0, &["broken"]);
        assert!(wait(params(&r, 1.0)).is_err());
        after_backoff();
        assert!(wait(params(&r, 1.0)).is_ok());
        let l = log.take();
        assert_eq!(l[..3], ["make broken 1x1", "make 1x1", "reset"], "{l:?}");
    }

    /// Something that breaks every new viewport (a persistent GPU error)
    /// doesn't remake one per frame: a second replacement soon after the
    /// first waits out the back-off (review of 83d23dd #3).
    #[test]
    fn replacing_again_soon_waits() {
        let ((r, log), lost) = start_with(0, &[]);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 1.0)).is_ok());
        lost.store(true, SeqCst);
        assert!(wait(params(&r, 2.0)).is_ok(), "the first replacement is at once");
        lost.store(true, SeqCst);
        assert!(wait(params(&r, 3.0)).is_err(), "the second waits");
        after_backoff();
        assert!(wait(params(&r, 4.0)).is_ok());
        let makes = log.take().iter().filter(|s| s.starts_with("make")).count();
        assert_eq!(makes, 3, "start + two replacements");
    }

    /// A driver reset while nothing is being drawn is noticed without a
    /// message, and the UI told (review of 83d23dd #5).
    #[test]
    fn an_idle_lost_device_is_noticed() {
        let ((r, log), lost) = start_with(0, &[]);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 1.0)).is_ok());
        log.take();
        lost.store(true, SeqCst);
        std::thread::sleep(IDLE_CHECK + Duration::from_millis(500));
        let l = log.take();
        assert_eq!(l[..2], ["make 10x10", "reset"], "{l:?}");
    }

    /// Quit never builds a device on the way out (review of 83d23dd #5).
    #[test]
    fn quit_builds_nothing() {
        let ((r, log), _) = start_with(0, &["fail"]);
        after_backoff(); // a make would be due now
        r.send(Msg::Quit);
        std::thread::sleep(IDLE_CHECK + Duration::from_millis(500));
        assert_eq!(log.take(), ["make failed"]);
    }

    /// A lost device (a driver reset) is replaced before the next message is
    /// applied, and the UI is told.
    #[test]
    fn a_lost_device_is_replaced() {
        let ((r, log), lost) = start_with(0, &[]);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 1.0)).is_ok());
        log.take();
        lost.store(true, SeqCst);
        assert!(wait(params(&r, 2.0)).is_ok());
        let l = log.take();
        assert_eq!(l[..3], ["make 10x10", "reset", "apply 2"], "{l:?}");
    }

    /// A histogram asked for before a panic is not answered from the blank
    /// viewport that replaces it (review of c6e3b72 #5).
    #[test]
    fn a_panic_fails_queued_histograms_too() {
        let _g = gen_lock();
        let (r, _log) = start(300);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 0.0)).is_ok());
        let busy = params(&r, 0.5);
        std::thread::sleep(Duration::from_millis(50));
        let h = histogram(&r);
        let gen = OPEN_GEN.load(SeqCst);
        let (tx, _load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "panic".into(), decoded: (), lens: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
        assert!(wait(busy).is_ok());
        assert!(h.blocking_recv().is_err(), "failed, not zeros from the new viewport");
    }

    /// #699: a tile is read off the viewport after the frame of every edit sent before it, once, and without a frame
    /// of its own.
    #[test]
    fn a_tile_is_read_after_the_frame_of_the_edit_before_it() {
        let _g = gen_lock();
        let (r, log) = start(0);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 0.0)).is_ok());
        log.take();
        let p = params(&r, 0.5);
        let (tx, tile) = oneshot::channel();
        r.send(Msg::Tile { long_edge: 320, reply: tx });
        assert!(wait(p).is_ok());
        let got = wait(tile).expect("the tile");
        assert_eq!((got.w, got.h), (1, 1));
        let seen = log.take();
        let at = |what: &str| seen.iter().position(|l| l.starts_with(what));
        assert!(at("render").is_some() && at("tile 320") > at("render"), "the frame first, then the tile: {seen:?}");
        assert_eq!(seen.iter().filter(|l| l.starts_with("tile")).count(), 1, "{seen:?}");
    }

    /// #338: an open sends a blank first; when that frame goes out alone and the
    /// photo's frame comes later, the load reports how long the blank was up. A
    /// load with no blank before it reports none.
    #[test]
    fn a_load_reports_how_long_a_blank_frame_was_on_screen() {
        let _g = gen_lock();
        let (r, log) = start(0);
        rect(&r, 10.0, 10.0);
        let gen = OPEN_GEN.fetch_add(1, SeqCst) + 1;
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "a".into(), decoded: (), lens: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
        assert_eq!(wait(load).unwrap().blank_ms, None, "no blank, nothing to report");

        // The blank frame is presented alone. The test waits until it HAS been (the fake's render logs it), not for a time: on a loaded
        // machine the render thread can take longer than any fixed wait to get to it, and the load then reported less than the wait (#812).
        let _ = log.take();
        r.send(Msg::Blank);
        let t = Instant::now();
        while !log.0.lock().unwrap().iter().any(|e| e == "render") {
            assert!(t.elapsed() < Duration::from_secs(120), "the blank frame was never presented");
            std::thread::sleep(Duration::from_millis(2));
        }
        std::thread::sleep(Duration::from_millis(120)); // the blank stays up this long from here on, however late it was drawn
        let gen = OPEN_GEN.fetch_add(1, SeqCst) + 1;
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "b".into(), decoded: (), lens: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
        let ms = wait(load).unwrap().blank_ms.expect("a blank frame was on screen before the load");
        // The blank was up from before the test saw it drawn, so at least the wait after that (a little under, for the moment between
        // the fake's log line and the renderer's own clock). No upper band: how long a loaded machine takes to answer is not the claim.
        assert!(ms >= 60, "the blank was up at least the ~120 ms the test waited after it was drawn, got {ms}");
    }

    /// A preview asked for before an open that has since loaded would cover
    /// that open's full render: it is dropped (review of c6e3b72 #6).
    #[test]
    fn a_preview_older_than_the_loaded_open_is_dropped() {
        let _g = gen_lock();
        let (r, log) = start(0);
        rect(&r, 10.0, 10.0);
        let before = OPEN_GEN.load(SeqCst);
        let gen = OPEN_GEN.fetch_add(1, SeqCst) + 1;
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "b".into(), decoded: (), lens: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
        assert!(wait(load).is_ok());
        r.send(Msg::Preview { gen: before, rgba: vec![], w: 4, h: 3 });
        let _ = wait(params(&r, 1.0));
        assert!(!log.take().iter().any(|s| s.starts_with("preview")));
        r.send(Msg::Preview { gen: OPEN_GEN.load(SeqCst), rgba: vec![], w: 4, h: 3 });
        let _ = wait(params(&r, 1.0));
        assert!(log.take().iter().any(|s| s == "preview 4x3"), "a preview for a newer open shows");
    }

    /// A slow answer is waited for past the warning; only no answer at all
    /// gives up (review of c6e3b72 #3).
    #[test]
    fn a_slow_answer_is_waited_for_and_none_gives_up() {
        tauri::async_runtime::block_on(async {
            let (tx, rx) = oneshot::channel::<Result<u32, String>>();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                let _ = tx.send(Ok(5));
            });
            let slow = Duration::from_millis(50);
            let give_up = Duration::from_millis(1000);
            assert_eq!(await_reply_within("test", rx, slow, give_up).await, Ok(5));
            let (_tx, rx) = oneshot::channel::<Result<u32, String>>();
            assert_eq!(
                await_reply_within("test", rx, slow, Duration::from_millis(150)).await,
                Err(TIMED_OUT.to_string())
            );
        });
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
        let _g = gen_lock();
        let (r, log) = start(0);
        rect(&r, 10.0, 10.0);
        let gen = OPEN_GEN.fetch_add(1, SeqCst) + 1;
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "b".into(), decoded: (), lens: None, edit: edit(5.0), sent: Instant::now(), reply: tx });
        let p = params(&r, 6.0);
        let loaded = wait(load).expect("loaded");
        assert_eq!(loaded.stats, 7);
        assert!(wait(p).is_ok());
        let l = log.take();
        let i = l.iter().position(|s| s == "load b").unwrap();
        assert!(l[i..].iter().position(|s| s == "apply 6") > l[i..].iter().position(|s| s == "apply 5"));

        let (tx, stale) = oneshot::channel();
        r.send(Msg::Load { gen: gen.wrapping_sub(1), path: "a".into(), decoded: (), lens: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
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
        let _g = gen_lock();
        let (r, log) = start(300);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 0.0)).is_ok());
        // Queue the panicking load and a slider edit behind a slow render, so
        // both land in one batch.
        let busy = params(&r, 0.5);
        std::thread::sleep(Duration::from_millis(50));
        let gen = OPEN_GEN.load(SeqCst);
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "panic".into(), decoded: (), lens: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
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
    /// measured, not assumed). What it asserts is that every message was answered
    /// and the thread did not stall (10 ms a message would be a stall, five
    /// thousand times the measured cost); the old bound of 2 ms failed whenever
    /// the machine was at full load (#582), which says nothing about this thread.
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
        assert!(us < 10_000.0, "{us} µs per message: the render thread stalled");
    }
}
