//! Does the viewport's GPU work have to stay on the window's own thread?
//!
//! A measurement and deadlock probe, no product code. A visible top-level
//! window with a child viewport HWND, like the app's, and a real raw.
//!
//! 1. Today's design: everything on the window thread. Times `render` (a
//!    simulated slider drag with the heavy local-contrast sliders on),
//!    `histogram`, resize + render, and the GPU half of an open.
//! 2. A render thread owns the `Viewport` and the window thread only sends it
//!    messages and keeps pumping. Times each round trip and how long the
//!    window thread itself was busy.
//! 3. The same render thread, but the window thread BLOCKS for each reply
//!    without pumping (what happens if a main-thread command waits on a
//!    render thread). A 5 s timeout reports a hang instead of freezing.
//!
//! Usage: cargo run --release -p storylight-pipeline --example thread_probe -- <raw>

use std::sync::mpsc;
use std::time::{Duration, Instant};

use storylight_pipeline::Viewport;
use windows::core::w;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, MoveWindow, PeekMessageW, RegisterClassW,
    SetWindowPos, ShowWindow, TranslateMessage, HWND_TOP, SWP_ASYNCWINDOWPOS, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SW_MINIMIZE, SW_RESTORE, CS_HREDRAW, CS_VREDRAW, MSG, PM_REMOVE, SW_SHOWNOACTIVATE, WINDOW_EX_STYLE,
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
            lpszClassName: w!("StorylightThreadProbe"),
            ..Default::default()
        };
        RegisterClassW(&class);
        let top = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("StorylightThreadProbe"),
            w!("thread_probe (closes itself)"),
            WS_OVERLAPPEDWINDOW,
            40,
            40,
            1400,
            900,
            None,
            None,
            Some(hinstance.into()),
            None,
        )?;
        let child = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("StorylightThreadProbe"),
            w!(""),
            WS_CHILD | WS_VISIBLE | WS_CLIPSIBLINGS,
            0,
            0,
            1280,
            800,
            Some(top),
            None,
            Some(hinstance.into()),
            None,
        )?;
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

fn stats(name: &str, mut ms: Vec<f64>) {
    if ms.is_empty() {
        println!("  {name:<34} (none)");
        return;
    }
    ms.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f64| ms[((ms.len() - 1) as f64 * q).round() as usize];
    println!(
        "  {name:<34} n={:<4} p50 {:>7.2} ms  p95 {:>7.2} ms  max {:>7.2} ms",
        ms.len(),
        p(0.5),
        p(0.95),
        ms[ms.len() - 1]
    );
}

/// Bail if the GPU reported an error or the device was lost: the viewport records it in `lost()` and carries on, and
/// every timing after it is the timing of a dead device (#403).
fn alive(v: &Viewport, step: &str) -> anyhow::Result<()> {
    match v.lost() {
        Some(why) => anyhow::bail!("the GPU reported an error after {step}: {why}"),
        None => Ok(()),
    }
}

/// `Viewport::histogram`, asked again until the shader the viewport compiles in the background is ready.
fn histogram_when_ready(v: &mut Viewport) -> anyhow::Result<storylight_pipeline::HistogramData> {
    let t = Instant::now();
    loop {
        match v.histogram() {
            Err(e) if t.elapsed() < Duration::from_secs(60) && e.to_string().contains("still compiling") => {
                std::thread::sleep(Duration::from_millis(20));
            }
            other => return other,
        }
    }
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

/// The slider-drag frame: heavy local-contrast sliders on, exposure moving.
fn drag_step(v: &mut Viewport, i: usize) {
    v.params.clarity = 0.4;
    v.params.texture = 0.3;
    v.params.dehaze = 0.2;
    v.params.exposure_ev = ((i % 40) as f32 - 20.0) / 20.0;
}

const SIZES: [(i32, i32); 2] = [(1280, 800), (1100, 700)];

enum Cmd {
    Render(usize),
    Histogram,
    /// Resize the swapchain and render (MoveWindow done by the window thread).
    Resize(u32, u32),
    /// MoveWindow from the render thread, then resize and render.
    MoveResize(i32, i32),
    /// SetWindowPos(SWP_ASYNCWINDOWPOS) from the render thread: posted, not sent.
    AsyncMoveResize(i32, i32),
    Load,
    /// Drop the viewport and create a new one (device + swapchain) on the
    /// render thread, then load and render.
    NewViewport,
    /// The app's set_viewport_rect call, SetWindowPos(HWND_TOP, SWP_SHOWWINDOW),
    /// from the render thread, then render. `true` adds SWP_ASYNCWINDOWPOS.
    ShowTop(bool),
    Quit,
}

fn main() -> anyhow::Result<()> {
    let path = std::path::PathBuf::from(std::env::args().nth(1).expect("usage: thread_probe <raw>"));
    let (top, child) = windows()?;
    pump();

    let t = Instant::now();
    let decoded = std::sync::Arc::new(Viewport::decode_raw(&path, None, &storylight_pipeline::CancelFlag::default(), true)?);
    println!("raw decode (CPU, any thread): {:.0} ms", ms(t));

    // ---------------------------------------------------------------- 1
    println!("\n1. Today: everything on the window thread");
    {
        let t = Instant::now();
        let mut v = Viewport::new(child.0 as isize, 1280, 800)?;
        println!("  Viewport::new: {:.0} ms (the first entry to Develop waits for this)", ms(t));
        println!("  adapter: {} (software: {})", v.adapter_info, v.is_software);
        let first_histogram = Instant::now();
        let mut load = Vec::new();
        for _ in 0..4 {
            let t = Instant::now();
            v.load_decoded(&decoded)?;
            v.render()?;
            load.push(ms(t));
            pump();
        }
        alive(&v, "the loads")?;
        stats("open, GPU half (upload..render)", load);
        let mut r = Vec::new();
        for i in 0..300 {
            drag_step(&mut v, i);
            let t = Instant::now();
            v.render()?;
            r.push(ms(t));
            pump();
        }
        alive(&v, "the drag-frame renders")?;
        stats("render (drag frame)", r);
        let mut h = Vec::new();
        histogram_when_ready(&mut v)?;
        println!("  first histogram: {:.0} ms after the viewport was ready to load a photo (the shader compiles meanwhile)", ms(first_histogram));
        for _ in 0..30 {
            let t = Instant::now();
            histogram_when_ready(&mut v)?;
            h.push(ms(t));
            pump();
        }
        alive(&v, "the histograms")?;
        stats("histogram", h);
        // The exact buckets, for comparing one build of the histogram shader with
        // another on the same photo and params: THREAD_PROBE_HISTOGRAM_DUMP=<file>
        // writes them, THREAD_PROBE_HISTOGRAM_COMPARE=<file> checks them against one.
        {
            // The whole frame, then a crop, a straightened crop, a quarter turn with
            // a flip: the crop test is where the shader decides which pixels count.
            let cases: [(&str, [f32; 4], f32, i32, bool); 4] = [
                ("whole frame", [0.0, 0.0, 1.0, 1.0], 0.0, 0, false),
                ("crop", [0.2, 0.1, 0.6, 0.7], 0.0, 0, false),
                ("crop + straighten 7", [0.15, 0.2, 0.5, 0.6], 7.0, 0, false),
                ("quarter turn + flip + crop", [0.1, 0.05, 0.7, 0.8], -3.0, 1, true),
            ];
            let mut text = String::new();
            for (name, c, straighten, quarters, flip) in cases {
                (v.params.crop_x, v.params.crop_y, v.params.crop_w, v.params.crop_h) = (c[0], c[1], c[2], c[3]);
                (v.params.straighten, v.params.rotate_quarters, v.params.flip_h) = (straighten, quarters, flip);
                let hd = histogram_when_ready(&mut v)?;
                let flat: Vec<u32> = [&hd.r, &hd.g, &hd.b, &hd.luma].iter().flat_map(|c| c.iter().copied()).collect();
                println!("  histogram buckets, {name}: {} pixels counted per channel, checksum {:016x}", hd.r.iter().sum::<u32>(), {
                    use std::hash::{Hash, Hasher};
                    let mut s = std::collections::hash_map::DefaultHasher::new();
                    flat.hash(&mut s);
                    s.finish()
                });
                text.push_str(&flat.iter().map(|n| n.to_string()).collect::<Vec<_>>().join(" "));
                text.push(' ');
            }
            let text = text.trim_end().to_string();
            (v.params.crop_x, v.params.crop_y, v.params.crop_w, v.params.crop_h) = (0.0, 0.0, 1.0, 1.0);
            (v.params.straighten, v.params.rotate_quarters, v.params.flip_h) = (0.0, 0, false);
            if let Ok(p) = std::env::var("THREAD_PROBE_HISTOGRAM_DUMP") {
                std::fs::write(&p, &text)?;
            }
            if let Ok(p) = std::env::var("THREAD_PROBE_HISTOGRAM_COMPARE") {
                let want = std::fs::read_to_string(&p)?;
                let diff = want.split_whitespace().zip(text.split_whitespace()).filter(|(a, b)| a != b).count();
                println!("  histogram buckets vs {p}: {}", if diff == 0 && want.trim() == text { "IDENTICAL".to_string() } else { format!("{diff} of {} buckets differ", want.split_whitespace().count()) });
            }
        }
        let mut rs = Vec::new();
        for i in 0..60 {
            let (w, hh) = SIZES[i % 2];
            let t = Instant::now();
            unsafe { MoveWindow(child, 0, 0, w, hh, true)? };
            v.resize(w as u32, hh as u32);
            v.render()?;
            rs.push(ms(t));
            pump();
        }
        stats("move + resize + render", rs);
    }
    pump();

    // ------------------------------------------------------- render thread
    let (cmd_tx, cmd_rx) = mpsc::channel::<Cmd>();
    let (done_tx, done_rx) = mpsc::channel::<f64>();
    let hwnd = child.0 as isize;
    let d2 = decoded.clone();
    let worker = std::thread::spawn(move || -> anyhow::Result<()> {
        let mut v = Viewport::new(hwnd, 1280, 800)?;
        v.load_decoded(&d2)?;
        v.render()?;
        let _ = done_tx.send(0.0);
        for c in cmd_rx {
            let t = Instant::now();
            match c {
                Cmd::Render(i) => {
                    drag_step(&mut v, i);
                    v.render()?;
                }
                Cmd::Histogram => {
                    histogram_when_ready(&mut v)?;
                }
                Cmd::Resize(w, h) => {
                    v.resize(w, h);
                    v.render()?;
                }
                Cmd::MoveResize(w, h) => {
                    unsafe { MoveWindow(HWND(hwnd as *mut _), 0, 0, w, h, true)? };
                    v.resize(w as u32, h as u32);
                    v.render()?;
                }
                Cmd::AsyncMoveResize(w, h) => {
                    unsafe {
                        SetWindowPos(HWND(hwnd as *mut _), None, 0, 0, w, h, SWP_ASYNCWINDOWPOS | SWP_NOZORDER | SWP_NOACTIVATE)?
                    };
                    v.resize(w as u32, h as u32);
                    v.render()?;
                }
                Cmd::Load => {
                    v.load_decoded(&d2)?;
                    v.render()?;
                }
                Cmd::NewViewport => {
                    drop(v);
                    v = Viewport::new(hwnd, 1280, 800)?;
                    v.load_decoded(&d2)?;
                    v.render()?;
                }
                Cmd::ShowTop(post) => {
                    let mut flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW;
                    if post {
                        flags |= SWP_ASYNCWINDOWPOS;
                    }
                    unsafe { SetWindowPos(HWND(hwnd as *mut _), Some(HWND_TOP), 0, 0, 0, 0, flags)? };
                    v.render()?;
                }
                Cmd::Quit => break,
            }
            let _ = done_tx.send(ms(t));
        }
        alive(&v, "the render thread's commands")?;
        Ok(())
    });
    // Wait for the render thread to set up, pumping meanwhile.
    loop {
        pump();
        if done_rx.try_recv().is_ok() {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }

    // ---------------------------------------------------------------- 2
    println!("\n2. Render thread; the window thread keeps pumping (messaging)");
    let run_pumping = |name: &str, n: usize, mk: &dyn Fn(usize) -> Cmd, before: &dyn Fn(usize)| {
        let (mut trip, mut busy, mut work) = (Vec::new(), Vec::new(), Vec::new());
        for i in 0..n {
            let t = Instant::now();
            before(i);
            cmd_tx.send(mk(i)).unwrap();
            busy.push(ms(t));
            loop {
                pump();
                if let Ok(w) = done_rx.try_recv() {
                    work.push(w);
                    break;
                }
                std::thread::yield_now();
            }
            trip.push(ms(t));
        }
        stats(&format!("{name}: round trip"), trip);
        stats(&format!("{name}: render-thread work"), work);
        stats(&format!("{name}: window thread busy"), busy);
    };
    run_pumping("open GPU half", 4, &|_| Cmd::Load, &|_| {});
    run_pumping("render", 300, &|i| Cmd::Render(i), &|_| {});
    run_pumping("histogram", 30, &|_| Cmd::Histogram, &|_| {});
    // What a slider frame waits behind a histogram: a histogram is sent, a render
    // follows 2 ms later (the histogram has started), and the time from sending the
    // render to its answer is what the slider felt.
    {
        let mut behind = Vec::new();
        for i in 0..40 {
            cmd_tx.send(Cmd::Histogram).unwrap();
            let t0 = Instant::now();
            while t0.elapsed() < Duration::from_millis(2) {
                pump();
                std::thread::yield_now();
            }
            let t = Instant::now();
            cmd_tx.send(Cmd::Render(i)).unwrap();
            let mut answers = 0;
            while answers < 2 {
                pump();
                if done_rx.try_recv().is_ok() {
                    answers += 1;
                }
                std::thread::yield_now();
            }
            behind.push(ms(t));
        }
        stats("render sent behind a histogram", behind);
    }
    run_pumping(
        "move(win thr) + resize",
        60,
        &|i| Cmd::Resize(SIZES[i % 2].0 as u32, SIZES[i % 2].1 as u32),
        &|i| unsafe {
            let _ = MoveWindow(child, 0, 0, SIZES[i % 2].0, SIZES[i % 2].1, true);
        },
    );
    run_pumping("move(render thr) + resize", 60, &|i| Cmd::MoveResize(SIZES[i % 2].0, SIZES[i % 2].1), &|_| {});

    // ---------------------------------------------------------------- 3
    println!("\n3. Render thread; the window thread BLOCKS for each reply (no pumping)");
    let run_job = |name: &str, n: usize, mk: &dyn Fn(usize) -> Cmd| {
        let mut trip = Vec::new();
        let mut hung = 0;
        for i in 0..n {
            let t = Instant::now();
            cmd_tx.send(mk(i)).unwrap();
            match done_rx.recv_timeout(Duration::from_secs(5)) {
                Ok(_) => trip.push(ms(t)),
                Err(_) => {
                    hung += 1;
                    // Release it: pumping lets any message the render thread
                    // sent us be handled, so it can finish.
                    let t2 = Instant::now();
                    loop {
                        pump();
                        if done_rx.try_recv().is_ok() || t2.elapsed() > Duration::from_secs(10) {
                            break;
                        }
                    }
                    if hung >= 2 {
                        break;
                    }
                }
            }
        }
        stats(&format!("{name}: round trip"), trip);
        println!("  {name:<34} HUNG {hung} time(s) (5 s with the window thread blocked)");
    };
    run_job("render", 300, &|i| Cmd::Render(i));
    run_job("histogram", 30, &|_| Cmd::Histogram);
    run_job("open GPU half", 4, &|_| Cmd::Load);
    run_job("resize (no move)", 60, &|i| Cmd::Resize(SIZES[i % 2].0 as u32, SIZES[i % 2].1 as u32));
    run_job("async move(render thr) + resize", 60, &|i| Cmd::AsyncMoveResize(SIZES[i % 2].0, SIZES[i % 2].1));
    run_job("new viewport (device+swapchain)", 3, &|_| Cmd::NewViewport);
    run_job("show/top, posted (render thr)", 30, &|_| Cmd::ShowTop(true));
    // The window minimised and restored by its own thread, between blocked runs.
    unsafe {
        let _ = ShowWindow(top, SW_MINIMIZE);
    }
    pump();
    run_job("render while minimised", 30, &|i| Cmd::Render(i));
    run_job("resize while minimised", 10, &|i| Cmd::Resize(SIZES[i % 2].0 as u32, SIZES[i % 2].1 as u32));
    unsafe {
        let _ = ShowWindow(top, SW_RESTORE);
    }
    pump();
    run_job("render after restore", 30, &|i| Cmd::Render(i));
    // Expected to hang: sent (not posted) window calls from the render thread.
    run_job("show/top, sent (render thr)", 6, &|_| Cmd::ShowTop(false));
    run_job("move(render thr) + resize", 6, &|i| Cmd::MoveResize(SIZES[i % 2].0, SIZES[i % 2].1));

    cmd_tx.send(Cmd::Quit).unwrap();
    loop {
        pump();
        if worker.is_finished() {
            break;
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    worker.join().unwrap()?;
    unsafe {
        let _ = DestroyWindow(top);
    }
    Ok(())
}
