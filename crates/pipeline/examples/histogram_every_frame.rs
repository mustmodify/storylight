//! Does reading the histogram back after every slider frame cost the slider anything? (unmeasured.md #8)
//!
//! Develop waits 150 ms after the last change before it asks for the histogram, because a readback
//! was once "too costly to do on every frame". A readback has been ~10 ms since #574(c). This runs
//! the same scripted drag three ways on the window thread, like thread_probe's first section, and
//! prints what a frame of the drag costs the slider:
//!
//! 1. render only (today's drag, with the histogram waiting for the pause)
//! 2. render, then a histogram readback after every frame
//! 3. render, then a readback after every 3rd frame
//!
//! Usage: cargo run --release -p storylight-pipeline --example histogram_every_frame -- <raw>

use std::time::{Duration, Instant};

use storylight_pipeline::Viewport;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW, RegisterClassW, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, WINDOW_EX_STYLE,
    WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
};

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe { DefWindowProcW(hwnd, msg, wp, lp) }
}

fn windows() -> anyhow::Result<(HWND, HWND)> {
    unsafe {
        let hinstance = GetModuleHandleW(None)?;
        let class = WNDCLASSW {
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinstance.into(),
            lpszClassName: w!("StorylightHistogramEveryFrame"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let top = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("StorylightHistogramEveryFrame"), w!("histogram_every_frame (closes itself)"), WS_OVERLAPPEDWINDOW, 40, 40, 1400, 900, None, None, Some(hinstance.into()), None)?;
        let child = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("StorylightHistogramEveryFrame"), w!(""), WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS, 0, 0, 1280, 800, Some(top), None, Some(hinstance.into()), None)?;
        let _ = ShowWindow(top, SW_SHOWNOACTIVATE);
        Ok((top, child))
    }
}

fn pump() {
    unsafe {
        let mut msg = MSG::default();
        while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn stats(name: &str, mut v: Vec<f64>) {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    println!("  {name:<44} n={:<4} p50 {:>6.2} ms  p95 {:>6.2} ms  p99 {:>6.2} ms  max {:>6.2} ms", v.len(), p(0.5), p(0.95), p(0.99), v[v.len() - 1]);
}

fn histogram_when_ready(v: &mut Viewport) -> anyhow::Result<storylight_pipeline::HistogramData> {
    let t = Instant::now();
    loop {
        match v.histogram() {
            Err(e) if t.elapsed() < Duration::from_secs(60) && e.to_string().contains("still compiling") => std::thread::sleep(Duration::from_millis(20)),
            other => return other,
        }
    }
}

/// The slider-drag frame, as thread_probe's: heavy local-contrast sliders on, exposure moving.
fn drag_step(v: &mut Viewport, i: usize) {
    v.params.clarity = 0.4;
    v.params.texture = 0.3;
    v.params.dehaze = 0.2;
    v.params.exposure_ev = ((i % 40) as f32 - 20.0) / 20.0;
}

fn main() -> anyhow::Result<()> {
    let path = std::path::PathBuf::from(std::env::args().nth(1).expect("usage: histogram_every_frame <raw>"));
    let (top, child) = windows()?;
    pump();
    let decoded = Viewport::decode_raw(&path, None, &storylight_pipeline::CancelFlag::default(), true)?;
    let mut v = Viewport::new(child.0 as isize, 1280, 800)?;
    println!("adapter: {} (software: {})", v.adapter_info, v.is_software);
    v.load_decoded(&decoded)?;
    v.render()?;
    histogram_when_ready(&mut v)?;
    for _ in 0..30 {
        drag_step(&mut v, 7);
        v.render()?;
    }

    // A drag is 60 frames a second; a frame that overruns 16.7 ms is one the slider drops.
    println!("scripted drag, 300 frames, three rounds each:");
    for (label, every) in [("render only", 0usize), ("render + histogram every frame", 1), ("render + histogram every 3rd frame", 3)] {
        let (mut frame, mut readback, mut over) = (Vec::new(), Vec::new(), 0);
        for _round in 0..3 {
            for i in 0..300 {
                drag_step(&mut v, i);
                let t = Instant::now();
                v.render()?;
                if every > 0 && i % every == 0 {
                    let h = Instant::now();
                    histogram_when_ready(&mut v)?;
                    readback.push(ms(h));
                }
                let cost = ms(t);
                if cost > 1000.0 / 60.0 {
                    over += 1;
                }
                frame.push(cost);
                pump();
            }
        }
        stats(&format!("{label}: frame (render + any readback)"), frame);
        if !readback.is_empty() {
            stats(&format!("{label}: the readback alone"), readback);
        }
        println!("  {label}: {over} of 900 frames over 16.7 ms");
    }
    unsafe {
        let _ = DestroyWindow(top);
    }
    Ok(())
}
