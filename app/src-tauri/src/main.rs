// Storylight — Phase 0 shell.
// Proves the seam: a native Win32 child window inside the Tauri window,
// rendered by wgpu, positioned to match a <div> in the web UI.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod applog;
mod ingest_cmds;
mod library_cmds;
mod tasks;

use std::path::PathBuf;
use std::sync::Mutex;

use serde::Serialize;
use storylight_pipeline::Viewport;
use tauri::Manager;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, MoveWindow, RegisterClassW, SetWindowPos, CS_HREDRAW,
    CS_VREDRAW, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_SHOWWINDOW, WINDOW_EX_STYLE,
    WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_VISIBLE,
};

struct AppState {
    viewport_hwnd: isize,
    viewport: Mutex<Option<Viewport>>,
}

/// The SQLite catalog, managed once at setup. Commands take
/// `tauri::State<'_, CatalogState>` and go through `.0`'s typed accessors;
/// the Arc is shared with the XMP sidecar writer thread.
pub struct CatalogState(pub std::sync::Arc<storylight_catalog::Catalog>);

// ------------------------------------------------------------- xmp sidecars

/// Write every stale sidecar (dirty flag or develop edit). Returns how many
/// were written. Missing media files (unplugged drive) stay dirty and retry
/// on a later drain; write failures are logged once per path.
fn drain_sidecars(
    cat: &storylight_catalog::Catalog,
    warned: &mut std::collections::HashSet<String>,
) -> usize {
    let Ok(dirty) = cat.sidecar_dirty() else { return 0 };
    let mut written = 0usize;
    for path in dirty {
        let media = PathBuf::from(&path);
        if !media.is_file() {
            continue; // removable-media path — recover when it comes back
        }
        let Ok(state) = cat.sidecar_state(&path) else { continue };
        // Nothing worth a sidecar and none exists: just clear the mark
        // (an unflag on a photo that never had one).
        if state.flag == 0
            && state.label.is_none()
            && state.params_json.is_none()
            && !storylight_catalog::xmp::sidecar_path(&media).exists()
        {
            let _ = cat.sidecar_mark_clean(&path);
            continue;
        }
        match storylight_catalog::xmp::write_sidecar(&media, &state) {
            Ok(()) => {
                let _ = cat.sidecar_mark_clean(&path);
                written += 1;
            }
            Err(e) => {
                if warned.insert(path.clone()) {
                    applog::warn("xmp", &format!("sidecar write failed for {path}: {e}"));
                }
            }
        }
    }
    written
}

// The Viewport holds wgpu resources that are Send; the HWND is just an integer.
unsafe impl Send for AppState {}
unsafe impl Sync for AppState {}

extern "system" fn viewport_wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn create_viewport_child(parent: HWND) -> anyhow::Result<HWND> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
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
        Ok(hwnd)
    }
}

#[derive(Serialize)]
struct OpenResult {
    width: u32,
    height: u32,
    decode_ms: f32,
    /// The stored develop edit this image was just rendered with, if any —
    /// the UI sets its sliders from this instead of resetting.
    edit: Option<DevelopEdit>,
}

#[derive(Serialize)]
struct RenderResult {
    latency_ms: f32,
}

#[tauri::command]
fn set_viewport_rect(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    x: f64,
    y: f64,
    w: f64,
    h: f64,
) -> Result<(), String> {
    let scale = window.scale_factor().map_err(|e| e.to_string())?;
    let (px, py, pw, ph) = (
        (x * scale).round() as i32,
        (y * scale).round() as i32,
        ((w * scale).round() as i32).max(1),
        ((h * scale).round() as i32).max(1),
    );

    let hwnd = HWND(state.viewport_hwnd as *mut _);
    unsafe {
        let _ = MoveWindow(hwnd, px, py, pw, ph, true);
        // WebView2 hosts its own child HWND covering the client area. Ours must
        // sit above it in sibling z-order or the page paints over the GPU surface.
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
        );
    }

    let mut vp = state.viewport.lock().unwrap();
    match vp.as_mut() {
        Some(v) => {
            v.resize(pw as u32, ph as u32);
            v.render().map_err(|e| e.to_string())?;
        }
        None => {
            let t = std::time::Instant::now();
            let mut v =
                Viewport::new(state.viewport_hwnd, pw as u32, ph as u32).map_err(|e| e.to_string())?;
            applog::sys(&format!("GPU adapter: {}", v.adapter_info));
            if v.is_software {
                applog::warn("perf", "GPU is a software/CPU adapter — the develop pipeline will be slow");
            }
            applog::perf("viewport init (wgpu device + swapchain)", t.elapsed().as_secs_f64() * 1000.0, 800.0);
            v.render().map_err(|e| e.to_string())?;
            *vp = Some(v);
        }
    }
    Ok(())
}

#[tauri::command]
fn open_image(
    state: tauri::State<'_, AppState>,
    cat: tauri::State<'_, CatalogState>,
    path: String,
) -> Result<OpenResult, String> {
    let start = std::time::Instant::now();
    let mut vp = state.viewport.lock().unwrap();
    let v = vp.as_mut().ok_or("viewport not ready")?;
    // Clear to background and present *before* the ~1 s decode, so the previous
    // photo does not sit on screen while the new one loads.
    v.clear();
    v.render().map_err(|e| e.to_string())?;
    let stats = v.load_image(&PathBuf::from(&path)).map_err(|e| e.to_string())?;
    // Stored edit, applied before the first visible paint so the photo opens
    // looking the way it was left.
    let edit: Option<DevelopEdit> = cat
        .0
        .develop_get(&path)
        .ok()
        .flatten()
        .and_then(|(json, _version)| serde_json::from_str(&json).ok());
    if let Some(e) = &edit {
        apply_edit(v, e);
    }
    v.render().map_err(|e| e.to_string())?;
    let (width, height) = (stats.width, stats.height);
    let ms = start.elapsed().as_secs_f64() * 1000.0;
    applog::perf(&format!("raw decode {}", applog::base(&path)), stats.decode_ms as f64, 1200.0);
    applog::perf("bayer upload", stats.upload_ms as f64, 150.0);
    applog::perf("gpu demosaic (half)", stats.demosaic_ms as f64, 100.0);
    applog::perf(&format!("open_image {} ({width}×{height})", applog::base(&path)), ms, 1300.0);
    Ok(OpenResult { width, height, decode_ms: ms as f32, edit })
}

/// The Basic panel's edit state, in UI units (mostly -100..100). Serde default
/// means the front end can send only the fields it changed — and that stored
/// edits stay readable when new sliders are added (they're JSON in the
/// catalog, not columns, for exactly that reason).
#[derive(serde::Deserialize, serde::Serialize, Clone, Default)]
#[serde(default)]
struct DevelopEdit {
    exposure: f32, // EV, -5..5
    contrast: f32, // -100..100
    temp: f32,
    tint: f32,
    highlights: f32,
    shadows: f32,
    whites: f32,
    blacks: f32,
    texture: f32,   // accepted, not yet applied (needs a blur pass)
    clarity: f32,   // accepted, not yet applied
    dehaze: f32,    // accepted, not yet applied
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
    grain_amount: f32,
    grain_size: f32,
}

/// Map a UI-unit edit onto the viewport's pipeline params. Shared by the
/// per-slider `set_params` and the stored-edit path in `open_image`.
fn apply_edit(v: &mut Viewport, edit: &DevelopEdit) {
    let n = |x: f32| x / 100.0; // -100..100 slider -> -1..1
    v.params.exposure_ev = edit.exposure;
    v.params.contrast = n(edit.contrast);
    v.params.temp = n(edit.temp);
    v.params.tint = n(edit.tint);
    v.params.highlights = n(edit.highlights);
    v.params.shadows = n(edit.shadows);
    v.params.whites = n(edit.whites);
    v.params.blacks = n(edit.blacks);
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
    v.params.grain_amount = edit.grain_amount / 100.0;
    v.params.grain_size = edit.grain_size / 100.0;
    let _ = (edit.texture, edit.clarity, edit.dehaze); // reserved
}

#[tauri::command]
fn set_params(state: tauri::State<'_, AppState>, edit: DevelopEdit) -> Result<RenderResult, String> {
    let start = std::time::Instant::now();
    let mut vp = state.viewport.lock().unwrap();
    let v = vp.as_mut().ok_or("viewport not ready")?;
    apply_edit(v, &edit);
    v.render().map_err(|e| e.to_string())?;
    Ok(RenderResult { latency_ms: start.elapsed().as_secs_f32() * 1000.0 })
}

/// Persist a develop edit for one photo (fired by the UI on slider release,
/// debounced). Rendering already happened via `set_params`; this is storage
/// only — and it queues the XMP sidecar refresh via the xmp_dirty flag.
#[tauri::command]
fn develop_save(
    cat: tauri::State<'_, CatalogState>,
    path: String,
    edit: DevelopEdit,
) -> Result<(), String> {
    let json = serde_json::to_string(&edit).map_err(|e| e.to_string())?;
    cat.0.develop_set(&path, &json).map_err(|e| e.to_string())
}

/// A UI action or error forwarded from the WebView, written under the `ui`
/// bucket. Fire-and-forget from the frontend's `slog()` helper.
#[tauri::command]
fn log_ui(level: String, msg: String) {
    applog::ui_line(&level, &msg);
}

/// Every registered background task, for the tasks button/panel.
#[tauri::command]
fn tasks_list() -> Vec<tasks::TaskInfo> {
    tasks::list()
}

// ------------------------------------------------------------ thumb protocol

/// Cold thumbnail generations in flight at once. Cache hits bypass the permit
/// entirely, so a warm scroll never queues; 4 keeps a first-scroll burst of
/// ~40 tiles from saturating the disk and CPU.
static THUMB_GEN_SEM: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(4);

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
async fn thumb_response(uri: &str) -> tauri::http::Response<Vec<u8>> {
    let Ok(url) = tauri::Url::parse(uri) else {
        return thumb_not_found();
    };
    let mut path: Option<String> = None;
    let mut px: u32 = 320;
    for (k, v) in url.query_pairs() {
        match k.as_ref() {
            "path" => path = Some(v.into_owned()),
            "px" => px = v.parse().unwrap_or(320),
            _ => {}
        }
    }
    let Some(path) = path else {
        return thumb_not_found();
    };
    let px = px.clamp(16, 1024);

    // Fast path: cache read only, no permit — hits never queue behind decodes.
    let p = path.clone();
    if let Ok(Some(bytes)) =
        tauri::async_runtime::spawn_blocking(move || storylight_ingest::thumbnail_cache_try(&p, px)).await
    {
        return thumb_ok(bytes);
    }

    // Miss: generate under the semaphore. thumbnail_cached re-checks the cache
    // first, so requests racing on the same tile mostly collapse to one decode.
    let Ok(_permit) = THUMB_GEN_SEM.acquire().await else {
        return thumb_not_found();
    };
    match tauri::async_runtime::spawn_blocking(move || storylight_ingest::thumbnail_cached(&path, px)).await
    {
        Ok(Ok(bytes)) => thumb_ok(bytes),
        _ => thumb_not_found(),
    }
}

fn main() {
    applog::init();
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        // Thumbnails are served over a custom scheme (the webview requests
        // http://thumb.localhost/) instead of travelling as base64 data URIs.
        // Even this async variant's *closure* runs on the Windows UI thread, so
        // it must do nothing but capture and hop to the async runtime.
        .register_asynchronous_uri_scheme_protocol("thumb", |_ctx, request, responder| {
            let uri = request.uri().to_string();
            tauri::async_runtime::spawn(async move {
                responder.respond(thumb_response(&uri).await);
            });
        })
        .setup(|app| {
            tasks::init(app.handle().clone());
            // The catalog opens (and, first run after the update, migrates the
            // JSON ledger) before any command can run.
            let t = std::time::Instant::now();
            let (catalog, recovery) = storylight_catalog::Catalog::open_default()?;
            if let Some(note) = recovery {
                applog::warn("sys", &note);
            }
            if let Some(from) = catalog.meta_get("migrated_from").ok().flatten() {
                applog::sys(&format!("catalog open (migrated from {from})"));
            } else {
                applog::sys("catalog open");
            }
            applog::perf("catalog open", t.elapsed().as_secs_f64() * 1000.0, 500.0);
            let catalog = std::sync::Arc::new(catalog);
            // XMP sidecar writer: a ~2 s debounce loop draining dirty flags
            // and develop edits; the Exit handler flushes one last time.
            {
                let cat = catalog.clone();
                std::thread::spawn(move || {
                    let mut warned = std::collections::HashSet::new();
                    loop {
                        std::thread::sleep(std::time::Duration::from_secs(2));
                        let n = drain_sidecars(&cat, &mut warned);
                        if n > 0 {
                            applog::proc(&format!("xmp sidecars written: {n}"));
                        }
                    }
                });
            }
            app.manage(CatalogState(catalog));
            let window = app.get_webview_window("main").expect("main window");
            let parent = HWND(window.hwnd()?.0);
            let child = create_viewport_child(parent)?;
            app.manage(AppState {
                viewport_hwnd: child.0 as isize,
                viewport: Mutex::new(None),
            });
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            set_viewport_rect,
            open_image,
            set_params,
            develop_save,
            log_ui,
            tasks_list,
            ingest_cmds::ingest_devices,
            ingest_cmds::ingest_settings,
            ingest_cmds::ingest_save_settings,
            ingest_cmds::ingest_scan,
            ingest_cmds::ingest_set_name,
            ingest_cmds::ingest_merge,
            ingest_cmds::ingest_unmerge,
            ingest_cmds::ingest_split,
            ingest_cmds::ingest_forget_edits,
            ingest_cmds::ingest_relink,
            ingest_cmds::ingest_destination,
            ingest_cmds::ingest_import,
            ingest_cmds::ingest_delete_from_card,
            ingest_cmds::ingest_reveal,
            library_cmds::library_collections,
            library_cmds::library_describe,
            library_cmds::library_scan,
            library_cmds::library_scan_progress,
            library_cmds::library_name_grouping,
            library_cmds::library_merge_groupings,
            library_cmds::library_split_grouping,
            library_cmds::library_flags,
            library_cmds::library_set_flag,
            library_cmds::home_data,
            library_cmds::record_recent_collection,
            library_cmds::record_recent_photo,
            library_cmds::library_quality,
            library_cmds::library_new_pile,
            library_cmds::library_dissolve_pile,
            library_cmds::library_add_collection,
            library_cmds::library_new_collection,
            library_cmds::library_reset_groupings
        ])
        .build(tauri::generate_context!())
        .expect("error while building Storylight")
        .run(|app, event| {
            // Flush pending sidecars, then rotate the catalog backup, on
            // clean exit (bak1 newest … bak3).
            if let tauri::RunEvent::Exit = event {
                if let Some(cat) = app.try_state::<CatalogState>() {
                    drain_sidecars(&cat.0, &mut std::collections::HashSet::new());
                    match cat.0.backup_rotate() {
                        Ok(()) => applog::sys("catalog backup rotated on exit"),
                        Err(e) => applog::warn("sys", &format!("catalog backup failed: {e}")),
                    }
                }
            }
        });
}
