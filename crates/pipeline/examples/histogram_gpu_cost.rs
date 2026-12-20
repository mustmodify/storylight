//! What does one histogram read cost the GPU, and does its wait get in the render thread's way? (#1024, cut 2's measurement; numbers only)
//!
//! The read's pass runs over the whole stored image. This times, on an idle queue, for each raw given:
//!
//! 1. `render()` alone (the frame, for scale)
//! 2. the blocking `histogram()`: submit + the GPU's pass + the readback (the wall the render thread used to sleep for)
//! 3. `histogram_start()`: the call itself (what the render thread pays now) and the time until its answer arrives
//! 4. a `render()` called right after a `histogram_start()`, while its wait is out on the worker: the frame's wall against (1) says
//!    whether the worker's `device.poll(Wait)` and the frame's submit/present contend on the one device
//! 5. the same two with the SAMPLED read (#1024 cut 2: one texel in 4 x 4, about 1/16 of the work)
//!
//! each with the plain edit and with the drag's heavy sliders (clarity, texture, dehaze: the pass runs the same grading chain).
//! Prints numbers only; no picture is written.
//!
//! Usage: build.ps1 run --release -p storylight-pipeline --example histogram_gpu_cost -- <raw> [<raw>...]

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
            lpszClassName: w!("StorylightHistogramGpuCost"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let top = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("StorylightHistogramGpuCost"), w!("histogram_gpu_cost (closes itself)"), WS_OVERLAPPEDWINDOW, 40, 40, 1400, 900, None, None, Some(hinstance.into()), None)?;
        let child = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("StorylightHistogramGpuCost"), w!(""), WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS, 0, 0, 1280, 800, Some(top), None, Some(hinstance.into()), None)?;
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

fn heavy(v: &mut Viewport, on: bool) {
    v.params.clarity = if on { 0.4 } else { 0.0 };
    v.params.texture = if on { 0.3 } else { 0.0 };
    v.params.dehaze = if on { 0.2 } else { 0.0 };
}

fn started(v: &mut Viewport, sampled: bool) -> anyhow::Result<std::sync::mpsc::Receiver<anyhow::Result<storylight_pipeline::HistogramData>>> {
    let (tx, rx) = std::sync::mpsc::channel();
    v.histogram_start(sampled, false, Box::new(move |r| {
        let _ = tx.send(r);
    }))?;
    Ok(rx)
}

fn main() -> anyhow::Result<()> {
    let paths: Vec<std::path::PathBuf> = std::env::args().skip(1).map(Into::into).collect();
    anyhow::ensure!(!paths.is_empty(), "usage: histogram_gpu_cost <raw> [<raw>...]");
    let (top, child) = windows()?;
    pump();
    let mut v = Viewport::new(child.0 as isize, 1280, 800)?;
    println!("adapter: {} (software: {})", v.adapter_info, v.is_software);
    for (n, path) in paths.iter().enumerate() {
        let bytes = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        let decoded = Viewport::decode_raw(path, None, &storylight_pipeline::CancelFlag::default(), true)?;
        v.load_decoded(&decoded)?;
        v.render()?;
        histogram_when_ready(&mut v)?;
        println!("photo {} ({} MB on disk):", n + 1, bytes / 1_000_000);
        for on in [false, true] {
            heavy(&mut v, on);
            let label = if on { "heavy sliders" } else { "plain edit" };
            for _ in 0..10 {
                v.render()?;
                histogram_when_ready(&mut v)?;
            }
            let (mut frame, mut blocking, mut call, mut answer, mut frame_behind) = (Vec::new(), Vec::new(), Vec::new(), Vec::new(), Vec::new());
            let (mut s_answer, mut s_behind) = (Vec::new(), Vec::new());
            for i in 0..60 {
                v.params.exposure_ev = ((i % 20) as f32 - 10.0) / 20.0;
                let t = Instant::now();
                v.render()?;
                frame.push(ms(t));
                let t = Instant::now();
                histogram_when_ready(&mut v)?;
                blocking.push(ms(t));
                let t = Instant::now();
                let rx = started(&mut v, false)?;
                call.push(ms(t));
                rx.recv_timeout(Duration::from_secs(10))??;
                answer.push(ms(t));
                // a frame submitted while the read's wait is out on the worker
                let rx = started(&mut v, false)?;
                let t = Instant::now();
                v.render()?;
                frame_behind.push(ms(t));
                rx.recv_timeout(Duration::from_secs(10))??;
                let t = Instant::now();
                let rx = started(&mut v, true)?;
                rx.recv_timeout(Duration::from_secs(10))??;
                s_answer.push(ms(t));
                let rx = started(&mut v, true)?;
                let t = Instant::now();
                v.render()?;
                s_behind.push(ms(t));
                rx.recv_timeout(Duration::from_secs(10))??;
                pump();
            }
            stats(&format!("{label}: render() idle"), frame);
            stats(&format!("{label}: blocking histogram()"), blocking);
            stats(&format!("{label}: histogram_start() call"), call);
            stats(&format!("{label}: start to answer"), answer);
            stats(&format!("{label}: render() while a read is out"), frame_behind);
            stats(&format!("{label}: SAMPLED start to answer"), s_answer);
            stats(&format!("{label}: render() while a SAMPLED read is out"), s_behind);
        }
    }
    unsafe {
        let _ = DestroyWindow(top);
    }
    Ok(())
}
