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
//! until the queue is empty, and its read is started here but waited for on a worker thread (#1024), so it never holds up a frame.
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

/// Settings > Develop > "Draw Develop's photo above normal priority" (`render_above_normal`, #1028): the render thread reads it before each
/// batch of messages, so a change takes hold at once.
static RENDER_ABOVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Note the settings in force that the viewport reads: at startup and whenever Settings is saved.
pub fn note_settings(s: &storylight_ingest::Settings) {
    DEVELOP_RCD.store(s.rcd_develop, Relaxed);
    RENDER_ABOVE.store(s.render_above_normal, Relaxed);
}

/// The OS priority the render thread draws at (#1028).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RenderLevel {
    Normal,
    Above,
}

/// What the render thread's priority should be for the next batch, and why when it is not raised. Raised above normal, so Develop's
/// picture stays smooth while the machine is busy, EXCEPT: when the setting is off; while the splash is up (the splash's animation is drawn
/// first); and for a batch that holds a load, the one long kind (CPU p99 45 ms, against 4 ms for every other kind, #1006): a load at
/// above normal would crowd the page and the other normal-priority work for tens of milliseconds. Decided per batch BEFORE it is applied,
/// so a panic inside the batch cannot leave the thread at the wrong level.
pub fn render_level(setting_on: bool, splash_up: bool, load_in_batch: bool) -> (RenderLevel, &'static str) {
    if !setting_on {
        (RenderLevel::Normal, "setting off")
    } else if splash_up {
        (RenderLevel::Normal, "splash")
    } else if load_in_batch {
        (RenderLevel::Normal, "load")
    } else {
        (RenderLevel::Above, "frames")
    }
}

/// The render thread's own record of the level it has set, so the OS is asked only when the level changes (a syscall of microseconds,
/// on this thread alone) and the log says so only then: never per frame, and not for the drop around each load and the return from it,
/// which are as routine as the loads.
struct RenderPrio {
    level: RenderLevel,
    /// Why it is at `level`.
    why: &'static str,
}

impl RenderPrio {
    /// The thread starts at normal.
    fn new() -> Self {
        RenderPrio { level: RenderLevel::Normal, why: "start" }
    }

    fn set(&mut self, want: (RenderLevel, &'static str)) {
        let (level, why) = want;
        if level == self.level {
            self.why = why;
            return;
        }
        match level {
            RenderLevel::Above => storylight_threads::raise_current_thread_priority(),
            RenderLevel::Normal => storylight_threads::restore_current_thread_priority(),
        }
        let routine = why == "load" || self.why == "load";
        self.level = level;
        self.why = why;
        if !routine {
            let actual = if storylight_threads::current_thread_is_above_normal() { "above normal" } else { "normal" };
            applog::sys(&format!("render.priority {actual} ({why})"));
        }
    }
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
    type Hist: Send + Clone + 'static;
    /// What an open decoded the photo to, off this thread.
    type Decoded: Send + 'static;
    fn resize(&mut self, w: u32, h: u32);
    /// Draw a frame; answers how its time split (#920).
    fn render(&mut self) -> anyhow::Result<crate::frame_spans::DrawSplit>;
    /// Call `done` once the card has finished what [`Target::render`] submitted (#1170), without waiting. A target with no card
    /// finishes at once.
    fn card_done(&mut self, done: Box<dyn FnOnce() + Send>) {
        done()
    }
    /// Run the callbacks of work the card has finished, without waiting.
    fn poll_card(&mut self) {}
    /// Draw the next frames at this share of the size (#1170); 1 = full size.
    fn set_draft(&mut self, _scale: f32) {}
    fn drew_small(&self) -> bool {
        false
    }
    fn clear(&mut self);
    fn showing_preview(&self) -> bool;
    /// Err: the picture was not taken (why, naming no file); nothing of it is on screen.
    fn load_preview(&mut self, rgba: &[u8], w: u32, h: u32) -> Result<(), String>;
    fn load(&mut self, decoded: &Self::Decoded, path: &str) -> anyhow::Result<Self::Stats>;
    /// The lens correction for the photo just loaded (a load clears the last one).
    fn set_lens(&mut self, lens: Option<LensProfile>);
    fn apply(&mut self, edit: &DevelopEdit);
    /// What [`Target::apply`] changes, kept so a picture under another edit can be drawn and the live one put back (#1144).
    type Live;
    fn live(&self) -> Self::Live;
    fn restore(&mut self, live: Self::Live);
    fn crop_tool(&mut self, active: bool, guide: Option<u32>);
    /// Draw mask `which` (counting from 1; 0 = none) red over the photo: view state (#147).
    fn mask_overlay(&mut self, which: u32);
    /// Show where Color Mixer band `band` (1 to 8; 0 = none) is in the photo (#1081). View state like the mask overlay.
    fn band_overlay(&mut self, band: u32);
    /// Draw the Remove tool's spots' outlines over the photo (`selected` the chosen one); empty = none. View state, live draws only (#913).
    fn spot_guides(&mut self, guides: Vec<storylight_pipeline::spot_guides::Guide>, selected: Option<usize>);
    /// How the overlay is drawn: the heat-map and desaturate bits (`storylight_pipeline::masks::OVERLAY_*`), 0 = plain red (#855).
    fn mask_overlay_style(&mut self, style: u32);
    /// The colour around the photo, linear (#1185); None = its own.
    fn surround(&mut self, _color: Option<[f32; 3]>) {}
    /// What the shown mask selects: (strongest alpha, share of the frame over half), 0..1 (#855).
    fn mask_coverage(&mut self) -> anyhow::Result<(f32, f32)>;
    /// The masks `which` (counting from 1) each drawn small for its thumbnail: (which, w, h, alpha), white = selected (#865).
    fn mask_thumbs(&mut self, which: &[u32]) -> anyhow::Result<Vec<MaskThumb>>;
    /// A new photo opens with the crop tool closed and zoomed out: both are
    /// view state, not part of the edit.
    fn open_reset(&mut self);
    fn panes(&mut self, panes: Vec<Pane>);
    /// Start a read of the histogram of the picture as it is now (#1024) and return without waiting for the GPU: `done` is called,
    /// from any thread, with the numbers (or the reason there are none). The thread keeps one read out at a time. `sampled` reads a
    /// point sample of the picture (about 1/16 of the work, for the frames of a drag); otherwise every texel (#1024 cut 2).
    fn histogram_start(&mut self, sampled: bool, bands: bool, done: Box<dyn FnOnce(anyhow::Result<Self::Hist>) + Send>) -> anyhow::Result<()>;
    /// How long a started read may take before the thread gives up on it and answers its waiters with an error.
    fn histogram_give_up(&self) -> Duration {
        HIST_GIVE_UP
    }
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
    /// Trained denoise (#933, #1067): a frame is wanted though nobody asked for one: a band upload under way, or Amount waiting to hold still before
    /// the 100 % window is made again with it. Never true for a source that has not answered (that source wakes the thread itself).
    fn deep_wants_frame(&self) -> bool {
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
    fn card_done(&mut self, done: Box<dyn FnOnce() + Send>) {
        self.on_card_done(done)
    }
    fn set_draft(&mut self, scale: f32) {
        Viewport::set_draft(self, scale)
    }
    fn drew_small(&self) -> bool {
        Viewport::drew_small(self)
    }
    fn poll_card(&mut self) {
        Viewport::poll_card(self)
    }
    fn clear(&mut self) {
        Viewport::clear(self)
    }
    fn showing_preview(&self) -> bool {
        Viewport::showing_preview(self)
    }
    fn load_preview(&mut self, rgba: &[u8], w: u32, h: u32) -> Result<(), String> {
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
    type Live = (storylight_pipeline::PipelineParams, Vec<storylight_pipeline::masks::Mask>);
    fn live(&self) -> Self::Live {
        (self.params, self.masks.clone())
    }
    fn restore(&mut self, (params, masks): Self::Live) {
        self.params = params;
        self.masks = masks;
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
    fn band_overlay(&mut self, band: u32) {
        self.show_band(band);
    }
    fn spot_guides(&mut self, guides: Vec<storylight_pipeline::spot_guides::Guide>, selected: Option<usize>) {
        self.set_spot_guides(&guides, selected);
    }
    fn mask_overlay_style(&mut self, style: u32) {
        self.mask_overlay_style = style;
    }
    fn surround(&mut self, color: Option<[f32; 3]>) {
        self.set_surround(color);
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
        self.set_spot_guides(&[], None); // the guides belong to the photo they were placed on
        self.panes.clear();
    }
    fn panes(&mut self, panes: Vec<Pane>) {
        self.panes = panes;
    }
    fn histogram_start(&mut self, sampled: bool, bands: bool, done: Box<dyn FnOnce(anyhow::Result<HistogramData>) + Send>) -> anyhow::Result<()> {
        Viewport::histogram_start(self, sampled, bands, done)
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
    fn deep_wants_frame(&self) -> bool {
        Viewport::deep_wants_frame(self)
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
    /// The colour around the photo in Develop, linear (#1185); None = its own.
    Surround(Option<[f32; 3]>),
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
    Params { edit: DevelopEdit, reply: Reply<f32>, sent: Instant, slider: String, held: bool },
    /// Answered when the newest edit is on screen full size; `false` if it was given up on (#1170).
    Settled(Reply<bool>),
    CropTool { active: bool, guide: Option<u32> },
    /// The photo's lens correction on or off (#688): the profile to correct with, or none.
    Lens { lens: Option<LensProfile> },
    /// The mask to draw red over the photo, counting from 1 (0 = none).
    MaskOverlay(u32),
    /// The Color Mixer band whose colour the photo shows (#1081); 0 = none. View state, never sent to an export.
    BandOverlay(u32),
    /// The Remove tool's outlines (#913): the spots and the chosen one; empty list = none. View state like MaskOverlay, never sent to an export.
    SpotGuides(Vec<storylight_pipeline::spot_guides::Guide>, Option<usize>),
    /// How the overlay is drawn (#855): heat-map and desaturate bits; 0 = plain red.
    MaskOverlayStyle(u32),
    /// What the shown mask selects, measured after every message before this one (#855).
    MaskCoverage(Reply<(f32, f32)>),
    /// The thumbnails of these masks (counting from 1), drawn after every message before this one (#865).
    MaskThumbs { which: Vec<u32>, reply: Reply<Vec<MaskThumb>> },
    Panes(Vec<Pane>),
    /// A histogram of the picture on screen; `sampled` is what the asker will take (a drag's frames), not what it gets: the read is
    /// sampled only when every ask waiting for it took a sampled one.
    /// `bands`: the read also sums the Color Mixer's eight bands for its pies (#1081).
    Histogram { reply: Reply<T::Hist>, sampled: bool, bands: bool },
    /// A tile-size picture of the photo on screen as it is after every edit sent before this (#699).
    Tile { long_edge: u32, reply: Reply<TilePixels> },
    /// #1144: the photo of open `gen` under `edit`, drawn at `long_edge`; the picture on screen stays as it was. Refused once
    /// another photo has been opened.
    FilterTile { gen: u64, edit: Box<DevelopEdit>, long_edge: u32, reply: Reply<TilePixels> },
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

/// What the page says when the viewport can't be made because the computer has no usable graphics adapter (#1087), or None for any other trouble.
fn no_graphics_message(why: &str) -> Option<&'static str> {
    why.contains("no suitable GPU adapter").then_some(
        "Storylight can't find a graphics adapter it can use on this computer (it needs DirectX 12). The Library still works; Develop needs one.",
    )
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
        let mut v = made?;
        v.set_surround(*SURROUND.lock().unwrap_or_else(|e| e.into_inner()));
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
/// How often a thread with a histogram read out looks for its answer (the worker that waits on the GPU cannot wake it).
const HIST_POLL: Duration = Duration::from_millis(2);
/// How often a thread with a slider's frame on the card looks whether it has finished (#1170).
const CARD_POLL: Duration = Duration::from_millis(4);
/// A frame that took longer than this on the card makes the next edit's answer wait for the card (#1170), so the page, which keeps one
/// edit in flight, holds the newest value until the card is free. Under it an edit is answered at submit, as before.
const CARD_SLOW: Duration = Duration::from_millis(33);
/// While a slider is held, a full frame that takes longer than this on the card is drawn at half size, and longer than four times it at
/// a quarter (#1170).
const DRAFT_FROM: Duration = Duration::from_millis(150);
/// A smaller frame with no edit after it for this long is drawn again at full size, whether or not the page saw the release (#1170).
const DRAFT_IDLE: Duration = Duration::from_millis(300);
/// A frame the card has not finished after this long is not waited for any more (#1165).
#[cfg(not(test))]
const CARD_GIVE_UP: Duration = Duration::from_secs(30);
#[cfg(test)]
const CARD_GIVE_UP: Duration = Duration::from_secs(1);
/// How long the thread waits for a message while the deep-denoised picture has more to take in (a band a frame, or the window made again after a
/// move of Amount) before it draws that frame itself (#1067).
const DEEP_FRAME: Duration = Duration::from_millis(16);
/// A started histogram read that has not come back after this long is given up: its waiters get an error and the next ask starts a new
/// read, so one lost callback can never leave "a read is out" set for good.
const HIST_GIVE_UP: Duration = Duration::from_secs(2);
/// The surround chosen for Develop (#1185): a viewport made later, or again after a lost card, starts with it.
static SURROUND: std::sync::Mutex<Option<[f32; 3]>> = std::sync::Mutex::new(None);

pub fn keep_surround(color: Option<[f32; 3]>) {
    *SURROUND.lock().unwrap_or_else(|e| e.into_inner()) = color;
}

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
    /// How many times the target has been thrown away: a histogram read started on an earlier one is not delivered.
    replaced: u64,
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
        if let Some(message) = no_graphics_message(why) {
            crate::bus_bridge::publish("render/unavailable", serde_json::json!({ "message": message })); // the page says so (#1087)
        }
        self.next_try = Instant::now() + self.backoff;
        self.backoff = (self.backoff * 2).min(MAKE_BACKOFF_MAX);
        self.tell = true;
    }

    /// Throw the target away (it may be half-way through a change after a
    /// panic, or its device is gone or erroring) and make a fresh one: at
    /// once, unless the last replacement was recent, in which case after the
    /// back-off.
    fn replace(&mut self) {
        self.replaced += 1;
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

/// The answers of edits whose frame is on the card, with what each is answered.
type HeldReplies = std::sync::Arc<std::sync::Mutex<Vec<(Reply<f32>, Result<f32, String>)>>>;

/// Frames on the card (#1170). Nothing here waits for it: the card's callback answers, and the thread only looks, without blocking,
/// while a frame is out.
#[derive(Default)]
struct Card {
    out: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    /// How long the last finished frame was on the card, in microseconds.
    last_us: std::sync::Arc<std::sync::atomic::AtomicU64>,
    held: HeldReplies,
    /// When the newest frame out was submitted, and on which target.
    since: Option<(Instant, u64)>,
    /// How long the last finished full-size frame was on the card, in microseconds.
    full_us: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// The size chosen for the drag now going on: chosen once, so it never goes back and forth.
    drag: Option<f32>,
    /// The frame on screen is a smaller one, and since when the card has had nothing to do.
    small: bool,
    settled: Option<Instant>,
    /// Who waits to hear that an edit is on screen full size (the page's working sign), with the count of drawn changes it asked at.
    waiting: Vec<(u64, Reply<bool>)>,
    /// The count of drawn changes the frame being submitted holds, and the highest one a finished full-size frame held.
    edits: u64,
    sharp: std::sync::Arc<std::sync::atomic::AtomicU64>,
    /// The target the batch now being applied draws on (the keeper's count of replacements).
    epoch: u64,
}

fn answer_held(held: &HeldReplies) -> usize {
    let held = std::mem::take(&mut *held.lock().unwrap_or_else(|e| e.into_inner()));
    let n = held.len();
    if n > 0 {
        crate::frame_spans::stamp_reply();
    }
    for (reply, answer) in held {
        let _ = reply.send(answer);
    }
    n
}

impl Card {
    fn busy(&self) -> bool {
        self.out.load(SeqCst) > 0
    }

    /// The size to draw an edit at: smaller only while a slider is held and the last full frame was slow. Noise reduction is worked
    /// out on the whole working image, so a smaller frame would not be faster.
    fn draft_for(&mut self, held: bool, slider: &str, (w, h): (u32, u32)) -> f32 {
        if !held {
            self.drag = None;
            return 1.0;
        }
        if slider.starts_with("noise") {
            return 1.0;
        }
        if let Some(scale) = self.drag {
            return scale;
        }
        let full = Duration::from_micros(self.full_us.load(SeqCst));
        if full.is_zero() {
            return 1.0; // nothing measured yet: decided on a later move
        }
        let scale = if full > DRAFT_FROM * 4 { 0.25 } else if full > DRAFT_FROM { 0.5 } else { 1.0 };
        if scale < 1.0 {
            let (sw, sh) = ((w as f32 * scale) as u32, (h as f32 * scale) as u32);
            applog::proc(&format!("drag draws at {sw}x{sh} of {w}x{h}: the last full draw took {} ms", full.as_millis()));
        }
        self.drag = Some(scale);
        scale
    }

    /// Tell whoever waits that the screen is up to date (or, `false`, that it will not be).
    fn answer_waiting(&mut self, drawn: bool) {
        for (_, w) in self.waiting.drain(..) {
            let _ = w.send(Ok(drawn));
        }
    }

    /// Answer those whose edit a full-size frame has shown; all of them once no frame is out and the one there is not a smaller one.
    /// Newer edits still on the card do not hold back an older one, or a long drag on a fast card would look unfinished.
    fn answer_if_sharp(&mut self) {
        if !self.busy() && !self.small {
            return self.answer_waiting(true);
        }
        let sharp = self.sharp.load(SeqCst);
        let mut i = 0;
        while i < self.waiting.len() {
            if self.waiting[i].0 <= sharp {
                let _ = self.waiting.swap_remove(i).1.send(Ok(true));
            } else {
                i += 1;
            }
        }
    }

    /// How long the thread may sleep before a smaller frame is due to be drawn full size; starts the wait once the card is free.
    fn sharpen_in(&mut self) -> Option<Duration> {
        if !self.small || self.busy() {
            self.settled = None;
            return None;
        }
        Some(DRAFT_IDLE.saturating_sub(self.settled.get_or_insert_with(Instant::now).elapsed()))
    }

    /// No edit for a while after a smaller frame: the same picture at full size. The drag, if it goes on, is decided afresh.
    fn sharpen<T: Target>(&mut self, target: Option<&mut T>) {
        (self.small, self.settled, self.drag) = (false, None, None);
        let Some(t) = target else { return };
        match t.render() {
            Ok(_) => self.submitted(t, Vec::new(), Ok(0.0)),
            Err(e) => {
                applog::warn("render", &format!("render failed: {e}"));
                self.answer_waiting(false);
            }
        }
    }

    /// An edit's frame has been submitted: answer now, or when the card has drawn it, if it was slow on the last one.
    fn submitted<T: Target>(&mut self, t: &mut T, replies: Vec<Reply<f32>>, answer: Result<f32, String>) {
        let slow = Duration::from_micros(self.last_us.load(SeqCst)) > CARD_SLOW;
        if slow {
            self.held.lock().unwrap_or_else(|e| e.into_inner()).extend(replies.into_iter().map(|r| (r, answer.clone())));
        } else {
            crate::frame_spans::stamp_reply();
            for r in replies {
                let _ = r.send(answer.clone());
            }
        }
        let submitted = Instant::now();
        self.since = Some((submitted, self.epoch));
        self.out.fetch_add(1, SeqCst);
        self.small = t.drew_small();
        self.settled = None;
        let (out, last_us, held, timing) = (self.out.clone(), self.last_us.clone(), self.held.clone(), crate::slider_timing::drawn());
        let full_us = (!self.small).then(|| (self.full_us.clone(), self.sharp.clone(), self.edits));
        t.card_done(Box::new(move || {
            let us = submitted.elapsed().as_micros() as u64;
            last_us.store(us, SeqCst);
            if let Some((full, sharp, edits)) = full_us {
                full.store(us, SeqCst);
                sharp.fetch_max(edits, SeqCst);
            }
            if out.fetch_update(SeqCst, SeqCst, |n| n.checked_sub(1)) == Ok(1) {
                answer_held(&held);
            }
            if let Some(done) = timing {
                done();
            }
        }));
    }

    /// Stop waiting for a frame that is not coming: the target it was on is gone, or it has been too long.
    fn give_up(&mut self, epoch: u64) {
        let Some((since, on)) = self.since.filter(|_| self.busy()) else { return };
        if on == epoch && since.elapsed() < CARD_GIVE_UP {
            return;
        }
        self.out.store(0, SeqCst);
        let n = answer_held(&self.held);
        self.small = false;
        self.answer_waiting(false);
        applog::warn("render", &format!("the graphics card has not finished a frame after {} s{}; {n} waiting edit(s) answered without it", since.elapsed().as_secs(), if on == epoch { "" } else { " and its device was replaced" }));
    }
}

/// What the thread remembers between batches, besides the target.
/// One histogram read that has been started and not yet answered (#1024).
struct HistRead<T: Target> {
    /// Who asked before it started: they, and only they, are answered from it.
    waiters: Vec<Reply<T::Hist>>,
    seq: u64,
    /// The open, the count of drawn changes and the target it was started on: if any of them has moved on when it comes back, it is old.
    gen: u64,
    edits: u64,
    epoch: u64,
    started: Instant,
    give_up: Duration,
}

/// The thread's histogram reads: asks waiting for the next one, and at most ONE read out (the staging buffer is shared).
struct HistState<T: Target> {
    /// The asks waiting for the next read, each with whether a sampled answer will do and whether it wants the Color Mixer's band sums.
    waiting: Vec<(Reply<T::Hist>, bool, bool)>,
    inflight: Option<HistRead<T>>,
    seq: u64,
    done_tx: Sender<(u64, Result<T::Hist, String>)>,
    done_rx: Receiver<(u64, Result<T::Hist, String>)>,
}

impl<T: Target> HistState<T> {
    fn new() -> Self {
        let (done_tx, done_rx) = mpsc::channel();
        HistState { waiting: Vec::new(), inflight: None, seq: 0, done_tx, done_rx }
    }

    /// Everyone waiting or out gets an error (their senders are dropped): the viewport they asked of is gone.
    fn clear(&mut self) {
        self.waiting.clear();
        self.inflight = None;
    }

    /// Answer what has come back, and give up on a read that is lost: no waiter is left unanswered. `now_gen`, `edits` and `epoch` say
    /// where the thread is now. A read is answered with its numbers unless it is OLD: the photo changed, the viewport was replaced,
    /// or an edit was drawn since it started while a newer ask is waiting (that ask gets a fresher read); an old read is dropped
    /// ([`SUPERSEDED`]), never delivered stale.
    fn settle(&mut self, now_gen: u64, edits: u64, epoch: u64) {
        while let Ok((seq, result)) = self.done_rx.try_recv() {
            if self.inflight.as_ref().is_none_or(|r| r.seq != seq) {
                continue; // from a read that was given up or replaced
            }
            let Some(read) = self.inflight.take() else { continue };
            let old = read.gen != now_gen || read.epoch != epoch || (read.edits != edits && !self.waiting.is_empty());
            if old {
                for w in read.waiters {
                    let _ = w.send(Err(SUPERSEDED.to_string()));
                }
                continue;
            }
            for w in read.waiters {
                let _ = w.send(result.clone());
            }
        }
        if let Some(read) = self.inflight.take_if(|r| r.epoch != epoch) {
            for w in read.waiters {
                let _ = w.send(Err(SUPERSEDED.to_string()));
            }
        }
        if let Some(read) = self.inflight.take_if(|r| r.started.elapsed() > r.give_up) {
            applog::warn("render", &format!("a histogram read did not come back in {:?}; giving it up", read.give_up));
            for w in read.waiters {
                let _ = w.send(Err("the histogram read took too long".to_string()));
            }
        }
    }
}

struct State<T: Target> {
    hist: HistState<T>,
    /// How many batches drew a change: a read started before the last one is one edit behind.
    edits: u64,
    /// The newest open whose GPU half has loaded.
    loaded_gen: u64,
    /// When a blank frame (`Msg::Blank`) finished presenting on its own, until
    /// the next photo's first frame replaces it.
    blank_shown: Option<Instant>,
    /// The deep-denoised working image has been announced to the fills job for the photo now open (once per photo; reset when it is not in use).
    deep_announced: bool,
    /// Frames on the card (#1170).
    card: Card,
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
        replaced: 0,
    };
    crate::frame_spans::calibrate_cycles(); // before the first message, so none pays for it (#1006)
    k.ensure();
    let mut s: State<T> = State { hist: HistState::new(), edits: 0, loaded_gen: 0, blank_shown: None, deep_announced: false, card: Card::default() };
    let mut carry: Option<Msg<T>> = None;
    let mut prio = RenderPrio::new(); // #1028
    loop {
        let first = match carry.take() {
            Some(m) => m,
            None => match { s.card.answer_if_sharp(); &rx }.recv_timeout(s.card.sharpen_in().unwrap_or(Duration::MAX).min(if s.card.busy() { CARD_POLL } else if s.hist.inflight.is_some() { HIST_POLL } else if k.target.as_ref().is_some_and(|t| t.deep_wants_frame()) { DEEP_FRAME } else { IDLE_CHECK })) {
                Ok(m) => m,
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    if !s.card.busy() && s.card.settled.is_some_and(|at| at.elapsed() >= DRAFT_IDLE) {
                        s.card.sharpen(k.target.as_mut());
                        hist_turn(&mut k, &mut s, &rx, &mut carry);
                        continue;
                    }
                    if s.card.busy() {
                        if let Some(t) = k.target.as_mut() {
                            t.poll_card();
                        }
                        s.card.give_up(k.replaced);
                        hist_turn(&mut k, &mut s, &rx, &mut carry);
                        continue;
                    }
                    // #1067: bands are still going in, or Amount has been left where it is: the next frame is this thread's own
                    if k.target.as_ref().is_some_and(|t| t.deep_wants_frame()) {
                        carry = Some(Msg::Redraw);
                    }
                    // Nothing to draw: still notice a driver reset, and retry
                    // a failed make, so the UI is told without waiting for
                    // someone to touch a slider.
                    k.check();
                    k.ensure();
                    hist_turn(&mut k, &mut s, &rx, &mut carry);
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
        // #1028: the thread's priority for this batch, decided before it runs (a panic inside it cannot leave the level wrong).
        prio.set(render_level(RENDER_ABOVE.load(Relaxed), crate::splash::is_up(), batch.iter().any(|m| matches!(m, Msg::Load { .. }))));
        let painting = storylight_flight::span("viewport.batch", "render"); // the flight recorder (#763)
        s.card.epoch = k.replaced;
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
            s.hist.clear();
            k.replace();
        }
        if quit {
            return;
        }
        s.card.give_up(k.replaced); // a thread kept busy by messages still notices
        hist_turn(&mut k, &mut s, &rx, &mut carry);
    }
}

/// The thread's histogram work between messages: answer what the worker has brought back, and, when asks are waiting and nothing else
/// is queued, start ONE read (a histogram never holds up a frame: anything queued meanwhile goes first, and the read is of whatever
/// that leaves on screen). Starting costs the thread the pass's recording and submit, never the wait for the GPU.
fn hist_turn<T, M, R>(k: &mut Keeper<T, M, R>, s: &mut State<T>, rx: &Receiver<Msg<T>>, carry: &mut Option<Msg<T>>)
where
    T: Target,
    M: FnMut(u32, u32) -> anyhow::Result<T>,
    R: FnMut(),
{
    s.hist.settle(s.loaded_gen, s.edits, k.replaced);
    if s.hist.inflight.is_some() || s.hist.waiting.is_empty() {
        return;
    }
    match rx.try_recv() {
        Ok(m) => *carry = Some(m),
        Err(_) => {
            let _held = crate::frame_spans::MsgTimer::new(msg_kind_named("histogram"));
            s.hist.seq += 1;
            let seq = s.hist.seq;
            let asks = std::mem::take(&mut s.hist.waiting);
            // exact when anyone waiting needs it: a drag's sampled asks never keep the exact one at rest waiting for a later read
            let sampled = asks.iter().all(|(_, sampled, _)| *sampled);
            // the band sums when anyone waiting wants them (the page's histogram never does: it costs a hue and an OKLab per texel)
            let bands = asks.iter().any(|(_, _, bands)| *bands);
            let waiters: Vec<Reply<T::Hist>> = asks.into_iter().map(|(reply, _, _)| reply).collect();
            let done_tx = s.hist.done_tx.clone();
            let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| match k.target.as_mut() {
                Some(t) => {
                    let give_up = t.histogram_give_up();
                    t.histogram_start(sampled, bands, Box::new(move |r| {
                        let _ = done_tx.send((seq, r.map_err(|e| e.to_string())));
                    }))
                    .map(|_| give_up)
                    .map_err(|e| e.to_string())
                }
                None => Err("viewport not ready".to_string()),
            }));
            match outcome {
                Ok(Ok(give_up)) => {
                    s.hist.inflight = Some(HistRead { waiters, seq, gen: s.loaded_gen, edits: s.edits, epoch: k.replaced, started: Instant::now(), give_up });
                    s.hist.settle(s.loaded_gen, s.edits, k.replaced); // an answer that was ready at once is delivered at once
                }
                Ok(Err(e)) => {
                    for w in waiters {
                        let _ = w.send(Err(e.clone()));
                    }
                }
                Err(p) => {
                    applog::error("render", &format!("render thread panicked starting the histogram ({}); replacing the viewport", panic_text(&*p)));
                    s.hist.clear(); // dropping the senders fails the waits
                    k.replace();
                }
            }
        }
    }
}

/// The photo under `edit`, drawn at `long_edge`, with the live edit put back however the draw ends (an error or a panic).
pub(crate) fn filter_tile<T: Target>(t: &mut T, edit: &DevelopEdit, long_edge: u32) -> anyhow::Result<TilePixels> {
    struct Back<'a, T: Target> {
        t: &'a mut T,
        live: Option<T::Live>,
    }
    impl<T: Target> Drop for Back<'_, T> {
        fn drop(&mut self) {
            if let Some(live) = self.live.take() {
                self.t.restore(live);
            }
        }
    }
    let live = t.live();
    let back = Back { t, live: Some(live) };
    back.t.apply(edit);
    back.t.tile(long_edge)
}

/// The index of a message's kind in `frame_spans::MSG_KINDS` (#1006).
fn msg_kind<T: Target>(m: &Msg<T>) -> usize {
    msg_kind_named(match m {
        Msg::Rect { .. } => "rect",
        Msg::Blank => "blank",
        Msg::Preview { .. } => "preview",
        Msg::Redraw => "redraw",
        Msg::Surround(_) => "surround",
        Msg::Load { .. } => "load",
        Msg::Params { .. } => "params",
        Msg::Settled(_) => "settled",
        Msg::CropTool { .. } => "crop_tool",
        Msg::Lens { .. } => "lens",
        Msg::MaskOverlay(_) => "mask_overlay",
        Msg::BandOverlay(_) => "mask_overlay",
        Msg::SpotGuides(..) => "spot_guides",
        Msg::MaskOverlayStyle(_) => "mask_overlay_style",
        Msg::MaskCoverage(_) => "mask_coverage",
        Msg::MaskThumbs { .. } => "mask_thumbs",
        Msg::Panes(_) => "panes",
        Msg::Histogram { .. } => "histogram",
        Msg::Tile { .. } => "tile",
        Msg::FilterTile { .. } => "tile",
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
    let mut squares: Vec<(u64, Box<DevelopEdit>, u32, Reply<TilePixels>)> = Vec::new();
    let mut coverages: Vec<Reply<(f32, f32)>> = Vec::new();
    let mut mask_thumbs: Vec<(Vec<u32>, Reply<Vec<MaskThumb>>)> = Vec::new();
    let start = Instant::now();
    // the oldest edit of the batch has waited longest; the last one's slider names the frame (#920)
    let mut oldest_sent: Option<Instant> = None;
    let mut slider = String::new();
    let mut held = false;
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
                    if let Err(why) = t.load_preview(&rgba, w, h) {
                        // one line, and no path: the screen stays empty until the working image arrives (#1158)
                        applog::warn("render", &format!("the first picture ({w}x{h}) was not shown: {}", why.split_whitespace().collect::<Vec<_>>().join(" ")));
                    }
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
            Msg::Settled(reply) => s.card.waiting.push((s.edits, reply)),
            Msg::Params { edit, reply, sent, slider: name, held: down } => {
                let Some(t) = target.as_mut() else {
                    let _ = reply.send(Err("viewport not ready".into()));
                    continue;
                };
                p.params.push(reply);
                oldest_sent = Some(oldest_sent.map_or(sent, |o| o.min(sent)));
                if Some(i) == last_params {
                    slider = name;
                    held = down;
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
                // the crop tool's own pointer goes with it; Remove's, which the page holds (CURSOR_FOLLOWS), stays
                if !active && !crate::CURSOR_FOLLOWS.load(Relaxed) {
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
            Msg::BandOverlay(band) => {
                if let Some(t) = target.as_mut() {
                    t.band_overlay(band);
                    p.dirty = true;
                }
            }
            Msg::SpotGuides(guides, selected) => {
                if let Some(t) = target.as_mut() {
                    t.spot_guides(guides, selected);
                    p.dirty = true;
                }
            }
            Msg::Surround(color) => {
                if let Some(t) = target.as_mut() {
                    t.surround(color);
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
            Msg::Histogram { reply, sampled, bands } => s.hist.waiting.push((reply, sampled, bands)),
            Msg::Tile { long_edge, reply } => tiles.push((long_edge, reply)),
            Msg::FilterTile { gen, edit, long_edge, reply } => squares.push((gen, edit, long_edge, reply)),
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
    if p.dirty {
        s.edits += 1; // a histogram read started before this is one edit behind
    }
    let draw_start = Instant::now();
    let mut draw = crate::frame_spans::DrawSplit::default();
    let rendered: Result<(), String> = match (p.dirty, target.as_mut()) {
        (true, Some(t)) => {
            if !p.params.is_empty() {
                t.set_draft(s.card.draft_for(held, &slider, *size));
            }
            let drawn = t.render().map(|d| draw = d).map_err(|e| e.to_string());
            t.set_draft(1.0);
            s.card.small = t.drew_small();
            drawn
        }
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
    // #1170: an edit's frame is timed on the card, and on a slow one answered when the card has drawn it
    match target.as_mut() {
        Some(t) if rendered.is_ok() && !p.params.is_empty() => {
            s.card.edits = s.edits;
            s.card.submitted(t, p.params, Ok(ms))
        }
        _ => {
            crate::frame_spans::stamp_reply();
            for r in p.params {
                let _ = r.send(rendered.clone().map(|_| ms));
            }
        }
    }
    answer_tiles(target, tiles);
    // #1144: after the frame and the tiles, so the edit put back is the newest one
    for (gen, edit, long_edge, reply) in squares {
        let _held = crate::frame_spans::MsgTimer::new(msg_kind_named("tile"));
        let _ = reply.send(match target.as_mut() {
            _ if gen != OPEN_GEN.load(SeqCst) || s.loaded_gen != gen => Err(SUPERSEDED.to_string()),
            Some(t) => filter_tile(t, &edit, long_edge).map_err(|e| e.to_string()),
            None => Err("viewport not ready".to_string()),
        });
    }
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

    /// #1087: no usable graphics adapter becomes a sentence for the page; other trouble does not.
    #[test]
    fn no_adapter_is_a_sentence_for_the_page_and_other_trouble_is_not() {
        let m = no_graphics_message("no suitable GPU adapter").expect("no adapter says so");
        assert!(m.contains("DirectX 12") && m.contains("graphics"), "{m}");
        assert!(no_graphics_message("panicked: boom").is_none());
        assert!(no_graphics_message("the device was lost").is_none());
    }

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

    /// #1028: what the OS says the render thread's priority is, read inside the fake target's calls: (what was called, above normal).
    /// Each entry carries the [`Log`] of the Fake that made it, so a test takes only its own render thread's: another test's render thread, running
    /// at the same time, never lands in it.
    static SEEN: Mutex<Vec<(usize, String, bool)>> = Mutex::new(Vec::new());

    fn log_id(log: &Log) -> usize {
        Arc::as_ptr(&log.0) as usize
    }

    fn seen_take(log: &Log) -> Vec<(String, bool)> {
        let id = log_id(log);
        let mut all = SEEN.lock().unwrap();
        let (mine, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut *all).into_iter().partition(|(who, _, _)| *who == id);
        *all = rest;
        mine.into_iter().map(|(_, what, up)| (what, up)).collect()
    }

    fn seen_push(log: &Log, what: &str) {
        SEEN.lock().unwrap().push((log_id(log), what.to_string(), storylight_threads::current_thread_is_above_normal()));
    }

    struct Fake {
        log: Log,
        /// Each render sleeps this long, standing in for the GPU.
        render_ms: u64,
        /// The Exposure last applied: the live edit, as far as the fake has one.
        exposure: f32,
        /// Set by a test to stand in for a driver reset.
        lost: Arc<std::sync::atomic::AtomicBool>,
        /// What a test does to the histogram reads (#1024).
        hold: Arc<Hold>,
        /// The size the next frame is to be drawn at (#1170).
        draft: f32,
    }

    /// The histogram reads of a [`Fake`]: with `park` set a started read is not answered until the test completes it, the way the GPU
    /// answers later; `starts` counts reads started, `open` and `most_open` how many were out at once.
    #[derive(Default)]
    struct Hold {
        /// #1170: the fake card finishes nothing while set; the frames out, and how often the thread looked.
        card_held: std::sync::atomic::AtomicBool,
        card: std::sync::Mutex<Vec<Box<dyn FnOnce() + Send>>>,
        polls: std::sync::atomic::AtomicUsize,
        /// The size each frame was drawn at.
        drawn: std::sync::Mutex<Vec<f32>>,
        park: std::sync::atomic::AtomicBool,
        parked: Mutex<Vec<Box<dyn FnOnce(anyhow::Result<u32>) + Send>>>,
        starts: std::sync::atomic::AtomicUsize,
        open: std::sync::atomic::AtomicUsize,
        most_open: std::sync::atomic::AtomicUsize,
        /// The number the next read answers with.
        value: std::sync::atomic::AtomicU32,
        give_up_ms: std::sync::atomic::AtomicU64,
    }

    impl Hold {
        /// Answer the oldest parked read.
        fn complete(&self) {
            let done = self.parked.lock().unwrap().remove(0);
            done(Ok(self.value.load(SeqCst)));
        }
        fn parked_now(&self) -> usize {
            self.parked.lock().unwrap().len()
        }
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
            self.hold.drawn.lock().unwrap().push(self.draft);
            Ok(Default::default())
        }
        fn clear(&mut self) {
            self.log.push("clear");
        }
        fn showing_preview(&self) -> bool {
            false
        }
        fn load_preview(&mut self, _: &[u8], w: u32, h: u32) -> Result<(), String> {
            self.log.push(format!("preview {w}x{h}"));
            Ok(())
        }
        fn set_lens(&mut self, _: Option<LensProfile>) {}
        fn load(&mut self, _: &(), path: &str) -> anyhow::Result<u32> {
            seen_push(&self.log, &format!("load {path}"));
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
        type Live = f32;
        fn live(&self) -> f32 {
            self.exposure
        }
        fn restore(&mut self, exposure: f32) {
            self.exposure = exposure;
            self.log.push(format!("restore {exposure}"));
        }
        fn apply(&mut self, edit: &DevelopEdit) {
            self.exposure = edit.exposure;
            seen_push(&self.log, "apply");
            self.log.push(format!("apply {}", edit.exposure));
        }
        fn crop_tool(&mut self, active: bool, _: Option<u32>) {
            self.log.push(format!("crop {active}"));
        }
        fn mask_overlay(&mut self, which: u32) {
            self.log.push(format!("mask_overlay {which}"));
        }
        fn band_overlay(&mut self, band: u32) {
            self.log.push(format!("band_overlay {band}"));
        }
        fn spot_guides(&mut self, guides: Vec<storylight_pipeline::spot_guides::Guide>, selected: Option<usize>) {
            self.log.push(format!("spot_guides {} {selected:?}", guides.len()));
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
            anyhow::ensure!(self.exposure != 99.0, "the fake cannot draw this");
            Ok(TilePixels { rgb: vec![0; 3], w: 1, h: 1 })
        }
        fn histogram_start(&mut self, sampled: bool, _bands: bool, done: Box<dyn FnOnce(anyhow::Result<u32>) + Send>) -> anyhow::Result<()> {
            self.log.push(if sampled { "histogram sampled" } else { "histogram" });
            let h = self.hold.clone();
            h.starts.fetch_add(1, SeqCst);
            let open = h.open.fetch_add(1, SeqCst) + 1;
            h.most_open.fetch_max(open, SeqCst);
            let hh = h.clone();
            let done: Box<dyn FnOnce(anyhow::Result<u32>) + Send> = Box::new(move |r| {
                hh.open.fetch_sub(1, SeqCst);
                done(r)
            });
            if h.park.load(SeqCst) {
                h.parked.lock().unwrap().push(done);
            } else {
                done(Ok(h.value.load(SeqCst)));
            }
            Ok(())
        }
        fn set_draft(&mut self, scale: f32) {
            self.draft = scale;
        }
        fn drew_small(&self) -> bool {
            self.hold.drawn.lock().unwrap().last().is_some_and(|s| *s < 1.0)
        }
        fn card_done(&mut self, done: Box<dyn FnOnce() + Send>) {
            if self.hold.card_held.load(SeqCst) {
                self.hold.card.lock().unwrap().push(done);
            } else {
                done()
            }
        }
        fn poll_card(&mut self) {
            self.hold.polls.fetch_add(1, SeqCst);
            if !self.hold.card_held.load(SeqCst) {
                let done: Vec<_> = self.hold.card.lock().unwrap().drain(..).collect();
                done.into_iter().for_each(|d| d());
            }
        }
        fn histogram_give_up(&self) -> Duration {
            match self.hold.give_up_ms.load(SeqCst) {
                0 => HIST_GIVE_UP,
                ms => Duration::from_millis(ms),
            }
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
        let hold = Arc::new(Hold::default());
        hold.value.store(42, SeqCst);
        start_with_hold(render_ms, plan, hold)
    }

    /// As [`start_with`], with the histogram reads in the test's hands.
    fn start_with_hold(
        render_ms: u64,
        plan: &[&'static str],
        hold: Arc<Hold>,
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
                        return Ok(Fake { log: l.clone(), render_ms, lost: lost2.clone(), hold: hold.clone(), exposure: 0.0, draft: 1.0 });
                    }
                    _ => {}
                }
                l.push(format!("make {w}x{h}"));
                lost2.store(false, SeqCst);
                Ok(Fake { log: l.clone(), render_ms, lost: lost2.clone(), hold: hold.clone(), exposure: 0.0, draft: 1.0 })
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
    /// #1028: raised above normal except with the setting off, while the splash is up, and for a batch that holds a load.
    #[test]
    fn the_render_level_is_above_normal_except_off_splash_and_load() {
        use RenderLevel::{Above, Normal};
        assert_eq!(render_level(true, false, false), (Above, "frames"));
        assert_eq!(render_level(false, false, false), (Normal, "setting off"));
        assert_eq!(render_level(true, true, false), (Normal, "splash"));
        assert_eq!(render_level(true, false, true), (Normal, "load"));
        assert_eq!(render_level(false, true, true).0, Normal, "off wins over everything");
    }

    /// #1028: the OS's own read-back: edits are drawn above normal, a load at normal, edits above normal again after it, and a panic inside
    /// the load's batch does not leave the thread at the load's level or anywhere else wrong: the level is decided per batch before it runs.
    #[test]
    fn the_thread_is_raised_for_edits_lowered_for_a_load_and_raised_again_even_after_a_panic() {
        let _g = gen_lock();
        note_settings(&storylight_ingest::Settings::default());
        let (r, log) = start(0);
        rect(&r, 10.0, 10.0);
        let gen = OPEN_GEN.load(SeqCst);
        seen_take(&log);
        assert!(wait(params(&r, 1.0)).is_ok());
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "a".into(), decoded: (), lens: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
        let _ = load.blocking_recv();
        assert!(wait(params(&r, 2.0)).is_ok());
        let (tx, load) = oneshot::channel();
        r.send(Msg::Load { gen, path: "panic".into(), decoded: (), lens: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
        let _ = load.blocking_recv();
        after_backoff();
        assert!(wait(params(&r, 3.0)).is_ok());
        let seen = seen_take(&log);
        let got: Vec<(&str, bool)> = seen.iter().map(|(w, b)| (w.as_str(), *b)).collect();
        // The first edit is drawn above normal. A batch that holds a load runs at normal, the load's own edit with it; the edit sent after it
        // is above normal again. The batch whose load panicked ran at normal too, and everything after it (the replaced viewport's edits and
        // the last one) is above normal: the level was decided before the batch, so the panic left nothing behind.
        assert_eq!(got[..4], [("apply", true), ("load a", false), ("apply", false), ("apply", true)], "(call, above normal) as the OS reports it: {got:?}");
        let panic_at = got.iter().position(|(w, _)| *w == "load panic").expect("the panicking load ran");
        assert_eq!(got[panic_at], ("load panic", false), "{got:?}");
        assert!(panic_at >= 4 && got[panic_at + 1..].iter().all(|(w, up)| *w == "apply" && *up) && got.len() > panic_at + 1, "after the panic every edit is above normal: {got:?}");
    }

    /// #1028: the setting turns it off at once, no restart, and on again.
    #[test]
    fn the_setting_takes_the_raise_away_at_once_and_gives_it_back() {
        let _g = gen_lock();
        let (r, log) = start(0);
        rect(&r, 10.0, 10.0);
        seen_take(&log);
        note_settings(&storylight_ingest::Settings { render_above_normal: false, ..Default::default() });
        assert!(wait(params(&r, 1.0)).is_ok());
        note_settings(&storylight_ingest::Settings::default());
        assert!(wait(params(&r, 2.0)).is_ok());
        let got: Vec<bool> = seen_take(&log).into_iter().map(|(_, b)| b).collect();
        assert_eq!(got, vec![false, true], "off: drawn at normal; on again: above normal");
    }

    fn gen_lock() -> std::sync::MutexGuard<'static, ()> {
        crate::open_gen_lock()
    }

    fn after_backoff() {
        std::thread::sleep(MAKE_BACKOFF_MIN + Duration::from_millis(100));
    }

    fn edit(exposure: f32) -> DevelopEdit {
        DevelopEdit { exposure, ..Default::default() }
    }

    /// #1170: under 33 ms an edit is answered at submit; after a slow frame it waits for the card; a frame that never comes back is
    /// given up; and the thread only looks at the card while a frame is out.
    #[test]
    fn a_slow_card_holds_the_next_answer_until_it_has_drawn() {
        let hold = Arc::new(Hold::default());
        let ((r, _log), _lost) = start_with_hold(0, &[], hold.clone());
        let answered = |rx: &mut oneshot::Receiver<Result<f32, String>>, ms: u64| {
            let until = Instant::now() + Duration::from_millis(ms);
            loop {
                match rx.try_recv() {
                    Ok(_) => return true,
                    Err(oneshot::error::TryRecvError::Empty) if Instant::now() < until => std::thread::sleep(Duration::from_millis(2)),
                    _ => return false,
                }
            }
        };
        hold.card_held.store(true, SeqCst);
        assert!(answered(&mut params(&r, 1.0), 500), "nothing is known to be slow: answered at submit, the frame still out");
        std::thread::sleep(Duration::from_millis(60));
        hold.card_held.store(false, SeqCst); // it took over 33 ms
        std::thread::sleep(Duration::from_millis(50));
        hold.card_held.store(true, SeqCst);
        let mut second = params(&r, 2.0);
        assert!(!answered(&mut second, 150), "after a slow frame the answer waits for the card");
        hold.card_held.store(false, SeqCst);
        assert!(answered(&mut second, 500), "and comes when it has drawn");
        assert!(answered(&mut params(&r, 3.0), 500), "held until a frame that is done at once");
        std::thread::sleep(Duration::from_millis(50));
        hold.card_held.store(true, SeqCst);
        assert!(answered(&mut params(&r, 4.0), 500), "a fast card again: answered at submit, as before");
        std::thread::sleep(Duration::from_millis(100));
        hold.card_held.store(false, SeqCst); // slow once more
        std::thread::sleep(Duration::from_millis(50));
        let polls = hold.polls.load(SeqCst);
        std::thread::sleep(Duration::from_millis(150));
        assert_eq!(hold.polls.load(SeqCst), polls, "no frame out: the thread does not look");
        hold.card_held.store(true, SeqCst);
        let mut lost = params(&r, 5.0);
        assert!(!answered(&mut lost, 300));
        assert!(answered(&mut lost, 3000), "a frame that never comes back is given up");
    }

    /// #1170: an edit that has been drawn is settled even while a newer one is still on the card.
    #[test]
    fn a_newer_frame_on_the_card_does_not_hold_back_an_older_edit() {
        let hold = Arc::new(Hold::default());
        let ((r, _log), _lost) = start_with_hold(0, &[], hold.clone());
        hold.card_held.store(true, SeqCst);
        drag(&r, 0.1, "exposure", false);
        let (tx, mut first) = oneshot::channel();
        r.send(Msg::Settled(tx));
        drag(&r, 0.2, "exposure", false);
        std::thread::sleep(Duration::from_millis(50));
        assert!(matches!(first.try_recv(), Err(oneshot::error::TryRecvError::Empty)), "nothing is drawn yet");
        let done = hold.card.lock().unwrap().remove(0);
        done(); // the card has drawn the first; the second is still on it
        std::thread::sleep(Duration::from_millis(50));
        assert_eq!(first.try_recv().expect("answered"), Ok(true));
    }

    fn params(r: &Render<Fake>, exposure: f32) -> oneshot::Receiver<Result<f32, String>> {
        let (tx, rx) = oneshot::channel();
        r.send(Msg::Params { edit: edit(exposure), reply: tx, sent: Instant::now(), slider: "exposure".into(), held: false });
        rx
    }

    fn drag(r: &Render<Fake>, exposure: f32, slider: &str, held: bool) {
        let (tx, mut rx) = oneshot::channel();
        r.send(Msg::Params { edit: edit(exposure), reply: tx, sent: Instant::now(), slider: slider.into(), held });
        let until = Instant::now() + Duration::from_secs(5);
        while matches!(rx.try_recv(), Err(oneshot::error::TryRecvError::Empty)) && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// #1170: while a slider is held, a card whose full frame is over 150 ms draws half size, and the picture comes back full size by
    /// itself when no edit follows; keys, noise reduction and a fast card are always full size.
    #[test]
    fn a_held_slider_on_a_slow_card_draws_small_and_comes_back_sharp() {
        let hold = Arc::new(Hold::default());
        let ((r, _log), _lost) = start_with_hold(0, &[], hold.clone());
        let drawn = || std::mem::take(&mut *hold.drawn.lock().unwrap());
        let rest = || std::thread::sleep(Duration::from_millis(500));
        drag(&r, 0.1, "exposure", true);
        drag(&r, 0.2, "exposure", true);
        rest();
        assert!(drawn().iter().all(|s| *s == 1.0), "a fast card: full size, always");
        // a full frame that is 200 ms on the card
        hold.card_held.store(true, SeqCst);
        drag(&r, 0.3, "exposure", false);
        std::thread::sleep(Duration::from_millis(200));
        hold.card_held.store(false, SeqCst);
        rest();
        drawn();
        drag(&r, 0.4, "exposure", false);
        assert_eq!(drawn(), [1.0], "a key or the wheel: full size");
        // that one was quick again, so measure a slow one once more
        hold.card_held.store(true, SeqCst);
        drag(&r, 0.5, "exposure", false);
        std::thread::sleep(Duration::from_millis(200));
        hold.card_held.store(false, SeqCst);
        rest();
        drawn();
        drag(&r, 0.6, "noise_luminance", true);
        assert_eq!(drawn(), [1.0], "noise reduction is not faster small");
        hold.card_held.store(true, SeqCst);
        drag(&r, 0.7, "exposure", false);
        std::thread::sleep(Duration::from_millis(200));
        hold.card_held.store(false, SeqCst);
        rest();
        drawn();
        drag(&r, 0.8, "exposure", true);
        drag(&r, 0.9, "exposure", true);
        assert_eq!(drawn(), [0.5, 0.5], "held: half size, and it stays so");
        let (tx, mut sharp) = oneshot::channel();
        r.send(Msg::Settled(tx));
        std::thread::sleep(Duration::from_millis(100));
        assert!(matches!(sharp.try_recv(), Err(oneshot::error::TryRecvError::Empty)), "a smaller picture is up: not settled");
        rest();
        assert_eq!(sharp.try_recv().expect("answered"), Ok(true), "settled once it is drawn full size");
        assert_eq!(drawn(), [1.0], "no edit since: drawn again at full size, with no word from the page");
        rest();
        assert!(drawn().is_empty(), "once");
    }

    fn histogram(r: &Render<Fake>) -> oneshot::Receiver<Result<u32, String>> {
        let (tx, rx) = oneshot::channel();
        r.send(Msg::Histogram { reply: tx, sampled: false, bands: false });
        rx
    }

    fn histogram_sampled(r: &Render<Fake>) -> oneshot::Receiver<Result<u32, String>> {
        let (tx, rx) = oneshot::channel();
        r.send(Msg::Histogram { reply: tx, sampled: true, bands: false });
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

    fn filter_tile_msg(r: &Render<Fake>, gen: u64, exposure: f32) -> oneshot::Receiver<Result<TilePixels, String>> {
        let (tx, rx) = oneshot::channel();
        r.send(Msg::FilterTile { gen, edit: Box::new(edit(exposure)), long_edge: 576, reply: tx });
        rx
    }

    /// #1144: a filter square is drawn after the live edit's frame and leaves the live edit as it was, also when the draw fails;
    /// a square asked for a photo that is no longer the open one is refused.
    #[test]
    fn a_filter_square_leaves_the_live_edit_as_it_was_also_when_its_draw_fails() {
        let _g = gen_lock();
        let (r, log) = start(0);
        rect(&r, 10.0, 10.0);
        let gen = OPEN_GEN.fetch_add(1, SeqCst) + 1;
        let (tx, loaded) = oneshot::channel();
        r.send(Msg::Load { gen, path: "a".into(), decoded: (), lens: None, edit: edit(1.0), sent: Instant::now(), reply: tx });
        assert!(wait(loaded).is_ok());
        let seen_of = |log: &Log| log.take().into_iter().filter(|l| l.starts_with("apply ") || l.starts_with("tile") || l.starts_with("restore")).collect::<Vec<_>>();
        log.take();
        assert!(wait(filter_tile_msg(&r, gen, 2.0)).is_ok());
        assert_eq!(seen_of(&log), ["apply 2", "tile 576", "restore 1"]);
        let failed = wait(filter_tile_msg(&r, gen, 99.0));
        assert!(failed.is_err(), "the fake cannot draw exposure 99");
        assert_eq!(seen_of(&log), ["apply 99", "tile 576", "restore 1"]);
        let stale = wait(filter_tile_msg(&r, gen - 1, 2.0));
        assert!(stale.is_err());
        assert_eq!(seen_of(&log), Vec::<String>::new());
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

    /// A render thread with a Fake whose histogram reads are parked until the test completes them (the GPU answering later).
    fn start_parked(render_ms: u64) -> (Render<Fake>, Log, Arc<Hold>, Arc<std::sync::atomic::AtomicBool>) {
        let hold = Arc::new(Hold::default());
        hold.value.store(42, SeqCst);
        hold.park.store(true, SeqCst);
        let ((r, log), lost) = start_with_hold(render_ms, &[], hold.clone());
        (r, log, hold, lost)
    }

    /// Wait up to `ms` for `ok` to hold.
    fn until(ms: u64, ok: impl Fn() -> bool) -> bool {
        let t = Instant::now();
        while t.elapsed() < Duration::from_millis(ms) {
            if ok() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        ok()
    }

    /// The answer of `rx` if it comes within `ms`.
    fn within<R>(mut rx: oneshot::Receiver<R>, ms: u64) -> Option<R> {
        within_ref(&mut rx, ms)
    }

    fn within_ref<R>(rx: &mut oneshot::Receiver<R>, ms: u64) -> Option<R> {
        let t = Instant::now();
        loop {
            match rx.try_recv() {
                Ok(v) => return Some(v),
                Err(oneshot::error::TryRecvError::Closed) => return None,
                Err(oneshot::error::TryRecvError::Empty) => {}
            }
            if t.elapsed() >= Duration::from_millis(ms) {
                return None;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    /// #1024, THE pin: a histogram read that has been started and is waiting for the GPU does not hold the thread: a slider edit sent
    /// meanwhile is applied, drawn and answered at once, and the read is answered when the GPU is done.
    #[test]
    fn a_params_message_is_served_while_a_histogram_read_is_pending() {
        let _g = gen_lock();
        let (r, log, hold, _lost) = start_parked(0);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 0.0)).is_ok());
        let h = histogram(&r);
        assert!(until(1000, || hold.parked_now() == 1), "the read was started");
        log.take();
        let p = params(&r, 2.0);
        assert!(matches!(within(p, 200), Some(Ok(_))), "the edit was drawn while the read was out");
        let l = log.take();
        assert!(l.iter().any(|e| e == "apply 2") && l.iter().any(|e| e == "render"), "{l:?}");
        assert_eq!(hold.parked_now(), 1, "the read is still out");
        hold.complete();
        assert_eq!(within(h, 1000), Some(Ok(42)), "answered when the GPU was done: no newer ask waits, so an edit behind does not drop it");
    }

    /// #1024: never two reads in flight. Asks that come while one is out wait for the next, which answers all of them, each once.
    #[test]
    fn asks_during_a_read_wait_for_the_next_one_and_never_two_are_out() {
        let _g = gen_lock();
        let (r, _log, hold, _lost) = start_parked(0);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 0.0)).is_ok());
        let first = histogram(&r);
        assert!(until(1000, || hold.parked_now() == 1));
        let rest: Vec<_> = (0..4).map(|_| histogram(&r)).collect();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!((hold.starts.load(SeqCst), hold.parked_now()), (1, 1), "no second read while one is out");
        hold.complete();
        assert_eq!(within(first, 1000), Some(Ok(42)), "the first ask was answered by the first read");
        hold.value.store(7, SeqCst);
        assert!(until(1000, || hold.starts.load(SeqCst) == 2 && hold.parked_now() == 1), "the four that waited are served by one more read");
        hold.complete();
        for h in rest {
            assert_eq!(within(h, 1000), Some(Ok(7)), "each waiter is answered once, from the second read");
        }
        assert_eq!(hold.most_open.load(SeqCst), 1, "never two out at once");
    }

    /// #1024: the photo changing while a read is out: its numbers are of the previous photo, so they are dropped, never delivered.
    #[test]
    fn a_read_started_on_the_previous_photo_is_dropped_not_delivered() {
        let _g = gen_lock();
        let (r, _log, hold, _lost) = start_parked(0);
        rect(&r, 10.0, 10.0);
        let load = |name: &str| {
            let gen = OPEN_GEN.fetch_add(1, SeqCst) + 1;
            let (tx, rx) = oneshot::channel();
            r.send(Msg::Load { gen, path: name.into(), decoded: (), lens: None, edit: edit(0.0), sent: Instant::now(), reply: tx });
            assert!(wait(rx).is_ok());
        };
        load("a");
        let h = histogram(&r);
        assert!(until(1000, || hold.parked_now() == 1));
        load("b");
        hold.complete();
        assert_eq!(within(h, 1000), Some(Err(SUPERSEDED.to_string())), "the numbers of photo a are not given to photo b's asker");
        let again = histogram(&r);
        assert!(until(1000, || hold.parked_now() == 1), "the next ask starts a fresh read");
        hold.complete();
        assert_eq!(within(again, 1000), Some(Ok(42)));
    }

    /// #1024 cut 2: a read is sampled only when every ask waiting for it took a sampled one: a drag's frames read the sample, and one exact
    /// ask (the read at rest) among them makes it exact, so the thread never answers it from a sample.
    #[test]
    fn a_read_is_sampled_only_when_every_ask_waiting_for_it_took_a_sampled_one() {
        let _g = gen_lock();
        let (r, log, hold, _lost) = start_parked(0);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 0.0)).is_ok());
        let first = histogram_sampled(&r);
        assert!(until(1000, || hold.parked_now() == 1));
        assert!(log.take().iter().any(|e| e == "histogram sampled"), "a lone sampled ask reads the sample");
        // two sampled asks and an exact one wait for the next read
        let (a, b, rest) = (histogram_sampled(&r), histogram_sampled(&r), histogram(&r));
        std::thread::sleep(Duration::from_millis(30));
        hold.complete();
        assert_eq!(within(first, 1000), Some(Ok(42)));
        assert!(until(1000, || hold.parked_now() == 1));
        let l = log.take();
        assert!(l.iter().any(|e| e == "histogram") && !l.iter().any(|e| e == "histogram sampled"), "one exact ask makes the read exact: {l:?}");
        hold.complete();
        for h in [a, b, rest] {
            assert_eq!(within(h, 1000), Some(Ok(42)), "all three are answered by that one read");
        }
        // only sampled asks waiting: the next read is sampled again
        let one = histogram_sampled(&r);
        assert!(until(1000, || hold.parked_now() == 1));
        assert!(log.take().iter().any(|e| e == "histogram sampled"));
        hold.complete();
        assert_eq!(within(one, 1000), Some(Ok(42)));
    }

    /// #1024: an edit drawn while a read is out, with a newer ask waiting: the old read is dropped and the newer ask gets a fresh one.
    #[test]
    fn an_old_read_is_dropped_when_a_newer_ask_is_waiting() {
        let _g = gen_lock();
        let (r, _log, hold, _lost) = start_parked(0);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 0.0)).is_ok());
        let old = histogram(&r);
        assert!(until(1000, || hold.parked_now() == 1));
        assert!(wait(params(&r, 1.0)).is_ok());
        let newer = histogram(&r);
        std::thread::sleep(Duration::from_millis(30));
        hold.complete();
        assert_eq!(within(old, 1000), Some(Err(SUPERSEDED.to_string())));
        assert!(until(1000, || hold.parked_now() == 1), "the newer ask is read after the edit");
        hold.complete();
        assert_eq!(within(newer, 1000), Some(Ok(42)));
    }

    /// #1024: a viewport replaced (a lost device) while a read is out leaves nothing "in flight": its waiter is answered, the late
    /// callback of the dead viewport is ignored, and the next ask starts a fresh read.
    #[test]
    fn a_viewport_replaced_while_a_read_is_out_leaves_no_read_in_flight() {
        let _g = gen_lock();
        let (r, _log, hold, lost) = start_parked(0);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 0.0)).is_ok());
        let h = histogram(&r);
        assert!(until(1000, || hold.parked_now() == 1));
        lost.store(true, SeqCst);
        assert!(wait(params(&r, 1.0)).is_ok(), "the thread replaced the viewport and drew");
        assert_eq!(within(h, 1000), Some(Err(SUPERSEDED.to_string())), "the waiter of the dead viewport was answered");
        let mut again = histogram(&r);
        assert!(until(1000, || hold.parked_now() == 2), "a fresh read was started (the dead one's callback is still parked)");
        hold.complete(); // the dead viewport's callback: ignored
        assert!(within_ref(&mut again, 60).is_none(), "the dead callback does not answer the new ask");
        hold.complete();
        assert_eq!(within(again, 1000), Some(Ok(42)));
    }

    /// #1024: a read whose callback never comes back is given up (its waiters get an error) and the next ask starts a new one: "one in
    /// flight" can never stay set for good.
    #[test]
    fn a_read_that_never_comes_back_is_given_up_and_the_next_ask_starts_a_new_one() {
        let _g = gen_lock();
        let (r, _log, hold, _lost) = start_parked(0);
        hold.give_up_ms.store(50, SeqCst);
        rect(&r, 10.0, 10.0);
        assert!(wait(params(&r, 0.0)).is_ok());
        let lost_one = histogram(&r);
        assert!(matches!(within(lost_one, 2000), Some(Err(e)) if e.contains("too long")), "the waiter was told");
        let next = histogram(&r);
        assert!(until(1000, || hold.starts.load(SeqCst) == 2), "a new read was started");
        hold.complete(); // the first read's callback, late: ignored
        hold.complete();
        assert_eq!(within(next, 1000), Some(Ok(42)));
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
