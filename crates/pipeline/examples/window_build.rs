//! #711 step 0 (and #76 step 0): what the full-resolution window costs today, with the standard demosaic (MHC).
//!
//! A Viewport on a hidden window, a real raw, a pane at 1:1 (and other zooms). For each case this times the
//! first `render()` after the change plus waiting for the GPU to finish it: the window build (the demosaic of
//! the sensor area, the denoise when on) and the display pass. Each case is repeated, median and range given.
//! The same frame's full-size export is timed beside it (`export_rgb8`, tiles of 2048).
//!
//!   cargo run -p storylight-pipeline --release --example window_build -- <raw> [width=2000] [height=1100] [reps=6] [mhc|rcd]
//!
//! Reads the raw only.
use std::time::Instant;

use storylight_pipeline::{CancelFlag, DemosaicMethod, ExportTimes, Pane, Viewport};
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

fn spread(mut v: Vec<f64>) -> String {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    format!("median {:>6.1} ms  (min {:.1}, max {:.1}, n={})", v[v.len() / 2], v[0], v[v.len() - 1], v.len())
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = std::path::PathBuf::from(args.next().expect("usage: window_build <raw> [w] [h] [reps]"));
    let w_px: u32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(2000);
    let h_px: u32 = args.next().and_then(|a| a.parse().ok()).unwrap_or(1100);
    let reps: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(6);
    let method = if args.next().as_deref() == Some("rcd") { DemosaicMethod::Rcd } else { DemosaicMethod::Mhc };
    println!("demosaic method: {method:?}");

    let decoded = Viewport::decode_raw(&path, None, &CancelFlag::default(), true)?;
    let hwnd = unsafe {
        let hinstance = GetModuleHandleW(None)?;
        RegisterClassW(&WNDCLASSW { style: CS_HREDRAW | CS_VREDRAW, lpfnWndProc: Some(wndproc), hInstance: hinstance.into(), lpszClassName: w!("StorylightWindowBuild"), ..Default::default() });
        CreateWindowExW(WINDOW_EX_STYLE::default(), w!("StorylightWindowBuild"), w!("window_build"), WS_OVERLAPPEDWINDOW, 0, 0, w_px as i32, h_px as i32, None, None, Some(hinstance.into()), None)?
    };
    let mut vp = Viewport::new(hwnd.0 as isize, w_px, h_px)?;
    println!("adapter: {} (software: {})", vp.adapter_info, vp.is_software);
    vp.load_decoded(&decoded)?;
    vp.demosaic_method = method;
    let (fw, fh) = vp.export_frame_size().unwrap();
    println!("frame {fw}x{fh} ({:.1} MP), window {w_px}x{h_px}", fw as f64 * fh as f64 / 1e6);
    let pane = |x: f32, y: f32, zoom: f32| Pane {
        rect: [0.0, 0.0, 1.0, 1.0],
        // `zoom` 1.0 is 1:1 (one frame pixel per screen pixel); 2.0 shows half the area
        window: [x, y, w_px as f32 / zoom / fw as f32, h_px as f32 / zoom / fh as f32],
        outline: None,
        label: None,
        label_px: 0.0,
        badge: None,
        badge_px: 0.0,
    };
    let fit = [Pane { rect: [0.0, 0.0, 1.0, 1.0], window: [0.0, 0.0, 1.0, 1.0], outline: None, label: None, label_px: 0.0, badge: None, badge_px: 0.0 }];
    let timed = |vp: &mut Viewport| -> f64 {
        let t = Instant::now();
        vp.render().unwrap();
        vp.wait_gpu().unwrap();
        t.elapsed().as_secs_f64() * 1e3
    };

    // warm-up: the shaders' first use
    vp.panes = vec![pane(0.3, 0.3, 1.0)];
    timed(&mut vp);
    vp.panes = fit.to_vec();
    timed(&mut vp);

    let mut cases: Vec<(&str, Vec<f64>)> = vec![("fit view back to a 100% window (build)", vec![]), ("pan to another place at 100% (rebuild)", vec![]), ("zoom in to 200% inside the window (reuse?)", vec![]), ("zoom out to 50% (a bigger window)", vec![]), ("slider drag at 100%, a render with the window kept", vec![])];
    for i in 0..reps {
        let jitter = (i % 3) as f32 * 0.05;
        vp.panes = fit.to_vec();
        timed(&mut vp);
        vp.panes = vec![pane(0.30 + jitter, 0.30, 1.0)];
        cases[0].1.push(timed(&mut vp));
        vp.panes = vec![pane(0.62 - jitter, 0.55, 1.0)];
        cases[1].1.push(timed(&mut vp));
        vp.panes = vec![pane(0.62 - jitter + 0.01, 0.55 + 0.01, 2.0)];
        cases[2].1.push(timed(&mut vp));
        vp.panes = vec![pane(0.20, 0.25, 0.5)];
        cases[3].1.push(timed(&mut vp));
        vp.panes = vec![pane(0.30, 0.30, 1.0)];
        timed(&mut vp);
        vp.params.exposure_ev = 0.1 * (i as f32 + 1.0);
        cases[4].1.push(timed(&mut vp));
        vp.params.exposure_ev = 0.0;
    }
    for (name, v) in cases {
        println!("{name:<52} {}", spread(v));
    }

    // the full-size export on the same device settings
    let mut export = Viewport::new_offscreen(2048, 2048, wgpu::TextureFormat::Rgba8Unorm)?;
    export.load_decoded(&decoded)?;
    export.demosaic_method = method;
    let mut totals = vec![];
    let mut last = ExportTimes::default();
    for _ in 0..3 {
        let t = Instant::now();
        let img = export.export_rgb8(2048, 0, &mut |_, _| true)?;
        totals.push(t.elapsed().as_secs_f64() * 1e3);
        last = img.times;
    }
    println!("{:<52} {}", "full-size export (tiles of 2048)", spread(totals));
    println!("  last one: {} tiles, render {:.0} ms, readback {:.0} ms, slowest tile {:.0} ms", last.tiles, last.render_ms, last.readback_ms, last.slowest_tile_ms);
    Ok(())
}
