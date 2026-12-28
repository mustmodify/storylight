// Storylight — Phase 0 shell.
// Proves the seam: a native Win32 child window inside the Tauri window,
// rendered by wgpu, positioned to match a <div> in the web UI.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod applog;
mod art_filter_tiles;
mod art_filters;
mod auto_pending;
mod brush_cursor;
mod bus_bridge;
mod cache_keys;
mod carry;
mod coalesce;
mod clipboard;
mod deep_denoise;
mod deep_export;
mod deep_feed;
mod deep_worker;
mod develop_input;
mod background_gpu;
mod background;
mod draw_watch;
mod commands;
mod cutout;
mod decodes;
mod devtools;
mod colormix;
mod diag;
mod export;
mod export_items;
mod export_quality;
mod export_room;
mod health;
mod mcp;
mod mcp_calls;
mod mcp_pipe;
mod ranked_gate;
mod units;
mod previews;
mod repo;
mod processing;
mod process_lock;
mod rendered;
mod fill;
mod fills_job;
mod stacking;
mod pause;
mod privacy;
mod reach;
mod resume;
mod frame_spans;
mod sched_wait;
mod exif_queue;
mod ingest_cmds;
mod landing;
mod launch_sweeps;
mod event_read;
mod page_events;
mod rollup;
mod lens;
mod lens_fetch;
mod missing;
mod home_mix;
mod library_cmds;
mod render;
mod autoadd;
mod slider_timing;
mod splash;
mod page_storage;
mod spawn;
mod tag_index;
mod flight_trace;
mod tasks;
mod thumb_stats;
mod timing;
mod ui_writes;
mod work;
#[cfg(test)]
mod window_thread_commands;
mod uistate;
mod bundle_conf; // the installer's contract, tests only (#1086)
mod region_model;

// Parallel raw decodes contend in the Windows heap (#575, docs/old/decisions-2026-10.md).
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

/// `mi_option_arena_purge_mult` in the mimalloc this build links (v3 of
/// libmimalloc-sys 0.1.49, which does not name it): mimalloc waits `purge_delay`
/// (1000 ms) times this before it gives freed memory back to the OS, and only acts
/// on it when the program allocates again. At its default of 1 the decodes the
/// wanted list drops stay resident while the app idles: 1.2 GB after leaving
/// Develop against 0.1 GB on the Windows heap (#575). 0 gives memory back as it is
/// freed. `allocator_tests` checks the behaviour, not this number.
const MI_OPTION_ARENA_PURGE_MULT: libmimalloc_sys::mi_option_t = 24;

/// Give freed memory back at once, as the Windows heap did. Called first in `main`.
fn configure_allocator() {
    // SAFETY: an option setter, called before the threads that allocate start
    // (mimalloc documents it as not thread safe).
    unsafe { libmimalloc_sys::mi_option_set(MI_OPTION_ARENA_PURGE_MULT, 0) };
}

#[cfg(test)]
mod allocator_tests {
    #[repr(C)]
    #[derive(Default)]
    struct Counters {
        cb: u32,
        page_faults: u32,
        peak_working_set: usize,
        working_set: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_nonpaged: usize,
        quota_nonpaged: usize,
        private: usize,
        peak_private: usize,
    }

    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
    }

    /// (working set, committed private bytes) of this process, in bytes.
    pub(crate) fn memory() -> (usize, usize) {
        let mut c = Counters { cb: std::mem::size_of::<Counters>() as u32, ..Default::default() };
        // SAFETY: a pseudo-handle to this process and a struct of the size passed.
        let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        assert!(ok != 0, "GetProcessMemoryInfo failed");
        (c.working_set, c.private)
    }

    /// The app allocates through mimalloc, not the Windows heap: parallel raw
    /// decodes contend in the Windows heap (#575, docs/old/decisions-2026-10.md).
    #[test]
    fn the_app_allocates_through_mimalloc() {
        let b = Box::new([7u8; 64]);
        let from_mimalloc = unsafe { libmimalloc_sys::mi_is_in_heap_region(b.as_ptr().cast()) };
        assert!(from_mimalloc, "a Box is not in mimalloc's heap: the global allocator is another");
    }

    /// Memory the app frees goes back to the OS as it is freed, as the Windows
    /// heap did: a decode's 85 MB plane, made on one thread and freed on
    /// another (the wanted list evicts from whichever thread moves), is not still
    /// resident when the free returns.
    #[test]
    fn memory_freed_on_another_thread_goes_back_to_the_os() {
        super::configure_allocator();
        const MB: usize = 1 << 20;
        let planes: Vec<Vec<u8>> = std::thread::spawn(|| (0..4).map(|i| vec![i as u8 + 1; 85 * MB]).collect()).join().unwrap();
        let held = memory().1;
        std::thread::spawn(move || drop(planes)).join().unwrap();
        let after = memory().1;
        assert!(
            held.saturating_sub(after) >= 250 * MB,
            "freed 340 MB, but only {} MB went back: {} MB private before, {} MB after",
            held.saturating_sub(after) / MB,
            held / MB,
            after / MB
        );
    }
}

use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use storylight_pipeline::Viewport;
use tauri::Manager;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, GetClientRect, RegisterClassW, CS_DBLCLKS, CS_HREDRAW, CS_VREDRAW,
    WINDOW_EX_STYLE, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_VISIBLE,
};

/// The Develop viewport's render thread: the only way to draw (see render.rs).
struct AppState {
    render: render::Render<Viewport>,
}

/// Does this file go through the raw decoder? A raw extension AND a raw
/// container header: the header check alone (`looks_like_raw`) also accepts
/// every TIFF, which is a finished image for `Viewport::decode_rgb_image`, not
/// a raw.
fn decodes_as_raw(p: &std::path::Path) -> bool {
    storylight_ingest::is_raw_path(p) && storylight_ingest::looks_like_raw(p)
}

/// The decode of a photo, with a decoder panic turned into an error: a raw
/// through `Viewport::decode_raw` (with `profile`), anything else (a phone JPEG,
/// an exported TIFF/PNG) through `Viewport::decode_rgb_image` with the EXIF
/// orientation the grid uses (`ingest::orientation_of`; rawler reads none from
/// a JPEG), shrunk to the GPU's texture limit if it is wider. A finished image
/// has no colour profile, so `profile` is moot for it.
/// A raw extension without a raw header is refused here, before anything reads
/// it: `orientation_of` would hand it to rawler, which on a zeroed header reads
/// bogus dimensions and allocates gigabytes (#127).
///
/// A decode whose `cancel` flag is set stops at its next stop point with
/// `Err(Cancelled)` (`downcast_ref::<Cancelled>()`). `mapped` is how a raw is
/// read (`Viewport::decode_raw`); a non-raw ignores it.
fn decode_guarded(
    path: &str,
    profile: Option<&str>,
    cancel: &storylight_pipeline::CancelFlag,
    mapped: bool,
) -> anyhow::Result<storylight_pipeline::Decoded> {
    use storylight_pipeline::Decoded;
    let _quiet = storylight_ingest::PanicQuiet::new();
    let p = PathBuf::from(path);
    let decode = || -> anyhow::Result<Decoded> {
        if decodes_as_raw(&p) {
            Viewport::decode_photo(&p, profile, cancel, mapped, render::max_texture_side())
        } else if storylight_ingest::is_raw_path(&p) {
            anyhow::bail!("unrecognizable or corrupt raw header: {}", p.display())
        } else {
            Viewport::decode_rgb_image(&p, storylight_ingest::orientation_of(&p), render::max_texture_side(), cancel)
                .map(|d| Decoded::Image(std::sync::Arc::new(d)))
        }
    };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(decode)) {
        Ok(decoded) => decoded,
        Err(_) => Err(anyhow::anyhow!("the decoder crashed on this file")),
    }
}

/// One decode for the wanted list's workers (decodes.rs): [`decode_guarded`], and
/// a raw offered for its clip count. A raw is decoded anyway, and its clipped
/// photosites cost a count, not a decode (sent to another thread, never waited
/// for).
fn decode_job(job: &decodes::DecodeJob, cancel: &storylight_pipeline::CancelFlag) -> anyhow::Result<storylight_pipeline::Decoded> {
    let decoded = decode_guarded(&job.key, job.profile.as_deref(), cancel, job.mapped)?;
    if let storylight_pipeline::Decoded::Raw(raw) = &decoded {
        library_cmds::offer_raw_clip(&job.key, raw);
    }
    Ok(decoded)
}

/// The catalog, reachable from the `thumb://` protocol handler.
///
/// That handler is registered on the builder *before* `setup` runs, so it can
/// never borrow Tauri state; it needs a plain global. Set once in `setup`,
/// read-only afterwards — anything racing a thumbnail request during startup
/// simply sees `None` and skips the decode-failure bookkeeping.
static CATALOG: std::sync::OnceLock<std::sync::Arc<storylight_catalog::Catalog>> =
    std::sync::OnceLock::new();

/// A fatal startup error (most likely: the catalog was written by a NEWER
/// Storylight than this build understands — schema too new). When set, `setup`
/// still returns Ok so the window opens on the intro screen; the UI reads this
/// via the `startup_error` command and shows a dialog with an OK button, instead
/// of the process panicking out of the setup hook and vanishing.
static STARTUP_ERROR: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// The SQLite catalog, managed once at setup. Commands take
/// `tauri::State<'_, CatalogState>` and go through `.0`'s typed accessors;
/// the Arc is shared with the XMP sidecar writer thread.
pub struct CatalogState(pub std::sync::Arc<storylight_catalog::Catalog>);

// ------------------------------------------------------------- xmp sidecars

/// Where the sidecar drain (the catalog crate's `writer`, #103) reports: the app log, and the bus for the UI's notice.
struct AppDrainSink;

impl storylight_catalog::writer::DrainSink for AppDrainSink {
    fn warn(&self, message: &str) {
        applog::warn("xmp", message);
    }
    fn unwritable(&self, count: usize, folders: &[String]) {
        crate::bus_bridge::publish("sidecars/unwritable", serde_json::json!({ "count": count, "folders": folders }));
    }
}

/// The longest the drain at exit may take: it runs on the event loop's thread, and an offline share can
/// make each file wait for the network's timeout.
const EXIT_DRAIN_BUDGET: std::time::Duration = std::time::Duration::from_secs(3);

/// The viewport is a native Win32 child window (see module doc), so its mouse
/// input never reaches the WebView2 DOM — a JS `mouseup` listener for the
/// mouse's side "Back" button never fires while the pointer is over the photo
/// itself, which is most of the Develop screen. This forwards that one button
/// to the frontend as a Tauri event instead. Set once in `setup()`, read here
/// on every message since `viewport_wndproc` is a raw WNDPROC with no capturable
/// state of its own.
static VIEWPORT_APP: std::sync::OnceLock<tauri::AppHandle> = std::sync::OnceLock::new();

/// The app's handle, once the window is up (the jobs that talk to the render thread read it).
pub(crate) fn viewport_app() -> Option<&'static tauri::AppHandle> {
    VIEWPORT_APP.get()
}

const WM_XBUTTONUP: u32 = 0x020C;
const XBUTTON1: u16 = 1;
const XBUTTON2: u16 = 2;
const WM_MOUSEMOVE: u32 = 0x0200;
const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_LBUTTONDBLCLK: u32 = 0x0203;
const WM_CANCELMODE: u32 = 0x001F;
const WM_CAPTURECHANGED: u32 = 0x0215;
const WM_SETCURSOR: u32 = 0x0020;
const WM_SIZE: u32 = 0x0005;
const HTCLIENT: u16 = 1;

/// Is the crop tool open? Read by `viewport_wndproc`, which is a raw WNDPROC
/// with nowhere to keep state, to decide whether a plain hover is worth
/// forwarding. Off, a hover over the photo emits nothing at all.
static CROP_TOOL_ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Which cursor the viewport should show, as an index into [`CURSORS`]. The web
/// UI cannot set a cursor over the photo — it is a native window, so CSS never
/// applies — so it names one and the window procedure serves it on WM_SETCURSOR.
static VIEWPORT_CURSOR: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// Cursor names the UI may ask for, paired with their Win32 ids. Index 0 is the
/// default; an unknown name falls back to it.
const CURSORS: [&str; 8] = ["default", "move", "ns", "we", "nwse", "nesw", "cross", "brush"];
/// "brush" is no Windows pointer: a circle the size the page asked for, made off the window's thread ([`brush_cursor`]).
const BRUSH_CURSOR: usize = 7;
/// The page wants every mouse move over the photo (Remove's pointer changes over a spot, #1168).
static CURSOR_FOLLOWS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// The photo window, to post it "your pointer changed"; 0 until it is made.
static CURSOR_WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
/// That message (WM_APP + 1).
const WM_CURSOR_CHANGED: u32 = 0x8001;

fn cursor_id(idx: usize) -> windows::core::PCWSTR {
    use windows::Win32::UI::WindowsAndMessaging::{
        IDC_ARROW, IDC_CROSS, IDC_SIZEALL, IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE,
    };
    match idx {
        1 => IDC_SIZEALL,
        2 => IDC_SIZENS,
        3 => IDC_SIZEWE,
        4 => IDC_SIZENWSE,
        5 => IDC_SIZENESW,
        6 | BRUSH_CURSOR => IDC_CROSS, // the brush's own is drawn; this is what shows if Windows refuses it
        _ => IDC_ARROW,
    }
}

/// Name the cursor shown over the photo. Cheap and idempotent — the UI calls it
/// only when the zone under the pointer changes.
#[tauri::command]
fn set_viewport_cursor(kind: String, size: Option<u32>, follow: Option<bool>) {
    use std::sync::atomic::Ordering::Relaxed;
    let idx = CURSORS.iter().position(|c| *c == kind).unwrap_or(0);
    CURSOR_FOLLOWS.store(follow.unwrap_or(false), Relaxed);
    VIEWPORT_CURSOR.store(idx, Relaxed);
    if idx == BRUSH_CURSOR {
        brush_cursor::want(size.unwrap_or(0), post_cursor_changed); // posts again when the new width is made
    }
    // Windows asks for the pointer only when the mouse moves: a size changed by a key or a resize is posted to the window.
    post_cursor_changed();
}

/// Tell the photo window to set its pointer again (it does so only while the mouse is over it). Posted: nothing waits.
fn post_cursor_changed() {
    let hwnd = CURSOR_WINDOW.load(std::sync::atomic::Ordering::Relaxed);
    if hwnd != 0 {
        use windows::Win32::UI::WindowsAndMessaging::PostMessageW;
        let _ = unsafe { PostMessageW(Some(HWND(hwnd as *mut _)), WM_CURSOR_CHANGED, WPARAM(0), LPARAM(0)) };
    }
}

/// The pointer the page asked for, set now (on the photo window's thread).
fn serve_cursor() {
    use std::sync::atomic::Ordering::Relaxed;
    use windows::Win32::UI::WindowsAndMessaging::{LoadCursorW, SetCursor};
    let idx = VIEWPORT_CURSOR.load(Relaxed);
    if idx == BRUSH_CURSOR && brush_cursor::show() {
        return;
    }
    if let Ok(c) = unsafe { LoadCursorW(None, cursor_id(idx)) } {
        unsafe { SetCursor(Some(c)) };
    }
}

/// Whether the mouse is over `hwnd` now (and not the page or a window above it).
fn pointer_is_over(hwnd: HWND) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetCursorPos, WindowFromPoint};
    let mut at = Default::default();
    unsafe { GetCursorPos(&mut at).is_ok() && WindowFromPoint(at) == hwnd }
}

/// A left-drag over the photo, forwarded to the front end.
///
/// This exists because the Develop viewport is a native Win32 child window: no
/// DOM event ever fires for input landing on the picture, so anything that has
/// to respond to a drag there (the crop rectangle today) must be picked up in
/// the window procedure and re-emitted as a Tauri event. Same pattern as the
/// mouse-back button below it — see @README.md "Lessons learned".
///
/// Coordinates are client pixels, and the client size rides along so the front
/// end can normalise without a second round trip (it cannot measure a window it
/// does not own).
#[derive(Clone, Serialize)]
struct ViewportPointer {
    kind: &'static str, // "down" | "dblclick" | "move" | "hover" | "up" | "cancel"
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    buttons: u32,
}

/// Is the left button currently held? `wp` carries the modifier/button state on
/// mouse messages; MK_LBUTTON is bit 0.
fn lbutton_down(wp: WPARAM) -> bool {
    wp.0 & 0x0001 != 0
}

/// Whether an idle mouse-move over the photo may go to the front end now: at most once every [`HOVER_EVERY_MS`].
fn hover_due() -> bool {
    use std::sync::atomic::{AtomicU64, Ordering};
    static LAST: AtomicU64 = AtomicU64::new(0);
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    let last = LAST.load(Ordering::Relaxed);
    now.saturating_sub(last) >= HOVER_EVERY_MS && LAST.compare_exchange(last, now, Ordering::Relaxed, Ordering::Relaxed).is_ok()
}

/// The shortest time between two idle hover events (~20 a second).
const HOVER_EVERY_MS: u64 = 50;

fn emit_pointer(hwnd: HWND, kind: &'static str, lp: LPARAM, wp: WPARAM) {
    let Some(app) = VIEWPORT_APP.get() else { return };
    // LOWORD/HIWORD of lParam, as *signed* 16-bit: a drag can leave the window
    // (we capture the mouse), and then these go negative.
    let x = (lp.0 & 0xFFFF) as u16 as i16 as i32;
    let y = ((lp.0 >> 16) & 0xFFFF) as u16 as i16 as i32;
    let mut rect = RECT::default();
    let ok = unsafe { GetClientRect(hwnd, &mut rect) }.is_ok();
    if !ok {
        return;
    }
    use tauri::Emitter;
    let _ = app.emit(
        "viewport://pointer",
        ViewportPointer {
            kind,
            x,
            y,
            w: rect.right - rect.left,
            h: rect.bottom - rect.top,
            buttons: wp.0 as u32,
        },
    );
}

/// A panic must not unwind out of a window procedure: across the `extern "system"` boundary it aborts
/// the whole app. Run `f`; if it panics, log it and answer with `fallback` (SHL-52).
fn contain_panic<T>(what: &str, f: impl FnOnce() -> T, fallback: impl FnOnce() -> T) -> T {
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)) {
        Ok(v) => v,
        Err(p) => {
            let why = p.downcast_ref::<&str>().map(|s| s.to_string()).or_else(|| p.downcast_ref::<String>().cloned()).unwrap_or_default();
            applog::sys(&format!("{what} panicked ({why}); carrying on with the default handling"));
            fallback()
        }
    }
}

extern "system" fn viewport_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    contain_panic(
        "the viewport window procedure",
        || viewport_wndproc_inner(hwnd, msg, wp, lp),
        || unsafe { windows::Win32::UI::WindowsAndMessaging::DefWindowProcW(hwnd, msg, wp, lp) },
    )
}

/// The event the frontend hears for a side button pressed over the photo: Back and Forward, as a browser has them (#877); none for any other.
fn viewport_side_button_event(xbutton: u16) -> Option<&'static str> {
    match xbutton {
        XBUTTON1 => Some("viewport://mouse-back"),
        XBUTTON2 => Some("viewport://mouse-forward"),
        _ => None,
    }
}

fn viewport_wndproc_inner(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_XBUTTONUP => {
            let xbutton = ((wp.0 >> 16) & 0xFFFF) as u16;
            // the side buttons: Back (XBUTTON1) and Forward (XBUTTON2, #877)
            if let (Some(topic), Some(app)) = (viewport_side_button_event(xbutton), VIEWPORT_APP.get()) {
                use tauri::Emitter;
                let _ = app.emit(topic, ());
            }
        }
        // Capture on press and release on lift, or a drag that leaves the
        // window stops sending moves and the crop rectangle sticks mid-drag.
        WM_LBUTTONDOWN => {
            unsafe { SetCapture(hwnd) };
            emit_pointer(hwnd, "down", lp, wp);
        }
        // The second press of a double-click (CS_DBLCLKS). It is still a press
        // — a WM_LBUTTONUP follows — so capture as for "down"; the UI treats it
        // as a press for the crop tool and as a zoom everywhere else.
        WM_LBUTTONDBLCLK => {
            unsafe { SetCapture(hwnd) };
            emit_pointer(hwnd, "dblclick", lp, wp);
        }
        // A held button is a drag. A plain hover is only worth forwarding while
        // the crop tool is open, where the UI turns it into a resize cursor;
        // otherwise an idle mouse over the photo would fire an event per
        // mouse-move message for a front end with nothing to do with them.
        WM_MOUSEMOVE if lbutton_down(wp) => emit_pointer(hwnd, "move", lp, wp),
        WM_MOUSEMOVE if CROP_TOOL_ACTIVE.load(std::sync::atomic::Ordering::Relaxed) || CURSOR_FOLLOWS.load(std::sync::atomic::Ordering::Relaxed) => {
            emit_pointer(hwnd, "hover", lp, wp)
        }
        // Otherwise a few a second, for the zoom percentage's quadrant (#624): the front end has nothing else to do with them.
        WM_MOUSEMOVE if hover_due() => emit_pointer(hwnd, "hover", lp, wp),
        // CSS cursors never reach this window, so serve the one the UI asked
        // for. Returning TRUE is required: DefWindowProc would otherwise put the
        // class cursor straight back.
        WM_SETCURSOR if (lp.0 & 0xFFFF) as u16 == HTCLIENT => {
            serve_cursor();
            return LRESULT(1);
        }
        WM_CURSOR_CHANGED if pointer_is_over(hwnd) => serve_cursor(),
        // "up" first: releasing capture sends WM_CAPTURECHANGED at once, and its
        // "cancel" must find the drag already finished.
        WM_LBUTTONUP => {
            emit_pointer(hwnd, "up", lp, wp);
            let _ = unsafe { ReleaseCapture() };
        }
        // Capture taken away mid-drag (Alt+Tab, a system dialog) sends no button-up:
        // tell the UI to end the drag where it stands, or the crop is never saved
        // and a zoom pan sticks (#357). After a normal "up" it is a no-op there.
        WM_CAPTURECHANGED | WM_CANCELMODE => emit_pointer(hwnd, "cancel", LPARAM(0), WPARAM(0)),
        // The render thread posts this window's moves, so they land after it
        // drew at the new size, and the compositor showed that frame stretched
        // to the old one. Now the window has its size: draw once more.
        WM_SIZE => {
            if let Some(s) = VIEWPORT_APP.get().and_then(|app| app.try_state::<AppState>()) {
                s.render.send(render::Msg::Redraw);
            }
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

/// #1115: whether the page's WebView keeps its own browser keys (Ctrl+F's find bar, F5 and Ctrl+R reload, Ctrl+P print, the zoom keys, F12 and Ctrl+Shift+I
/// devtools). A stranger who hits one gets a browser inside the app, so a release build turns them off; only a debug build, or a catalog whose Developer mode
/// is on (read at start: a change takes effect at the next start), keeps them, for the devtools. Every Storylight key is the page's own handler, and Ctrl+C and
/// Ctrl+V in a text field are editing commands, not accelerators: neither goes with them.
fn browser_keys_wanted(debug_build: bool, dev_mode: bool) -> bool {
    debug_build || dev_mode
}

/// Set the WebView2 setting for the main window's browser keys (on the window's own thread: `with_webview` queues it). Not blocking: the caller does not wait.
fn set_browser_keys(window: &tauri::WebviewWindow, on: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2Settings3;
    use windows::core::Interface;
    let asked = window.with_webview(move |wv| unsafe {
        let applied = wv
            .controller()
            .CoreWebView2()
            .and_then(|core| core.Settings())
            .and_then(|settings| settings.cast::<ICoreWebView2Settings3>())
            .and_then(|settings| settings.SetAreBrowserAcceleratorKeysEnabled(on));
        match applied {
            Ok(()) => applog::sys(&format!("webview: browser keys {}", if on { "on (debug build or Developer mode)" } else { "off" })),
            Err(e) => applog::warn("webview", &format!("the browser keys could not be set: {e}")),
        }
    });
    if let Err(e) = asked {
        applog::warn("webview", &format!("the browser keys could not be set: {e}"));
    }
}

fn create_viewport_child(parent: HWND) -> anyhow::Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            // CS_DBLCLKS: Windows recognises the double-click (honouring the
            // user's own double-click speed setting) and sends
            // WM_LBUTTONDBLCLK in place of the second press. Develop's zoom
            // trail is driven by it.
            style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(viewport_wndproc),
            hInstance: hinstance.into(),
            lpszClassName: w!("StorylightViewport"),
            ..Default::default()
        };
        // Returns 0 on repeat registration; only the first call matters.
        RegisterClassW(&class);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("StorylightViewport"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
            0,
            0,
            16,
            16,
            Some(parent),
            None,
            Some(hinstance.into()),
            None,
        )?;
        CURSOR_WINDOW.store(hwnd.0 as isize, std::sync::atomic::Ordering::Relaxed);
        Ok(hwnd)
    }
}

#[derive(Serialize)]
struct OpenResult {
    width: u32,
    height: u32,
    /// Width / height of the image **as displayed** (EXIF orientation applied,
    /// before any user quarter-turn). The crop tool needs it to turn a pointer
    /// position in the letterboxed viewport into a position in the frame.
    display_aspect: f32,
    /// Full sensor dimensions, display-oriented. `width`/`height` above are the
    /// half-resolution working texture, so the crop tool would report an output
    /// half the real size in each axis if it used those.
    full_width: u32,
    full_height: u32,
    decode_ms: f32,
    /// The stored develop edit this image was just rendered with, if any —
    /// the UI sets its sliders from this instead of resetting.
    edit: Option<DevelopEdit>,
    /// The colour profile this render used, and the ones available for this
    /// camera. Returned with the open so the picker can populate without
    /// decoding the file a second time.
    profile: String,
    profiles: Vec<String>,
    /// The profile list was not ready yet (the startup DCP scan was still
    /// running), so `profiles` is only the camera's own; the UI fills the
    /// picker by calling `list_profiles` with `camera_model`.
    profiles_pending: bool,
    camera_model: String,
    /// Decoded from a raw. The UI's sharpening and colour noise reduction
    /// defaults depend on it (Lightroom's for a raw, 0 otherwise; `per_file`).
    is_raw: bool,
    /// A line for the stats at the foot of the Develop panel, when the open did
    /// less than the file asked: a non-raw wider than the GPU takes is shown
    /// shrunk.
    notice: Option<String>,
    /// The lens profile this photo's lens has in the database ("Canon RF 15-35mm f/2.8L IS USM, lensfun"), or none
    /// (#604), and whether the correction is on for it now (#688). The Shape tab's checkbox shows both.
    lens_profile: Option<String>,
    lens_on: bool,
    /// Why there is no profile, when there is none (#1084): the line the Develop panel shows, and which case it is (`no_database`, `unreadable`,
    /// `no_facts`, `unknown_camera`, `unknown_lens`). Only the last two switch the checkbox off; for the others the profile will come.
    lens_profile_reason: Option<String>,
    lens_profile_kind: Option<&'static str>,
}

#[derive(Serialize)]
struct RenderResult {
    latency_ms: f32,
    /// The command's own time, from its start to this answer: the page subtracts it from its round trip to find the webview's share (#920).
    handler_ms: f32,
}

/// Where the viewport sits, in CSS pixels; a zero size hides it. Sent to the
/// render thread and forgotten: it moves the native window, sizes the
/// swapchain and redraws there (and logs any failure).
#[tauri::command]
fn set_viewport_rect(state: tauri::State<'_, AppState>, x: f64, y: f64, w: f64, h: f64) {
    state.render.send(render::Msg::Rect { x, y, w, h });
    cutout::set_rect((x, y, w, h));
}

/// The command palette's rectangle (CSS pixels, like the viewport's), or nothing when it closes:
/// the photo's window gets a hole there so the page shows through (#683). Runs on the window's
/// thread, where `SetWindowRgn` is safe; see cutout.rs.
#[tauri::command]
fn set_viewport_cutout(x: Option<f64>, y: Option<f64>, w: Option<f64>, h: Option<f64>) {
    cutout::set_cut(x.zip(y).zip(w).zip(h).map(|(((x, y), w), h)| (x, y, w, h)));
}

/// Progressive open, phase 1 (#128): paint the camera's embedded preview into
/// the viewport immediately, so the frame appears in ~250 ms while `open_image`
/// runs the ~800 ms raw decode behind it. Resets the previous image's edits
/// (via `clear`) so the preview shows with default params; `open_image` sees the
/// preview is up and skips its own blanking clear, keeping it visible until the
/// full render replaces it. Best-effort — the caller ignores failure and just
/// gets the normal (blank-then-decode) open. The preview is read on the
/// blocking pool and handed to the render thread.
#[tauri::command]
async fn open_preview(app: tauri::AppHandle, path: String) -> Result<(), String> {
    let t = std::time::Instant::now();
    let gen = OPEN_GEN.load(std::sync::atomic::Ordering::SeqCst);
    let p = path.clone();
    // A photo full-view has already drawn opens on that picture, edits included, not on the
    // camera's unedited JPEG (#605): the same place and scale as full-view showed it.
    let cat = CATALOG.get().cloned();
    let (rgba, w, h) = tauri::async_runtime::spawn_blocking(move || {
        match cat.and_then(|c| rendered::cached_rgba8(&c, &p, rendered::LONG_EDGE)) {
            Some(drawn) => Ok(drawn),
            None => storylight_ingest::preview_rgba8(&p),
        }
    })
    .await
    .map_err(|e| e.to_string())?
    .map_err(|e| e.to_string())?;
    app.state::<AppState>().render.send(render::Msg::Preview { gen, rgba, w, h });
    applog::perf(
        &format!("open_preview {} ({w}×{h}) read", applog::base(&path)),
        t.elapsed().as_secs_f64() * 1000.0,
        400.0,
    );
    Ok(())
}

/// Bumped by every `open_image`. A load whose number is no longer the latest
/// was overtaken by a newer open (the user stepped on while it decoded), so it
/// leaves the viewport alone.
static OPEN_GEN: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Held for the whole of every test that bumps [`OPEN_GEN`] or needs it to stay
/// put (the render thread's tests, an open's decode). Tests run in parallel in
/// one process and share it, and one bumping it supersedes another's open.
#[cfg(test)]
fn open_gen_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

/// What an overtaken `open_image` rejects with. The UI ignores exactly this
/// (`OPEN_SUPERSEDED` in ui/open-photo.js): the newer open owns the screen, even
/// when it is the same photo (A, B, A, or a profile switch mid-open).
const SUPERSEDED: &str = "superseded";

/// A photo's stored Develop edit: `Ok(None)` when it has none or the row is
/// corrupt (logged: every write of an edit, `develop_set` and the transaction's
/// `develop_write` that gestures and undo use, backs the unreadable row up under meta
/// `develop_corrupt_backup:<path>` before it overwrites it, #267), `Err` when the read itself failed. A failed read is not "no
/// edit": an open that took it for one would show the defaults and the next slider
/// move would overwrite the stored edit (#341).
fn stored_edit(cat: &storylight_catalog::Catalog, path: &str) -> Result<Option<DevelopEdit>, String> {
    edit_from_read(path, cat.develop_get(path))
}

/// `stored_edit` over what `develop_get` answered.
fn edit_from_read(path: &str, read: anyhow::Result<Option<(String, i64)>>) -> Result<Option<DevelopEdit>, String> {
    match read {
        Err(e) => Err(format!("could not read the stored edit for {path}: {e}")),
        Ok(None) => Ok(None),
        Ok(Some((json, _version))) => match serde_json::from_str::<DevelopEdit>(&json) {
            Ok(e) => Ok(Some(e)),
            Err(e) => {
                applog::warn("xmp", &format!("stored develop edit for {path} is corrupt ({e}); ignoring for this open"));
                Ok(None)
            }
        },
    }
}

/// Winnow: the page on screen is `paths` (frames nearest the cursor first). Hold their
/// full previews within the shared memory budget and decode the missing ones in the
/// background, so press-and-hold zoom is a crop, not a decode (previews.rs, #579).
#[tauri::command(async)]
fn winnow_page(paths: Vec<String>, pool: tauri::State<'_, decodes::DecodePool>) {
    previews::declare_page(paths, decodes::available_memory_now(), pool.held_bytes());
}

/// Winnow closed: drop the held previews.
#[tauri::command(async)]
fn winnow_release() {
    previews::release();
}

/// Full-view closed or moved to another photo: let go of the photo its full-resolution windows
/// were drawn from (#636), 400 MB of the graphics memory for a 45 MP raw.
#[tauri::command(async)]
fn fullview_release() {
    export::release_window_engine();
}

/// Where each frame of the page zooms for a press at (`x`, `y`) (fractions) on `held`:
/// the same face, else the same spot after registering the frames, else the same
/// fractions marked not matched.
#[tauri::command(async)]
fn winnow_points(held: String, x: f32, y: f32, paths: Vec<String>) -> Vec<previews::Point> {
    previews::points(&held, x, y, &paths)
}

/// An open's decode, in two steps: the stored edit (it settles which profile to
/// decode with), then the wanted list's decode of the photo (decodes.rs). The
/// pool makes the position Develop on this photo, recomputes the list, and
/// answers with the photo's decode: at once when the store holds it (the bool
/// says so), else when a worker has made it. Waiting is an `await`, so a queued
/// open holds no thread. An open overtaken meanwhile (`my_gen` is no longer the
/// newest) says SUPERSEDED, and its decode is cancelled if nothing else wants it.
async fn open_decode(
    cat: std::sync::Arc<storylight_catalog::Catalog>,
    pool: decodes::DecodePool,
    p: String,
    profile: Option<String>,
    my_gen: u64,
) -> Result<(Option<DevelopEdit>, storylight_pipeline::Decoded, bool), String> {
    use std::sync::atomic::Ordering::SeqCst;
    let (edit, profile) = {
        let p = p.clone();
        tauri::async_runtime::spawn_blocking(move || -> Result<_, String> {
            // Overtaken while waiting for a blocking-pool thread: don't start a
            // decode nobody will see.
            if OPEN_GEN.load(SeqCst) != my_gen {
                return Err(SUPERSEDED.into());
            }
            let edit: Option<DevelopEdit> = stored_edit(&cat, &p)?;
            // An explicit `profile` argument wins (the picker asking for a change);
            // otherwise fall back to the one this photo was last developed with.
            let profile = profile.or_else(|| edit.as_ref().and_then(|e| e.profile.clone()));
            // A raw goes through the Bayer decode + demosaic; anything else (a
            // phone JPEG, an exported TIFF/PNG) is already a finished RGB image,
            // decoded to its pixels for the same working texture and edit
            // pipeline. It has no colour profile, so a profile for it is moot
            // and must not keep it out of the store.
            let profile = profile.filter(|_| decodes_as_raw(&PathBuf::from(&p)));
            Ok((edit, profile))
        })
        .await
        .map_err(|e| e.to_string())??
    };
    // The store holds default-profile decodes only, so a chosen profile always
    // decodes fresh (a profile switch, which nothing keeps).
    let opened = pool
        .open(&storylight_ingest::pathkey::canon(&p), profile, my_gen)
        .await
        .map_err(|_| "the decoder pool stopped".to_string())??;
    Ok((edit, opened.decoded, opened.hit))
}

/// How long an open waits before it clears the viewport for the photo it is loading (#338). A photo the wanted
/// list already has decoded (the store hit of stepping with the arrows) answers within a few milliseconds and is
/// uploaded at once, so clearing first only put a blank frame on screen for the upload and demosaic that follow: 1893
/// such steps in JW's own log had it up a median 92 ms (p25 64, p75 154), 4 to 9 frames at every step. A cold open
/// takes half a second or more and keeps its blank (the previous photo must not sit there while the new one
/// decodes), just this much later.
const BLANK_AFTER_MS: u64 = 40;

/// Send the blank frame after `delay`, unless the open's decode has come back by then (`decoded`) or a newer open has
/// replaced it (`current_gen() != my_gen`).
async fn blank_unless_decoded(
    delay: std::time::Duration,
    my_gen: u64,
    current_gen: impl Fn() -> u64,
    decoded: &std::sync::atomic::AtomicBool,
    blank: impl FnOnce(),
) {
    tokio::time::sleep(delay).await;
    if current_gen() == my_gen && !decoded.load(std::sync::atomic::Ordering::SeqCst) {
        blank();
    }
}

/// Open a photo in Develop. Async, so the ~800 ms raw decode runs on the wanted
/// list's worker threads (decodes.rs), not the main thread: a plain sync command
/// runs on the main thread in Tauri v2, which froze the window and every other
/// command for the whole decode (#165). The viewport work (clear, GPU upload,
/// render) is a message to the render thread, which owns the viewport
/// (render.rs).
#[tauri::command]
async fn open_image(
    app: tauri::AppHandle,
    path: String,
    profile: Option<String>,
) -> Result<OpenResult, String> {
    use std::sync::atomic::Ordering::SeqCst;
    let my_gen = OPEN_GEN.fetch_add(1, SeqCst) + 1;
    let start = std::time::Instant::now();

    // Clear to background and present while the decode runs, so the previous
    // photo does not sit on screen while the new one loads — UNLESS the embedded
    // preview is already showing this photo (open_preview ran first), in which
    // case keep it up as the "loading" visual until the full render is ready.
    // Sent and forgotten: the decode needn't wait for the blank frame. And not at all
    // for a photo the decode comes back for within BLANK_AFTER_MS (a store hit): its load
    // follows at once, and the previous photo stays up until it paints (#338).
    let decode_back = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    {
        let app = app.clone();
        let decode_back = decode_back.clone();
        tauri::async_runtime::spawn(async move {
            blank_unless_decoded(
                std::time::Duration::from_millis(BLANK_AFTER_MS),
                my_gen,
                || OPEN_GEN.load(SeqCst),
                &decode_back,
                || app.state::<AppState>().render.send(render::Msg::Blank),
            )
            .await;
        });
    }

    // Off the main thread: the stored edit, then the decode.
    //
    // The stored edit is read BEFORE the decode, not after, because of one
    // field: the colour profile (#124). A profile is applied inside the
    // demosaic, so "which profile" has to be settled before a single pixel is
    // decoded — reading the edit afterwards, as this used to, meant a
    // remembered profile could only take effect on a second open.
    //
    // A parse failure is corruption, not "no edit" — logged so it doesn't
    // silently disappear when the next slider move overwrites the row
    // (develop_set backs up the raw value first).
    let t = std::time::Instant::now();
    let cat = app.state::<CatalogState>().0.clone();
    let pool = app.state::<decodes::DecodePool>().inner().clone();
    let opened = open_decode(cat.clone(), pool, path.clone(), profile, my_gen).await;
    decode_back.store(true, SeqCst);
    let (edit, decoded, from_store) = opened?;
    let decode_ms = t.elapsed().as_millis();
    if OPEN_GEN.load(SeqCst) != my_gen {
        return Err(SUPERSEDED.into());
    }

    // The render thread: upload, apply the stored edit, first paint. The
    // stored edit was read above (the profile had to be known before the
    // decode). No stored edit means the defaults, which also clears the
    // previous photo's geometry, or opening an uncropped frame after a cropped
    // one keeps the old rectangle. The thread also closes the crop tool and
    // zooms out (view state, not edit); the UI mirrors both on this reply
    // (noteProfile).
    let is_raw = matches!(decoded, storylight_pipeline::Decoded::Raw(_));
    // The lens correction, for a raw only: a JPEG or TIFF is often corrected in
    // camera already. Off the async thread, since the first one reads the
    // database from the user's lensfun folder.
    let (lens, lens_profile, lens_on, lens_why) = if is_raw {
        let (cat, p) = (cat.clone(), path.clone());
        let own = edit.as_ref().and_then(|e| e.lens_correction);
        tokio::task::spawn_blocking(move || {
            let on = lens::wanted(&cat, own);
            if on {
                lens::fetch_if_needed(&cat);
            }
            let matched = lens::explain(&cat, &p);
            let why = matched.as_ref().err().cloned();
            let matched = matched.ok();
            (matched.as_ref().filter(|_| on).map(|(profile, _)| *profile), matched.map(|(_, name)| name), on, why)
        })
        .await
        .unwrap_or((None, None, false, None))
    } else {
        (None, None, false, None)
    };
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.state::<AppState>().render.send(render::Msg::Load {
        gen: my_gen,
        path: path.clone(),
        decoded,
        lens,
        edit: edit.clone().unwrap_or_default(),
        sent: std::time::Instant::now(),
        reply: tx,
    });
    let loaded = render::await_reply(&format!("open_image {}", applog::base(&path)), rx).await;
    if loaded.as_ref().is_err_and(|e| e == render::TIMED_OUT) {
        // Given up on: if the load is still queued, it must not paint later.
        // The UI took this open as failed and never applied its stored edit,
        // so a late paint would show that edit under default sliders, and the
        // next nudge would save the defaults over it.
        let _ = OPEN_GEN.compare_exchange(my_gen, my_gen + 1, SeqCst, SeqCst);
    }
    let render::Loaded { stats, queue_ms, gpu_ms, blank_ms } = loaded?;
    // Remove (#913): the stored list of spots is filled now that the picture is there
    fills_job::opened(&path, edit.as_ref().map_or(&[][..], |e| &e.removals[..]));
    // Deep denoise (#933): a finished result for this photo is handed to the viewport (the cache check is a file open: off this thread)
    if is_raw {
        let (app, p) = (app.clone(), path.clone());
        let wanted = edit.as_ref().is_some_and(|e| e.trained_denoise);
        tokio::task::spawn_blocking(move || deep_feed::opened(&app, &p, my_gen, wanted));
    }
    if from_store {
        applog::proc(&format!("open_image {} — store hit", applog::base(&path)));
    }

    let (width, height) = (stats.width, stats.height);
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    // #338: the blank frame every open presents first. On a store hit this is the
    // flash between two photos; over one frame (17 ms) it is a WARN.
    match blank_ms {
        Some(b) => applog::perf(&format!("blank frame before {}{}", applog::base(&path), if from_store { " (store hit)" } else { "" }), b as f64, 17.0),
        None => applog::proc(&format!("open_image {} — no blank frame of its own", applog::base(&path))),
    }
    applog::perf(&format!("decode {}", applog::base(&path)), stats.decode_ms as f64, 1200.0);
    applog::perf("profile resolve (dcp)", stats.profile_ms as f64, 200.0);
    // A non-raw's upload includes submitting its sRGB-to-linear convert, a GPU
    // pass; the wait for the GPU to finish it is in the mipgen time.
    applog::perf(if is_raw { "bayer upload" } else { "image convert + upload" }, stats.upload_ms as f64, 150.0);
    applog::perf("gpu demosaic (half)", stats.demosaic_ms as f64, 100.0);
    applog::perf("blur pyramid (mipgen)", stats.mipgen_ms as f64, 60.0);
    applog::perf(&format!("open_image {} ({width}×{height})", applog::base(&path)), ms, 1300.0);
    if ms > 1300.0 {
        // The sub-timings above localise it; historically the untimed gap here
        // was the per-open DCP scan (now indexed once), NOT shader compile.
        let rest_ms = (ms as u128).saturating_sub(decode_ms + queue_ms + gpu_ms);
        applog::warn(
            "perf",
            &format!(
                "open_image {} SLOW breakdown: decode phase {decode_ms}ms · render-thread queue {queue_ms}ms · gpu load {gpu_ms}ms (decode {:.0} · profile {:.0} · upload {:.0} · demosaic {:.0} · mipgen {:.0}) · rest {rest_ms}ms",
                applog::base(&path), stats.decode_ms, stats.profile_ms, stats.upload_ms, stats.demosaic_ms, stats.mipgen_ms
            ),
        );
    }
    let (display_aspect, full_width, full_height) =
        display_shape(width, height, stats.full_width, stats.full_height, stats.orientation);
    Ok(OpenResult {
        width,
        height,
        display_aspect,
        full_width,
        full_height,
        decode_ms: ms as f32,
        edit,
        profile: stats.profile.clone(),
        profiles: stats.profiles_available.clone(),
        profiles_pending: stats.profiles_pending,
        camera_model: stats.camera_model.clone(),
        is_raw,
        notice: shrink_notice(is_raw, width, height, stats.full_width, stats.full_height),
        lens_profile,
        lens_profile_reason: lens_why.as_ref().map(lens::Why::text),
        lens_profile_kind: lens_why.as_ref().map(lens::Why::kind),
        lens_on,
    })
}

/// The line for a non-raw that was shrunk to fit the GPU's texture limit, which
/// is the case when the texture is smaller than the file (a raw's is half of
/// the sensor's by design). None otherwise.
fn shrink_notice(is_raw: bool, w: u32, h: u32, full_w: u32, full_h: u32) -> Option<String> {
    (!is_raw && (w, h) != (full_w, full_h)).then(|| format!("shown at {} px, the GPU limit", w.max(h)))
}

/// The Develop view's shape, from an open's stats: the display aspect and the
/// full size in display orientation. The front end needs the DISPLAY aspect to
/// map a pointer position inside the letterboxed viewport (the crop tool's
/// drag), and `w`/`h` are sensor-space — a quarter-turn in EXIF means they are
/// the wrong way round. Reported for zero user quarter-turns; the UI swaps it for
/// odd ones, the same rule `Viewport::render` uses.
///
/// Returns `(display aspect, full width, full height)`.
fn display_shape(w: u32, h: u32, full_w: u32, full_h: u32, orientation: u32) -> (f32, u32, u32) {
    if matches!(orientation, 5 | 6 | 7 | 8) {
        (h as f32 / w as f32, full_h, full_w)
    } else {
        (w as f32 / h as f32, full_w, full_h)
    }
}

/// The Basic panel's edit state, in UI units (mostly -100..100). Serde default
/// means the front end can send only the fields it changed — and that stored
/// edits stay readable when new sliders are added (they're JSON in the
/// catalog, not columns, for exactly that reason). A key the struct has no
/// field for is ignored when a stored edit loads.
#[derive(serde::Deserialize, serde::Serialize, Clone, Default)]
#[serde(default)]
pub(crate) struct DevelopEdit {
    exposure: f32, // EV, -5..5
    contrast: f32, // -100..100
    temp: f32,
    tint: f32,
    highlights: f32,
    shadows: f32,
    whites: f32,
    blacks: f32,
    texture: f32,
    clarity: f32,
    dehaze: f32,
    encrisp: f32, // adaptive, per-patch dehaze (dark-channel-prior-style)
    vibrance: f32,
    saturation: f32,
    curve_highlights: f32,
    curve_lights: f32,
    curve_darks: f32,
    curve_shadows: f32,
    vignette_amount: f32,
    vignette_midpoint: f32,
    vignette_feather: f32,
    vignette_roundness: f32,
    // ---- Colour mixer (HSL, #79): Lightroom's own units, -100..100, 0 = off. Hue shifts, Saturation and Luminance scale, per colour band.
    hsl_hue_red: f32,
    hsl_hue_orange: f32,
    hsl_hue_yellow: f32,
    hsl_hue_green: f32,
    hsl_hue_aqua: f32,
    hsl_hue_blue: f32,
    hsl_hue_purple: f32,
    hsl_hue_magenta: f32,
    hsl_sat_red: f32,
    hsl_sat_orange: f32,
    hsl_sat_yellow: f32,
    hsl_sat_green: f32,
    hsl_sat_aqua: f32,
    hsl_sat_blue: f32,
    hsl_sat_purple: f32,
    hsl_sat_magenta: f32,
    hsl_lum_red: f32,
    hsl_lum_orange: f32,
    hsl_lum_yellow: f32,
    hsl_lum_green: f32,
    hsl_lum_aqua: f32,
    hsl_lum_blue: f32,
    hsl_lum_purple: f32,
    hsl_lum_magenta: f32,
    // ---- Colour grading (#79), Lightroom's units: a wheel is a Hue (0..360), a Saturation (0..100) and a Luminance (-100..100); 0 = off.
    grading_shadows_hue: f32,
    grading_shadows_sat: f32,
    grading_shadows_lum: f32,
    grading_midtones_hue: f32,
    grading_midtones_sat: f32,
    grading_midtones_lum: f32,
    grading_highlights_hue: f32,
    grading_highlights_sat: f32,
    grading_highlights_lum: f32,
    grading_global_hue: f32,
    grading_global_sat: f32,
    grading_global_lum: f32,
    /// 0..100: how much the shadow, midtone and highlight ranges overlap. `None` (every edit stored before) means Lightroom's default, 50.
    grading_blending: Option<f32>,
    /// -100..100: moves the boundary between the ranges toward the shadows or the highlights.
    grading_balance: f32,
    // ---- Sharpening (Lightroom's units) ---------------------------------
    /// 0..150. `None` — every edit stored before sharpening existed — means
    /// the default for the file: 40 for a raw, as Lightroom applies, and 0 for
    /// a JPEG/TIFF/PNG, which was sharpened by whatever made it.
    sharpen_amount: Option<f32>,
    /// Photosites, 0.5..3.0; `None` means 1.0.
    sharpen_radius: Option<f32>,
    /// 0..100: 0 sharpens everywhere, 100 only the strongest edges.
    sharpen_masking: f32,
    // ---- Noise reduction (Lightroom's units) ----------------------------
    /// 0..100, edge-preserving smoothing of brightness. 0 by default, as in
    /// Lightroom.
    noise_luminance: f32,
    /// 0..100, smoothing of colour speckle. `None` means the default for the
    /// file: 25 for a raw, as Lightroom applies, 0 for a JPEG/TIFF/PNG.
    noise_color: Option<f32>,
    // ---- Geometry -------------------------------------------------------
    // The crop travels as four **insets** — the fraction trimmed off each edge
    // of the display-oriented frame — rather than an origin+size rect, because
    // every inset defaults to 0.0 and `#[serde(default)]` then means "no crop"
    // for free. An origin+size rect would default to a zero-area crop and every
    // stored edit written before today would open as a black frame.
    crop_left: f32,   // 0..1
    crop_top: f32,    // 0..1
    crop_right: f32,  // 0..1
    crop_bottom: f32, // 0..1
    straighten: f32,  // degrees, -45..45
    flip_h: bool,
    flip_v: bool,
    /// Extra quarter-turns the user asked for, on top of the EXIF orientation:
    /// 0..3, clockwise.
    rotate_quarters: i32,
    /// The colour profile this photo was last developed with (#124), e.g.
    /// "Camera neutral" or an Adobe `.dcp` name. `None` means the default
    /// profile (Adobe Standard when installed, else the camera's own matrix;
    /// `storylight_pipeline::color::DEFAULT_PROFILE`), which is also what every
    /// edit stored before this field existed deserializes to.
    ///
    /// It rides in the develop-edit blob rather than a `photos` column because
    /// that is additive (no migration) and reaches the XMP sidecar for free —
    /// a column would need the v6 `_edited` trigger rebuilt. It is NOT a
    /// pipeline parameter: `apply_edit` ignores it, because a profile is
    /// applied inside the demosaic and changing one re-decodes the file.
    profile: Option<String>,
    /// Whether this photo's lens correction (#604) is on: the photo's own choice (#688). `None` follows the
    /// setting "Apply lens corrections to new photos"; a photo's first stored edit writes the setting's value
    /// here (catalog `lens_snapshot`). Like `profile`, `apply_edit` ignores it: the correction is a lens
    /// profile given to the viewport on load, not a slider.
    lens_correction: Option<bool>,
    /// Local adjustments (#147): masks, each a selection and a set of local sliders. They ride in
    /// the edit like every other setting (a JSON field with a default, so no schema change), and
    /// reach the pipeline through `apply_edit`.
    masks: Vec<MaskEdit>,
    /// Remove (#913): the photo's spots, an ordered list of circles and brush strokes in fractions of the picture
    /// (`storylight_vision::removals::Spot`'s JSON, kept to six decimals; `commands::remove`). A JSON field with a default, so
    /// no schema change and an older edit or sidecar, which has no key, reads as no spots. The pipeline does not read it yet (the
    /// fills are the next slice); a copy, a paste and a vibe leave it out (the spots belong to this photo's pixels).
    removals: Vec<serde_json::Value>,
    /// Trained denoise (#933): this photo's raw is denoised by the trained model (`deep_worker`; the result is kept in the deep cache and shown
    /// in Develop and used by the export). Off by default, and only a person turns it on (a checkbox, or the paste group of the same name):
    /// Auto, a vibe and a look match never set or carry it. A JSON field with a default, so no schema change and every edit stored before reads as off.
    /// The pipeline's `apply_edit` ignores it: it decides what is cached, not what a slider does.
    trained_denoise: bool,
    /// Trained denoise Amount (#1067), 0 to 100: how much of the cleaned picture is mixed into the plain one. Unset reads as 50. Only meaningful
    /// while `trained_denoise` is on; the cleaned picture is the same whatever Amount is (the cache never sees it). A vibe, a look match and Auto
    /// never carry it, like the switch.
    trained_denoise_amount: Option<f32>,
    /// What Auto (#71) proposed for this photo and the strength it was applied at: the full-strength values of its
    /// eight sliders, so the strength can be changed later and the screen can say "edited" once any of them was moved by
    /// hand. Written by Auto in the same change as the sliders, carried back unchanged by every save of the edit,
    /// cleared by Reset. Not a slider: `apply_edit` ignores it, a copy, a paste and a vibe leave it out, and the
    /// sidecar has no key for it.
    auto: Option<AutoEdit>,
    /// The art filter the photo has on (#1144), laid over the settings above where they are drawn (`art_filters::composed`)
    /// and never written into them. A JSON field with a default, so no schema change.
    #[serde(deserialize_with = "art_filters::read")]
    art_filter: Option<art_filters::ArtFilterEdit>,
}

/// Auto's proposal for one photo (#71). `proposed` is `{ setting: value }` in Develop's units at full strength;
/// `strength` is the percent (0..100) the sliders were last set at: each slider is the proposal scaled from neutral (0),
/// rounded as the slider rounds (`commands::auto::applied`).
#[derive(serde::Deserialize, serde::Serialize, Clone, PartialEq, Debug)]
#[serde(default)]
pub(crate) struct AutoEdit {
    pub proposed: std::collections::BTreeMap<String, f64>,
    pub strength: f64,
    /// Auto WB (#739), on a frame the gate took and only then: the as-shot light and the Temp put at `strength` (the pull is scaled in mired, not
    /// like the other sliders, so the Temp at another strength is found from `shot_k`, and "edited" compares the Temp with `temp`).
    pub wb: Option<AutoWb>,
}

/// What Auto WB did to a frame: the as-shot light (K) it started from, the grey-world light it blended and the light it went to, and the Temp (Develop's units) it
/// put (#1069). A record from before the blend (#739's pull toward 3200 K) has only `shot_k` and `temp`: [`AutoWb::target_k`] gives the light that pull went to.
#[derive(serde::Deserialize, serde::Serialize, Clone, PartialEq, Debug, Default)]
#[serde(default)]
pub(crate) struct AutoWb {
    pub shot_k: f64,
    pub temp: f64,
    pub grey_k: f64,
    pub target_k: f64,
    /// The light the blend asked for, before the 60 mired limit held it (equal to `target_k` when the limit did not).
    pub asked_k: f64,
    pub clamped: bool,
}

impl AutoWb {
    /// The light the move goes to: the record's own, or for a #739 record (no `target_k`) the light a quarter of the way in mired from as shot to 3200 K.
    pub(crate) fn target_k(&self) -> f32 {
        if self.target_k > 0.0 {
            return self.target_k as f32;
        }
        let m0 = 1.0e6 / self.shot_k.max(1.0);
        (1.0e6 / (m0 + 0.25 * (1.0e6 / 3200.0 - m0))) as f32
    }
}

impl Default for AutoEdit {
    fn default() -> Self {
        AutoEdit { proposed: std::collections::BTreeMap::new(), strength: 100.0, wb: None }
    }
}

/// One mask of an edit, in UI units (percent for the range and Amount, the sliders' own units for
/// the local sliders). `storylight_pipeline::masks` is its pipeline form.
#[derive(serde::Deserialize, serde::Serialize, Clone)]
#[serde(default)]
pub(crate) struct MaskEdit {
    /// A stable id, so the UI and Claude can name one mask among several.
    id: String,
    name: String,
    invert: bool,
    /// 0..100.
    amount: f32,
    /// The eye (#853): off, the mask's ADJUSTMENTS are not applied, but its selection is still worked out, so another mask that reads it
    /// (#150) and the red overlay still see what it picks. On unless an edit says otherwise.
    enabled: bool,
    /// What an AI mask was made of ("sky", "plants", ...; empty for a mask made by hand or before this field): the Masks panel offers
    /// Precise edges (#860) on a sky mask.
    group: String,
    /// A sky mask's first choice (#862): "clear" (the sky without the clouds at full strength, today's colour-keyed one; also an empty value) or
    /// "whole" (everything above the land, clouds and haze at full strength).
    sky_mode: String,
    /// A sky mask whose edges are the closed-form matting ones (Precise edges, #860) rather than the colour-keyed ones.
    precise: bool,
    /// The stored raster of each selection of this sky mask made so far, by `clear`, `clear+precise`, `whole`, `whole+precise`: turning a choice
    /// on again swaps the mask's raster for the stored one, so it costs nothing after the first time.
    rasters: std::collections::BTreeMap<String, String>,
    components: Vec<ComponentEdit>,
    local: LocalEdit,
}

impl Default for MaskEdit {
    fn default() -> Self {
        MaskEdit { id: String::new(), name: String::new(), invert: false, amount: 100.0, enabled: true, group: String::new(), sky_mode: String::new(), precise: false, rasters: Default::default(), components: Vec::new(), local: LocalEdit::default() }
    }
}

#[derive(serde::Deserialize, serde::Serialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub(crate) enum OpEdit {
    #[default]
    Add,
    Subtract,
    Intersect,
}

#[derive(serde::Deserialize, serde::Serialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub(crate) enum KindEdit {
    /// By the pixel's luminance (the range in `lo`..`hi`, percent).
    #[default]
    Luminance,
    /// By colour: hue within `width` degrees of `hue`, easing off over `feather` more, ignoring
    /// colours less saturated than `min_sat` percent.
    Hue,
    /// A linear gradient from (`x0`, `y0`), full, to (`x1`, `y1`), nothing (percent of the picture).
    Linear,
    /// An ellipse at (`cx`, `cy`) with radii `rx`, `ry` (percent of the picture's height), easing off over
    /// the outer `radial_feather` percent of its radius.
    Radial,
    /// A closed polygon of `points` (percent of the picture), easing in over the inner `polygon_feather` percent of the picture's shorter side (#936).
    Polygon,
    /// A raster a model made (sky, plants, the subject...): the catalog's `mask_rasters` row `raster`.
    Raster,
    /// Another mask of the same edit (#150): the mask whose id is `mask`. Stored by id, never by name or place.
    Mask,
}

#[derive(serde::Deserialize, serde::Serialize, Clone)]
#[serde(default)]
pub(crate) struct ComponentEdit {
    op: OpEdit,
    invert: bool,
    kind: KindEdit,
    /// Percent of the luminance range, 0..100.
    lo: f32,
    lo_feather: f32,
    hi: f32,
    hi_feather: f32,
    /// A hue range: the centre hue in degrees (0..360), the half-width and the soft edge in degrees
    /// (0..180), and the saturation below which a colour is left out (percent).
    hue: f32,
    width: f32,
    feather: f32,
    min_sat: f32,
    /// A linear gradient's two points and a radial gradient's centre and radii, in percent of the picture
    /// (the radii of its height) in its own space: the oriented, uncropped image.
    x0: f32,
    y0: f32,
    x1: f32,
    y1: f32,
    cx: f32,
    cy: f32,
    rx: f32,
    ry: f32,
    radial_feather: f32,
    /// A radial's turn about its centre, degrees clockwise (#936).
    angle: f32,
    /// A polygon's points, [x, y] in percent of the picture (width across, height down), in order, closed from the last to the first (#936).
    points: Vec<[f32; 2]>,
    /// A polygon's soft edge: percent of the picture's shorter side, easing in from the edge.
    polygon_feather: f32,
    /// A raster mask's raster: its id in the catalog (`Catalog::mask_raster_get`).
    raster: String,
    /// A mask-reference component's target: the `id` of another mask of the edit (#150).
    mask: String,
}

impl Default for ComponentEdit {
    fn default() -> Self {
        ComponentEdit {
            op: OpEdit::Add,
            invert: false,
            kind: KindEdit::Luminance,
            lo: 0.0,
            lo_feather: 0.0,
            hi: 100.0,
            hi_feather: 0.0,
            hue: 0.0,
            width: 30.0,
            feather: 15.0,
            min_sat: 15.0,
            x0: 50.0,
            y0: 20.0,
            x1: 50.0,
            y1: 60.0,
            cx: 50.0,
            cy: 50.0,
            rx: 30.0,
            ry: 30.0,
            radial_feather: 50.0,
            angle: 0.0,
            points: Vec::new(),
            polygon_feather: 0.0,
            raster: String::new(),
            mask: String::new(),
        }
    }
}

/// A mask's local sliders, in the units of the global ones (Exposure in EV, the rest -100..100).
#[derive(serde::Deserialize, serde::Serialize, Clone, Default)]
#[serde(default)]
pub(crate) struct LocalEdit {
    exposure: f32,
    contrast: f32,
    highlights: f32,
    shadows: f32,
    whites: f32,
    blacks: f32,
    temp: f32,
    tint: f32,
    saturation: f32,
    vibrance: f32,
    texture: f32,
    clarity: f32,
    /// Smooth (#907): 0..100, how much of the mask's creases and broad ridges is flattened.
    smooth: f32,
    /// Hue (#938): -180..180 degrees the selected pixels' hue is turned in OKLCH, times the mask's alpha. 0 when an edit has none.
    hue: f32,
}

impl MaskEdit {
    /// The mask as the pipeline takes it, with no raster on any layer.
    fn to_pipeline(&self) -> storylight_pipeline::masks::Mask {
        self.to_pipeline_with(&[])
    }

    /// The mask as the pipeline takes it; a raster component reads the layer its raster id is at in
    /// `layers` ([`raster_layers`]), or selects nothing when it is on none.
    fn to_pipeline_with(&self, layers: &[String]) -> storylight_pipeline::masks::Mask {
        self.to_pipeline_in(layers, &[])
    }

    /// [`MaskEdit::to_pipeline_with`] where a mask-reference component finds its target among `ids`, the ids of the edit's masks in
    /// their order (#150): the place in the list is worked out here, from the id, every time the edit is read, and is never stored. An
    /// id that is empty or not in `ids` names nothing.
    fn to_pipeline_in(&self, layers: &[String], ids: &[String]) -> storylight_pipeline::masks::Mask {
        use storylight_pipeline::masks as m;
        let pct = |x: f32| (x / 100.0).clamp(0.0, 1.0);
        let n = |x: f32| (x / 100.0).clamp(-1.0, 1.0);
        let l = &self.local;
        // the polygons' points, one run after another (#936); a Polygon component names its run
        let mut pool: Vec<[f32; 2]> = Vec::new();
        let mut runs: Vec<(u32, u32)> = Vec::new();
        for c in &self.components {
            if c.kind == KindEdit::Polygon {
                runs.push((pool.len() as u32, c.points.len() as u32));
                pool.extend(c.points.iter().map(|p| [(p[0] / 100.0).clamp(0.0, 1.0), (p[1] / 100.0).clamp(0.0, 1.0)]));
            } else {
                runs.push((0, 0));
            }
        }
        let mut mask = m::Mask {
            points: pool,
            invert: self.invert,
            amount: pct(self.amount),
            components: self
                .components
                .iter()
                .enumerate()
                .map(|(ci, c)| m::Component {
                    op: match c.op {
                        OpEdit::Add => m::Op::Add,
                        OpEdit::Subtract => m::Op::Subtract,
                        OpEdit::Intersect => m::Op::Intersect,
                    },
                    invert: c.invert,
                    kind: match c.kind {
                        KindEdit::Luminance => m::Kind::Luminance { lo: pct(c.lo), lo_feather: pct(c.lo_feather), hi: pct(c.hi), hi_feather: pct(c.hi_feather) },
                        KindEdit::Linear => m::Kind::Linear { x0: c.x0 / 100.0, y0: c.y0 / 100.0, x1: c.x1 / 100.0, y1: c.y1 / 100.0 },
                        KindEdit::Radial => m::Kind::Radial { cx: c.cx / 100.0, cy: c.cy / 100.0, rx: (c.rx / 100.0).max(0.001), ry: (c.ry / 100.0).max(0.001), feather: pct(c.radial_feather), angle: c.angle },
                        KindEdit::Polygon => m::Kind::Polygon { start: runs[ci].0, count: runs[ci].1, feather: pct(c.polygon_feather) },
                        KindEdit::Hue => m::Kind::Hue { center: c.hue.rem_euclid(360.0), width: c.width.clamp(0.0, 180.0), feather: c.feather.clamp(0.0, 180.0), min_sat: pct(c.min_sat) },
                        KindEdit::Raster => m::Kind::Raster { layer: layers.iter().position(|id| *id == c.raster).map_or(u32::MAX, |i| i as u32) },
                        KindEdit::Mask => m::Kind::Mask { target: if c.mask.is_empty() { m::NO_MASK } else { ids.iter().position(|id| *id == c.mask).map_or(m::NO_MASK, |i| i as u32) } },
                    },
                })
                .collect(),
            local: m::Local {
                exposure: l.exposure.clamp(-5.0, 5.0),
                contrast: n(l.contrast),
                highlights: n(l.highlights),
                shadows: n(l.shadows),
                whites: n(l.whites),
                blacks: n(l.blacks),
                temp: n(l.temp),
                tint: n(l.tint),
                saturation: n(l.saturation),
                vibrance: n(l.vibrance),
                texture: (l.texture / 100.0).clamp(-1.0, storylight_pipeline::TEXTURE_MAX),
                clarity: n(l.clarity),
                smooth: (l.smooth / 100.0).clamp(0.0, 1.0),
                hue: if l.hue.is_finite() { l.hue.clamp(-180.0, 180.0) } else { 0.0 },
            },
        };
        // a mask with its eye shut adds nothing: its sliders are zero in the render (zero is exactly "nothing", the tests of #147), while
        // its selection (the components, Invert, Amount) is as it was, for the masks that read it and the overlay
        if !self.enabled {
            mask.local = m::Local::default();
        }
        mask
    }
}

/// The ONE check of the mask limits (#934): a photo has at most [`storylight_pipeline::masks::MAX_MASKS`] masks and a mask at most
/// [`storylight_pipeline::masks::MAX_COMPONENTS`] components. Over either, the edit is refused by name and nothing is stored: the render
/// never drops the rest (it used to, silently). The command registry runs it for every way an edit gets written (the Develop screen, the
/// MCP, the shell relay), so no caller keeps a copy of the numbers.
pub(crate) fn mask_limit_problem(masks: &[MaskEdit]) -> Option<String> {
    let (max_masks, max_comps) = (storylight_pipeline::masks::MAX_MASKS, storylight_pipeline::masks::MAX_COMPONENTS);
    if masks.len() > max_masks {
        return Some(format!("a photo has {} masks; at most {max_masks}; delete one first", masks.len()));
    }
    // #938: Hue is a turn of -180..180 degrees; outside that is refused by name (the edit changes nothing), not clamped
    for (i, m) in masks.iter().enumerate() {
        if !m.local.hue.is_finite() || m.local.hue.abs() > 180.0 {
            let label = if m.name.trim().is_empty() { format!("mask {}", i + 1) } else { format!("mask '{}'", m.name.trim()) };
            return Some(format!("{label} has a Hue of {}; Hue is -180 to 180 degrees", m.local.hue));
        }
    }
    for (i, m) in masks.iter().enumerate() {
        if m.components.len() > max_comps {
            let label = if m.name.trim().is_empty() { format!("mask {}", i + 1) } else { format!("mask '{}'", m.name.trim()) };
            return Some(format!("{label} has {} components; at most {max_comps}; flatten the mask to combine them (flatten: \"{}\")", m.components.len(), m.id));
        }
    }
    for (i, m) in masks.iter().enumerate() {
        let label = if m.name.trim().is_empty() { format!("mask {}", i + 1) } else { format!("mask '{}'", m.name.trim()) };
        for c in m.components.iter().filter(|c| c.kind == KindEdit::Polygon) {
            if c.points.len() < 3 {
                return Some(format!("{label} has a polygon of {} point(s); at least 3 (it is closed from the last point to the first)", c.points.len()));
            }
            if c.points.len() > storylight_pipeline::masks::MAX_POLYGON_POINTS {
                return Some(format!("{label} has a polygon of {} points; at most {}", c.points.len(), storylight_pipeline::masks::MAX_POLYGON_POINTS));
            }
        }
    }
    let total: usize = masks.iter().map(|m| m.components.iter().filter(|c| c.kind == KindEdit::Polygon).map(|c| c.points.len()).sum::<usize>()).sum();
    if total > storylight_pipeline::masks::POLY_POOL_POINTS {
        return Some(format!("the photo's polygons have {total} points in all; at most {}", storylight_pipeline::masks::POLY_POOL_POINTS));
    }
    None
}

/// What is wrong with the references between an edit's masks (#150), or None: a mask-reference component with no mask chosen, one whose
/// target is not in the edit (a mask that was deleted while another still used it), one that names its own mask, and a cycle. The
/// message names the masks (their names, or `mask N` when a mask has none), so a person or Claude can see which one to fix. A mask's
/// id is what a reference stores, so two masks with the same non-empty id would make a reference ambiguous: that is refused too.
pub(crate) fn mask_reference_problem(masks: &[MaskEdit]) -> Option<String> {
    let label = |i: usize| if masks[i].name.trim().is_empty() { format!("mask {}", i + 1) } else { format!("'{}'", masks[i].name.trim()) };
    for (i, m) in masks.iter().enumerate() {
        if !m.id.is_empty() && masks[..i].iter().any(|o| o.id == m.id) {
            return Some(format!("{} has the same id as another mask, so a reference to it would be ambiguous", label(i)));
        }
    }
    // the references of each mask, by place in the list
    let mut edges: Vec<Vec<usize>> = vec![Vec::new(); masks.len()];
    for (i, m) in masks.iter().enumerate() {
        for c in m.components.iter().filter(|c| c.kind == KindEdit::Mask) {
            if c.mask.is_empty() {
                return Some(format!("{} has an 'Another mask' range with no mask chosen", label(i)));
            }
            match masks.iter().position(|o| o.id == c.mask) {
                None => return Some(format!("{} uses a mask that is not in this edit (it was deleted while {} still used it)", label(i), label(i))),
                Some(t) if t == i => return Some(format!("{} would use itself", label(i))),
                Some(t) => edges[i].push(t),
            }
        }
    }
    // a cycle: a depth-first walk, with the path kept so the message can name it
    fn walk(i: usize, edges: &[Vec<usize>], state: &mut [u8], path: &mut Vec<usize>) -> Option<Vec<usize>> {
        state[i] = 1;
        path.push(i);
        for &t in &edges[i] {
            if state[t] == 1 {
                let from = path.iter().position(|&p| p == t).unwrap_or(0);
                let mut ring = path[from..].to_vec();
                ring.push(t);
                return Some(ring);
            }
            if state[t] == 0 {
                if let Some(r) = walk(t, edges, state, path) {
                    return Some(r);
                }
            }
        }
        path.pop();
        state[i] = 2;
        None
    }
    let mut state = vec![0u8; masks.len()];
    for i in 0..masks.len() {
        if state[i] == 0 {
            if let Some(ring) = walk(i, &edges, &mut state, &mut Vec::new()) {
                let names: Vec<String> = ring.iter().map(|&p| label(p)).collect();
                return Some(format!("{} would use itself through the others ({})", label(ring[0]), names.join(" -> ")));
            }
        }
    }
    None
}

/// The rasters the masks of an edit use, in the order they first appear: layer `i` of the viewport's
/// rasters holds the raster with id `result[i]`. At most [`storylight_pipeline::masks::MAX_RASTERS`].
fn raster_layers(masks: &[MaskEdit]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    // every mask and component: the registry refuses an edit past the limits (`mask_limit_problem`), so nothing is cut here
    for m in masks.iter() {
        for c in m.components.iter() {
            if c.kind == KindEdit::Raster && !c.raster.is_empty() && !out.contains(&c.raster) && out.len() < storylight_pipeline::masks::MAX_RASTERS {
                out.push(c.raster.clone());
            }
        }
    }
    out
}

/// Put the rasters of `layers` on the viewport from the catalog, those not already there. A raster the
/// catalog does not have leaves its layer empty (the mask selects nothing).
fn sync_mask_rasters(v: &mut Viewport, layers: &[String], cat: &storylight_catalog::Catalog) {
    sync_mask_rasters_with(v, layers, |id| match cat.mask_raster_get(id) {
        Ok(Some(r)) => Some((r.w, r.h, r.alpha)),
        Ok(None) => {
            applog::warn("mask-raster", &format!("mask raster {id} is not in the catalog"));
            None
        }
        Err(e) => {
            applog::warn("mask-raster", &format!("mask raster {id}: {e}"));
            None
        }
    });
}

fn sync_mask_rasters_with(v: &mut Viewport, layers: &[String], get: impl Fn(&str) -> Option<(u32, u32, Vec<u8>)>) {
    for (i, id) in layers.iter().enumerate() {
        if v.mask_raster_tag(i) == id {
            continue;
        }
        if let Some((w, h, alpha)) = get(id) {
            v.set_mask_raster(i, id, w, h, &alpha);
        }
    }
}

/// Capture sharpening a raw gets when its edit doesn't say: Lightroom's
/// default Amount for raws. `ui/develop.js` shows the same number as the
/// Amount slider's default for a raw (`is_raw` in the open reply).
const DEFAULT_RAW_SHARPEN: f32 = 40.0;

/// Colour noise reduction a raw gets when its edit doesn't say: Lightroom's
/// default for raws. `ui/develop.js` shows the same number
/// (`RAW_COLOR_NR_DEFAULT`).
const DEFAULT_RAW_COLOR_NR: f32 = 25.0;

/// A Detail value an edit means for a file: its own if it has one, else
/// `raw_default` for a raw and 0 for anything else — which was sharpened and
/// noise-reduced by whatever made it.
fn per_file(value: Option<f32>, raw_default: f32, is_raw: bool) -> f32 {
    value.unwrap_or(if is_raw { raw_default } else { 0.0 })
}

/// The sharpening Amount (Lightroom's 0..150) an edit means for a file.
fn sharpen_amount_for(edit: &DevelopEdit, is_raw: bool) -> f32 {
    per_file(edit.sharpen_amount, DEFAULT_RAW_SHARPEN, is_raw).clamp(0.0, 150.0)
}

/// The colour noise reduction (0..100) an edit means for a file.
fn noise_color_for(edit: &DevelopEdit, is_raw: bool) -> f32 {
    per_file(edit.noise_color, DEFAULT_RAW_COLOR_NR, is_raw).clamp(0.0, 100.0)
}

/// The colour mixer and the colour grading of an edit onto the pipeline params (#79): Lightroom's values over 100, the wheels' hue in degrees; the
/// bands in Lightroom's order (red, orange, yellow, green, aqua, blue, purple, magenta), the wheels as shadows, midtones, highlights, global.
fn apply_colour_edit(p: &mut storylight_pipeline::PipelineParams, edit: &DevelopEdit) {
    let n = |x: f32| x / 100.0;
    p.hsl_hue = [edit.hsl_hue_red, edit.hsl_hue_orange, edit.hsl_hue_yellow, edit.hsl_hue_green, edit.hsl_hue_aqua, edit.hsl_hue_blue, edit.hsl_hue_purple, edit.hsl_hue_magenta].map(n);
    p.hsl_sat = [edit.hsl_sat_red, edit.hsl_sat_orange, edit.hsl_sat_yellow, edit.hsl_sat_green, edit.hsl_sat_aqua, edit.hsl_sat_blue, edit.hsl_sat_purple, edit.hsl_sat_magenta].map(n);
    p.hsl_lum = [edit.hsl_lum_red, edit.hsl_lum_orange, edit.hsl_lum_yellow, edit.hsl_lum_green, edit.hsl_lum_aqua, edit.hsl_lum_blue, edit.hsl_lum_purple, edit.hsl_lum_magenta].map(n);
    p.grading_hue = [edit.grading_shadows_hue, edit.grading_midtones_hue, edit.grading_highlights_hue, edit.grading_global_hue];
    p.grading_sat = [edit.grading_shadows_sat, edit.grading_midtones_sat, edit.grading_highlights_sat, edit.grading_global_sat].map(n);
    p.grading_lum = [edit.grading_shadows_lum, edit.grading_midtones_lum, edit.grading_highlights_lum, edit.grading_global_lum].map(n);
    p.grading_blending = edit.grading_blending.unwrap_or(50.0).clamp(0.0, 100.0) / 100.0;
    p.grading_balance = n(edit.grading_balance);
}

/// Map a UI-unit edit onto the viewport's pipeline params. Shared by the
/// per-slider `set_params` and the stored-edit path in `open_image`.
fn apply_edit(v: &mut Viewport, edit: &DevelopEdit) {
    // the photo's art filter goes on here, so Develop, exports and tiles draw the same picture (#1144)
    let composed = art_filters::composed(edit);
    let edit = &*composed;
    let n = |x: f32| x / 100.0; // -100..100 slider -> -1..1
    v.params.exposure_ev = edit.exposure;
    v.params.contrast = n(edit.contrast);
    v.params.temp = n(edit.temp);
    v.params.tint = n(edit.tint);
    v.params.highlights = n(edit.highlights);
    v.params.shadows = n(edit.shadows);
    v.params.whites = n(edit.whites);
    v.params.blacks = n(edit.blacks);
    v.params.texture = n(edit.texture);
    v.params.clarity = n(edit.clarity);
    v.params.dehaze = n(edit.dehaze);
    v.params.dehaze_adaptive = n(edit.encrisp);
    v.params.vibrance = n(edit.vibrance);
    v.params.saturation = n(edit.saturation);
    v.params.curve_highlights = n(edit.curve_highlights);
    v.params.curve_lights = n(edit.curve_lights);
    v.params.curve_darks = n(edit.curve_darks);
    v.params.curve_shadows = n(edit.curve_shadows);
    v.params.vignette_amount = n(edit.vignette_amount);
    v.params.vignette_midpoint = edit.vignette_midpoint / 100.0;
    v.params.vignette_feather = edit.vignette_feather / 100.0;
    v.params.vignette_roundness = n(edit.vignette_roundness);
    v.params.sharpen_amount = sharpen_amount_for(edit, v.is_raw()) / 100.0;
    v.params.sharpen_radius = edit.sharpen_radius.unwrap_or(1.0).clamp(0.5, 3.0);
    v.params.sharpen_masking = edit.sharpen_masking.clamp(0.0, 100.0) / 100.0;
    v.params.noise_luminance = edit.noise_luminance.clamp(0.0, 100.0) / 100.0;
    v.params.noise_color = noise_color_for(edit, v.is_raw()) / 100.0;
    v.params.deep_amount = edit.trained_denoise_amount.unwrap_or(50.0).clamp(0.0, 100.0) / 100.0; // #1067
    apply_colour_edit(&mut v.params, edit);
    // Insets -> origin+size, clamped so a nonsense pair (left+right >= 1) can
    // never produce a zero or negative extent the shader would divide by.
    let l = edit.crop_left.clamp(0.0, 0.9);
    let t = edit.crop_top.clamp(0.0, 0.9);
    let r = edit.crop_right.clamp(0.0, 0.9);
    let b = edit.crop_bottom.clamp(0.0, 0.9);
    v.params.crop_x = l;
    v.params.crop_y = t;
    v.params.crop_w = (1.0 - l - r).max(0.05);
    v.params.crop_h = (1.0 - t - b).max(0.05);
    v.params.straighten = edit.straighten.clamp(-45.0, 45.0);
    v.params.rotate_quarters = edit.rotate_quarters;
    v.params.flip_h = edit.flip_h;
    v.params.flip_v = edit.flip_v;
    let layers = raster_layers(&edit.masks);
    let mask_ids: Vec<String> = edit.masks.iter().take(storylight_pipeline::masks::MAX_MASKS).map(|m| m.id.clone()).collect();
    v.masks = edit.masks.iter().take(storylight_pipeline::masks::MAX_MASKS).map(|m| m.to_pipeline_in(&layers, &mask_ids)).collect();
    if !layers.is_empty() {
        if let Some(cat) = CATALOG.get() {
            sync_mask_rasters(v, &layers, cat);
        }
    }
}

/// Answered when the newest edit is on screen full size (the working sign, #1170); `false` if the card never drew it.
#[tauri::command]
async fn develop_settled(app: tauri::AppHandle) -> Result<bool, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.state::<AppState>().render.send(render::Msg::Settled(tx));
    render::await_reply("develop_settled", rx).await
}

/// A slider edit, rendered on the render thread. Answers once the frame is
/// drawn, with how long the render thread spent on it; the UI keeps one in
/// flight and sends the latest when it returns (`pushDevelop`).
#[tauri::command]
async fn set_params(app: tauri::AppHandle, edit: DevelopEdit, slider: Option<String>, spans: Option<frame_spans::PageSpans>, moved: Option<slider_timing::Moved>) -> Result<RenderResult, String> {
    develop_input::note(); // #933: a deep-denoise tile starts no sooner than 500 ms after this
    let started = std::time::Instant::now();
    // #920: the page's account of the frame before (its slider-to-call time and round trip), counted with this frame's own stages
    if let Some(p) = spans.filter(|p| p.input_ms.is_finite() && p.rt_ms.is_finite() && p.handler_ms.is_finite()) {
        frame_spans::spans().record_page(&p);
    }
    let (tx, rx) = tokio::sync::oneshot::channel();
    let sent = std::time::Instant::now();
    let slider = slider.filter(|s| !s.is_empty() && s.len() <= 32).unwrap_or_else(|| "other".into());
    fills_job::sync_open(&edit.removals);
    let held = moved.as_ref().is_some_and(|m| m.held);
    if let Some(m) = moved.filter(|m| m.age_ms.is_finite()) {
        slider_timing::sent(&slider, m.age_ms, m.skipped); // #1170
    }
    app.state::<AppState>().render.send(render::Msg::Params { edit, reply: tx, sent, slider, held });
    let pre_ms = sent.saturating_duration_since(started).as_secs_f32() * 1000.0;
    let latency_ms = render::await_reply("set_params", rx).await?;
    let wake_ms = frame_spans::since_reply_ms();
    let handler_ms = started.elapsed().as_secs_f32() * 1000.0;
    frame_spans::spans().record_command(pre_ms, wake_ms, handler_ms);
    Ok(RenderResult { latency_ms, handler_ms })
}

/// Turn the open photo's lens correction on or off (#688): the viewport corrects with the photo's lens profile or
/// not. Only the picture changes here; the choice is saved with the edit (`lens_correction`) by the Develop screen.
/// The answer is the photo's profile as `load_image` gives it, so the line under the checkbox can follow the database
/// arriving (#1109).
#[tauri::command]
async fn set_lens_correction(app: tauri::AppHandle, path: String, on: bool) -> Result<LensAnswer, String> {
    let cat = app.state::<CatalogState>().0.clone();
    let matched = tokio::task::spawn_blocking(move || {
        if on {
            lens::fetch_if_needed(&cat);
        }
        lens::explain(&cat, &path)
    })
    .await
    .map_err(|e| e.to_string())?;
    app.state::<AppState>().render.send(render::Msg::Lens { lens: matched.as_ref().ok().filter(|_| on).map(|(profile, _)| *profile) });
    let why = matched.as_ref().err();
    Ok(LensAnswer { lens_profile_reason: why.map(lens::Why::text), lens_profile_kind: why.map(lens::Why::kind), lens_profile: matched.ok().map(|(_, name)| name) })
}

#[derive(serde::Serialize)]
struct LensAnswer {
    lens_profile: Option<String>,
    lens_profile_reason: Option<String>,
    lens_profile_kind: Option<&'static str>,
}

/// What Develop's Trained denoise checkbox needs to know about a photo (#933 S7a): whether it can be ticked (a raw, and the model file there)
/// and where the work stands. Cheap (a stat and a lookup); Develop asks again while it works.
#[derive(serde::Serialize)]
struct TrainedState {
    raw: bool,
    model: bool,
    state: deep_worker::State,
}

/// Settings > Image quality > Trained denoise: how much the kept results hold and the cap (#933 S6). A walk of a folder: off the UI thread.
#[tauri::command]
async fn trained_denoise_cache() -> deep_worker::CacheInfo {
    tokio::task::spawn_blocking(deep_worker::cache_info).await.unwrap_or(deep_worker::CacheInfo { bytes: 0, max_bytes: 0 })
}

/// The Clear button next to it: the results go to the Recycle Bin (never deleted for good); off the UI thread, since the shell takes its time.
#[tauri::command]
async fn trained_denoise_cache_clear() -> Result<deep_worker::Cleared, String> {
    tokio::task::spawn_blocking(deep_worker::clear_cache).await.map_err(|e| e.to_string())
}

#[tauri::command]
async fn trained_denoise_state(path: String) -> TrainedState {
    tokio::task::spawn_blocking(move || TrainedState {
        raw: storylight_ingest::is_raw_path(std::path::Path::new(&path)),
        model: deep_worker::model_path().is_some(),
        state: deep_worker::state_of(&path),
    })
    .await
    .unwrap_or(TrainedState { raw: false, model: false, state: deep_worker::State::Idle })
}

/// Set the OS window title.
///
/// The window title is the one piece of chrome that costs no layout at all, so
/// it is where "which photo am I looking at" belongs (JW 2026-08-23). It is also
/// what the taskbar and Alt-Tab show, so the app says which frame is open
/// without being focused. A Rust command rather than the JS `setTitle` so no
/// window capability has to be granted for it.
#[tauri::command]
fn set_window_title(window: tauri::Window, title: String) {
    // A title is cosmetic: never fail a render over one.
    let _ = window.set_title(&title);
}

/// Open or close the crop tool. Transient view state, not part of the saved
/// edit: while it is on, the viewport shows the whole frame with the crop
/// rectangle drawn over it (dimmed surround, border, thirds) instead of showing
/// only the crop. Separate from `set_params` so toggling the tool never looks
/// like an edit to the undo history or the sidecar.
/// `guide` picks the composition overlay: 0 thirds, 1 golden ratio, 2
/// diagonals, 3 off. A preference about the tool, not an edit to the photo, so
/// it rides here rather than in `DevelopEdit`.
/// Sent to the render thread and forgotten.
#[tauri::command]
fn set_crop_tool(state: tauri::State<'_, AppState>, active: bool, guide: Option<u32>) {
    develop_input::note();
    state.render.send(render::Msg::CropTool { active, guide });
}

/// One pane of the zoom trail, as the UI lays it out (see `storylight_pipeline::Pane`).
#[derive(serde::Deserialize)]
struct PaneArg {
    rect: [f32; 4],
    window: [f32; 4],
    outline: Option<[f32; 4]>,
    /// The piece's size, drawn in a band under the picture.
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    label_px: f32,
    /// The zoom percentage drawn over the picture (#624).
    #[serde(default)]
    badge: Option<String>,
    #[serde(default)]
    badge_px: f32,
}

/// Set the Develop zoom trail: the zoomed-out levels as context panes in a
/// strip, the deepest zoom on the easel. An empty list is the plain whole-photo view. View
/// state like the crop tool — never an edit, never in undo or the sidecar. The
/// layout lives in `develop.js` (which also hit-tests clicks against it); this
/// only draws what it is handed. Sent to the render thread and forgotten.
#[tauri::command]
fn set_zoom_panes(state: tauri::State<'_, AppState>, panes: Vec<PaneArg>) {
    develop_input::note();
    let panes = panes
        .into_iter()
        .map(|p| storylight_pipeline::Pane {
            rect: p.rect,
            window: p.window,
            outline: p.outline,
            label: p.label,
            label_px: p.label_px,
            badge: p.badge,
            badge_px: p.badge_px,
        })
        .collect();
    state.render.send(render::Msg::Panes(panes));
}

/// Draw mask `which` of the photo red over it (counting from 1; 0 = none): what a mask selects, while
/// it is being edited (#147). View state, not part of the edit; sent to the render thread in order.
/// Show where Color Mixer band `band` (1 to 8; 0 = none) is in the photo: the rest dimmed (#1081). View state, not part of the edit; sent in order.
#[tauri::command]
fn set_band_overlay(state: tauri::State<'_, AppState>, band: u32) {
    state.render.send(render::Msg::BandOverlay(band));
}

#[tauri::command]
fn set_mask_overlay(state: tauri::State<'_, AppState>, which: u32) {
    state.render.send(render::Msg::MaskOverlay(which));
}

/// Draw the Remove tool's spots' outlines over the photo (#913): `spots` as the edit stores them (circle `{kind, cx, cy, r}` or brush `{kind, points, size}`,
/// fractions of the upright picture), `selected` the chosen one (an index); an empty list takes the outlines away. View state like `set_mask_overlay`: sent
/// to the render thread in order, the command never waits on it, and only the live draw ever shows them (never an export or a thumbnail).
#[tauri::command]
fn set_spot_guides(state: tauri::State<'_, AppState>, spots: Vec<serde_json::Value>, selected: Option<usize>) {
    use storylight_pipeline::spot_guides::Guide;
    let num = |v: &serde_json::Value, k: &str| v.get(k).and_then(serde_json::Value::as_f64).map(|f| f as f32);
    let guides: Vec<Guide> = spots
        .iter()
        .take(storylight_pipeline::spot_guides::MAX_SPOTS)
        .filter_map(|s| match s.get("kind").and_then(serde_json::Value::as_str) {
            Some("circle") => Some(Guide::Circle { cx: num(s, "cx")?, cy: num(s, "cy")?, r: num(s, "r")? }),
            Some("brush") => {
                let points = s.get("points")?.as_array()?.iter().filter_map(|p| Some([p.get(0)?.as_f64()? as f32, p.get(1)?.as_f64()? as f32])).collect();
                Some(Guide::Brush { points, size: num(s, "size")? })
            }
            _ => None,
        })
        .collect();
    state.render.send(render::Msg::SpotGuides(guides, selected));
}

/// The background colour in use (#1185): `{color, surfaces}`, both null for the app's own.
#[tauri::command]
async fn background_get(cat: tauri::State<'_, CatalogState>) -> Result<serde_json::Value, String> {
    background::current(&cat.0)
}

/// What Develop's photo window shows around the photo (#1185): `color` `#rrggbb`, null for its own dark grey.
#[tauri::command]
fn set_viewport_surround(state: tauri::State<'_, AppState>, color: Option<String>) {
    let linear = color.as_deref().and_then(background::parse).map(|c| c.map(|v| background::linear(v) as f32));
    render::keep_surround(linear);
    state.render.send(render::Msg::Surround(linear));
}

/// How the shown mask is drawn (#855): bit 1 the heat map instead of red, bit 2 the photo under it greyer and darker; 0 = plain red.
/// View state like the overlay itself, sent to the render thread in order.
#[tauri::command]
fn set_mask_overlay_style(state: tauri::State<'_, AppState>, style: u32) {
    state.render.send(render::Msg::MaskOverlayStyle(style & 3));
}

/// What the shown mask selects, measured once on a small render of its alpha: `{ max, share }`, both 0..1 (#855). The panel says
/// 'no match' when `max` is 0 and treats a small `share` as a small selection.
#[tauri::command]
async fn mask_overlay_coverage(state: tauri::State<'_, AppState>) -> Result<serde_json::Value, String> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    state.render.send(render::Msg::MaskCoverage(tx));
    let (max, share) = render::await_reply("mask coverage", rx).await?;
    Ok(serde_json::json!({ "max": max, "share": share }))
}

/// The thumbnails of the masks the CPU cannot draw (a brightness or colour rule reads the photo's own pixels), drawn on the GPU at 96 px from
/// the photo as it is open in Develop (#865): `[{ index, w, h, alpha }]`, `index` counting from 0 as `mask_thumb`'s does, `alpha` the grey
/// bytes in base64 (white = selected). An error (no photo is open yet) leaves the kind's icon where it is; the UI asks again with the next edit.
#[tauri::command]
async fn mask_thumbs(state: tauri::State<'_, AppState>, indices: Vec<usize>) -> Result<serde_json::Value, String> {
    use base64::Engine;
    let (tx, rx) = tokio::sync::oneshot::channel();
    let which: Vec<u32> = indices.iter().take(storylight_pipeline::masks::MAX_MASKS).map(|&i| i as u32 + 1).collect();
    state.render.send(render::Msg::MaskThumbs { which, reply: tx });
    let thumbs = render::await_reply("mask thumbnails", rx).await?;
    Ok(serde_json::Value::Array(
        thumbs
            .into_iter()
            .map(|(i, w, h, alpha)| serde_json::json!({ "index": i - 1, "w": w, "h": h, "alpha": base64::engine::general_purpose::STANDARD.encode(alpha) }))
            .collect(),
    ))
}

/// The runs of [`look_previews_start`] that can still be stopped: id -> its cancel flag.
static LOOK_PREVIEWS: std::sync::Mutex<Vec<(u64, storylight_pipeline::CancelFlag)>> = std::sync::Mutex::new(Vec::new());

/// One tile the look browser asks for (#791): `key` is what the card puts the picture under; `kind` is `builtin` and `vibe` (a vibe by `name`), `auto`
/// (at `share` percent of its proposal) or `profile` (a camera profile by `name`).
#[derive(serde::Deserialize)]
struct TileReq {
    key: String,
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    share: Option<f64>,
    /// An Auto tile: the parts of Auto that are on, and whether Auto Texture is.
    #[serde(default)]
    parts: Option<serde_json::Value>,
    #[serde(default)]
    texture: bool,
}

/// The tiles as the engine draws them; one that cannot be made (a vibe that is gone, an unknown kind) is left out, and its card stays without a picture.
fn tiles_of(cat: &storylight_catalog::Catalog, reqs: &[TileReq]) -> Vec<export::Tile> {
    reqs.iter()
        .filter_map(|r| {
            let look = match r.kind.as_str() {
                "vibe" => commands::vibe::find(cat, &r.name)?.tile_look(),
                "auto" => export::TileLook::Auto { share: r.share.unwrap_or(100.0), parts: r.parts.clone().unwrap_or_else(|| serde_json::json!({})), texture: r.texture },
                "profile" => export::TileLook::Profile(r.name.clone()),
                _ => return None,
            };
            Some(export::Tile { key: r.key.clone(), look })
        })
        .collect()
}

/// The look browser's pictures of a photo, made lazily for the Vibes card (#791, from #828 1b): one run per card, one picture per tile, each sent as the
/// event `look://preview` `{ id, key, src }` (`src` a data URL, 256 px) as soon as it is made, the instant ones first (Auto, a vibe's values), then
/// the solved ones (vibes with a look), then each profile (a decode apiece). The run is stopped by [`look_previews_stop`] (the card closed,
/// the photo changed) between two pictures. Returns the run's id.
#[tauri::command]
async fn look_previews_start(app: tauri::AppHandle, path: String, tiles: Vec<TileReq>) -> Result<u64, String> {
    use base64::Engine;
    use tauri::Emitter;
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let cancel = storylight_pipeline::CancelFlag::default();
    LOOK_PREVIEWS.lock().map_err(|e| e.to_string())?.push((id, cancel.clone()));
    // the pictures are GPU work: off the window thread, like every command that renders
    tauri::async_runtime::spawn_blocking(move || {
        if let Some(cat) = CATALOG.get() {
            let items = tiles_of(cat, &tiles);
            let result = export::look_previews(cat, &path, &cancel, &items, &mut |key, jpeg| {
                let src = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(jpeg));
                let _ = app.emit("look://preview", serde_json::json!({ "id": id, "key": key, "src": src }));
            });
            if let Err(f) = result {
                if !matches!(f, export::Failure::Cancelled) {
                    applog::warn("look", &format!("the look previews could not be made: {}", f.message()));
                }
            }
            let _ = app.emit("look://preview-done", serde_json::json!({ "id": id }));
        }
        if let Ok(mut v) = LOOK_PREVIEWS.lock() {
            v.retain(|(i, _)| *i != id);
        }
    });
    Ok(id)
}

/// Stop a run of [`look_previews_start`] (the card was closed or the photo changed). Nothing if it has ended.
#[tauri::command]
async fn look_previews_stop(id: u64) -> Result<(), String> {
    if let Ok(v) = LOOK_PREVIEWS.lock() {
        if let Some((_, c)) = v.iter().find(|(i, _)| *i == id) {
            c.set();
        }
    }
    Ok(())
}

/// What mask `index` of `masks` really selects, drawn small for its card's thumbnail (#865): `{ w, h, alpha }`, `alpha` the w x h grey bytes
/// in base64 (white = selected, no Amount). Drawn on the CPU from the stored raster or the gradient, so it costs no GPU pass; `null` for a
/// mask that reads the photo's colours (a brightness or colour rule, or a reference to one), which keeps the kind's icon until the coverage
/// pass's readback draws it. `aspect` is the picture's width over its height. The UI keeps what comes back by the mask's settings.
#[tauri::command]
async fn mask_thumb(masks: Vec<MaskEdit>, index: usize, aspect: f32) -> Option<serde_json::Value> {
    // a CPU pass over the stored rasters and a catalog read: off the window thread (CONTRIBUTING 6b)
    tauri::async_runtime::spawn_blocking(move || mask_thumb_blocking(masks, index, aspect)).await.ok().flatten()
}

// Flatten (#934) is the row `develop.mask.flatten.run` (commands/mask.rs, #1048 3c): off the command lane for the draw, one lane step for the raster's write.

fn mask_thumb_blocking(masks: Vec<MaskEdit>, index: usize, aspect: f32) -> Option<serde_json::Value> {
    use base64::Engine;
    let max = storylight_pipeline::masks::MAX_MASKS;
    let layers = raster_layers(&masks);
    let ids: Vec<String> = masks.iter().take(max).map(|m| m.id.clone()).collect();
    let pm: Vec<_> = masks.iter().take(max).map(|m| m.to_pipeline_in(&layers, &ids)).collect();
    if index >= pm.len() || storylight_pipeline::masks::reads_pixels(&pm, index) {
        return None;
    }
    let rows: Vec<Option<storylight_catalog::MaskRasterRow>> = layers.iter().map(|id| CATALOG.get().and_then(|c| c.mask_raster_get(id).ok().flatten())).collect();
    let rasters: Vec<Option<(u32, u32, &[u8])>> = rows.iter().map(|r| r.as_ref().map(|r| (r.w, r.h, r.alpha.as_slice()))).collect();
    let (w, h, alpha) = storylight_pipeline::masks::selection_thumb(&pm, index, &rasters, aspect)?;
    Some(serde_json::json!({ "w": w, "h": h, "alpha": base64::engine::general_purpose::STANDARD.encode(alpha) }))
}

/// Every action's default keys, the rows' bindings and the keys of the actions that are no row (#1092): the one table the page's keymap starts from.
#[tauri::command]
async fn keymap_defaults() -> serde_json::Value {
    commands::keys::defaults_json()
}

/// Every command the app can run: id, label, key bindings, request schema (the
/// UI seeds its keymap from this; see commands/list.rs).
#[tauri::command]
async fn command_list() -> serde_json::Value {
    commands::list()
}

#[derive(Serialize)]
struct HistogramResult {
    r: Vec<u32>,
    g: Vec<u32>,
    b: Vec<u32>,
    luma: Vec<u32>,
    /// The Color Mixer's eight band shares of the photo, 0 to 1, when the ask wanted them (#1081); empty otherwise.
    bands: Vec<f32>,
}

/// 256-bucket RGB+luma histogram of the image as currently graded (the same
/// pipeline `set_params`/`open_image` render, minus the vignette). Callers
/// should throttle this — it is a GPU readback (~96 ms) on the render thread,
/// which reads it only when nothing else is queued — rather than call it on
/// every slider-drag tick the way `set_params` is. It is refused for the first seconds after the
/// viewport is made, while the histogram shader compiles in the background (#598); the UI asks again.
/// `sampled` (#1024 cut 2) takes a point sample of the picture, about 1/16 of the GPU work, for the frames of a drag; absent, or false, reads
/// every texel, as every histogram at rest does. The read is sampled only when every ask waiting for it took one.
#[tauri::command]
async fn histogram(app: tauri::AppHandle, why: Option<String>, sampled: Option<bool>, bands: Option<bool>) -> Result<HistogramResult, String> {
    frame_spans::spans().count_histogram_ask(why.as_deref().unwrap_or("other")); // #1024: who asked, counted in the roll-up
    let (tx, rx) = tokio::sync::oneshot::channel();
    app.state::<AppState>().render.send(render::Msg::Histogram { reply: tx, sampled: sampled.unwrap_or(false), bands: bands.unwrap_or(false) });
    let h = render::await_reply("histogram", rx).await?;
    let shares = if bands.unwrap_or(false) { crate::colormix::shares(&h.bands) } else { Vec::new() };
    Ok(HistogramResult { r: h.r.to_vec(), g: h.g.to_vec(), b: h.b.to_vec(), luma: h.luma.to_vec(), bands: shares })
}

// Saving a develop edit (`develop.set` with `step: false`), the UI's log lines (`ui.log.add`),
// the key bindings, the UI's location and the recent lists are requests now:
// @app/src-tauri/src/ui_writes.rs.

/// Is Lightroom Classic running right now?
///
/// Both apps write the same XMP sidecars, and neither was designed to be a
/// live sync partner for the other: Storylight drains every 2 s, Lightroom
/// writes on Save Metadata to File (or continuously, with auto-write XMP on).
/// Concurrent editing resolves per photo by last writer, so the loser's change
/// is simply gone. Rather than build a merge nobody asked for, the UI shows an
/// advisory banner — this is the signal behind it.
///
/// A *heuristic*, deliberately: a running Lightroom may be pointed at an
/// entirely different library, or sitting idle, and the cloud Lightroom is a
/// different binary. It answers "is that process alive", nothing more, which
/// is why it drives a warning rather than blocking anything.
#[tauri::command(async)]
fn lightroom_running() -> bool {
    static LAST: Mutex<Option<(std::time::Instant, bool)>> = Mutex::new(None);
    cached_probe(&LAST, std::time::Instant::now(), LIGHTROOM_PROBE_EVERY, probe_lightroom)
}

/// The process list is read at most this often: the UI asks on every window focus, and each answer
/// is a `tasklist.exe` process (SHL-16).
const LIGHTROOM_PROBE_EVERY: std::time::Duration = std::time::Duration::from_secs(5);

/// `probe`'s answer, kept in `cache` for `ttl`: asked again inside that time it is not run again.
fn cached_probe(
    cache: &Mutex<Option<(std::time::Instant, bool)>>, now: std::time::Instant, ttl: std::time::Duration, probe: impl FnOnce() -> bool,
) -> bool {
    let mut last = cache.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, answer)) = *last {
        if now.saturating_duration_since(at) < ttl {
            return answer;
        }
    }
    let answer = probe();
    *last = Some((now, answer));
    answer
}

fn probe_lightroom() -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: this is a GUI app, and a console flashing on every
        // window focus would be worse than the problem being warned about.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let out = std::process::Command::new("tasklist")
            .args(["/NH", "/FI", "IMAGENAME eq Lightroom.exe"])
            .creation_flags(CREATE_NO_WINDOW)
            .output();
        // tasklist prints "INFO: No tasks are running..." when the filter
        // matches nothing, so look for the image name rather than trusting
        // that the output is empty.
        return match out {
            Ok(o) => String::from_utf8_lossy(&o.stdout).to_ascii_lowercase().contains("lightroom.exe"),
            Err(_) => false,
        };
    }
    #[cfg(not(windows))]
    false
}

/// Publish which screen the UI is on, for the `screen_get` MCP tool.
/// Fire-and-forget from the ticker in ui/main.js ("screen reporting") whenever the screen changes.
///
/// This only updates memory; the in-process MCP server reads the cell directly
/// (app/src-tauri/src/mcp.rs). Nothing is written to disk, so there is no stale
/// last-known-screen to mislead a reader after the app closes.
#[tauri::command]
fn ui_screen_report(state: tauri::State<'_, UiScreen>, screen: String, detail: Option<String>, mode: Option<String>, place: Option<serde_json::Value>) {
    // `place` (#906): where the user is, as the UI knows it: { collection: uuid, stack: name, photo: path, selection: [paths], selected: n }.
    let body = serde_json::json!({ "screen": screen, "detail": detail, "mode": mode, "place": place }).to_string();
    if let Ok(mut slot) = state.0.lock() {
        *slot = Some(body);
    }
}

/// The UI's last reported screen, shared with the MCP server thread.
struct UiScreen(uistate::Shared);

// ------------------------------------------------- Claude Code MCP setup

/// Where Claude Code keeps its user-level config. Not under %APPDATA%, so it
/// is not subject to the MSIX redirection described in docs/app.md.
fn claude_config_path() -> Option<PathBuf> {
    storylight_ingest::localdata::profile_dir().map(|h| h.join(".claude.json"))
}

/// The Claude Code skills Storylight installs alongside the MCP registration
/// (TODO #157/#158): how to use the tools, and how to build a photo album with
/// them. They teach a Claude working in *any* folder — which never sees this
/// repo's docs — so they have to be installed, not just written. Compiled in, so
/// an installed skill always matches the tools of the build that installed it.
/// The sources are `skills/<name>/SKILL.md`; setup overwrites the installed
/// copies, which say so at the top.
const CLAUDE_SKILLS: &[(&str, &str)] = &[
    ("storylight", include_str!("../../../skills/storylight/SKILL.md")),
    (
        "storylight-photo-album",
        include_str!("../../../skills/storylight-photo-album/SKILL.md"),
    ),
];

/// `~/.claude/skills` — Claude Code's user-level skills folder. Like
/// ~/.claude.json, outside %APPDATA%, so not MSIX-redirected.
fn claude_skills_dir() -> Option<PathBuf> {
    storylight_ingest::localdata::profile_dir().map(|h| h.join(".claude").join("skills"))
}

/// Every Storylight skill is installed and byte-identical to this build's copy.
fn claude_skills_current() -> bool {
    let Some(dir) = claude_skills_dir() else { return false };
    CLAUDE_SKILLS.iter().all(|(name, body)| {
        std::fs::read_to_string(dir.join(name).join("SKILL.md")).is_ok_and(|t| t == skill_text(body))
    })
}

/// A skill as installed: `{{STORYLIGHT_MCP}}` becomes this copy's relay path, so
/// a Claude reading the skill can run the relay's CLI without hunting the disk
/// for it (it is not on PATH). Forward slashes: they work in every shell.
fn skill_text(body: &str) -> String {
    let relay = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("storylight-mcp.exe")))
        .map(|p| storylight_catalog::pathkey::slashes(&p.to_string_lossy()))
        .unwrap_or_else(|| "storylight-mcp.exe".into());
    body.replace("{{STORYLIGHT_MCP}}", &relay)
}

/// Write (or overwrite) every Storylight skill. Only our own folders are
/// touched; other skills in the directory are left alone.
fn install_claude_skills() -> Result<(), String> {
    let dir = claude_skills_dir().ok_or("Could not locate your user profile.")?;
    for (name, body) in CLAUDE_SKILLS {
        let d = dir.join(name);
        std::fs::create_dir_all(&d).map_err(|e| format!("Creating {}: {e}", d.display()))?;
        let f = d.join("SKILL.md");
        storylight_ingest::write_atomic(&f, skill_text(body).as_bytes())
            .map_err(|e| format!("Writing {}: {e}", f.display()))?;
    }
    Ok(())
}

#[derive(Serialize)]
struct ClaudeStatus {
    /// Claude Code's config file exists — our proxy for "installed".
    installed: bool,
    /// Our server is already registered under mcpServers.storylight.
    registered: bool,
    /// The registered command still points at this executable.
    current: bool,
    /// The Storylight skills are installed and match this build.
    skills_current: bool,
}

/// What the Advanced panel needs to label its button.
#[tauri::command(async)]
fn claude_code_status() -> ClaudeStatus {
    let cfg = claude_config_path();
    let installed = cfg.as_ref().map(|p| p.is_file()).unwrap_or(false);
    let entry = cfg
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("mcpServers")?.get("storylight").cloned());
    // The registered command should point at the thin relay next to the app.
    let relay = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("storylight-mcp.exe")));
    let current = match (&entry, &relay) {
        (Some(e), Some(relay)) => {
            e.get("command").and_then(|c| c.as_str()) == Some(&*relay.to_string_lossy())
        }
        _ => false,
    };
    ClaudeStatus { installed, registered: entry.is_some(), current, skills_current: claude_skills_current() }
}

/// Register this executable as an MCP server with Claude Code, by adding one
/// entry under the top-level `mcpServers` key of ~/.claude.json (user scope,
/// so it works from any directory — the tool reports on the running app, not
/// on a repo).
///
/// That file is the user's, is large, and holds state we don't own: it is
/// backed up, edited as parsed JSON so unknown keys survive verbatim, and
/// written temp-then-rename so an interrupted write can't truncate it.
#[tauri::command(async)]
fn claude_code_setup() -> Result<String, String> {
    let cfg = claude_config_path().ok_or("Could not locate your user profile.")?;
    if !cfg.is_file() {
        return Err("Claude Code doesn't appear to be installed (no ~/.claude.json).".into());
    }
    let exe = std::env::current_exe().map_err(|e| format!("Could not locate Storylight: {e}"))?;

    let text = std::fs::read_to_string(&cfg).map_err(|e| format!("Reading {}: {e}", cfg.display()))?;
    let mut root: serde_json::Value = serde_json::from_str(&text)
        .map_err(|e| format!("Your ~/.claude.json is not valid JSON ({e}); leaving it untouched."))?;
    if !root.is_object() {
        return Err("Your ~/.claude.json is not a JSON object; leaving it untouched.".into());
    }

    // Back up before the first modification, so there is always a way back.
    let bak = cfg.with_extension("json.storylight-bak");
    std::fs::write(&bak, &text).map_err(|e| format!("Writing backup {}: {e}", bak.display()))?;

    // Register the thin relay next to the app, not the app itself: the MCP server
    // lives in the running app; the relay only pumps bytes to it over a pipe.
    let relay = exe
        .parent()
        .map(|d| d.join("storylight-mcp.exe"))
        .ok_or("Could not locate storylight-mcp next to Storylight.")?;
    let entry = serde_json::json!({
        "command": relay.to_string_lossy(),
        "args": [],
    });
    let already = root.get("mcpServers").and_then(|m| m.get("storylight")).is_some();
    root.as_object_mut()
        .expect("checked is_object above")
        .entry("mcpServers")
        .or_insert_with(|| serde_json::json!({}))
        .as_object_mut()
        .ok_or("The mcpServers key in ~/.claude.json is not an object; leaving it untouched.")?
        .insert("storylight".into(), entry);

    let body = serde_json::to_string_pretty(&root).map_err(|e| e.to_string())?;
    storylight_ingest::write_atomic(&cfg, body.as_bytes())
        .map_err(|e| format!("Writing {}: {e}", cfg.display()))?;

    applog::sys(&format!("registered MCP relay with Claude Code: {}", relay.display()));

    install_claude_skills()?;
    applog::sys("installed the Storylight skills for Claude Code");

    Ok(if already {
        "Updated — the MCP entry points at this copy of Storylight and the skills are current. Restart Claude Code.".into()
    } else {
        "Done — restart Claude Code. It can now see and cull your shoots, export photos, and build photo albums from them.".into()
    })
}

/// Persisted key-binding overrides, as a JSON object of {action: [keys]} —
/// only entries that differ from `KEYMAP`'s built-in defaults (ui/library-base.js
/// merges this over them at startup). `None` when nothing has been rebound.
#[tauri::command(async)]
fn keymap_get(cat: tauri::State<'_, CatalogState>) -> Result<Option<String>, String> {
    cat.0.meta_get("keymap").map_err(|e| e.to_string())
}

/// Dev mode's settings for Settings > Advanced, with the folders they resolve
/// to (or why they don't). Runs git once, so off the window's thread.
#[tauri::command(async)]
fn dev_settings_get(cat: tauri::State<'_, CatalogState>) -> Result<devtools::SettingsView, String> {
    devtools::view(&cat.0)
}

// Saving dev mode's settings is the row `dev.settings.set` (commands/saves.rs): `max_builds` is clamped to 1..=3, and MCP sessions see the change on their next
// tools/list or call.

/// The dev tab's read of the dev store (see `devtools::overview`): read-only,
/// refused while dev mode is off, and run as a task so the SQLite open and read
/// never touch the window's thread.
#[tauri::command(async)]
async fn dev_overview(
    cat: tauri::State<'_, CatalogState>,
    status: String,
    query: String,
    priority: Option<String>,
) -> Result<serde_json::Value, String> {
    let cat = cat.0.clone();
    let priority = priority.unwrap_or_default();
    tasks::run_job(
        tasks::Spec {
            kind: "dev-overview",
            label: "Reading the dev store".to_string(),
            resource: tasks::Resource::Io,
            class: tasks::Class::Action,
            total: 1,
            writes_disk: false,
        },
        move || devtools::overview(&cat, &status, &query, &priority).map_err(anyhow::Error::msg),
    )
    .await
}

/// Where the user was in the Library last time, as opaque JSON the front end
/// defines (#112). Library state was in memory only, so a restart always
/// dropped you at the root even if you had been three thousand frames deep in
/// a shoot.
///
/// Deliberately opaque here: what "where you were" means is a UI question and
/// will grow (scroll position, the open stack, a filter), and none of that is
/// worth a schema change — it is a single `meta` row, like the keymap above.
#[tauri::command(async)]
fn ui_location_get(cat: tauri::State<'_, CatalogState>) -> Result<Option<String>, String> {
    cat.0.meta_get("ui_location").map_err(|e| e.to_string())
}

/// Every registered background task, for the tasks button/panel.
#[tauri::command]
fn tasks_list() -> Vec<tasks::TaskInfo> {
    tasks::list()
}

/// The notice a failed catalog check leaves for the page (#949), until the app ends: the page asks for it with `catalog_damage_get` and is told
/// by the bus topic `catalog.check_failed` when it arrives later.
static CHECK_FAILED_NOTICE: Mutex<Option<String>> = Mutex::new(None);


/// The whole-file `quick_check`, on a low-priority thread of its own after the launch (#949: it was 7.4 s of the open on a 319 MB catalog).
fn spawn_catalog_check(db: std::path::PathBuf) {
    let _ = crate::spawn::spawn_named("catalog-check", crate::spawn::Kind::Place(crate::spawn::Place::Upkeep), crate::spawn::Prio::Lower, move || {
        crate::tasks::wait_after_splash_unless_red(); // was a fixed 20 s (#983 D2c): after the splash, and not while the processor is red
        check_catalog(&db);
    });
}

/// Run the check and act on the verdict: logged either way; a bad one leaves the marker the next open acts on (the live catalog cannot be
/// set aside while it is open), and puts a notice on the page now. Returns the notice, if any.
fn check_catalog(db: &std::path::Path) -> Option<String> {
    let t = std::time::Instant::now();
    let verdict = storylight_catalog::Catalog::background_check(db);
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    match verdict {
        Ok(None) => {
            applog::sys(&format!("catalog quick_check {ms:.0} ms: ok"));
            None
        }
        Ok(Some(why)) => {
            applog::warn("sys", &format!("catalog quick_check {ms:.0} ms: {why}"));
            if let Err(e) = storylight_catalog::Catalog::record_failed_check(db, &why) {
                applog::warn("sys", &format!("could not leave the marker for the next start: {e}"));
            }
            let text = "Storylight's check of its catalog found damage. The catalog will be set aside and rebuilt the next time Storylight starts, from your photos and their sidecars; the damaged copy is kept. Close and open Storylight to do it now.".to_string();
            *CHECK_FAILED_NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some(text.clone());
            bus_bridge::publish("catalog.check_failed", serde_json::json!({ "text": text }));
            Some(text)
        }
        Err(e) => {
            // could not be checked (locked, a disk error): not a verdict of damage, so nothing is marked
            applog::warn("sys", &format!("catalog quick_check {ms:.0} ms: could not run: {e:#}"));
            None
        }
    }
}

/// The fatal startup error, if any — the UI polls this on load and, when set,
/// shows a dialog over the intro screen instead of running its normal init
/// (which would fail, since the catalog never came up). `None` on a clean start.
///
/// It answers when the startup worker has finished (#946): the page is up while the catalog opens, and this is the page's cue that the rest of the
/// backend is ready. Async, so the wait is not on the window's thread.
#[tauri::command]
async fn startup_error() -> Option<String> {
    let _ = tauri::async_runtime::spawn_blocking(startup_wait).await;
    STARTUP_ERROR.get().cloned()
}

/// Whether the startup worker (setup's catalog open and everything after it) has finished, and the signal for it.
static STARTUP_DONE: (Mutex<bool>, std::sync::Condvar) = (Mutex::new(false), std::sync::Condvar::new());

/// Called by the startup worker when it ends, well or not: lets `startup_error` answer.
fn startup_done() {
    *STARTUP_DONE.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
    STARTUP_DONE.1.notify_all();
}

/// Block until [`startup_done`] (on a blocking thread, never the window's).
fn startup_wait() {
    let mut done = STARTUP_DONE.0.lock().unwrap_or_else(|e| e.into_inner());
    while !*done {
        done = STARTUP_DONE.1.wait(done).unwrap_or_else(|e| e.into_inner());
    }
}

/// The longest a quit waits for the startup worker (a catalog open: a migration, or a set-aside and rebuild) before the exit work (#965 B2).
const EXIT_STARTUP_WAIT: std::time::Duration = std::time::Duration::from_secs(60);

/// Wait up to `bound` for the startup worker to be done (`pair` is [`STARTUP_DONE`] in the app): true when it is, false when the bound ran out.
/// Returns at once when it already is. Never held by the window's thread (the exit thread calls it).
fn wait_startup_bounded(pair: &(Mutex<bool>, std::sync::Condvar), bound: std::time::Duration) -> bool {
    let (lock, cv) = pair;
    let guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let (guard, _) = cv.wait_timeout_while(guard, bound, |done| !*done).unwrap_or_else(|e| e.into_inner());
    *guard
}

/// What the page's exit overlay says (#965 C). The ordinary quit shows nothing at all: the windows go out of sight at once and the work runs
/// unseen. The overlay appears only when there is real work to protect (JW: "Nearly every close is instant and shows nothing; the message appears
/// only when there's real work to protect"): the catalog still opening (B2's wait), or the drain still running past 400 ms.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ExitLine {
    /// "Shutting down…"
    Shutting,
    /// JW's line, "Inconvenient timing, it'll be just a bit…": the catalog is still opening, or the drain has run past 3 s.
    Long,
}

impl ExitLine {
    fn name(self) -> &'static str {
        match self {
            ExitLine::Shutting => "shutting",
            ExitLine::Long => "long",
        }
    }
}

/// How long the drain runs before the window and "Shutting down…" appear.
const EXIT_OVERLAY_AFTER: std::time::Duration = std::time::Duration::from_millis(400);
/// How long the drain runs before the line becomes JW's.
const EXIT_LONG_AFTER: std::time::Duration = std::time::Duration::from_secs(3);

/// What the overlay should say when the drain (the bus lanes and the sidecar drain) has run for `elapsed`: nothing at first.
fn overlay_for_drain(elapsed: std::time::Duration) -> Option<ExitLine> {
    if elapsed >= EXIT_LONG_AFTER {
        Some(ExitLine::Long)
    } else if elapsed >= EXIT_OVERLAY_AFTER {
        Some(ExitLine::Shutting)
    } else {
        None
    }
}

/// Watch the drain: while `draining`, call `show` once for each line the overlay moves to ([`overlay_for_drain`]). The backup that follows the
/// drain is NOT watched (it runs unseen, even when it takes seconds): the caller says `draining` is over before it starts.
fn watch_drain(draining: &dyn Fn() -> bool, elapsed: &dyn Fn() -> std::time::Duration, pause: &dyn Fn(), show: &mut dyn FnMut(ExitLine)) {
    let mut shown: Option<ExitLine> = None;
    while draining() {
        let want = overlay_for_drain(elapsed());
        if let Some(line) = want.filter(|l| Some(*l) != shown) {
            shown = Some(line);
            show(line);
        }
        pause();
    }
}

/// True from the start of the exit work until the drain is over (then the Recycle Bin purge, the backup and the checkpoint run unseen).
static EXIT_DRAINING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Bring the windows back and tell the page what to say (#965 C): the overlay is the page's, on whichever screen it is, the splash included.
fn show_exit_line(app: &tauri::AppHandle, line: ExitLine) {
    use tauri::{Emitter, Manager};
    for w in app.webview_windows().values() {
        let _ = w.show();
    }
    let _ = app.emit("app://shutting-down", serde_json::json!({ "line": line.name() }));
    applog::sys(&format!("exit: overlay {}", line.name()));
}

/// Whether the startup worker has finished (the catalog is open, or it failed).
fn startup_is_done() -> bool {
    *STARTUP_DONE.0.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long after a held close a second close request goes through.
const CLOSE_HOLD_WINDOW: std::time::Duration = std::time::Duration::from_secs(10);
/// When the window's close was last held for unfinished moves.
static LAST_CLOSE_HELD: Mutex<Option<std::time::Instant>> = Mutex::new(None);
/// The page has flushed its pending writes (`close_ready`), or the wait for it ran out: the next close request goes
/// through (#411).
static CLOSE_FLUSHED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How long the page gets to flush before the shell closes the window anyway. The page's own wait is shorter
/// (`EXIT_FLUSH_WAIT_MS`), so this only matters for a page that is hung or gone.
const CLOSE_FLUSH_WAIT: std::time::Duration = std::time::Duration::from_secs(4);

/// What a request to close the window does.
#[derive(Debug, PartialEq, Eq)]
enum CloseAction {
    /// Photos are being moved: hold it and let the page ask whether to quit anyway.
    Hold,
    /// Hold it and ask the page to flush what it has not saved (`app://closing`); it answers `close_ready`.
    Flush,
    /// Let it go.
    Allow,
}

fn close_action(moves: usize, last_held: Option<std::time::Instant>, flushed: bool, now: std::time::Instant) -> CloseAction {
    if should_hold_close(moves, last_held, now) {
        CloseAction::Hold
    } else if !flushed {
        CloseAction::Flush
    } else {
        CloseAction::Allow
    }
}

/// The page's answer to `app://closing`: what it had not saved is saved. The window's close goes through.
#[tauri::command]
fn close_ready(window: tauri::WebviewWindow) {
    CLOSE_FLUSHED.store(true, std::sync::atomic::Ordering::SeqCst);
    let _ = window.close();
}

/// How long the exit waits for the bus lanes to finish the edits still queued (#378). The
/// lanes drain 500 edits in well under a second when the writer is free, so this only
/// matters while a pass holds the catalog's writer; past it the quit goes ahead.
const EXIT_LANE_WAIT: std::time::Duration = std::time::Duration::from_secs(5);

/// Let the lanes catch up before the final drain and backup, and say in the log how long
/// that took, every time, so a wait that nears the bound shows (JW's log).
fn wait_for_lanes_at_exit(bus: &storylight_bus::Bus, bound: std::time::Duration) {
    let t = std::time::Instant::now();
    let left = bus.wait_idle(bound);
    let (warn, line) = exit_wait_line(left, t.elapsed(), bound);
    if warn {
        applog::warn("sys", &line);
    } else {
        applog::sys(&line);
    }
}

/// The log line for an exit wait, and whether it is a warning (something was dropped).
fn exit_wait_line(left: usize, waited: std::time::Duration, bound: std::time::Duration) -> (bool, String) {
    let ms = waited.as_millis();
    if left == 0 {
        (false, format!("exit waited {ms} ms for the edit queues to drain (bound {} ms)", bound.as_millis()))
    } else {
        (true, format!("exit gave up after {ms} ms: {left} queued or running edit(s) dropped (bound {} ms)", bound.as_millis()))
    }
}

/// Hold the window's close (and let the page ask "Haven't finished moving
/// photos. Quit anyway?") only while photos are being moved, and only the first
/// time: a second request within CLOSE_HOLD_WINDOW goes through, so a page that
/// is hung or has crashed cannot make the window impossible to close.
fn should_hold_close(moves: usize, last_held: Option<std::time::Instant>, now: std::time::Instant) -> bool {
    moves > 0 && last_held.map_or(true, |t| now.duration_since(t) > CLOSE_HOLD_WINDOW)
}

/// Quit the app: the OK button on the startup-error dialog (there is nothing to
/// recover to when the catalog could not open), and the Yes of "Haven't finished
/// moving photos. Quit anyway?". `exit` does not raise another close request.
#[tauri::command]
fn quit_app(app: tauri::AppHandle) {
    app.exit(0);
}

#[derive(serde::Serialize)]
pub struct BuildInfo {
    /// git branch this exe was built from (a `+` on the hash means the tree was
    /// dirty). Shown in the System-Health dropdown so a worktree build and the
    /// main-checkout build — same name, different binaries — are never confused
    /// again.
    branch: String,
    hash: String,
    /// Build time, UNIX epoch seconds; the UI formats it in local time.
    epoch: u64,
}

/// The page's batched events for the event log (#818): a plain command, not a bus message, so a slow request cannot hold the log up.
#[tauri::command(async)]
fn log_events(cat: tauri::State<'_, CatalogState>, privacy: tauri::State<'_, privacy::PrivacyState>, events: Vec<page_events::PageEvent>) {
    page_events::record(&cat.0, &privacy, events);
}

/// The note a damaged-and-rebuilt catalog left for the user (#87): the words to show and the damaged copy's path, or null. The page
/// asks once at start and shows it on every screen until it is dismissed.
#[tauri::command(async)]
fn catalog_damage_get(cat: tauri::State<'_, CatalogState>) -> Option<serde_json::Value> {
    cat.0.damage_note().ok().flatten().map(|n| serde_json::json!({ "text": n.text(), "path": n.aside, "at": n.at })).or_else(|| {
        // a check after this launch found damage (#949): nothing is set aside yet, so no copy to show
        CHECK_FAILED_NOTICE.lock().unwrap_or_else(|e| e.into_inner()).clone().map(|text| serde_json::json!({ "text": text, "path": null, "pending": true }))
    })
}

#[tauri::command]
fn build_info() -> BuildInfo {
    BuildInfo {
        branch: env!("SL_BUILD_BRANCH").to_string(),
        hash: env!("SL_BUILD_HASH").to_string(),
        epoch: env!("SL_BUILD_EPOCH").parse().unwrap_or(0),
    }
}

// ------------------------------------------------------------ thumb protocol

fn thumb_ok(bytes: Vec<u8>) -> tauri::http::Response<Vec<u8>> {
    // One line on the first serve proves the protocol wiring in the log
    // without per-thumb noise.
    static FIRST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
    if FIRST.swap(false, std::sync::atomic::Ordering::Relaxed) {
        applog::sys(&format!("thumb:// serving (first hit: {} KB)", bytes.len() / 1024));
    }
    tauri::http::Response::builder()
        .status(200)
        .header("Content-Type", "image/jpeg")
        // WebView2 honors this inconsistently on custom schemes, but Chromium's
        // per-document image cache dedups by URL regardless, and a miss is one
        // ~45 KB read from our own disk cache.
        .header("Cache-Control", "public, max-age=604800, immutable")
        .body(bytes)
        .expect("static response parts")
}

/// The origins of the app's own page (Windows, and macOS's form).
const PAGE_ORIGINS: [&str; 2] = ["http://tauri.localhost", "tauri://localhost"];

/// Lets the app's own page read a picture's pixels with fetch (#1164: it turns a thumbnail at once on Rotate). Any other origin gets no
/// header: thumbnails include Sensitive and Locked photos.
fn readable_by_the_page(mut res: tauri::http::Response<Vec<u8>>, origin: Option<&tauri::http::HeaderValue>) -> tauri::http::Response<Vec<u8>> {
    if let Some(origin) = origin.filter(|o| PAGE_ORIGINS.iter().any(|p| o.as_bytes() == p.as_bytes())) {
        res.headers_mut().insert("Access-Control-Allow-Origin", origin.clone());
    }
    res.headers_mut().insert("Vary", tauri::http::HeaderValue::from_static("Origin"));
    res
}

#[cfg(test)]
mod picture_origin_tests {
    #[test]
    fn only_the_apps_own_page_may_read_a_pictures_pixels() {
        let allowed = |origin: Option<&str>| {
            let origin = origin.map(|o| tauri::http::HeaderValue::from_str(o).unwrap());
            let res = super::readable_by_the_page(super::thumb_ok(vec![1]), origin.as_ref());
            res.headers().get("Access-Control-Allow-Origin").map(|v| v.to_str().unwrap().to_string())
        };
        assert_eq!(allowed(Some("http://tauri.localhost")), Some("http://tauri.localhost".into()));
        for foreign in [None, Some("null"), Some("https://example.com"), Some("http://tauri.localhost.example.com"), Some("http://localhost:1420")] {
            assert_eq!(allowed(foreign), None, "{foreign:?}");
        }
    }
}

fn thumb_not_found() -> tauri::http::Response<Vec<u8>> {
    // Deliberately no Cache-Control: a thumb on a removable card must recover
    // after the card is re-inserted, not cache the failure.
    tauri::http::Response::builder()
        .status(404)
        .body(Vec::new())
        .expect("static response parts")
}

/// Serve `thumb://localhost/?path=<abs>&px=<n>` from the on-disk JPEG cache,
/// generating on miss. Every code path must produce a response — an unanswered
/// request leaves the WebView2 deferral pending forever.
/// A 100% crop of a frame's full preview, as JPEG: cut from the held preview when
/// Winnow holds it, else decoded for this request.
async fn preview_response(uri: &str) -> tauri::http::Response<Vec<u8>> {
    let Ok(url) = tauri::Url::parse(uri) else { return thumb_not_found() };
    let (mut path, mut cx, mut cy, mut size) = (None, 0.5f32, 0.5f32, 700u32);
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "path" => path = Some(v.into_owned()),
            "cx" => cx = v.parse().unwrap_or(0.5),
            "cy" => cy = v.parse().unwrap_or(0.5),
            "size" => size = v.parse().unwrap_or(700),
            _ => {}
        }
    }
    let Some(path) = path else { return thumb_not_found() };
    let size = size.clamp(64, 2048);
    match tauri::async_runtime::spawn_blocking(move || previews::crop(&path, cx, cy, size)).await {
        Ok(Ok((bytes, _, _))) => thumb_ok(bytes),
        _ => thumb_not_found(),
    }
}

/// A rendered picture over `rendered://localhost/?path=&px=` (full-view, the preview-view; #605):
/// the file when it is already drawn, else drawn under the same admission cap as a thumbnail.
async fn rendered_response(uri: &str) -> tauri::http::Response<Vec<u8>> {
    let Ok(url) = tauri::Url::parse(uri) else { return thumb_not_found() };
    let (mut path, mut px, mut win) = (None, rendered::LONG_EDGE, None);
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "path" => path = Some(v.into_owned()),
            "px" => px = v.parse().unwrap_or(rendered::LONG_EDGE),
            "win" => win = Some(rendered::parse_window(&v)),
            _ => {}
        }
    }
    let (Some(path), Some(cat)) = (path, CATALOG.get()) else { return thumb_not_found() };
    if let Some(win) = win {
        // A window at 1:1 (zoomed past the rendered picture, #636): drawn, never kept.
        let Some(win) = win else { return thumb_not_found() };
        let permit = tasks::acquire_as(tasks::Resource::GpuDecode, "rendered", Some(&path)).await;
        let c = cat.clone();
        let made = tauri::async_runtime::spawn_blocking(move || {
            let p = path.clone();
            fill::draw_for_view(&path, move || rendered::render_window(&c, &p, win))
        })
        .await;
        drop(permit);
        return match made {
            Ok(Ok(bytes)) => tauri::http::Response::builder()
                .status(200)
                .header("Content-Type", "image/png")
                .header("Cache-Control", "no-store") // 16 MB, and the next window is another address
                .body(bytes)
                .unwrap_or_else(|_| thumb_not_found()),
            Ok(Err(why)) => {
                applog::warn("rendered", &why);
                thumb_not_found()
            }
            Err(_) => thumb_not_found(),
        };
    }
    let px = px.clamp(256, 4096);
    let (p, c) = (path.clone(), cat.clone());
    // a file that has gone from its folder is answered before anything is drawn (#1157)
    match tauri::async_runtime::spawn_blocking(move || if missing::is_gone_file(&c, &p) { Err(rendered::gone_words(&p)) } else { Ok(rendered::cached(&c, &p, px)) }).await {
        Ok(Err(words)) => return rendered_gone(words),
        Ok(Ok(Some(bytes))) => return thumb_ok(bytes),
        _ => {}
    }
    let permit = tasks::acquire_as(tasks::Resource::GpuDecode, "rendered", Some(&path)).await;
    let c = cat.clone();
    let made = tauri::async_runtime::spawn_blocking(move || {
        let p = path.clone();
        fill::draw_for_view(&path, move || rendered::render(&c, &p, px))
    })
    .await;
    drop(permit);
    match made {
        Ok(Ok((bytes, _))) => thumb_ok(bytes),
        Ok(Err(why)) => {
            applog::warn("rendered", &why);
            thumb_not_found()
        }
        Err(_) => thumb_not_found(),
    }
}

/// The file has gone from its folder (#1157): the words travel with the answer, so full view can say them instead of offering Retry.
fn rendered_gone(words: String) -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(410)
        .header("Content-Type", "text/plain; charset=utf-8")
        .header("Access-Control-Allow-Origin", "*") // the page reads them with fetch, from another origin
        .header("Cache-Control", "no-store")
        .body(words.into_bytes())
        .unwrap_or_else(|_| thumb_not_found())
}

/// A picture of a locked collection that is not open (#707): refused, and not cached, so it works the moment the lock is opened.
fn thumb_refused() -> tauri::http::Response<Vec<u8>> {
    tauri::http::Response::builder()
        .status(403)
        .header("Cache-Control", "no-store")
        .body(Vec::new())
        .expect("static response parts")
}

/// `thumb://localhost/?path=&px=` and, with `&blur=1`, the blurred copy of the same thumbnail (#707: the Sensitive set shows covers and
/// thumbnails blurred; the copy is kept beside the plain one).
async fn thumb_response(uri: &str) -> tauri::http::Response<Vec<u8>> {
    let flag = |name: &str| tauri::Url::parse(uri).is_ok_and(|u| u.query_pairs().any(|(k, v)| k == name && v == "1"));
    let (blur, stored) = (flag("blur"), flag("stored"));
    let plain = thumb_plain_response(uri).await;
    if !blur || plain.status() != 200 {
        return plain;
    }
    let bytes = plain.into_body();
    let (bytes, kept) = match tauri::async_runtime::spawn_blocking(move || {
        let kept = storylight_ingest::blurred_thumbnail_try(&bytes);
        (bytes, kept)
    })
    .await
    {
        Ok(found) => found,
        Err(_) => return thumb_not_found(),
    };
    if let Some(out) = kept {
        return thumb_ok(out);
    }
    if stored {
        return thumb_not_found(); // nothing is made for a stored-only ask
    }
    // making the copy waits its turn with the other pictures being made (#1177)
    let path = tauri::Url::parse(uri).ok().and_then(|u| u.query_pairs().find(|(k, _)| k == "path").map(|(_, v)| v.into_owned()));
    let permit = tasks::acquire_as(tasks::Resource::GpuDecode, "thumb", path.as_deref()).await;
    let made = tauri::async_runtime::spawn_blocking(move || {
        let _permit = permit;
        storylight_ingest::blurred_thumbnail(&bytes)
    })
    .await;
    match made {
        Ok(Ok(out)) => thumb_ok(out),
        _ => thumb_not_found(),
    }
}

async fn thumb_plain_response(uri: &str) -> tauri::http::Response<Vec<u8>> {
    let t0 = std::time::Instant::now(); // the answer is timed from here, by how it was made (thumb_stats, #872)
    let Ok(url) = tauri::Url::parse(uri) else {
        return thumb_not_found();
    };
    let mut path: Option<String> = None;
    let mut px: u32 = 320;
    let mut stored = false;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "path" => path = Some(v.into_owned()),
            "px" => px = v.parse().unwrap_or(320),
            "stored" => stored = v == "1",
            _ => {}
        }
    }
    let Some(path) = path else {
        return thumb_not_found();
    };
    let px = px.clamp(16, 1024);
    // #1188: from what is stored or not at all; no decode, no permit
    if stored {
        return rendered::thumb_stored(CATALOG.get().cloned(), path, px).await.map_or_else(thumb_not_found, thumb_ok);
    }

    // Storylight's own picture first (#645): the tile made from the photo's render, as Develop
    // shows it, edits included. The camera's JPEG below is only the stand-in until one is drawn.
    if let Some(cat) = CATALOG.get() {
        if let Some(bytes) = rendered::thumb_asked(cat.clone(), path.clone(), px).await {
            thumb_stats::note(thumb_stats::How::Rendered, t0);
            return thumb_ok(bytes);
        }
    }

    // Fast path: cache read only, no permit — hits never queue behind decodes.
    let p = path.clone();
    if let Ok(Some(bytes)) =
        tauri::async_runtime::spawn_blocking(move || storylight_ingest::thumbnail_cache_try(&p, px)).await
    {
        thumb_stats::note(thumb_stats::How::Cache, t0);
        return thumb_ok(bytes);
    }

    // Known-bad: answer immediately instead of re-running a decode that will
    // panic again. This is what keeps a library of unreadable DNGs from
    // re-decoding on every render. The catalog read runs on the blocking pool, not on
    // an async worker (SHL-14).
    let known = path.clone();
    let known_bad = tauri::async_runtime::spawn_blocking(move || {
        CATALOG.get().is_some_and(|cat| matches!(cat.decode_error(&known), Ok(Some(_))))
    })
    .await
    .unwrap_or(false);
    if known_bad {
        thumb_stats::note(thumb_stats::How::None, t0);
        return thumb_not_found();
    }

    // Miss: generate under the GpuDecode admission cap. thumbnail_cached
    // re-checks the cache first, so requests racing on the same tile mostly
    // collapse to one decode.
    let permit = tasks::acquire_as(tasks::Resource::GpuDecode, "thumb", Some(&path)).await;
    let record = path.clone();
    let made = tauri::async_runtime::spawn_blocking(move || {
        // While the splash is up, Home's first thumbnails (~146 misses of 0.4-2.5 s each at JW's 12-11 launch: Home's tiles
        // come from a new seed each visit, #919) decode below normal priority, so the splash's animation gets the processor
        // first (JW 2026-11-21: "If we have to slow down loading so that the animation isn't jerky, do that").
        let _low = splash::LowWhileSplash::new();
        let before = file_stamp(&path);
        (storylight_ingest::thumbnail_cached(&path, px), before)
    })
    .await;
    // The permit is for the decode; the bookkeeping below does not hold it (SHL-14).
    drop(permit);
    match made {
        Ok((Ok(bytes), _)) => {
            thumb_stats::note(thumb_stats::How::Decode, t0);
            thumb_ok(bytes)
        }
        Ok((Err(e), before)) => {
            thumb_stats::note(thumb_stats::How::None, t0);
            // A failure that comes from what is in the file is deterministic: the same file will
            // fail the same way. Record it so the UI can explain itself and so we stop paying for
            // the decode on every re-render. A failure to read the file at all (a lock, an offline
            // placeholder, an unplugged card, a flaky read), or of a file that changed while it was
            // being decoded, says nothing about the file: it is not recorded, and the next request
            // tries again (#261).
            let why = e.to_string();
            let read_failure = storylight_ingest::is_read_failure(&e);
            let _ = tauri::async_runtime::spawn_blocking(move || {
                if should_record_decode_error(read_failure, before, file_stamp(&record), file_reads(&record)) {
                    if let Some(cat) = CATALOG.get() {
                        let _ = cat.set_decode_error(&record, &why);
                    }
                }
            })
            .await;
            thumb_not_found()
        }
        Err(_) => thumb_not_found(),
    }
}

/// A file's size and modified time, as the decode saw it; `None` when it cannot be statted.
fn file_stamp(path: &str) -> Option<(u64, std::time::SystemTime)> {
    let m = std::fs::metadata(path).ok()?;
    if !m.is_file() {
        return None;
    }
    Some((m.len(), m.modified().ok()?))
}

/// Does the file open and give up its first bytes right now?
fn file_reads(path: &str) -> bool {
    use std::io::Read;
    std::fs::File::open(path).and_then(|mut f| f.read(&mut [0u8; 16])).is_ok()
}

/// Whether a failed thumbnail decode is recorded as "undecodable" (#261): only when the failure was
/// not a read failure, the file's size and time are the same after the decode as before it, and the
/// file opens and reads now (analysis::measure's rule).
fn should_record_decode_error(
    read_failure: bool, before: Option<(u64, std::time::SystemTime)>, after: Option<(u64, std::time::SystemTime)>, reads: bool,
) -> bool {
    !read_failure && reads && before.is_some() && before == after
}

/// How long a launch waits for a Storylight that is still exiting (its flush and catalog backup run to the end of the
/// process) before it gives up and does not start (#412).
const PROCESS_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

fn main() {
    applog::startup("process starts"); // #927: the clock's zero
    configure_allocator();
    // One Storylight owns the catalog from its start to the end of its exit flush and backup: the single-instance
    // plugin's own mutex is let go as the exit begins, so a quick relaunch used to start a second copy on the same
    // catalog (#412). Held until the process ends, which is after the flush and the backup.
    let _process_lock = match process_lock::acquire("Local\\Storylight.process", PROCESS_LOCK_WAIT) {
        Ok(lock) => lock,
        Err(process_lock::Held) => {
            eprintln!("Another Storylight is still running or still closing (saving and backing up the catalog); not starting a second one.");
            // Not silent: a double-click that starts nothing looks like a broken app.
            process_lock::tell_still_closing();
            std::process::exit(0);
        }
    };
    // `--mcp` used to turn this exe into a second MCP process (its own catalog,
    // its own copy of the app). That is retired: the MCP server now lives in the
    // running app and is reached by the tiny `storylight-mcp` relay. An old
    // registration still passing --mcp lands here — say so and exit, rather than
    // launching a second app window.
    if std::env::args().any(|a| a == "--mcp") {
        eprintln!(
            "`storylight.exe --mcp` is retired: the MCP server now lives in the running app. \
             Re-run Setup in Storylight's Advanced settings so Claude Code launches \
             `storylight-mcp` (the thin relay) instead."
        );
        std::process::exit(1);
    }
    applog::init();
    // Third-party decoder panics we already catch must not flood the log.
    storylight_ingest::install_panic_filter();
    // #1119: before the builder makes the window (and with it WebView2's folder), and after the process lock, so no Storylight is using either.
    page_storage::carry_at_start();
    // Build the DCP profile index now, in the background, so the first photo
    // open finds it ready. Scanning + parsing every .dcp on the machine (~4,000+
    // with Lightroom) was the bulk of a ~70 s first-open freeze when it ran on
    // the interactive path (2026-08-16); it is a startup chore, so it warms at
    // below-normal priority off the open path.
    // The histogram's shader compiles on its own thread after a viewport is made: Develop waits for this fact instead of asking on a timer (#627).
    storylight_pipeline::set_histogram_ready_hook(|| crate::bus_bridge::publish("histogram.ready", serde_json::json!({})));
    storylight_pipeline::dcp::set_cache_file(storylight_ingest::localdata::local_data_dir().join("dcp-index.tsv"));
    storylight_pipeline::dcp::warm_index(|s| {
        // Remembered between launches (dcp-index.tsv), so after the first run
        // `parsed` should be 0 and this a fraction of a second.
        applog::perf(
            &format!("dcp profile index ({} profiles, {} read)", s.files, s.parsed),
            s.ms as f64,
            2000.0,
        );
    });
    // The three cache sweeps (the thumbnails #91, the analysis and signature records #50, the rendered pictures #605), once per launch:
    // Io chores at background priority in the task system, so they show in the Tasks panel and wait for the health gate like every
    // other chore (#499).
    launch_sweeps::start();
    tauri::Builder::default()
        // Single-instance guard, registered first so it runs before anything
        // else. A second launch triggers this callback in the *running* instance
        // (focus its window) and the newcomer exits — no more orphaned copies.
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            applog::sys("second-instance launch deflected; focusing existing window");
            if let Some(w) = app.get_webview_window("main") {
                // Still hidden for the splash (splash.rs): leave it to the splash, which shows it within 2.5 s; showing it now
                // would show the black window the hiding avoids.
                if !w.is_visible().unwrap_or(true) {
                    return;
                }
                let _ = w.unminimize();
                let _ = w.show();
                let _ = w.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        // Thumbnails are served over a custom scheme (the webview requests
        // http://thumb.localhost/) instead of travelling as base64 data URIs.
        // Even this async variant's *closure* runs on the Windows UI thread, so
        // it must do nothing but capture and hop to the async runtime.
        // Winnow's 100% crops: preview://localhost/?path=&cx=&cy=&size= (previews.rs).
        .register_asynchronous_uri_scheme_protocol("preview", |ctx, request, responder| {
            let uri = request.uri().to_string();
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                responder.respond(if privacy::uri_refused(&app, &uri) { thumb_refused() } else { preview_response(&uri).await });
            });
        })
        // Rendered pictures for full-view: rendered://localhost/?path=&px= (rendered.rs).
        .register_asynchronous_uri_scheme_protocol("rendered", |ctx, request, responder| {
            let uri = request.uri().to_string();
            let origin = request.headers().get("Origin").cloned();
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let res = if privacy::uri_refused(&app, &uri) { thumb_refused() } else { rendered_response(&uri).await };
                responder.respond(readable_by_the_page(res, origin.as_ref()));
            });
        })
        .register_asynchronous_uri_scheme_protocol("thumb", |ctx, request, responder| {
            let uri = request.uri().to_string();
            let origin = request.headers().get("Origin").cloned();
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let res = if privacy::uri_refused(&app, &uri) { thumb_refused() } else { thumb_response(&uri).await };
                responder.respond(readable_by_the_page(res, origin.as_ref()));
            });
        })
        // #927: the webview has loaded index.html (the splash's own line follows: its first frame, after the page began)
        .on_page_load(|_webview, payload| {
            if matches!(payload.event(), tauri::webview::PageLoadEvent::Finished) {
                applog::startup("webview loaded index.html");
            }
        })
        .setup(|app| {
            // The splash holds the launch's other work until it has gone, 20 s at most (splash.rs).
            splash::start();
            splash::show_by_deadline(app.handle().clone());
            // #927: setup runs with the window already created (its webview cannot load until setup returns)
            applog::startup("window created, setup begins");
            // Before anything can serve a thumbnail: privacy::uri_refused asks it about every thumb:// request.
            app.manage(privacy::PrivacyState::default());
            tasks::init(app.handle().clone());
            // The message bus: install the backend→frontend bridge and the
            // diagnostic subscriber before any command can publish.
            bus_bridge::init(app.handle().clone());
            // The health monitor service: sample the machine and publish health
            // transitions on the bus. Scores the disk the catalog/caches live on.
            let health_disk = app
                .path()
                .app_local_data_dir()
                .unwrap_or_else(|_| std::path::PathBuf::from("."));
            health::init(app.handle().clone(), health_disk);
            let _ = VIEWPORT_APP.set(app.handle().clone());
            // Catalog open + every catalog-dependent service. A failure here —
            // most likely the catalog is a NEWER schema than this build — used to
            // propagate out of `setup`, so Tauri panicked and the window flashed
            // open then vanished. Instead we record it and still return Ok: the
            // window opens on the intro screen and the UI shows a dialog (it polls
            // `startup_error`), with an OK button that quits.
            //
            // It runs on a worker thread (#946): setup returns at once, the window thread goes on to make the webview, and the splash (the
            // page's own HTML) is on screen while the catalog opens and the services start. Run inside setup, the 7 s catalog open kept
            // the window thread from pumping its messages, so the page could not even be made until it was done. The page holds every
            // command that needs the catalog until `startup_error` answers (ui/startup-gate.js); a panic is reported the same way, so the
            // splash never waits for ever. Nothing before this line opens the catalog or touches a file of the library.
            let app = app.handle().clone();
            crate::spawn::spawn_named("startup", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
            let startup: Result<(), Box<dyn std::error::Error>> = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| -> Result<(), Box<dyn std::error::Error>> {
                // Dev hook: force the fatal-startup path so the error dialog can be
                // exercised without an actual bad catalog. Set SL_SIMULATE_STARTUP_ERROR.
                if std::env::var("SL_SIMULATE_STARTUP_ERROR").is_ok() {
                    return Err("Simulated startup error: this catalog was written by a \
                                newer version of Storylight (schema v99); this build \
                                understands v10. Update Storylight rather than letting an \
                                older build write to it."
                        .into());
                }
                // The catalog opens (and, first run after the update, migrates the
                // JSON ledger) before any command can run.
                let t = std::time::Instant::now();
                splash::step_start("catalog"); // the splash's checklist lists it (#967)
                applog::startup("catalog open begins");
                let (catalog, recovery) = storylight_catalog::Catalog::open_default()?;
                applog::startup("catalog open ends");
                if let Some(note) = recovery {
                    applog::warn("sys", &note);
                    splash::notice("catalog-rebuilt", None); // set aside at this open: the splash says so (#966)
                }
                // Names that lost out when two spellings of one stack's key were
                // merged (the original rows are in the catalog's meta table under
                // grouping_keys_backup_*), so a missing name can be found.
                if let Ok(Some(e)) = catalog.meta_take("grouping_keys_rekey_error") {
                    applog::warn("sys", &format!("grouping key re-key failed (nothing changed; tried again at the next open): {e}"));
                }
                if let Ok(Some(lost)) = catalog.meta_take("grouping_keys_collisions") {
                    for line in lost.lines() {
                        applog::warn("sys", &format!("grouping key re-key: {line}"));
                    }
                }
                // where the open's time went, step by step (#946)
                for (name, ms) in storylight_catalog::Catalog::take_open_steps() {
                    applog::perf(&format!("catalog open: {name}"), ms, 200.0);
                }
                applog::sys("catalog open");
                applog::perf("catalog open", t.elapsed().as_secs_f64() * 1000.0, 500.0);
                // Retire collections today's scan rules would never have created —
                // scratch directories and app output that were registered before
                // those rules existed. Registered-source rows with no stacks only;
                // see prune_excluded_collections.
                match catalog.prune_excluded_collections() {
                    Ok(removed) if !removed.is_empty() => {
                        applog::sys(&format!(
                            "unregistered {} excluded collection(s): {}",
                            removed.len(),
                            removed.join(", ")
                        ));
                    }
                    Err(e) => applog::warn("catalog", &format!("pruning collections failed: {e}")),
                    _ => {}
                }
                let catalog = std::sync::Arc::new(catalog);
                let _ = CATALOG.set(catalog.clone());
                // The catalog step is the OPEN (and what it set aside), nothing after it: its time is the catalog's own (#1029; the 18:13 splash
                // said 5.5 s for 44 ms because the step ran to the end of this worker). The services are the next step.
                splash::step_end("catalog", true);
                splash::step_start("services");
                // The whole-file integrity check no longer holds the open back (#949): it runs here, once the launch has settled, at low priority.
                spawn_catalog_check(storylight_catalog::catalog_path());
                // The caches key on a file's content (#50); the catalog remembers each file's key beside its stamp.
                {
                    let (cat, peeker) = (catalog.clone(), catalog.clone());
                    storylight_ingest::contentkey::set_provider(move |p| cat.content_key(p).ok().map(|c| c.key), move |p| peeker.content_key_peek(p));
                    storylight_library::register_cache_adopters();
                    cache_keys::init();
                    deep_worker::watch_edits(); // #933: a photo's Trained denoise switch, however it was set, starts or stops its work
                }
                // The exit backup misses a kill, a crash or a shutdown, so a backup a day old (or none) is
                // renewed shortly after launch (#385): off the window thread, after the catalog is open and the
                // first screen has had its work, so the launch itself is no slower.
                {
                    let cat = catalog.clone();
                    let _ = crate::spawn::spawn_named("backup-age-check", crate::spawn::Kind::Place(crate::spawn::Place::Upkeep), crate::spawn::Prio::Normal, move || {
                        crate::tasks::wait_after_splash_unless_red(); // was a fixed 45 s (#983 D2c): after the splash, and not while the processor is red
                        let age = cat.newest_backup_age();
                        let line = match age {
                            Some(a) => format!("newest catalog backup is {:.1} h old", a.as_secs_f64() / 3600.0),
                            None => "no catalog backup yet".to_string(),
                        };
                        if !storylight_catalog::backup_due(age, std::time::Duration::from_secs(24 * 3600)) {
                            applog::sys(&format!("{line}; none needed"));
                            return;
                        }
                        match cat.backup(storylight_catalog::backup::Why::Startup) {
                            Ok(file) => applog::sys(&format!("{line}; catalog backup taken at startup: {}", file.display())),
                            Err(e) => applog::warn("sys", &format!("{line}; catalog backup at startup failed: {e}")),
                        }
                    });
                }
                // XMP sidecar writer (the catalog crate's `SidecarWriter`, #103). **Woken by the message bus**, not by a
                // poll: the events that dirty a sidecar announce themselves on the bus (`photo.flag.`, `develop.`), so the
                // drain subscribes and sleeps until one arrives (an idle app runs no queries). A flag or a crop reaches its
                // sidecar once the debounce allows; the Exit handler flushes once more regardless.
                {
                    let writer = storylight_catalog::writer::SidecarWriter::spawn(catalog.clone(), std::sync::Arc::new(AppDrainSink), |n| {
                        applog::proc(&format!("xmp sidecars written: {n}"));
                    });
                    for topic in ["photo.flag.", "develop."] {
                        let writer = writer.clone();
                        // The subscription is RAII, so it must be leaked to live
                        // as long as the app: there is nowhere here to own it.
                        std::mem::forget(storylight_bus::bus().subscribe(storylight_bus::Filter::prefix(topic), move |_m| writer.wake()));
                    }
                }
                // The screen the UI reports, read by the MCP server's `screen_get`
                // (hosted below, in this process). Shared as an Arc so the MCP thread
                // holds only this, nothing Tauri-owned.
                let screen: uistate::Shared = std::sync::Arc::new(Mutex::new(None));
                // an edit the app cannot read is kept, not overwritten, by the next write (#267). Before the receivers below and the MCP pipe:
                // a develop write that arrives the moment they are live must meet the check (#1040 f)
                storylight_catalog::set_develop_validator(|s| serde_json::from_str::<DevelopEdit>(s).is_ok());
                // Changes to the user's data are requests with one receiver
                // each; register them before anything can send one, the MCP
                // server's tool calls included (MSG-24).
                commands::init(catalog.clone());
                ui_writes::init(catalog.clone());
                // PrivacyState is managed in setup, before this worker starts (it needs no catalog): thumb:// asks it about every
                // request, and here, after CATALOG is set, a request could have found it missing and panicked (Fresh Perspective
                // review, 2026-11-21). The MCP server below takes a clone of it (#707).
                // The backend's events in the event log name a collection by id, and know a shut one (#818): after the state exists.
                page_events::init(catalog.clone(), app.state::<privacy::PrivacyState>().inner().clone());
                // The event log's keeper: rolls finished days up, compresses them, expires the old (#819); a low-priority thread, after a pause.
                rollup::spawn_keeper(catalog.clone());
                // The MCP server, hosted in THIS process (never a second app),
                // reached over a named pipe by the thin `storylight-mcp` relay. Its
                // own thread (it blocks on connections forever); holds only clones
                // of the catalog Arc and the live screen state.
                {
                    let ctx = mcp::McpCtx { catalog: catalog.clone(), screen: screen.clone(), privacy: app.state::<privacy::PrivacyState>().inner().clone() };
                    let _ = crate::spawn::spawn_named("mcp-pipe", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || mcp::serve_pipe(ctx));
                }
                // Command timing: the collector and the bus sink. The dev store takes its rows in dev mode only; the flight recorder (#763)
                // runs in every build, and the traces folder is kept to its caps (a cache: pruned off the main path).
                timing::init();
                timing::configure(&devtools::settings(&catalog).unwrap_or_default());
                let _ = crate::spawn::spawn_named("storylight-traces-prune", crate::spawn::Kind::Place(crate::spawn::Place::Upkeep), crate::spawn::Prio::Normal, flight_trace::prune_at_startup);
                app.manage(UiScreen(screen));
                // Read the lensfun database (if a folder is set) before the first open
                // needs it: a startup chore, at below-normal priority.
                {
                    let catalog = catalog.clone();
                    let _ = crate::spawn::spawn_named("lensfun-warm", crate::spawn::Kind::Place(crate::spawn::Place::Upkeep), crate::spawn::Prio::Lower, move || {
                        lens::warm(&catalog);
                    });
                }
                // the photos the camera blended from several exposures: their picture keys carry a marker (#716)
                storylight_ingest::multiexp::mark(catalog.multi_exposure_paths().unwrap_or_default());
                pause::spawn_watchdog(library_cmds::resume_background); // a pause not renewed or released lapses (#255)
                // a Reset to drafts the last run did not finish gives its kept stacks back (#257)
                commands::stack::recover_resets(&catalog);
                // photos deleted from disk wait in a hidden holding folder; the due ones go to the Recycle Bin, now and every minute (#859)
                commands::photo_delete::spawn_purger(catalog.clone());
                resume::spawn_after_startup(catalog.clone()); // the recent collections' queued work comes back (#551)
                commands::update_check::spawn(catalog.clone()); // #1090: nothing starts while the repository is not named
                autoadd::start(catalog.clone()); // #1138: new folders are added by themselves, on a thread of its own, once the splash has gone
                render::note_settings(&catalog.settings());
                storylight_library::describe_words::set_auto_tag(catalog.settings().auto_tag_images); // #1064
                commands::saves::describe_words_load(&catalog); // the tag words in force: the catalog's row, the old file once, or the defaults (#1064)
                app.manage(CatalogState(catalog));
                // A child window belongs to the thread that makes it and needs that thread's message loop: the window's own thread makes
                // it, and this one waits for the answer.
                splash::step_end("services", true);
                splash::step_start("window"); // the wait for the window's thread, which grows when the machine is busy
                let window = app.get_webview_window("main").expect("main window");
                set_browser_keys(&window, browser_keys_wanted(cfg!(debug_assertions), devtools::settings(&app.state::<CatalogState>().0).map(|d| d.dev_mode).unwrap_or(false))); // #1115
                let parent = window.hwnd()?.0 as isize;
                let (tx, rx) = std::sync::mpsc::channel();
                app.run_on_main_thread(move || {
                    let made = create_viewport_child(HWND(parent as *mut std::ffi::c_void)).map(|h| h.0 as isize).map_err(|e| e.to_string());
                    let _ = tx.send(made);
                })?;
                let child = rx.recv().map_err(|e| e.to_string())??;
                cutout::init(child);
                app.manage(AppState { render: render::spawn_viewport(child, app.clone()) });
                app.manage(decodes::init(decode_job));
                splash::step_end("window", true);
                Ok(())
            }))
            .unwrap_or_else(|_| Err("Storylight's startup failed (a panic; see the log).".into()));
            let startup_ok = startup.is_ok();
            if let Err(e) = startup {
                applog::sys(&format!("FATAL startup: {e}"));
                let _ = STARTUP_ERROR.set(e.to_string());
            }
            applog::startup("startup worker done (catalog and services ready)");
            splash::fail_running(); // a failure or a panic anywhere above: the step that was running failed (a step already ended stays as it ended)
            startup_done();
            })?;
            applog::startup("setup returns (the webview loads now)");
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            set_viewport_rect,
            set_viewport_cutout,
            open_preview,
            winnow_page,
            winnow_release,
            fullview_release,
            winnow_points,
            open_image,
            set_params,
            develop_settled,
            set_lens_correction,
            trained_denoise_state,
            trained_denoise_cache,
            trained_denoise_cache_clear,
            set_crop_tool,
            set_mask_overlay,
            set_band_overlay,
            set_spot_guides,
            set_mask_overlay_style,
            set_viewport_surround,
            background_get,
            mask_overlay_coverage,
            mask_thumbs,
            look_previews_start,
            look_previews_stop,
            art_filter_tiles::art_filter_previews_start,
            art_filter_tiles::art_filter_previews_stop,
            mask_thumb,
            set_zoom_panes,
            set_window_title,
            set_viewport_cursor,
            histogram,
            startup_error,
            splash::splash_done,
            splash::splash_shown,
            splash::splash_progress,
            quit_app,
            close_ready,
            build_info,
            log_events,
            catalog_damage_get,
            lightroom_running,
            ui_screen_report,
            claude_code_status,
            claude_code_setup,
            command_list,
            keymap_get,
            keymap_defaults,
            dev_settings_get,
            dev_overview,
            ui_location_get,
            tasks_list,
            auto_pending::auto_pending_list,
            processing::processing_current,
            processing::processing_close,
            bus_bridge::bus_publish,
            bus_bridge::bus_request,
            timing::timing_report,
            timing::long_frames_report,
            develop_input::text_typing,
            timing::dev_long_frames,
            flight_trace::flight_traces_list,
            timing::inputs_report,
            timing::dev_inputs,
            timing::dev_timings,
            timing::dev_queues,
            timing::dev_timings_clear,
            timing::dev_timings_export,
            ingest_cmds::ingest_devices,
            ingest_cmds::ingest_settings,
            ingest_cmds::ingest_scan,
            ingest_cmds::ingest_duplicates,
            ingest_cmds::ingest_rename_preview,
            ingest_cmds::ingest_skipped,
            ingest_cmds::ingest_importing,
            ingest_cmds::ingest_destination,
            ingest_cmds::import_places,
            ingest_cmds::import_subfolders,
            ingest_cmds::import_dest_resolve,
            ingest_cmds::ingest_delete_preview,
            ingest_cmds::ingest_reveal,
            library_cmds::library_collections,
            library_cmds::library_prints,
            library_cmds::folder_states,
            library_cmds::library_words_available,
            library_cmds::describe_words_get,
            library_cmds::library_words_search,
            library_cmds::library_grid,
            privacy::collection_privacy_get,
            privacy::collection_lock_prepare,
            privacy::collection_unlock,
            privacy::collection_relock,
            privacy::collection_lock_remove_prepare,
            library_cmds::library_child_collections,
            library_cmds::library_describe,
            library_cmds::library_scan,
            library_cmds::library_open,
            clipboard::photo_clipboard_set,
            library_cmds::library_seed_sidecars,
            library_cmds::library_stacking_params,
            library_cmds::library_pause_background,
            library_cmds::library_flags,
            library_cmds::library_labels,
            library_cmds::library_label_names,
            library_cmds::library_scores,
            library_cmds::library_shortlist,
            library_cmds::library_dims,
            library_cmds::library_crops,
            fill::rendered_fill_start,
            fill::rendered_have,
            fill::rendered_refresh,
            fill::rendered_tile_from_develop,
            fill::develop_still,
            library_cmds::library_brackets,
            library_cmds::library_search,
            library_cmds::home_data,
            library_cmds::home_gone,
            library_cmds::library_quality,
            library_cmds::library_exif,
            library_cmds::library_image_stats,
            library_cmds::photo_analysis,
            library_cmds::library_undecodable,
            library_cmds::library_verify_failures,
            export_room::export_room,
            export::export_status,
        ])
        .build(tauri::generate_context!())
        .expect("error while building Storylight")
        .run(|app, event| {
            // Closing the window while photos are being moved: cancel the close
            // and let the page ask "Haven't finished moving photos. Quit
            // anyway?" (JW, 2026-08-30). The page answers by calling quit_app,
            // which exits without another close request. Nothing here waits.
            // The embedding of every photo (a background chore) runs on one thread while the window is in front.
            if let tauri::RunEvent::WindowEvent { event: tauri::WindowEvent::Focused(front), .. } = &event {
                storylight_library::describe::set_in_foreground(*front);
                if *front {
                    autoadd::front();
                }
            }
            if let tauri::RunEvent::WindowEvent { label, event: tauri::WindowEvent::CloseRequested { api, .. }, .. } = &event {
                let moves = library_cmds::moves_in_progress();
                let now = std::time::Instant::now();
                let mut last = LAST_CLOSE_HELD.lock().unwrap_or_else(|e| e.into_inner());
                match close_action(moves, *last, CLOSE_FLUSHED.load(std::sync::atomic::Ordering::SeqCst), now) {
                    CloseAction::Hold => {
                        *last = Some(now);
                        api.prevent_close();
                        use tauri::Emitter;
                        let _ = app.emit_to(label.as_str(), "app://close-blocked", serde_json::json!({ "moves": moves }));
                        applog::sys(&format!("window close held: {moves} move(s) to a new collection not finished"));
                    }
                    CloseAction::Flush => {
                        // The page sends its pending Develop save and waits for the writes in flight (#411); the
                        // window closes when it answers `close_ready`, or after CLOSE_FLUSH_WAIT if it never does.
                        api.prevent_close();
                        use tauri::{Emitter, Manager};
                        let _ = app.emit_to(label.as_str(), "app://closing", serde_json::json!({}));
                        let (app, label) = (app.clone(), label.clone());
                        let _ = crate::spawn::spawn_named("close-flush", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
                            std::thread::sleep(CLOSE_FLUSH_WAIT);
                            if !CLOSE_FLUSHED.swap(true, std::sync::atomic::Ordering::SeqCst) {
                                applog::warn("sys", "the page did not answer the close in time; closing the window anyway");
                                if let Some(w) = app.get_webview_window(&label) {
                                    let _ = w.close();
                                }
                            }
                        });
                        if moves > 0 {
                            applog::warn("sys", &format!("window closing on a second request with {moves} move(s) unfinished"));
                        }
                    }
                    CloseAction::Allow => {
                        if moves > 0 {
                            applog::warn("sys", &format!("window closed on a second request with {moves} move(s) unfinished"));
                        }
                        // The exit work (the sidecar drain, the backup) runs on its own thread, not on this one (#965): the close is held
                        // while the window goes out of sight, and the thread asks for the exit when the work is done.
                        if !EXIT_WORK_DONE.load(std::sync::atomic::Ordering::SeqCst) {
                            api.prevent_close();
                            begin_exit(app);
                        }
                    }
                }
            }
            // Stop the render thread: sent, not waited on, so a busy GPU never
            // holds up the exit.
            if let tauri::RunEvent::Exit = event {
                if let Some(s) = app.try_state::<AppState>() {
                    s.render.send(render::Msg::Quit);
                }
            }
            // A move waiting for an earlier move out of the same folder has not
            // started, so no photo is at risk; but it will not happen, and the
            // person who asked should be able to find that out.
            if let tauri::RunEvent::Exit = event {
                let n = library_cmds::queued_moves();
                if n > 0 {
                    applog::warn("sys", &format!("exit dropped {n} queued move(s) to a new collection that had not started"));
                }
            }
            // The log has its own writer thread (#761): let it finish what was logged before the process ends.
            if let tauri::RunEvent::Exit = event {
                applog::flush(std::time::Duration::from_millis(1500));
            }
            // Flush pending sidecars and take the catalog backup on a clean exit. The work starts at
            // `ExitRequested`, not `Exit`: the single-instance plugin releases its lock when it sees `Exit`, and a
            // second copy started in the gap between the lock and the backup would open the same catalog (#88, SHL-4).
            // It runs on its own thread (#965): this closure is the window's event loop, which must never be held by it. An exit asked for
            // before the work is done is held (prevent_exit); the thread asks again when the work is over, and that one goes through.
            if let tauri::RunEvent::ExitRequested { api, .. } = &event {
                if !EXIT_WORK_DONE.load(std::sync::atomic::Ordering::SeqCst) {
                    api.prevent_exit();
                    begin_exit(app);
                }
            }
            // `Exit` with the work never asked for (nothing asked for the exit first): it still runs, here, once; it is the last thing.
            if let tauri::RunEvent::Exit = event {
                exit_work(app);
            }
        });
}

#[cfg(test)]
mod browser_keys_tests {
    use super::browser_keys_wanted;

    /// #1115: a release build turns the WebView's browser keys off (Ctrl+F, F5, Ctrl+P, zoom, devtools); a debug build or Developer mode keeps them
    #[test]
    fn a_release_build_without_developer_mode_has_no_browser_keys() {
        assert!(!browser_keys_wanted(false, false), "release, no Developer mode: off");
        assert!(browser_keys_wanted(false, true), "Developer mode keeps the devtools");
        assert!(browser_keys_wanted(true, false), "a debug build keeps them");
    }

    /// #1115: the setting is made at start on the main window, from this rule and nothing else (so the test above is the whole of "off in release")
    #[test]
    fn the_main_window_gets_the_setting_from_that_rule_at_start() {
        let src = include_str!("main.rs");
        assert!(src.contains("set_browser_keys(&window, browser_keys_wanted(cfg!(debug_assertions)"), "the start-up code asks the rule");
        assert!(src.contains("SetAreBrowserAcceleratorKeysEnabled(on)"), "and sets WebView2's own accelerator setting");
    }
}

#[cfg(test)]
mod viewport_side_button_tests {
    use super::*;

    /// #877: the two side buttons over the native photo window reach the page as Back and Forward; no other button does.
    #[test]
    fn the_side_buttons_over_the_photo_are_back_and_forward() {
        assert_eq!(viewport_side_button_event(XBUTTON1), Some("viewport://mouse-back"));
        assert_eq!(viewport_side_button_event(XBUTTON2), Some("viewport://mouse-forward"));
        assert_eq!(viewport_side_button_event(0), None);
        assert_eq!(viewport_side_button_event(3), None);
    }
}

#[cfg(test)]
mod decode_guard_tests {
    use super::*;
    use storylight_pipeline::{CancelFlag, Cancelled, Decoded};

    /// A temp folder named for the test and this process (tests run in parallel).
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sl-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// An unreadable raw fails as an error, not a hang. A zeroed header never
    /// reaches rawler (it allocates gigabytes for one, #127), not even for the EXIF
    /// orientation of a file taken for a finished image.
    #[test]
    fn a_bad_raw_fails_cleanly() {
        let dir = scratch("bad-raw");
        let p = dir.join("bad.cr3");
        std::fs::write(&p, vec![0u8; 4096]).unwrap();
        for mapped in [true, false] {
            let e = decode_guarded(&p.to_string_lossy(), None, &CancelFlag::default(), mapped)
                .err()
                .expect("a zeroed raw does not decode");
            assert!(format!("{e:#}").contains("corrupt raw header"), "refused for its header (mapped {mapped}): {e:#}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A JPEG decodes like a raw does (#334): it comes back as an image, not a raw.
    #[test]
    fn a_jpeg_decodes_to_an_image() {
        let dir = scratch("jpeg-decodes");
        let jpg = dir.join("a.jpg");
        image::RgbImage::new(16, 8).save(&jpg).unwrap();
        let d = decode_guarded(&jpg.to_string_lossy(), None, &CancelFlag::default(), false).expect("a JPEG decodes");
        assert!(matches!(d, Decoded::Image(_)), "as an image, not a raw");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The first third-party image bytes through the guard (#334): an empty JPEG
    /// and a truncated one each fail as an error, not a hang.
    #[test]
    fn a_bad_jpeg_fails_cleanly() {
        let dir = scratch("bad-jpeg");
        let whole = dir.join("whole.jpg");
        image::RgbImage::from_fn(64, 64, |x, y| image::Rgb([x as u8 * 4, y as u8 * 4, 7])).save(&whole).unwrap();
        let bytes = std::fs::read(&whole).unwrap();
        assert!(bytes.len() > 100, "a JPEG longer than the cut");
        std::fs::write(dir.join("empty.jpg"), b"").unwrap();
        std::fs::write(dir.join("truncated.jpg"), &bytes[..100]).unwrap();
        for name in ["empty.jpg", "truncated.jpg"] {
            let path = dir.join(name).to_string_lossy().into_owned();
            let e = decode_guarded(&path, None, &CancelFlag::default(), false)
                .err()
                .unwrap_or_else(|| panic!("{name} does not decode"));
            assert!(format!("{e:#}").contains("failed to decode image"), "{name}: {e:#}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A decode whose flag is set stops with `Cancelled`, which the pool tells
    /// from a failure by downcast: the flag reaches the decoder.
    #[test]
    fn a_decode_whose_flag_is_set_stops_with_cancelled() {
        let dir = scratch("cancelled-decode");
        let jpg = dir.join("a.jpg");
        image::RgbImage::new(16, 8).save(&jpg).unwrap();
        let flag = CancelFlag::default();
        flag.set();
        let e = decode_guarded(&jpg.to_string_lossy(), None, &flag, false).err().expect("a cancelled decode makes nothing");
        assert!(e.downcast_ref::<Cancelled>().is_some(), "cancelled, not failed: {e:#}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod close_tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// #411: a close request is let through only after the page has flushed; a first request with nothing flushed
    /// asks the page to, whatever else; photos being moved are held first, as before.
    #[test]
    fn a_close_asks_the_page_to_flush_before_it_goes_through() {
        let now = Instant::now();
        assert_eq!(close_action(0, None, false, now), CloseAction::Flush, "nothing flushed yet: ask");
        assert_eq!(close_action(0, None, true, now), CloseAction::Allow, "flushed: go");
        assert_eq!(close_action(2, None, false, now), CloseAction::Hold, "photos being moved: hold (the page asks to quit)");
        // a second request within the hold window is not held again (it is how a hung page cannot keep the window
        // open); it still has to flush, and goes through once it has
        let soon = now + Duration::from_secs(1);
        assert_eq!(close_action(2, Some(now), false, soon), CloseAction::Flush);
        assert_eq!(close_action(2, Some(now), true, soon), CloseAction::Allow);
        // a request long after the hold is a new one: held again
        assert_eq!(close_action(2, Some(now), false, now + CLOSE_HOLD_WINDOW + Duration::from_secs(1)), CloseAction::Hold);
    }

    /// The shell's wait is longer than the page's own, so the page's answer is what usually closes the window.
    #[test]
    fn the_shells_wait_outlasts_the_pages() {
        assert!(CLOSE_FLUSH_WAIT > Duration::from_millis(2500) && CLOSE_FLUSH_WAIT <= Duration::from_secs(10));
    }
}

#[cfg(test)]
mod blank_tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::SeqCst};
    use std::time::Duration;

    fn run(decoded_by_then: bool, newer_open: bool) -> bool {
        let decoded = AtomicBool::new(decoded_by_then);
        let gen = AtomicU64::new(if newer_open { 8 } else { 7 });
        let sent = AtomicBool::new(false);
        tauri::async_runtime::block_on(blank_unless_decoded(Duration::from_millis(5), 7, || gen.load(SeqCst), &decoded, || sent.store(true, SeqCst)));
        sent.load(SeqCst)
    }

    /// #338: an open whose decode is not back after the delay blanks the screen (a cold open); one whose decode is
    /// back (a store hit) does not, so the previous photo stays up until the new one paints; and an open a newer
    /// one has replaced does not blank over the newer one.
    #[test]
    fn a_blank_is_sent_for_a_slow_open_and_not_for_a_store_hit_or_a_replaced_open() {
        assert!(run(false, false), "the decode is not back: blank");
        assert!(!run(true, false), "the decode is back: no blank");
        assert!(!run(false, true), "a newer open owns the screen: no blank");
    }

    /// The delay is under one frame of the flash it removes (a median 92 ms) and not so long a cold open waits.
    #[test]
    fn the_blank_delay_is_short() {
        assert!((20..=100).contains(&BLANK_AFTER_MS));
    }
}

#[cfg(test)]
mod mask_tests {
    use super::*;

    /// #147: a mask rides in the edit as JSON, in UI units, and reaches the pipeline in its own.
    /// #938: Hue is in degrees both ways, an old edit has none (0), it survives a save and a load, and one past 180 is refused by name.
    #[test]
    fn a_masks_hue_defaults_to_zero_survives_a_round_trip_and_is_refused_past_180() {
        let old: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [{ "local": { "exposure": 0.5 } }] })).unwrap();
        assert_eq!(old.masks[0].to_pipeline().local.hue, 0.0, "an edit written before Hue reads 0");
        let set: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [{ "name": "Lips", "local": { "hue": 45 } }] })).unwrap();
        assert_eq!(set.masks[0].to_pipeline().local.hue, 45.0, "degrees stay degrees");
        let back: DevelopEdit = serde_json::from_str(&serde_json::to_string(&set).unwrap()).unwrap();
        assert_eq!(back.masks[0].to_pipeline().local.hue, 45.0, "saved and loaded");
        assert!(mask_limit_problem(&set.masks).is_none(), "45 is in range");
        let edge: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [{ "local": { "hue": 180 } }, { "local": { "hue": -180 } }] })).unwrap();
        assert!(mask_limit_problem(&edge.masks).is_none(), "both ends are allowed");
        let past: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [{}, { "name": "Lips", "local": { "hue": 200 } }] })).unwrap();
        let why = mask_limit_problem(&past.masks).expect("refused");
        assert!(why.contains("mask 'Lips'") && why.contains("Hue") && why.contains("-180 to 180"), "{why}");
        assert_eq!(past.masks[1].to_pipeline().local.hue, 180.0, "the render clamps if one ever got through");
    }

    #[test]
    fn a_mask_in_an_edit_reaches_the_pipeline_in_its_units() {
        let edit: DevelopEdit = serde_json::from_value(serde_json::json!({
            "exposure": 0.3,
            "masks": [{
                "id": "a", "name": "Sky", "invert": true, "amount": 80,
                "components": [{ "op": "subtract", "invert": true, "kind": "luminance", "lo": 25, "lo_feather": 5, "hi": 75, "hi_feather": 10 }],
                "local": { "exposure": -0.7, "highlights": -40, "clarity": 20, "smooth": 60 }
            }]
        }))
        .unwrap();
        let m = edit.masks[0].to_pipeline();
        use storylight_pipeline::masks::{Kind, Op};
        assert!(m.invert && (m.amount - 0.8).abs() < 1e-6);
        assert_eq!((m.components[0].op, m.components[0].invert), (Op::Subtract, true));
        let Kind::Luminance { lo, lo_feather, hi, hi_feather } = m.components[0].kind else { panic!("a luminance range") };
        assert_eq!((lo, lo_feather, hi, hi_feather), (0.25, 0.05, 0.75, 0.1), "percent become fractions");
        assert_eq!((m.local.exposure, m.local.highlights, m.local.clarity, m.local.contrast), (-0.7, -0.4, 0.2, 0.0), "the local sliders are the global ones' units");
        assert!((m.local.smooth - 0.6).abs() < 1e-6, "Smooth (#907) is 0..100 over 100");
        let past: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [{ "local": { "smooth": 250 } }, { "local": { "smooth": -5 } }] })).unwrap();
        assert_eq!((past.masks[0].to_pipeline().local.smooth, past.masks[1].to_pipeline().local.smooth), (1.0, 0.0), "Smooth stays in 0..1");
        // a hue range: degrees stay degrees, the saturation floor is a fraction
        let sky: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [{ "components": [{ "kind": "hue", "hue": 725, "width": 40, "feather": 500, "min_sat": 20 }] }] })).unwrap();
        let Kind::Hue { center, width, feather, min_sat } = sky.masks[0].to_pipeline().components[0].kind else { panic!("a hue range") };
        assert_eq!((center, width, feather, min_sat), (5.0, 40.0, 180.0, 0.2), "725 degrees is 5, the soft edge is kept inside the circle");
        // gradients: percent of the picture become fractions, the radii of its height
        let g: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [{ "components": [
            { "kind": "linear", "x0": 25, "y0": 0, "x1": 75, "y1": 100 },
            { "kind": "radial", "cx": 40, "cy": 60, "rx": 20, "ry": 30, "radial_feather": 25 }
        ] }] })).unwrap();
        let comps = g.masks[0].to_pipeline().components;
        assert_eq!(comps[0].kind, Kind::Linear { x0: 0.25, y0: 0.0, x1: 0.75, y1: 1.0 });
        assert_eq!(comps[1].kind, Kind::Radial { cx: 0.4, cy: 0.6, rx: 0.2, ry: 0.3, feather: 0.25, angle: 0.0 });
        // an edit stored before masks existed has none, and a mask with little in it has the defaults
        let old: DevelopEdit = serde_json::from_value(serde_json::json!({ "exposure": 1.0 })).unwrap();
        assert!(old.masks.is_empty());
        let bare: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [{}] })).unwrap();
        let b = bare.masks[0].to_pipeline();
        assert!((b.amount - 1.0).abs() < 1e-6 && b.components.is_empty() && !b.invert, "Amount is full unless the mask says");
        // and the round trip through JSON keeps it
        let back: DevelopEdit = serde_json::from_value(serde_json::to_value(&edit).unwrap()).unwrap();
        assert_eq!(back.masks[0].components[0].op, OpEdit::Subtract);
        assert_eq!(back.masks[0].name, "Sky");
    }

    /// #853: the eye. A mask with `enabled: false` reaches the pipeline with no local sliders, but the same selection, so a mask that
    /// reads it still gets its alpha; an edit with no `enabled` is on; the flag survives the round trip.
    #[test]
    fn a_mask_with_its_eye_shut_adds_nothing_but_is_still_read() {
        use storylight_pipeline::masks::{alphas, Pixel};
        let edit: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [
            { "id": "sky", "name": "Sky", "enabled": false, "amount": 80, "components": [{ "kind": "luminance", "lo": 50, "hi": 100 }], "local": { "exposure": 1.5, "contrast": 30, "texture": 40 } },
            { "id": "read", "name": "Reader", "components": [{ "kind": "mask", "mask": "sky" }], "local": { "exposure": -0.5 } },
            { "id": "on", "name": "On", "components": [{ "kind": "luminance" }], "local": { "exposure": 0.7 } }
        ] })).unwrap();
        let ids: Vec<String> = edit.masks.iter().map(|m| m.id.clone()).collect();
        let pm: Vec<_> = edit.masks.iter().map(|m| m.to_pipeline_in(&[], &ids)).collect();
        assert!(!edit.masks[0].enabled && edit.masks[1].enabled && edit.masks[2].enabled, "off only where the edit says so");
        assert_eq!((pm[0].local.exposure, pm[0].local.contrast, pm[0].local.texture), (0.0, 0.0, 0.0), "a mask with its eye shut applies no sliders");
        assert!((pm[1].local.exposure + 0.5).abs() < 1e-6 && (pm[2].local.exposure - 0.7).abs() < 1e-6, "the others keep theirs");
        assert!((pm[0].amount - 0.8).abs() < 1e-6 && pm[0].components.len() == 1, "its selection is the same");
        let bright = Pixel { luma: 0.9, ..Pixel::default() };
        let a = alphas(&pm, bright);
        assert!(a[0] > 0.7, "the shut mask's alpha is still worked out: {}", a[0]);
        assert!((a[1] - a[0]).abs() < 1e-6, "and the mask that reads it gets that alpha: {} vs {}", a[1], a[0]);
        // a stored edit with no `enabled` is on, and the flag round-trips
        let bare: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [{}] })).unwrap();
        assert!(bare.masks[0].enabled);
        let back: DevelopEdit = serde_json::from_value(serde_json::to_value(&edit).unwrap()).unwrap();
        assert!(!back.masks[0].enabled && back.masks[1].enabled, "enabled false is kept through the edit's JSON");
    }

    /// #151: a raster component names its raster by id; the edit's rasters get layers in the order they
    /// appear, the same raster shares one, and one that is on no layer selects nothing.
    #[test]
    fn raster_components_find_their_layers_by_id() {
        use storylight_pipeline::masks::Kind;
        let edit: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [
            { "components": [{ "kind": "raster", "raster": "sky" }, { "kind": "luminance" }] },
            { "components": [{ "kind": "raster", "raster": "plants" }, { "kind": "raster", "raster": "sky", "op": "subtract" }, { "kind": "raster" }] }
        ] })).unwrap();
        let layers = raster_layers(&edit.masks);
        assert_eq!(layers, vec!["sky".to_string(), "plants".to_string()], "first appearance, once each, none for an empty id");
        let (a, b) = (edit.masks[0].to_pipeline_with(&layers), edit.masks[1].to_pipeline_with(&layers));
        assert_eq!(a.components[0].kind, Kind::Raster { layer: 0 });
        assert_eq!((b.components[0].kind, b.components[1].kind), (Kind::Raster { layer: 1 }, Kind::Raster { layer: 0 }));
        assert_eq!(b.components[2].kind, Kind::Raster { layer: u32::MAX }, "no id, no layer");

        // and a pixel that a missing layer reads is nothing
        assert_eq!(b.alpha(storylight_pipeline::masks::Pixel::default()), 0.0);
    }

    /// #865: the thumbnail command draws a gradient mask on the CPU at the picture's shape, answers null for a brightness rule (which reads
    /// the photo), and null for an index that is not there.
    #[test]
    fn the_mask_thumbnail_is_drawn_for_a_gradient_and_left_to_the_gpu_for_a_colour_rule() {
        use base64::Engine;
        let edit: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [
            { "id": "m-grad", "components": [{ "kind": "linear", "x0": 50, "y0": 10, "x1": 50, "y1": 90 }] },
            { "id": "m-lum", "components": [{ "kind": "luminance", "lo": 50 }] }
        ] })).unwrap();
        let t = mask_thumb_blocking(edit.masks.clone(), 0, 1.5).expect("a gradient is drawn");
        assert_eq!((t["w"].as_u64(), t["h"].as_u64()), (Some(96), Some(64)));
        let alpha = base64::engine::general_purpose::STANDARD.decode(t["alpha"].as_str().unwrap()).unwrap();
        assert_eq!(alpha.len(), 96 * 64);
        assert!(alpha[2 * 96 + 48] > 250 && alpha[61 * 96 + 48] < 5, "full at the top, nothing at the bottom");
        assert!(mask_thumb_blocking(edit.masks.clone(), 1, 1.5).is_none(), "a brightness rule is read back from the GPU instead");
        assert!(mask_thumb_blocking(edit.masks, 5, 1.5).is_none(), "no such mask");
    }

    /// #150: a reference stores the target's id; its place is worked out from the ids each time, so a rename or a reorder of the
    /// list changes nothing stored, and a reference to a mask that is gone names nothing.
    #[test]
    fn a_mask_reference_follows_the_id_through_a_rename_and_a_reorder() {
        use storylight_pipeline::masks::{Kind, NO_MASK};
        let edit_of = |sky_name: &str, reader_first: bool| -> DevelopEdit {
            let sky = serde_json::json!({ "id": "m-sky", "name": sky_name, "components": [{ "kind": "luminance", "lo": 50 }] });
            let reader = serde_json::json!({ "id": "m-read", "name": "Bright sky", "components": [{ "kind": "mask", "mask": "m-sky", "invert": true }] });
            let masks = if reader_first { vec![reader, sky] } else { vec![sky, reader] };
            serde_json::from_value(serde_json::json!({ "masks": masks })).unwrap()
        };
        let target = |e: &DevelopEdit, reader: usize| {
            let ids: Vec<String> = e.masks.iter().map(|m| m.id.clone()).collect();
            e.masks[reader].to_pipeline_in(&[], &ids).components[0].kind
        };
        assert_eq!(target(&edit_of("Sky", false), 1), Kind::Mask { target: 0 }, "the sky is first in the list");
        assert_eq!(target(&edit_of("Sky", true), 0), Kind::Mask { target: 1 }, "reordered, the same stored reference finds it at 1");
        assert_eq!(target(&edit_of("Renamed completely", true), 0), Kind::Mask { target: 1 }, "renamed, nothing breaks: the name is not what is stored");
        let alone: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": [{ "id": "m-read", "components": [{ "kind": "mask", "mask": "m-gone" }] }] })).unwrap();
        assert_eq!(alone.masks[0].to_pipeline_in(&[], &["m-read".to_string()]).components[0].kind, Kind::Mask { target: NO_MASK }, "a target that is gone names nothing");
        assert_eq!(alone.masks[0].to_pipeline().components[0].kind, Kind::Mask { target: NO_MASK }, "and with no ids at all");
        assert!(mask_reference_problem(&edit_of("Sky", true).masks).is_none() && mask_reference_problem(&alone.masks).is_some());
    }

    /// #151: applying an edit puts the rasters of its masks on their layers, those already there left alone.
    #[test]
    fn applying_an_edit_loads_its_rasters_once() {
        let Ok(mut vp) = Viewport::new_offscreen(64, 64, storylight_pipeline::TextureFormat::Rgba8Unorm) else {
            eprintln!("skipping: no GPU adapter");
            return;
        };
        let asked = std::cell::RefCell::new(Vec::new());
        let get = |id: &str| {
            asked.borrow_mut().push(id.to_string());
            (id == "sky").then(|| (2u32, 2u32, vec![0u8, 255, 0, 255]))
        };
        let layers = vec!["sky".to_string(), "gone".to_string()];
        sync_mask_rasters_with(&mut vp, &layers, &get);
        assert_eq!(vp.mask_raster_tag(0), "sky");
        assert_eq!(vp.mask_raster_tag(1), "", "a raster that is not there leaves its layer empty");
        asked.borrow_mut().clear();
        sync_mask_rasters_with(&mut vp, &layers, &get);
        assert_eq!(*asked.borrow(), vec!["gone".to_string()], "the one already on its layer is not read again");
    }

    /// #861: an edit's rasters go to their tier by their own size: a precise one (2048 on its long side) to a hi slot, an old precise or any
    /// other (1024) to the 1024 array as ever; no raster is re-made.
    #[test]
    fn applying_an_edit_puts_a_2048_raster_in_the_hi_tier_and_a_1024_one_where_it_always_went() {
        let Ok(mut vp) = Viewport::new_offscreen(64, 64, storylight_pipeline::TextureFormat::Rgba8Unorm) else {
            eprintln!("skipping: no GPU adapter");
            return;
        };
        let get = |id: &str| match id {
            "old" => Some((1024u32, 683u32, vec![255u8; 1024 * 683])),
            "new" | "new2" | "new3" => Some((2048u32, 1366u32, vec![255u8; 2048 * 1366])),
            _ => None,
        };
        let layers: Vec<String> = ["old", "new", "new2", "new3"].iter().map(|s| s.to_string()).collect();
        sync_mask_rasters_with(&mut vp, &layers, &get);
        assert_eq!([0, 1, 2, 3].map(|l| vp.mask_raster_slot(l)), [None, Some(0), Some(1), None], "the old 1024 one stays in the 1024 array, two new ones are hi, a third falls back");
        assert_eq!(vp.mask_raster_tag(3), "new3", "and is on its layer");
    }

    /// #147: more masks than the shader holds are left out, not an error.
    #[test]
    fn masks_beyond_the_limit_are_left_out_when_the_edit_is_applied() {
        let many: Vec<serde_json::Value> = (0..20).map(|i| serde_json::json!({ "id": i.to_string() })).collect();
        let edit: DevelopEdit = serde_json::from_value(serde_json::json!({ "masks": many })).unwrap();
        assert_eq!(edit.masks.len(), 20);
        let taken = edit.masks.iter().take(storylight_pipeline::masks::MAX_MASKS).count();
        assert_eq!(taken, 16);
    }
}

#[cfg(test)]
mod nit_tests {
    use super::*;

    /// SHL-16: the process list is read once per window, not once per focus.
    #[test]
    fn a_probe_asked_again_inside_its_window_is_not_run_again() {
        let cache = Mutex::new(None);
        let t0 = std::time::Instant::now();
        let ttl = std::time::Duration::from_secs(5);
        let runs = std::cell::Cell::new(0);
        let probe = |answer: bool| {
            let runs = &runs;
            move || {
                runs.set(runs.get() + 1);
                answer
            }
        };
        assert!(cached_probe(&cache, t0, ttl, probe(true)));
        assert!(cached_probe(&cache, t0 + std::time::Duration::from_secs(4), ttl, probe(false)), "the kept answer, not a new probe");
        assert_eq!(runs.get(), 1);
        assert!(!cached_probe(&cache, t0 + std::time::Duration::from_secs(6), ttl, probe(false)), "after the window it asks again");
        assert_eq!(runs.get(), 2);
    }

    /// SHL-52: a panic inside the window procedure is logged and answered with the default handling.
    #[test]
    fn a_panic_in_a_window_procedure_is_contained() {
        let out = contain_panic("a test", || -> i32 { panic!("boom") }, || -7);
        assert_eq!(out, -7);
        assert_eq!(contain_panic("a test", || 3, || -7), 3);
    }
}

/// Set once the exit flush and backup have started, so `ExitRequested` and `Exit` do the work once between them.
static EXIT_WORK_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Run `work` the first time this is called with `flag`, and never again. Returns whether it ran.
fn run_once(flag: &std::sync::atomic::AtomicBool, work: impl FnOnce()) -> bool {
    if flag.swap(true, std::sync::atomic::Ordering::SeqCst) {
        return false;
    }
    work();
    true
}

/// Set when the exit work has finished: the exit that follows it goes through; one asked for before it is held (#965).
static EXIT_WORK_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// Set when the "exit" thread has been started, so asking again starts nothing.
static EXIT_THREAD_STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Run `work` and then `then` on a thread of their own, named "exit", once (#965): the thread that asks (the window's event loop) never runs the
/// exit work, so the window stays responsive while it runs. `done` is set between the two, so the exit `then` asks for is let through. If the
/// thread cannot be made the pair runs on the caller's, so the exit is never lost. Returns whether this call started it.
fn run_on_exit_thread(started: &std::sync::atomic::AtomicBool, done: &'static std::sync::atomic::AtomicBool, work: impl FnOnce() + Send + 'static, then: impl FnOnce() + Send + 'static) -> bool {
    type Pair = Option<(Box<dyn FnOnce() + Send>, Box<dyn FnOnce() + Send>)>;
    fn run_pair(cell: &std::sync::Mutex<Pair>, done: &std::sync::atomic::AtomicBool) {
        if let Some((work, then)) = cell.lock().unwrap_or_else(|e| e.into_inner()).take() {
            work();
            done.store(true, std::sync::atomic::Ordering::SeqCst);
            then();
        }
    }
    run_once(started, || {
        let cell: std::sync::Arc<std::sync::Mutex<Pair>> = std::sync::Arc::new(std::sync::Mutex::new(Some((Box::new(work), Box::new(then)))));
        let for_thread = cell.clone();
        if crate::spawn::spawn_named("exit", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || run_pair(&for_thread, done)).is_err() {
            applog::warn("sys", "the exit thread could not be made; the exit work runs on the asking thread");
            run_pair(&cell, done);
        }
    })
}

/// Start the exit: the windows go out of sight at once (what the person sees is the app closing, as before), and the exit work runs on its own
/// thread, which then asks for the exit again, now let through (#965).
fn begin_exit(app: &tauri::AppHandle) {
    deep_worker::stop_all(); // #933: one atomic; the deep-denoise thread stops within a tile or a poll and is not joined
    use tauri::Manager;
    for w in app.webview_windows().values() {
        let _ = w.hide();
    }
    applog::sys("exit: window hidden");
    let (work_app, exit_app) = (app.clone(), app.clone());
    run_on_exit_thread(
        &EXIT_THREAD_STARTED,
        &EXIT_WORK_DONE,
        move || {
            // A quit during the catalog open waits for it (#965 B2); a second click does not cut this short: it asks begin_exit again, which starts nothing.
            // the catalog is still opening: a real wait, so the window comes back and says so at once (#965 C)
            if !startup_is_done() {
                show_exit_line(&work_app, ExitLine::Long);
            }
            if !wait_startup_bounded(&STARTUP_DONE, EXIT_STARTUP_WAIT) {
                applog::warn("sys", "the quit waited the longest it will for the catalog open to end; exiting without the backup");
            }
            exit_work(&work_app)
        },
        move || {
            applog::sys("exit: process ending");
            exit_app.exit(0)
        },
    );
}

/// The work of a clean exit: the edits still queued on the bus lanes, the sidecar drain, the catalog backup, then the
/// checkpoint. The drain and backup must include the lanes' edits, and nothing after the lanes may commit one.
fn exit_work(app: &tauri::AppHandle) {
    run_once(&EXIT_WORK_STARTED, || {
        applog::proc(&storylight_ingest::evictlog::STATS.line()); // #983 D0: the launch's one cache line (atomics read; no wait)
        // The drain (the bus lanes, the sidecar drain) is watched: past 400 ms the window and "Shutting down…" come back, past 3 s it is JW's
        // line (#965 C). The Recycle Bin purge, the backup and the checkpoint after it are not: they run unseen.
        EXIT_DRAINING.store(true, std::sync::atomic::Ordering::SeqCst);
        let began = std::time::Instant::now();
        let watcher_app = app.clone();
        let _ = crate::spawn::spawn_named("exit-overlay", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || {
            watch_drain(
                &|| EXIT_DRAINING.load(std::sync::atomic::Ordering::SeqCst),
                &|| began.elapsed(),
                &|| std::thread::sleep(std::time::Duration::from_millis(50)),
                &mut |line| show_exit_line(&watcher_app, line),
            )
        });
        wait_for_lanes_at_exit(storylight_bus::bus(), EXIT_LANE_WAIT);
        if let Some(cat) = app.try_state::<CatalogState>() {
            storylight_catalog::writer::drain_shared(&cat.0, Some(EXIT_DRAIN_BUDGET), &AppDrainSink);
        }
        EXIT_DRAINING.store(false, std::sync::atomic::Ordering::SeqCst); // the drain is over: what follows runs unseen
        if let Some(cat) = app.try_state::<CatalogState>() {
            // what was deleted from disk and is still held goes to the Recycle Bin now (#859)
            commands::photo_delete::purge_all(&cat.0);
            match cat.0.backup(storylight_catalog::backup::Why::Exit) {
                Ok(file) => applog::sys(&format!("catalog backup taken on exit: {}", file.display())),
                Err(e) => applog::warn("sys", &format!("catalog backup failed: {e}")),
            }
            // The log goes back into the database and the -wal file is cut to nothing, so
            // the next start opens a settled catalog (#595).
            if let Err(e) = cat.0.checkpoint_truncate() {
                applog::warn("sys", &format!("catalog checkpoint on exit failed: {e}"));
            }
        }
    });
}

#[cfg(test)]
mod exit_startup_wait_tests {
    use super::*;
    use std::sync::{Arc, Condvar};
    use std::time::{Duration, Instant};

    fn pair(done: bool) -> Arc<(Mutex<bool>, Condvar)> {
        Arc::new((Mutex::new(done), Condvar::new()))
    }

    /// #965 B2: a quit after the startup worker is done does not wait.
    #[test]
    fn the_wait_returns_true_at_once_when_the_startup_is_done() {
        assert!(wait_startup_bounded(&pair(true), Duration::from_secs(30)));
    }

    /// Not done and never will be: it gives up after the bound and says so (no upper bound asserted: a slow machine may take longer).
    #[test]
    fn the_wait_gives_up_after_the_bound_when_the_startup_never_ends() {
        let p = pair(false);
        let t = Instant::now();
        assert!(!wait_startup_bounded(&p, Duration::from_millis(60)));
        assert!(t.elapsed() >= Duration::from_millis(60), "it waited the whole bound: {:?}", t.elapsed());
    }

    /// Done while it waits: it wakes and returns true, long before a generous bound.
    #[test]
    fn the_wait_wakes_when_the_startup_ends_during_it() {
        let p = pair(false);
        let p2 = p.clone();
        let setter = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(30));
            *p2.0.lock().unwrap() = true;
            p2.1.notify_all();
        });
        assert!(wait_startup_bounded(&p, Duration::from_secs(60)));
        setter.join().unwrap();
    }

    /// The exit thread's FIRST step is the startup wait, then the exit work (the order is the point: the work needs the catalog opened).
    #[test]
    fn the_exit_threads_first_step_is_the_startup_wait() {
        let src = include_str!("main.rs");
        let begin = src.split("fn begin_exit(").nth(1).unwrap().split("\nfn exit_work(").next().unwrap();
        let wait = begin.find("wait_startup_bounded(&STARTUP_DONE, EXIT_STARTUP_WAIT)").expect("begin_exit waits for the startup");
        let work = begin.find("exit_work(&work_app)").expect("and then does the exit work");
        assert!(wait < work, "the wait comes before the exit work");
    }

    /// A second request to quit while the first waits starts nothing new and is held: the thread is started once.
    #[test]
    fn a_second_quit_request_starts_no_second_exit_thread() {
        static STARTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        static DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        let ran = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let r1 = ran.clone();
        assert!(run_on_exit_thread(&STARTED, &DONE, move || { rx.recv().ok(); r1.fetch_add(1, std::sync::atomic::Ordering::SeqCst); }, || {}));
        let r2 = ran.clone();
        assert!(!run_on_exit_thread(&STARTED, &DONE, move || { r2.fetch_add(10, std::sync::atomic::Ordering::SeqCst); }, || {}), "the second asks for nothing");
        tx.send(()).unwrap();
        let t = Instant::now();
        while !DONE.load(std::sync::atomic::Ordering::SeqCst) && t.elapsed() < Duration::from_secs(30) {
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(ran.load(std::sync::atomic::Ordering::SeqCst), 1, "the first work ran once, the second never");
    }
}

#[cfg(test)]
mod exit_overlay_tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::time::Duration;

    const MS: fn(u64) -> Duration = Duration::from_millis;

    /// Drive `watch_drain` on a fake clock: the drain lasts `drain_ms`, the clock moves 50 ms a pause. The lines it showed.
    fn shown_when_the_drain_lasts(drain_ms: u64) -> Vec<ExitLine> {
        let now = Cell::new(0u64);
        let shown = RefCell::new(Vec::new());
        watch_drain(&|| now.get() < drain_ms, &|| MS(now.get()), &|| now.set(now.get() + 50), &mut |l| shown.borrow_mut().push(l));
        shown.into_inner()
    }

    /// #965 C: the thresholds. Nothing for the first 400 ms, then "Shutting down…", then JW's line from 3 s.
    #[test]
    fn the_overlay_says_nothing_for_400_ms_then_shutting_down_then_jws_line_from_3_s() {
        assert_eq!(overlay_for_drain(MS(0)), None);
        assert_eq!(overlay_for_drain(MS(399)), None);
        assert_eq!(overlay_for_drain(MS(400)), Some(ExitLine::Shutting));
        assert_eq!(overlay_for_drain(MS(2999)), Some(ExitLine::Shutting));
        assert_eq!(overlay_for_drain(MS(3000)), Some(ExitLine::Long));
        assert_eq!(overlay_for_drain(Duration::from_secs(60)), Some(ExitLine::Long));
    }

    /// A quit with the startup done and a quick drain never shows the window or emits a long event.
    #[test]
    fn a_quick_drain_never_shows_the_overlay() {
        assert!(shown_when_the_drain_lasts(0).is_empty());
        assert!(shown_when_the_drain_lasts(100).is_empty());
        assert!(shown_when_the_drain_lasts(350).is_empty(), "under 400 ms: nothing");
    }

    /// A slow drain shows each line once, in order.
    #[test]
    fn a_slow_drain_shows_shutting_down_once_and_then_the_long_line_once() {
        assert_eq!(shown_when_the_drain_lasts(1000), vec![ExitLine::Shutting]);
        assert_eq!(shown_when_the_drain_lasts(3500), vec![ExitLine::Shutting, ExitLine::Long]);
    }

    /// #1040 (f): the check that keeps an edit the app cannot read is installed before anything can send a develop write: before the command receivers and the
    /// MCP pipe are live.
    #[test]
    fn the_develop_validator_is_installed_before_the_receivers_and_the_mcp_pipe() {
        let src = include_str!("main.rs");
        let setup = src.split("commands::init(catalog.clone());").next().unwrap();
        assert!(setup.contains("set_develop_validator("), "the validator is installed before commands::init");
        let pipe = src.find("mcp::serve_pipe(ctx)").expect("the MCP pipe");
        assert!(src.find("set_develop_validator(|").unwrap() < pipe, "and before the MCP pipe");
    }

    /// The backup step alone never triggers the overlay: the drain is declared over before the purge and the backup, and only the drain is watched.
    #[test]
    fn the_backup_is_outside_the_watched_drain() {
        let src = include_str!("main.rs");
        let body = src.split("fn exit_work(").nth(1).unwrap().split("\n}").next().unwrap();
        let over = body.find("EXIT_DRAINING.store(false").expect("the drain is declared over");
        let purge = body.find("purge_all(").expect("the purge");
        let backup = body.find(".backup(").expect("the backup");
        let checkpoint = body.find("checkpoint_truncate(").expect("the checkpoint");
        assert!(over < purge && over < backup && over < checkpoint, "the unseen steps come after the drain is over");
        let drain = body.find("drain_shared(").expect("the drain");
        assert!(drain < over, "the drain is inside the watched part");
    }

    /// The ordinary quit hides the windows first and logs it; the exit logs that the process is ending; only a real wait brings the window back.
    #[test]
    fn the_ordinary_quit_hides_at_once_and_only_a_real_wait_shows_the_window() {
        let src = include_str!("main.rs");
        let begin = src.split("fn begin_exit(").nth(1).unwrap().split("\nfn exit_work(").next().unwrap();
        let hide = begin.find("w.hide()").expect("hides");
        let logged = begin.find("exit: window hidden").expect("says so in the log");
        let show = begin.find("show_exit_line(&work_app, ExitLine::Long)").expect("the catalog-open wait shows the window");
        assert!(hide < logged && logged < show, "hidden first, then only a real wait shows it");
        assert!(begin.contains("if !startup_is_done()"), "and only when the catalog is still opening");
        assert!(begin.contains("exit: process ending"), "the exit logs that the process is ending");
        assert_eq!(src.matches("w.show()").count() >= 1, true);
    }
}

#[cfg(test)]
mod catalog_check_start_tests {
    /// #983 D2c: the catalog's background check (#949) is Upkeep: it waits for the splash and rests while red, not a fixed 20 s.
    #[test]
    fn the_catalog_check_settles_on_the_splash_and_the_band_not_a_fixed_delay() {
        let src = include_str!("main.rs").replace("\r\n", "\n");
        let body = src.split("fn spawn_catalog_check(").nth(1).unwrap().split("\n}\n").next().unwrap();
        assert!(body.contains("wait_after_splash_unless_red()"), "it settles first");
        assert!(!body.contains("thread::sleep"), "and does not sleep a fixed time");
    }
}

#[cfg(test)]
mod backup_age_start_tests {
    /// #983 D2c: the startup backup-age check is Upkeep: it waits for the splash and rests while red, not a fixed 45 s.
    #[test]
    fn the_backup_age_check_settles_on_the_splash_and_the_band_not_a_fixed_delay() {
        let src = include_str!("main.rs").replace("\r\n", "\n");
        let body = src.split("\"backup-age-check\"").nth(1).unwrap().split("cat.newest_backup_age()").next().unwrap();
        assert!(body.contains("wait_after_splash_unless_red()"), "it settles first");
        assert!(!body.contains("thread::sleep"), "and does not sleep a fixed time");
    }
}

#[cfg(test)]
mod catalog_check_tests {
    /// #949: a bad verdict from the check after the launch leaves the marker the next open acts on, and puts the notice where the page reads it.
    #[test]
    fn a_bad_background_verdict_shows_the_notice_and_leaves_the_marker() {
        let d = std::env::temp_dir().join(format!("storylight-check-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let db = d.join("catalog.slcat");
        std::fs::write(&db, b"this is not a database, it is a long enough run of bytes for sqlite to call it a file that is not a database at all").unwrap();
        let text = super::check_catalog(&db).expect("a damaged catalog gives a notice");
        assert!(text.contains("found damage") && text.contains("set aside and rebuilt the next time Storylight starts"), "{text}");
        assert_eq!(super::CHECK_FAILED_NOTICE.lock().unwrap().as_deref(), Some(text.as_str()), "the page reads it from here");
        assert!(d.join("catalog.slcat.check-failed").exists(), "the marker for the next open");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// #949: the open itself no longer runs the whole-file check.
    #[test]
    fn open_at_does_not_run_the_whole_file_check() {
        let src = include_str!("../../../crates/catalog/src/lib.rs");
        let open_at = src.split("pub fn open_at(").nth(1).unwrap().split("pub fn damage_note(").next().unwrap();
        assert!(!open_at.contains("quick_check"), "open_at must not run quick_check; the check runs after the launch (background_check)");
    }
}

#[cfg(test)]
mod startup_order_tests {
    /// #946: the splash is the page's own HTML, and the page cannot be made while setup holds the window's thread. Setup therefore does no
    /// catalog work itself: everything from the catalog open on runs on the "startup" worker, and `startup_error` (the page's cue) waits
    /// for it. (6253a244 passed every test and still crashed at launch, so this pins the ORDER of the source, not only its parts.)
    #[test]
    fn setup_starts_the_worker_before_any_catalog_work_and_the_page_waits_for_it() {
        let src = include_str!("main.rs").split_whitespace().collect::<Vec<_>>().join(" ");
        let (_, setup) = src.split_once(".setup(|app| {").expect("the setup closure");
        let setup = setup.split(".invoke_handler(").next().unwrap();
        let (before, worker) = setup.split_once("crate::spawn::spawn_named(\"startup\", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, ").expect("setup starts the startup worker");
        for heavy in ["open_default(", "commands::init(", "ui_writes::init(", "CatalogState(", "Catalog::open", "resume::spawn_after_startup", "create_viewport_child(", "mcp::serve_pipe"] {
            assert!(!before.contains(heavy), "{heavy} runs in setup before the worker: the splash would wait for it");
            assert!(worker.contains(heavy), "{heavy} runs on the startup worker");
        }
        assert!(worker.contains("startup_done();"), "the worker says when it is done, however it ended");
        assert!(src.contains("async fn startup_error()") && src.contains("spawn_blocking(startup_wait)"), "the page's cue waits for the worker, off the window's thread");
        assert!(worker.contains("app.run_on_main_thread("), "the viewport's child window is made by the window's own thread");
    }

    /// #927: the launch's milestones are logged in the order they happen, so a slow launch names its slow step, and none of them is on the
    /// worker's heavy path before its own step (the stamps are single log lines: they cost nothing the splash waits for).
    #[test]
    fn the_launch_logs_its_milestones_in_order() {
        let src = include_str!("main.rs").split_whitespace().collect::<Vec<_>>().join(" ");
        let at = |what: &str| src.find(&format!("applog::startup(\"{what}")).unwrap_or_else(|| panic!("no stamp: {what}"));
        let order = ["process starts", "window created, setup begins", "catalog open begins", "catalog open ends", "startup worker done", "setup returns", "webview loaded"];
        let spots: Vec<usize> = order.iter().map(|w| at(w)).collect();
        // the page-load hook is registered before setup in the builder chain, so only the worker's stamps are ordered against each other
        for pair in [(0, 1), (1, 2), (2, 3), (3, 4)] {
            assert!(spots[pair.0] < spots[pair.1], "{} comes before {}", order[pair.0], order[pair.1]);
        }
    }
}

#[cfg(test)]
mod exit_work_tests {
    use super::*;

    /// #88 (SHL-4): `ExitRequested` and then `Exit` both ask for the work; it runs once, at the first.
    #[test]
    fn the_exit_work_runs_once_however_often_it_is_asked_for() {
        let flag = std::sync::atomic::AtomicBool::new(false);
        let mut ran = 0;
        assert!(run_once(&flag, || ran += 1));
        assert!(!run_once(&flag, || ran += 1));
        assert_eq!(ran, 1);
    }

    /// #965: the exit work runs on a thread of its own, named "exit", never on the thread that asked (the window's event loop); the exit
    /// that follows it is asked for from that thread, after the work is marked done; and asking twice starts nothing.
    #[test]
    fn the_exit_work_runs_on_its_own_thread_and_then_asks_for_the_exit() {
        use std::sync::atomic::{AtomicBool, Ordering::SeqCst};
        use std::sync::{mpsc, Arc, Mutex};
        static STARTED: AtomicBool = AtomicBool::new(false);
        static DONE: AtomicBool = AtomicBool::new(false);
        let log: Arc<Mutex<Vec<String>>> = Arc::default();
        let (tx, rx) = mpsc::channel::<()>();
        let me = std::thread::current().id();
        let (l1, l2) = (log.clone(), log.clone());
        let started = run_on_exit_thread(
            &STARTED,
            &DONE,
            move || {
                let t = std::thread::current();
                l1.lock().unwrap().push(format!("work on {:?} same_as_caller={}", t.name(), t.id() == me));
            },
            move || {
                l2.lock().unwrap().push(format!("then, done={}", DONE.load(SeqCst)));
                tx.send(()).unwrap();
            },
        );
        assert!(started, "the first ask starts it");
        rx.recv_timeout(std::time::Duration::from_secs(5)).expect("the exit is asked for when the work is over");
        let seen = log.lock().unwrap().clone();
        assert_eq!(seen, vec!["work on Some(\"exit\") same_as_caller=false".to_string(), "then, done=true".to_string()], "{seen:?}");
        assert!(!run_on_exit_thread(&STARTED, &DONE, || panic!("second work"), || panic!("second exit")), "asking again starts nothing");
    }

    /// #88 (SHL-4): the single-instance plugin releases its lock on `Exit`, so the work has to begin before that: the
    /// event loop's closure asks for it on `ExitRequested`.
    #[test]
    fn the_exit_work_is_asked_for_before_the_plugin_releases_its_lock() {
        // whitespace-normalised, so line endings and indentation do not matter
        let src = include_str!("main.rs").split_whitespace().collect::<Vec<_>>().join(" ");
        let handler = src.split("fn exit_work(").next().unwrap();
        assert!(
            handler.contains("tauri::RunEvent::ExitRequested { api, .. } = &event { if !EXIT_WORK_DONE.load(std::sync::atomic::Ordering::SeqCst) { api.prevent_exit(); begin_exit(app); } }"),
            "the closure starts the exit work at ExitRequested, held, on the exit thread"
        );
        assert_eq!(handler.matches("exit_work(app);").count(), 1, "the only inline call is the last-resort one at Exit, never at ExitRequested");
        assert!(handler.contains("if let tauri::RunEvent::Exit = event { exit_work(app); }"), "that one call is at Exit");
        assert!(
            handler.contains("exit_work(&work_app) }, move || { applog::sys(\"exit: process ending\"); exit_app.exit(0) }"),
            "the exit thread runs the work (after the startup wait, #965 B2), then asks for the exit again"
        );
        assert!(!handler.contains("catalog.backup(") && !handler.contains("cat.0.backup("), "no second copy of the backup outside exit_work");
    }
}

#[cfg(test)]
mod tests {
    /// #79: the colour mixer and colour grading keys reach the pipeline params in Lightroom's order and units, and an edit with none of them is neutral.
    #[test]
    fn colour_edit_maps_onto_the_pipeline_params() {
        let mut p = storylight_pipeline::PipelineParams::default();
        super::apply_colour_edit(&mut p, &DevelopEdit::default());
        assert_eq!(p.hsl_hue, [0.0; 8]);
        assert_eq!(p.hsl_sat, [0.0; 8]);
        assert_eq!(p.hsl_lum, [0.0; 8]);
        assert_eq!(p.grading_sat, [0.0; 4]);
        assert_eq!(p.grading_blending, 0.5, "an edit stored before the keys means Lightroom's Blending 50");
        assert_eq!(p.grading_balance, 0.0);
        let e = DevelopEdit {
            hsl_hue_red: 100.0, hsl_hue_magenta: -50.0, hsl_sat_orange: 20.0, hsl_sat_purple: -100.0, hsl_lum_yellow: 10.0, hsl_lum_aqua: -30.0,
            grading_shadows_hue: 240.0, grading_midtones_sat: 40.0, grading_highlights_lum: -20.0, grading_global_hue: 30.0,
            grading_blending: Some(80.0), grading_balance: -60.0,
            ..DevelopEdit::default()
        };
        super::apply_colour_edit(&mut p, &e);
        assert_eq!(p.hsl_hue, [1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, -0.5]);
        assert_eq!(p.hsl_sat, [0.0, 0.2, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0]);
        assert_eq!(p.hsl_lum, [0.0, 0.0, 0.1, 0.0, -0.3, 0.0, 0.0, 0.0]);
        assert_eq!(p.grading_hue, [240.0, 0.0, 0.0, 30.0], "the wheel hue stays in degrees, in the order shadows, midtones, highlights, global");
        assert_eq!(p.grading_sat, [0.0, 0.4, 0.0, 0.0]);
        assert_eq!(p.grading_lum, [0.0, 0.0, -0.2, 0.0]);
        assert_eq!(p.grading_blending, 0.8);
        assert_eq!(p.grading_balance, -0.6);
    }

    /// #1067: Trained denoise's Amount reaches the viewport as 0..1; unset reads as 50 and a number out of range is held to it.
    #[test]
    fn trained_denoise_amount_maps_onto_the_pipeline_param() {
        let mut v = |amount: Option<f32>| {
            let mut p = storylight_pipeline::PipelineParams::default();
            p.deep_amount = 7.0;
            let e = DevelopEdit { trained_denoise: true, trained_denoise_amount: amount, ..DevelopEdit::default() };
            p.deep_amount = (e.trained_denoise_amount.unwrap_or(50.0).clamp(0.0, 100.0)) / 100.0;
            p.deep_amount
        };
        assert_eq!(v(None), 0.5, "unset reads as 50");
        assert_eq!(v(Some(20.0)), 0.2);
        assert_eq!(v(Some(0.0)), 0.0);
        assert_eq!(v(Some(250.0)), 1.0, "held to the range");
        assert_eq!(v(Some(-3.0)), 0.0);
    }

    /// #261: a failed decode is recorded as undecodable only when the file itself is at fault.
    #[test]
    fn a_decode_failure_is_recorded_only_when_the_file_is_at_fault() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000);
        let stamp = Some((10u64, t));
        assert!(super::should_record_decode_error(false, stamp, stamp, true), "a bad file that stayed put");
        assert!(!super::should_record_decode_error(true, stamp, stamp, true), "a read failure (a lock, a flaky card)");
        assert!(!super::should_record_decode_error(false, stamp, Some((10, t + std::time::Duration::from_secs(5))), true), "it changed while decoding");
        assert!(!super::should_record_decode_error(false, stamp, None, true), "it is gone now");
        assert!(!super::should_record_decode_error(false, None, None, true), "it could not be statted before");
        assert!(!super::should_record_decode_error(false, stamp, stamp, false), "it does not open now");
    }

    /// #401: the build stamp (System Health, and the title bar in developer mode) names the
    /// commit the exe was built from. It used to go stale between dependency changes:
    /// build.rs reran only when cargo rescanned the package, so a commit or checkout
    /// that changed no file of the package kept the old hash. (A `+` means the tree was
    /// dirty at the build; the test compares the hash only.) Skips outside a git checkout.
    #[test]
    fn the_build_stamp_names_the_commit_the_exe_was_built_from() {
        let Ok(out) = std::process::Command::new("git").args(["rev-parse", "--short=9", "HEAD"]).output() else { return };
        if !out.status.success() {
            return;
        }
        let head = String::from_utf8_lossy(&out.stdout).trim().to_string();
        assert_eq!(env!("SL_BUILD_HASH").trim_end_matches('+'), head, "the stamp is from an older commit than HEAD");
    }

    use super::DevelopEdit;

    /// The close is held while photos are being moved, but a second request in
    /// the next few seconds goes through (a hung page must not trap the window).
    #[test]
    fn a_second_close_request_goes_through() {
        use std::time::{Duration, Instant};
        let t0 = Instant::now();
        assert!(!super::should_hold_close(0, None, t0), "nothing is being moved: close");
        assert!(super::should_hold_close(2, None, t0), "a move is running and none was held yet: hold");
        assert!(
            !super::should_hold_close(2, Some(t0), t0 + Duration::from_secs(3)),
            "a close was held 3 s ago and the window is still being closed: let it through"
        );
        assert!(
            super::should_hold_close(2, Some(t0), t0 + Duration::from_secs(30)),
            "a held close long ago does not count: ask again"
        );
    }
    use std::collections::HashSet;
    use std::sync::atomic::Ordering::SeqCst;
    use std::sync::{Arc, Mutex};

    /// A temp folder named for the test and this process (tests run in parallel).
    fn scratch(test: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("sl-{test}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The keys a test pool's decodes are held on, and the keys its worker was given.
    type Held = Arc<Mutex<HashSet<String>>>;
    type Seen = Arc<Mutex<Vec<String>>>;

    /// A pool of one worker over the app's own decode, except that a decode of a key
    /// in the first set waits there until it is taken out, without looking at its
    /// flag (as a decode inside rawler's mapped decompress does not). The second
    /// lists every key the worker was given.
    fn pool_of_one() -> (crate::decodes::DecodePool, Held, Seen) {
        let held: Held = Arc::default();
        let seen: Seen = Arc::default();
        let pool = crate::decodes::DecodePool::start(
            {
                let (held, seen) = (held.clone(), seen.clone());
                move |job, cancel| {
                    seen.lock().unwrap().push(job.key.clone());
                    while held.lock().unwrap().contains(&job.key) {
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                    super::decode_job(job, cancel)
                }
            },
            || 1,
            || 4 << 30,
        );
        (pool, held, seen)
    }

    /// The key a path has in the pool.
    fn key(path: &std::path::Path) -> String {
        storylight_ingest::pathkey::canon(&path.to_string_lossy())
    }

    /// Take the pool's only worker with a decode of `busy` that is held until it is
    /// taken out of `held`; returns when the worker has begun it.
    fn occupy(pool: &crate::decodes::DecodePool, held: &Held, seen: &Seen, busy: &std::path::Path) {
        held.lock().unwrap().insert(key(busy));
        let gen = super::OPEN_GEN.fetch_add(1, SeqCst) + 1;
        let _ = pool.open(&key(busy), None, gen);
        let t = std::time::Instant::now();
        while !seen.lock().unwrap().contains(&key(busy)) {
            assert!(t.elapsed() < std::time::Duration::from_secs(5), "the worker never began the held decode");
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    /// An open of `path` as `open_image` makes it.
    async fn open(
        cat: &Arc<storylight_catalog::Catalog>,
        pool: &crate::decodes::DecodePool,
        path: &str,
        profile: Option<&str>,
    ) -> Result<(Option<DevelopEdit>, storylight_pipeline::Decoded, bool), String> {
        let my_gen = super::OPEN_GEN.fetch_add(1, SeqCst) + 1;
        super::open_decode(cat.clone(), pool.clone(), path.to_string(), profile.map(String::from), my_gen).await
    }

    /// The workers are for real decodes: a photo the store holds never waits for
    /// one, even while a decode holds the only worker, and a PNG that is not stored
    /// waits for a free place (the worker and the one extra place for an open both
    /// held), then comes back as an image (#334).
    #[test]
    fn a_store_hit_never_waits_for_a_worker_and_a_png_needs_one() {
        use std::time::Duration;
        let _g = super::open_gen_lock();
        let dir = scratch("open-workers");
        let png = dir.join("a.png");
        image::RgbImage::from_fn(16, 12, |x, y| image::Rgb([x as u8, y as u8, 7])).save(&png).unwrap();
        let path = png.to_string_lossy().into_owned();
        let (cat, _) = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap();
        let cat = Arc::new(cat);
        let (pool, held, seen) = pool_of_one();
        occupy(&pool, &held, &seen, &dir.join("busy1.png"));
        occupy(&pool, &held, &seen, &dir.join("busy1b.png")); // an open takes the one place over the cap
        tauri::async_runtime::block_on(async {
            let mut cold = std::pin::pin!(open(&cat, &pool, &path, None));
            assert!(
                tokio::time::timeout(Duration::from_millis(200), &mut cold).await.is_err(),
                "a PNG that is not stored waits for a free place"
            );
            held.lock().unwrap().clear();
            let (_, decoded, hit) = tokio::time::timeout(Duration::from_secs(5), &mut cold)
                .await
                .expect("a free worker lets it decode")
                .expect("the open succeeds");
            assert!(matches!(decoded, storylight_pipeline::Decoded::Image(_)) && !hit, "a PNG decodes to an image");

            // Stored by that open. With the only worker held again, it still opens.
            occupy(&pool, &held, &seen, &dir.join("busy2.png"));
            for profile in [None, Some("Adobe Standard")] {
                let again = tokio::time::timeout(Duration::from_secs(5), open(&cat, &pool, &path, profile))
                    .await
                    .expect("a store hit must not wait for the worker")
                    .expect("the open succeeds");
                assert!(
                    matches!(again.1, storylight_pipeline::Decoded::Image(_)) && again.2,
                    "the copy from the store, whatever profile was asked for (a PNG has none)"
                );
            }
        });
        held.lock().unwrap().clear();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A JPEG with the EXIF orientation of a portrait phone photo: the image crate's
    /// JPEG with an APP1 (Exif) segment spliced in right after the start-of-image
    /// marker.
    fn jpeg_with_orientation(path: &std::path::Path, w: u32, h: u32, orientation: u16) {
        let mut jpeg = Vec::new();
        image::DynamicImage::ImageRgb8(image::RgbImage::new(w, h))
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
        std::fs::write(path, jpeg).unwrap();
    }

    /// A JPEG's EXIF orientation is read the way the grid reads it
    /// (`ingest::orientation_of`; rawler has no JPEG decoder and would give 1).
    /// The open decodes the pixels as stored, 16 wide here, and records 6: the
    /// shader turns them, and turning them here too would turn them twice (#335).
    #[test]
    fn a_portrait_jpeg_opens_with_its_exif_orientation() {
        let _g = super::open_gen_lock();
        let dir = scratch("open-portrait-jpeg");
        let jpg = dir.join("portrait.jpg");
        jpeg_with_orientation(&jpg, 16, 8, 6);
        let (cat, _) = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap();
        let cat = Arc::new(cat);
        let (pool, _, _) = pool_of_one();
        let (_, decoded, hit) = tauri::async_runtime::block_on(open(&cat, &pool, &jpg.to_string_lossy(), None))
            .expect("the open succeeds");
        let storylight_pipeline::Decoded::Image(img) = decoded else { panic!("a JPEG decodes to an image") };
        assert_eq!((img.w, img.h, img.orientation), (16, 8, 6));
        assert!(!hit);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The shape Develop reports follows the EXIF quarter-turn: a 16×8 file
    /// turned a quarter (EXIF 5 to 8, 6 and 8 the two ways a phone is held) is 8
    /// wide on screen (aspect 0.5), and its full size is reported turned too.
    /// 1 to 4 (upright, mirrored, upside down) are not a quarter.
    #[test]
    fn the_display_shape_follows_the_exif_orientation() {
        use super::display_shape;
        for o in [5, 6, 7, 8] {
            assert_eq!(display_shape(16, 8, 16, 8, o), (0.5, 8, 16), "orientation {o} turns a quarter");
        }
        for o in [1, 2, 3, 4] {
            assert_eq!(display_shape(16, 8, 16, 8, o), (2.0, 16, 8), "orientation {o} is not a quarter");
        }
        // A raw: the aspect is the half-size plane's, the full size is the sensor's.
        assert_eq!(display_shape(4096, 2731, 8192, 5464, 6), (2731.0 / 4096.0, 5464, 8192));
    }

    /// Only a non-raw shown smaller than its file says so: that is a shrink to the
    /// GPU's limit. A raw's working texture is half the sensor by design.
    #[test]
    fn only_a_shrunk_non_raw_gets_a_notice() {
        use super::shrink_notice;
        assert_eq!(shrink_notice(false, 16384, 4915, 20000, 6000).as_deref(), Some("shown at 16384 px, the GPU limit"));
        assert_eq!(shrink_notice(false, 16, 8, 16, 8), None, "a non-raw shown whole");
        assert_eq!(shrink_notice(true, 4096, 2731, 8192, 5464), None, "a raw is half-size on purpose");
    }

    /// An open overtaken while it waits for a free place (#507; the worker and the
    /// one extra place for an open both held) stops waiting at once with
    /// SUPERSEDED, without a place having come free, and its photo is never
    /// decoded: only the newest open's is.
    #[test]
    fn an_open_overtaken_while_it_waits_says_superseded_and_never_decodes() {
        use std::time::Duration;
        let _g = super::open_gen_lock();
        let dir = scratch("open-overtaken");
        let (a, b) = (dir.join("a.png"), dir.join("b.png"));
        for p in [&a, &b] {
            image::RgbImage::from_fn(16, 12, |x, y| image::Rgb([x as u8, y as u8, 7])).save(p).unwrap();
        }
        let (cat, _) = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap();
        let cat = Arc::new(cat);
        let (pool, held, seen) = pool_of_one();
        occupy(&pool, &held, &seen, &dir.join("busy.png"));
        occupy(&pool, &held, &seen, &dir.join("busy-extra.png")); // an open takes the one place over the cap
        tauri::async_runtime::block_on(async {
            let open_in_background = |path: &std::path::Path| {
                let (cat, pool, path) = (cat.clone(), pool.clone(), path.to_string_lossy().into_owned());
                let my_gen = super::OPEN_GEN.fetch_add(1, SeqCst) + 1;
                tauri::async_runtime::spawn(async move { super::open_decode(cat, pool, path, None, my_gen).await })
            };
            let first = open_in_background(&a);
            tokio::time::sleep(Duration::from_millis(150)).await; // it is waiting for the worker
            let second = open_in_background(&b);
            let overtaken = tokio::time::timeout(Duration::from_secs(5), first)
                .await
                .expect("an overtaken open stops waiting while the worker is still held")
                .unwrap();
            assert_eq!(overtaken.err().as_deref(), Some(super::SUPERSEDED));

            held.lock().unwrap().clear();
            let (_, decoded, _) = tokio::time::timeout(Duration::from_secs(5), second)
                .await
                .expect("the newest open is answered")
                .unwrap()
                .expect("and succeeds");
            assert!(matches!(decoded, storylight_pipeline::Decoded::Image(_)));
        });
        let seen = seen.lock().unwrap().clone();
        assert!(!seen.contains(&key(&a)), "the overtaken open's photo was never decoded: {seen:?}");
        assert!(seen.contains(&key(&b)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The edit Develop shows before the picture exists (#251): the stored one,
    /// nothing for a photo without one, and nothing (not a crash) for a row that
    /// no longer parses.
    #[test]
    fn stored_edit_reads_the_catalog_row() {
        let dir = std::env::temp_dir().join(format!("sl-stored-edit-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = storylight_catalog::Catalog::open_at(&dir.join("c.slcat"), None).unwrap();
        cat.develop_set("E:/Photos/a.cr3", r#"{"exposure":0.5,"crop_left":0.25}"#).unwrap();
        cat.develop_set("E:/Photos/bad.cr3", "{not json").unwrap();

        let e = super::stored_edit(&cat, "E:/Photos/a.cr3").unwrap().expect("a stored edit comes back");
        assert_eq!((e.exposure, e.crop_left), (0.5, 0.25));
        assert!(super::stored_edit(&cat, r"e:\photos\A.CR3").unwrap().is_some(), "the spelling of the path does not matter");
        assert!(super::stored_edit(&cat, "E:/Photos/none.cr3").unwrap().is_none(), "no row, no edit");
        assert!(super::stored_edit(&cat, "E:/Photos/bad.cr3").unwrap().is_none(), "a corrupt row reads as no edit");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #341: a read that fails is an error, not "no edit". Taken for none, the open
    /// shows the defaults and the next slider move overwrites the stored edit.
    #[test]
    fn a_failed_edit_read_is_an_error_not_no_edit() {
        let r = super::edit_from_read("E:/Photos/a.cr3", Err(anyhow::anyhow!("database is locked")));
        let msg = r.err().expect("a failed read must not read as no edit");
        assert!(msg.contains("database is locked") && msg.contains("a.cr3"), "{msg}");
        assert!(matches!(super::edit_from_read("p", Ok(None)), Ok(None)));
        assert!(matches!(super::edit_from_read("p", Ok(Some(("{not json".into(), 1)))), Ok(None)), "a corrupt row stays logged-and-ignored");
    }

    /// The XMP writer looks up develop values in the params blob by string key
    /// (`storylight_catalog::xmp::CRS_MAPPED`, plus `exposure`). Renaming a
    /// field on `DevelopEdit` would leave those lookups pointing at nothing,
    /// and the only symptom would be that the value silently stopped reaching
    /// Lightroom — no error, no test failure (CODE-REVIEW-FINDINGS.md #35).
    /// This pins the two together.
    #[test]
    fn develop_edit_keys_exist() {
        let json = serde_json::to_value(DevelopEdit::default()).expect("DevelopEdit serialises");
        let obj = json.as_object().expect("serialises to an object");

        let mut expected: Vec<&str> =
            storylight_catalog::xmp::CRS_MAPPED.iter().chain(storylight_catalog::xmp::CRS_IMPORT_ONLY).map(|(k, _)| *k).collect();
        expected.push("exposure"); // written separately, same hazard
        // the crop block is written from keys named in `our_props` itself (#102)
        expected.extend(["crop_left", "crop_top", "crop_right", "crop_bottom", "straighten"]);

        for key in expected {
            assert!(
                obj.contains_key(key),
                "the XMP writer looks for `{key}`, but DevelopEdit has no such field —                  renaming it silently stops that value reaching Lightroom"
            );
        }
    }

    /// A TIFF starts "II"/"MM" like a CR2 does, but it is a finished image for
    /// decode_rgb_image; only a raw extension with a raw header is a raw.
    #[test]
    fn a_tiff_is_not_decoded_as_a_raw() {
        let dir = std::env::temp_dir().join(format!("sl-decodes-as-raw-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = |name: &str, bytes: &[u8]| {
            let p = dir.join(name);
            std::fs::write(&p, bytes).unwrap();
            p
        };
        let tiff_header = b"II*\0\x08\0\0\0\0\0\0\0\0\0\0\0";
        let cr3_header = b"\0\0\0\x18ftypcrx \0\0\0\x01";
        assert!(!super::decodes_as_raw(&file("scan.tif", tiff_header)), "a TIFF");
        assert!(super::decodes_as_raw(&file("old.cr2", tiff_header)), "a CR2");
        assert!(super::decodes_as_raw(&file("new.cr3", cr3_header)), "a CR3");
        assert!(!super::decodes_as_raw(&file("zeroed.cr3", &[0u8; 16])), "a corrupt raw");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What sharpening an edit means for a file: its own Amount if it has one,
    /// else 40 for a raw and 0 for a JPEG/TIFF/PNG.
    #[test]
    fn sharpening_defaults_to_40_on_a_raw_and_0_otherwise() {
        use super::{sharpen_amount_for, DEFAULT_RAW_SHARPEN};
        let untouched = DevelopEdit::default();
        assert_eq!(sharpen_amount_for(&untouched, true), DEFAULT_RAW_SHARPEN);
        assert_eq!(sharpen_amount_for(&untouched, false), 0.0);
        let chosen: DevelopEdit = serde_json::from_str(r#"{"sharpen_amount": 60}"#).unwrap();
        assert_eq!(sharpen_amount_for(&chosen, true), 60.0);
        assert_eq!(sharpen_amount_for(&chosen, false), 60.0);
        let off: DevelopEdit = serde_json::from_str(r#"{"sharpen_amount": 0}"#).unwrap();
        assert_eq!(sharpen_amount_for(&off, true), 0.0, "an explicit 0 is not 'unset'");
        // An edit stored before sharpening existed has no such key.
        let old: DevelopEdit = serde_json::from_str(r#"{"exposure": 0.5}"#).unwrap();
        assert_eq!(sharpen_amount_for(&old, true), DEFAULT_RAW_SHARPEN);
    }

    /// Colour noise reduction follows the same rule as sharpening: the edit's
    /// own value, else 25 for a raw and 0 for anything else.
    #[test]
    fn colour_noise_reduction_defaults_to_25_on_a_raw_and_0_otherwise() {
        use super::{noise_color_for, DEFAULT_RAW_COLOR_NR};
        let untouched = DevelopEdit::default();
        assert_eq!(noise_color_for(&untouched, true), DEFAULT_RAW_COLOR_NR);
        assert_eq!(noise_color_for(&untouched, false), 0.0);
        let off: DevelopEdit = serde_json::from_str(r#"{"noise_color": 0}"#).unwrap();
        assert_eq!(noise_color_for(&off, true), 0.0, "an explicit 0 is not 'unset'");
        let old: DevelopEdit = serde_json::from_str(r#"{"exposure": 0.5}"#).unwrap();
        assert_eq!(noise_color_for(&old, true), DEFAULT_RAW_COLOR_NR);
    }

    /// What the UI-side contract checks (tools/ui-smoke/contract-values.js) need from the compiled program: the keymap registry's default
    /// bindings, DevelopEdit's serde field names, the sidecar's crs keys, `range_of`, the setting groups, and a few constants. The checks
    /// that compare the UI with these live in node, where they run on every UI change (#779); this test keeps the file they read in step
    /// with the Rust side. Out of date, it fails and says how to write it: `SL_WRITE_UI_FACTS=1` and run this test.
    fn ui_facts() -> serde_json::Value {
        use serde_json::json;
        let edit = serde_json::to_value(DevelopEdit::default()).expect("DevelopEdit serialises");
        let mut fields: Vec<String> = edit.as_object().expect("an object").keys().cloned().collect();
        fields.sort();
        let ranges: serde_json::Map<String, serde_json::Value> = crate::commands::develop::normalize(&serde_json::Value::Null)
            .keys()
            .filter_map(|k| crate::commands::develop::range_of(k).map(|(lo, hi)| (k.clone(), json!([lo, hi]))))
            .collect();
        let bindings: Vec<serde_json::Value> = crate::commands::COMMANDS
            .iter()
            .flat_map(|c| c.bindings.iter())
            .map(|b| json!({ "action": b.action, "label": b.label, "keys": b.keys }))
            .collect();
        let groups: Vec<serde_json::Value> = crate::commands::develop::GROUPS
            .iter()
            .map(|(id, name, keys)| json!({ "id": id, "name": name, "on": crate::commands::develop::DEFAULT_GROUPS.contains(id), "keys": keys }))
            .collect();
        let crs: Vec<&str> = storylight_catalog::xmp::CRS_MAPPED.iter().chain(storylight_catalog::xmp::CRS_IMPORT_ONLY).map(|(k, _)| *k).collect();
        let grouping = storylight_library::StackingParams::default();
        json!({
            "bindings": bindings,
            "crs_keys": crs,
            "develop_fields": fields,
            "stacking_params": { "gap_secs": grouping.gap_secs, "max_distance": grouping.max_distance },
            "raw_color_nr_default": super::DEFAULT_RAW_COLOR_NR,
            "raw_exts": storylight_ingest::RAW_EXTS,
            "raw_sharpen_default": super::DEFAULT_RAW_SHARPEN,
            "setting_groups": groups,
            "slider_ranges": ranges,
        })
    }

    #[test]
    fn ui_facts_are_current() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tools/ui-smoke/rust-facts.json");
        let want = format!("{}\n", serde_json::to_string_pretty(&ui_facts()).expect("facts serialise"));
        if std::env::var_os("SL_WRITE_UI_FACTS").is_some() {
            std::fs::write(&path, &want).expect("write rust-facts.json");
            return;
        }
        let have = std::fs::read_to_string(&path).unwrap_or_default().replace("\r\n", "\n");
        assert!(
            have == want,
            "tools/ui-smoke/rust-facts.json is out of date: the UI checks in tools/ui-smoke/contract-values.js read it. Write it with \
             `SL_WRITE_UI_FACTS=1 scripts\\test.ps1 -p storylight --bin storylight ui_facts_are_current`, then run `node tools/ui-smoke/build.js out.html` \
             to see whether the UI still agrees."
        );
    }
}

#[cfg(test)]
mod exit_wait_tests {
    use super::*;
    use std::time::Duration;
    use storylight_bus::{Bus, Message};

    /// #378: a `stack.reset` in flight at exit (its handler runs the scan, seconds long) is
    /// either waited for, and the log says how long, or dropped, and the log says so.
    #[test]
    fn a_slow_reset_in_flight_is_waited_for_or_logged_as_dropped() {
        let bus = Bus::new();
        let _r = bus.receive("stack.reset", |_m| {
            std::thread::sleep(Duration::from_millis(150));
            Ok(serde_json::Value::Null)
        });
        bus.request(Message::backend("stack.reset", serde_json::Value::Null)).unwrap();
        let t = std::time::Instant::now();
        let left = bus.wait_idle(Duration::from_secs(5));
        let (warn, line) = exit_wait_line(left, t.elapsed(), Duration::from_secs(5));
        assert!(!warn, "{line}");
        assert!(line.starts_with("exit waited ") && line.contains("(bound 5000 ms)"), "{line}");

        let _s = bus.receive("stack.reset2", |_m| {
            std::thread::sleep(Duration::from_millis(600));
            Ok(serde_json::Value::Null)
        });
        bus.request(Message::backend("stack.reset2", serde_json::Value::Null)).unwrap();
        let t = std::time::Instant::now();
        let left = bus.wait_idle(Duration::from_millis(50));
        let (warn, line) = exit_wait_line(left, t.elapsed(), Duration::from_millis(50));
        assert!(warn && line.contains("1 queued or running edit(s) dropped"), "{line}");
        assert_eq!(bus.wait_idle(Duration::from_secs(5)), 0);
    }

    #[test]
    fn the_exit_bound_is_five_seconds() {
        assert_eq!(EXIT_LANE_WAIT, Duration::from_secs(5));
    }
}
