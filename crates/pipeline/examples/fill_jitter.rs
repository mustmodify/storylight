//! #699: does drawing an edited photo's tile while Develop is open make the slider drag jitter?
//!
//! A measurement, no product code. One viewport stands for Develop (a real raw loaded, a slider
//! dragged frame after frame, each `render()` timed). Another thread does what the render fill does
//! for a photo (`app/src-tauri/src/rendered.rs`): decode the raw, make its own offscreen viewport,
//! load, `export_fit_rgb8(2560)`. Both viewports are offscreen with their own device, as the app's
//! fill viewport is; Develop's own is on a swapchain in the app, so frame times here are the GPU
//! work only (no present), which is what the fill would contend for.
//!
//!  1. the drag alone (baseline);
//!  2. the drag while the fill thread draws the photo over and over;
//!  3. the drag while the fill thread only decodes (the CPU half: is it the decode that hurts?);
//!  4. the drag while the fill thread draws on a thread at lower priority (as the fill runs);
//!  5. the other idea: the Develop viewport itself reads its picture back at tile size
//!     (`export_fit_rgb8(320)`): what it costs on the drag's own thread, once and repeated.
//!
//! Usage: cargo run --release -p storylight-pipeline --example fill_jitter -- <raw> [frames=300]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Instant;

use storylight_pipeline::{CancelFlag, Viewport};

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn stats(name: &str, mut v: Vec<f64>) {
    if v.is_empty() {
        println!("  {name:<44} (none)");
        return;
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let p = |q: f64| v[((v.len() - 1) as f64 * q).round() as usize];
    println!("  {name:<44} n={:<4} p50 {:>7.2} ms  p95 {:>7.2} ms  p99 {:>7.2} ms  max {:>7.2} ms", v.len(), p(0.5), p(0.95), p(0.99), v[v.len() - 1]);
}

fn drag_step(v: &mut Viewport, i: usize) {
    v.params.clarity = 0.4;
    v.params.texture = 0.3;
    v.params.dehaze = 0.2;
    v.params.exposure_ev = ((i % 40) as f32 - 20.0) / 20.0;
}

/// `frames` drag frames at about 60 per second (a drag is paced by the mouse, not run flat out). With `gpu`, each
/// frame's time runs to the moment the GPU has finished it, not just to its submission.
fn drag(v: &mut Viewport, frames: usize, gpu: bool) -> anyhow::Result<Vec<f64>> {
    let mut out = Vec::with_capacity(frames);
    for i in 0..frames {
        let tick = Instant::now();
        drag_step(v, i);
        let t = Instant::now();
        v.render()?;
        if gpu {
            v.wait_gpu()?;
        }
        out.push(ms(t));
        let left = 16.6 - ms(tick);
        if left > 0.0 {
            std::thread::sleep(std::time::Duration::from_secs_f64(left / 1000.0));
        }
    }
    Ok(out)
}

fn lower_priority() {
    storylight_pipeline::lower_current_thread_priority();
}

/// What the fill does for one photo, in a loop until `stop`: returns each photo's time.
fn fill_loop(path: std::path::PathBuf, stop: Arc<AtomicBool>, decode_only: bool, low: bool) -> std::thread::JoinHandle<Vec<f64>> {
    std::thread::spawn(move || {
        if low {
            lower_priority();
        }
        let mut times = Vec::new();
        while !stop.load(Ordering::Relaxed) {
            let t = Instant::now();
            let decoded = match Viewport::decode_raw(&path, None, &CancelFlag::default(), true) {
                Ok(d) => d,
                Err(e) => {
                    eprintln!("fill thread: decode failed: {e:#}");
                    break;
                }
            };
            if !decode_only {
                let run = || -> anyhow::Result<()> {
                    let mut vp = Viewport::new_offscreen(1024, 1024, wgpu_rgba8())?;
                    vp.load_decoded(&decoded)?;
                    vp.export_fit_rgb8(2560)?;
                    Ok(())
                };
                if let Err(e) = run() {
                    eprintln!("fill thread: {e:#}");
                    break;
                }
            }
            times.push(ms(t));
        }
        times
    })
}

fn wgpu_rgba8() -> wgpu::TextureFormat {
    wgpu::TextureFormat::Rgba8Unorm
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    let path = std::path::PathBuf::from(args.next().expect("usage: fill_jitter <raw> [frames]"));
    let frames: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(300);

    let decoded = Viewport::decode_raw(&path, None, &CancelFlag::default(), true)?;
    let mut dev = Viewport::new_offscreen(1280, 800, wgpu_rgba8())?;
    println!("adapter: {} (software: {})", dev.adapter_info, dev.is_software);
    dev.load_decoded(&decoded)?;
    dev.render()?;
    drag(&mut dev, 60, true)?; // warm the shaders

    for gpu in [false, true] {
        let what = if gpu { "to GPU done" } else { "to submitted" };
        println!("
===== drag frame time {what} =====");
        println!("
1. the drag alone");
        stats("render (drag frame)", drag(&mut dev, frames, gpu)?);

        for (title, decode_only, low) in [
            ("2. the drag while the fill draws photos (normal priority)", false, false),
            ("3. the drag while the fill only decodes the raw", true, false),
            ("4. the drag while the fill draws photos (low priority, as the fill runs)", false, true),
        ] {
            println!("
{title}");
            let stop = Arc::new(AtomicBool::new(false));
            let h = fill_loop(path.clone(), stop.clone(), decode_only, low);
            std::thread::sleep(std::time::Duration::from_millis(300));
            let frames_ms = drag(&mut dev, frames, gpu)?;
            stop.store(true, Ordering::Relaxed);
            let fills = h.join().unwrap_or_default();
            stats("render (drag frame)", frames_ms);
            stats(if decode_only { "the fill's decode (per photo)" } else { "the fill's whole draw (per photo)" }, fills);
        }
    }

    println!("
5. the other idea: Develop's viewport reads its own picture back at tile size");
    let mut once = Vec::new();
    for _ in 0..10 {
        let t = Instant::now();
        dev.export_fit_rgb8(320)?;
        once.push(ms(t));
    }
    stats("export_fit_rgb8(320) on the drag viewport", once);
    // as part of a drag: one frame in thirty also reads back, timed to GPU done
    let mut out = Vec::new();
    for i in 0..frames {
        drag_step(&mut dev, i);
        let t = Instant::now();
        dev.render()?;
        if i % 30 == 29 {
            dev.export_fit_rgb8(320)?;
        }
        dev.wait_gpu()?;
        out.push(ms(t));
    }
    stats("drag frames (to GPU done), a readback every 30th", out);
    Ok(())
}
