//! #84 measure-first (docs/design/export.md section 4): an export of a real raw, stage by
//! stage, the GPU memory it takes beside an open Develop viewport, and what it does to
//! Develop's frame rate while it runs.
//!
//!   cargo run -p storylight-pipeline --release --example export_stages -- <raw> [tile=2048]
//!
//! Printed: raw decode; the offscreen device's creation; the upload (`load_decoded`); the
//! export's per-tile render and readback time and the slowest tile (the driver gives up on a
//! GPU call at 2 s); the GPU memory of an export viewport alone and of Develop's viewport
//! (hidden window, same raw, pane at 1:1) beside it; and Develop's frames a second while the
//! export runs on its own thread, against idle. Reads the raw only.
use std::time::Instant;

use storylight_pipeline::{CancelFlag, ExportTimes, Pane, Viewport};
use windows::core::w;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, RegisterClassW, CS_HREDRAW, CS_VREDRAW, WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

extern "system" fn wndproc(
    hwnd: windows::Win32::Foundation::HWND,
    msg: u32,
    wp: windows::Win32::Foundation::WPARAM,
    lp: windows::Win32::Foundation::LPARAM,
) -> windows::Win32::Foundation::LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn mb(b: Option<u64>) -> String {
    b.map(|b| format!("{:.0} MB", b as f64 / 1e6)).unwrap_or_else(|| "n/a".into())
}

fn develop_fps(vp: &mut Viewport, seconds: f64) -> (f64, f64) {
    let t = Instant::now();
    let (mut frames, mut worst) = (0u32, 0.0f64);
    while t.elapsed().as_secs_f64() < seconds {
        let f = Instant::now();
        // A slider drag: a different exposure every frame.
        vp.params.exposure_ev = (frames % 20) as f32 * 0.05;
        vp.render().unwrap();
        worst = worst.max(f.elapsed().as_secs_f64() * 1e3);
        frames += 1;
    }
    (frames as f64 / t.elapsed().as_secs_f64(), worst)
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = std::path::PathBuf::from(args.next().expect("usage: export_stages <raw> [tile]"));
    let tile: u32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(2048);

    let t = Instant::now();
    let decoded = Viewport::decode_raw(&path, None, &CancelFlag::default(), true)?;
    println!("decode_raw:                {:>7.0} ms", t.elapsed().as_secs_f64() * 1e3);

    let t = Instant::now();
    let mut export = Viewport::new_offscreen(tile, tile, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("offscreen device created:  {:>7.0} ms ({})", t.elapsed().as_secs_f64() * 1e3, export.adapter_info);
    let before = export.gpu_memory_bytes();
    let t = Instant::now();
    export.load_decoded(&decoded)?;
    println!("upload + half demosaic:    {:>7.0} ms", t.elapsed().as_secs_f64() * 1e3);
    export.params.sharpen_amount = 40.0;
    export.params.clarity = 20.0;
    export.params.noise_color = 0.25;
    let (fw, fh) = export.export_frame_size().unwrap();
    println!("frame {fw}x{fh} ({:.1} MP), tiles of {tile}", (fw as f64 * fh as f64) / 1e6);

    let t = Instant::now();
    let img = export.export_rgb8(tile, 0, &mut |_, _| true)?;
    let ExportTimes { tiles, render_ms, readback_ms, slowest_tile_ms, .. } = img.times;
    println!(
        "export: {:>7.0} ms in all for {tiles} tiles: render {render_ms:.0} ms, readback {readback_ms:.0} ms, slowest tile {slowest_tile_ms:.0} ms",
        t.elapsed().as_secs_f64() * 1e3
    );
    println!("GPU memory, export viewport: {} (before the raw: {})", mb(export.gpu_memory_bytes()), mb(before));
    for le in [1600u32, 2048, 4096] {
        let t = Instant::now();
        let fit = export.export_fit_rgb8(le)?;
        println!("fit render at long edge {le}: {:>5.0} ms ({}x{}; render {:.0} ms, readback {:.0} ms)", t.elapsed().as_secs_f64() * 1e3, fit.w, fit.h, fit.times.render_ms, fit.times.readback_ms);
    }

    // A second device in the same process: is the first's cost the shaders, compiled once?
    let t = Instant::now();
    let second = Viewport::new_offscreen(tile, tile, wgpu::TextureFormat::Rgba8Unorm)?;
    println!("a second offscreen device: {:>7.0} ms", t.elapsed().as_secs_f64() * 1e3);
    drop(second);

    // Develop's viewport on a hidden window, the same raw.
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: w!("StorylightExportStages"),
            ..Default::default()
        });
        CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("StorylightExportStages"),
            w!("export_stages"),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            1600,
            1000,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?
    };
    let mut develop = Viewport::new(hwnd.0 as isize, 1600, 1000)?;
    develop.load_decoded(&decoded)?;
    develop.params.sharpen_amount = 40.0;
    develop.params.clarity = 20.0;
    // 1:1 on the screen: a pane showing a 1600x1000 window of the frame.
    develop.panes = vec![Pane {
        rect: [0.0, 0.0, 1.0, 1.0],
        window: [0.4, 0.4, 1600.0 / fw as f32, 1000.0 / fh as f32],
        outline: None,
        label: None,
        label_px: 0.0,
        badge: None,
        badge_px: 0.0,
    }];
    develop.render()?;
    println!("GPU memory, Develop's viewport at 1:1: {}", mb(develop.gpu_memory_bytes()));
    let (idle_fps, idle_worst) = develop_fps(&mut develop, 3.0);
    println!("Develop slider drag, idle:            {idle_fps:>6.1} frames/s, worst frame {idle_worst:.0} ms");

    let handle = std::thread::spawn(move || {
        let mut export = export;
        let t = Instant::now();
        let img = export.export_rgb8(tile, 0, &mut |_, _| true).unwrap();
        (t.elapsed().as_secs_f64() * 1e3, img.times, export.gpu_memory_bytes())
    });
    let (busy_fps, busy_worst) = develop_fps(&mut develop, 3.0);
    println!("Develop slider drag, while exporting: {busy_fps:>6.1} frames/s, worst frame {busy_worst:.0} ms");
    let (total_ms, times, mem) = handle.join().unwrap();
    println!("the export beside it: {total_ms:.0} ms, slowest tile {:.0} ms, its GPU memory {}", times.slowest_tile_ms, mb(mem));
    Ok(())
}
