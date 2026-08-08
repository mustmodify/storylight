// Storylight — Phase 0 shell.
// Proves the seam: a native Win32 child window inside the Tauri window,
// rendered by wgpu, positioned to match a <div> in the web UI.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ingest_cmds;
mod library_cmds;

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
            let mut v =
                Viewport::new(state.viewport_hwnd, pw as u32, ph as u32).map_err(|e| e.to_string())?;
            v.render().map_err(|e| e.to_string())?;
            *vp = Some(v);
        }
    }
    Ok(())
}

#[tauri::command]
fn open_image(state: tauri::State<'_, AppState>, path: String) -> Result<OpenResult, String> {
    let start = std::time::Instant::now();
    let mut vp = state.viewport.lock().unwrap();
    let v = vp.as_mut().ok_or("viewport not ready")?;
    let (width, height) = v.load_image(&PathBuf::from(path)).map_err(|e| e.to_string())?;
    v.render().map_err(|e| e.to_string())?;
    Ok(OpenResult { width, height, decode_ms: start.elapsed().as_secs_f32() * 1000.0 })
}

#[tauri::command]
fn set_params(
    state: tauri::State<'_, AppState>,
    exposure: f32,
    contrast: f32,
) -> Result<RenderResult, String> {
    let start = std::time::Instant::now();
    let mut vp = state.viewport.lock().unwrap();
    let v = vp.as_mut().ok_or("viewport not ready")?;
    v.params.exposure_ev = exposure;
    v.params.contrast = contrast;
    v.render().map_err(|e| e.to_string())?;
    Ok(RenderResult { latency_ms: start.elapsed().as_secs_f32() * 1000.0 })
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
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
            ingest_cmds::ingest_thumbs,
            ingest_cmds::ingest_destination,
            ingest_cmds::ingest_import,
            ingest_cmds::ingest_delete_from_card,
            ingest_cmds::ingest_reveal,
            library_cmds::library_collections,
            library_cmds::library_describe,
            library_cmds::library_scan,
            library_cmds::library_name_grouping,
            library_cmds::library_merge_groupings,
            library_cmds::library_split_grouping,
            library_cmds::library_reset_groupings
        ])
        .run(tauri::generate_context!())
        .expect("error while running Storylight");
}
