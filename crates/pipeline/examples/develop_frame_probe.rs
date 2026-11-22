//! #920: where do the ~45 ms of a slow Develop frame go? A measurement, no product code.
//!
//! The app's overlay says "Render: 0.8 ms core, Round-trip: 74.7 ms", and `render.slow` logs a frame at 40 ms or more (so the 45 ms median is
//! the median of a tail, not of frames). `render()` returns when the work is submitted; with `desired_maximum_frame_latency: 1` the NEXT
//! `get_current_texture` waits for the previous frame to finish. This probe times, on a real raw with a crop and a visible window like the
//! app's, a scripted Exposure drag three ways:
//!
//! 1. `render()` back to back (what the render thread does while a slider moves): the cost of each call, including any wait inside it
//! 2. `render()` then `wait_gpu()`: the time until the GPU has finished the frame (submit + execute + present)
//! 3. the same with the heavy local-contrast sliders on (Clarity, Texture, Dehaze)
//!
//! and prints p50 / p95 / p99 / max and how many frames were over 16.7 ms and over 40 ms.
//!
//! Usage: build.ps1 run --release -p storylight-pipeline --example develop_frame_probe -- <raw> [frames]

use std::time::Instant;

use storylight_pipeline::Viewport;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, PeekMessageW, RegisterClassW, ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, MSG, PM_REMOVE,
    SW_SHOWNOACTIVATE, WINDOW_EX_STYLE, WNDCLASSW, WS_CHILD, WS_CLIPSIBLINGS, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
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
            lpszClassName: w!("StorylightDevelopFrameProbe"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let top = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("StorylightDevelopFrameProbe"), w!("develop_frame_probe (closes itself)"), WS_OVERLAPPEDWINDOW, 40, 40, 1300, 860, None, None, Some(hinstance.into()), None)?;
        let child = CreateWindowExW(WINDOW_EX_STYLE::default(), w!("StorylightDevelopFrameProbe"), w!(""), WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS, 0, 0, 1280, 800, Some(top), None, Some(hinstance.into()), None)?;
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
    let over = |t: f64| v.iter().filter(|x| **x > t).count();
    println!(
        "  {name:<46} n={:<4} p50 {:>6.2}  p95 {:>6.2}  p99 {:>6.2}  max {:>6.2} ms | over 16.7: {:<4} over 40: {}",
        v.len(),
        p(0.5),
        p(0.95),
        p(0.99),
        v[v.len() - 1],
        over(1000.0 / 60.0),
        over(40.0)
    );
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = std::path::PathBuf::from(args.next().expect("usage: develop_frame_probe <raw> [frames]"));
    let frames: usize = args.next().and_then(|s| s.parse().ok()).unwrap_or(300);
    let (top, child) = windows()?;
    pump();
    let decoded = Viewport::decode_raw(&path, None, &storylight_pipeline::CancelFlag::default(), true)?;
    let mut v = Viewport::new(child.0 as isize, 1280, 800)?;
    println!("adapter: {} (software: {})", v.adapter_info, v.is_software);
    v.load_decoded(&decoded)?;
    // a crop, as the todo's plain-CR3-plus-crop case
    v.params.crop_x = 0.1;
    v.params.crop_y = 0.1;
    v.params.crop_w = 0.8;
    v.params.crop_h = 0.8;
    v.render()?;
    v.wait_gpu()?;
    for _ in 0..30 {
        v.params.exposure_ev = 0.1;
        v.render()?;
    }
    v.wait_gpu()?;

    let drag = |v: &mut Viewport, i: usize, heavy: bool| {
        if heavy {
            v.params.clarity = 0.4;
            v.params.texture = 0.3;
            v.params.dehaze = 0.2;
        }
        v.params.exposure_ev = ((i % 40) as f32 - 20.0) / 20.0;
    };

    for (label, heavy) in [("Exposure drag, crop set", false), ("Exposure drag + Clarity/Texture/Dehaze", true)] {
        println!("{label}, {frames} frames x 3 rounds:");
        let (mut call, mut done, mut wait) = (Vec::new(), Vec::new(), Vec::new());
        for _round in 0..3 {
            // back to back: what a drag does
            for i in 0..frames {
                drag(&mut v, i, heavy);
                let t = Instant::now();
                v.render()?;
                call.push(ms(t));
                pump();
            }
            v.wait_gpu()?;
            // each frame waited to the end: the full cost of one frame
            for i in 0..frames {
                drag(&mut v, i, heavy);
                let t = Instant::now();
                v.render()?;
                let submitted = ms(t);
                let w = Instant::now();
                v.wait_gpu()?;
                wait.push(ms(w));
                done.push(submitted + ms(w));
                pump();
            }
        }
        stats("render() back to back (the call alone)", call);
        stats("render() then wait_gpu(): submit to finished", done);
        stats("  of which the wait for the GPU after submit", wait);
    }
    {
    // The app's other GPU user: a second viewport (the export engine: thumbnails, analysis, fills) drawing 1600 px pictures flat out on its own
    // thread and device while the drag goes on. Each frame of the drag is timed as in the first section.
    println!("Exposure drag while another viewport exports 1600 px pictures flat out, {frames} frames x 3 rounds:");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let exports = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let bg = {
        let (stop, exports, path) = (stop.clone(), exports.clone(), path.clone());
        std::thread::spawn(move || -> anyhow::Result<()> {
            let decoded = Viewport::decode_raw(&path, None, &storylight_pipeline::CancelFlag::default(), true)?;
            let mut e = Viewport::new_offscreen(256, 256, storylight_pipeline::TextureFormat::Rgba8Unorm)?;
            e.load_decoded(&decoded)?;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                e.params.exposure_ev = (exports.load(std::sync::atomic::Ordering::Relaxed) % 7) as f32 * 0.1;
                let _ = e.export_fit_rgb8(1600)?;
                exports.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Ok(())
        })
    };
    // wait until the other viewport has decoded, uploaded and made a few exports, so only the exports are measured against
    let wait_from = Instant::now();
    while exports.load(std::sync::atomic::Ordering::Relaxed) < 3 && !bg.is_finished() && wait_from.elapsed().as_secs() < 60 {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let (mut call, mut done) = (Vec::new(), Vec::new());
    let before = exports.load(std::sync::atomic::Ordering::Relaxed);
    let started = Instant::now();
    for _round in 0..3 {
        for i in 0..frames {
            drag(&mut v, i, false);
            let t = Instant::now();
            v.render()?;
            call.push(ms(t));
            pump();
        }
        v.wait_gpu()?;
        for i in 0..frames {
            drag(&mut v, i, false);
            let t = Instant::now();
            v.render()?;
            v.wait_gpu()?;
            done.push(ms(t));
            pump();
        }
    }
    println!("  (the other viewport made {} exports in {:.1} s)", exports.load(std::sync::atomic::Ordering::Relaxed) - before, started.elapsed().as_secs_f64());
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    match bg.join() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => println!("  the other viewport failed: {e:#}"),
        Err(_) => println!("  the other viewport panicked"),
    }
    stats("render() back to back (the call alone)", call);
    stats("render() then wait_gpu(): submit to finished", done);
    }
    {
    // The app's other GPU user: a second viewport (the export engine: thumbnails, analysis, fills) drawing 1600 px pictures flat out on its own
    // thread and device while the drag goes on. Each frame of the drag is timed as in the first section.
    println!("Exposure drag while another viewport LOADS the photo again and again (decode kept, upload and mips each time) and exports a 512 px picture, {frames} frames x 3 rounds:");
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let exports = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let bg = {
        let (stop, exports, path) = (stop.clone(), exports.clone(), path.clone());
        std::thread::spawn(move || -> anyhow::Result<()> {
            let decoded = Viewport::decode_raw(&path, None, &storylight_pipeline::CancelFlag::default(), true)?;
            let mut e = Viewport::new_offscreen(256, 256, storylight_pipeline::TextureFormat::Rgba8Unorm)?;
            e.load_decoded(&decoded)?;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                e.params.exposure_ev = (exports.load(std::sync::atomic::Ordering::Relaxed) % 7) as f32 * 0.1;
                e.load_decoded(&decoded)?;
                let _ = e.export_fit_rgb8(512)?;
                exports.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            Ok(())
        })
    };
    // wait until the other viewport has decoded, uploaded and made a few exports, so only the exports are measured against
    let wait_from = Instant::now();
    while exports.load(std::sync::atomic::Ordering::Relaxed) < 3 && !bg.is_finished() && wait_from.elapsed().as_secs() < 60 {
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let (mut call, mut done) = (Vec::new(), Vec::new());
    let before = exports.load(std::sync::atomic::Ordering::Relaxed);
    let started = Instant::now();
    for _round in 0..3 {
        for i in 0..frames {
            drag(&mut v, i, false);
            let t = Instant::now();
            v.render()?;
            call.push(ms(t));
            pump();
        }
        v.wait_gpu()?;
        for i in 0..frames {
            drag(&mut v, i, false);
            let t = Instant::now();
            v.render()?;
            v.wait_gpu()?;
            done.push(ms(t));
            pump();
        }
    }
    println!("  (the other viewport made {} exports in {:.1} s)", exports.load(std::sync::atomic::Ordering::Relaxed) - before, started.elapsed().as_secs_f64());
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    match bg.join() {
        Ok(Ok(())) => {}
        Ok(Err(e)) => println!("  the other viewport failed: {e:#}"),
        Err(_) => println!("  the other viewport panicked"),
    }
    stats("render() back to back (the call alone)", call);
    stats("render() then wait_gpu(): submit to finished", done);
    }
    // The app's CPU chores: decodes of full-size raws on every core but one, at the lowered thread priority the chores run at.
    for lowered in [true, false] {
        let threads = std::thread::available_parallelism().map_or(4, |n| n.get().saturating_sub(1)).max(2);
        println!("Exposure drag while {threads} threads decode full-size raws flat out ({} priority), {frames} frames x 3 rounds:", if lowered { "lowered" } else { "normal" });
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let decodes = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                let (stop, decodes, path) = (stop.clone(), decodes.clone(), path.clone());
                std::thread::spawn(move || {
                    if lowered {
                        storylight_pipeline::lower_current_thread_priority();
                    }
                    while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                        let _ = Viewport::decode_raw(&path, None, &storylight_pipeline::CancelFlag::default(), true);
                        decodes.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    }
                })
            })
            .collect();
        std::thread::sleep(std::time::Duration::from_millis(1500));
        let (mut call, mut done) = (Vec::new(), Vec::new());
        for _round in 0..3 {
            for i in 0..frames {
                drag(&mut v, i, false);
                let t = Instant::now();
                v.render()?;
                call.push(ms(t));
                pump();
            }
            v.wait_gpu()?;
            for i in 0..frames {
                drag(&mut v, i, false);
                let t = Instant::now();
                v.render()?;
                v.wait_gpu()?;
                done.push(ms(t));
                pump();
            }
        }
        stop.store(true, std::sync::atomic::Ordering::Relaxed);
        for w in workers {
            let _ = w.join();
        }
        println!("  (those threads finished {} decodes)", decodes.load(std::sync::atomic::Ordering::Relaxed));
        stats("render() back to back (the call alone)", call);
        stats("render() then wait_gpu(): submit to finished", done);
    }
    unsafe {
        let _ = DestroyWindow(top);
    }
    Ok(())
}
