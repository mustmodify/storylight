//! The reference Develop frame (#980): a drag frame on the GPU, timed to the moment the GPU is done, at 60 per second.
//!
//! Like Develop's own viewport it holds one raw loaded on an offscreen device and renders it with the heavy sliders moved a little each
//! frame (the same drag the #920 probe used). What it records is what a slider drag would feel of whatever else uses the GPU. It needs
//! a raw and a GPU; without them it says so and the run goes on without these rows.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

pub struct GpuFrameProbe {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Vec<f64>>>,
}

impl GpuFrameProbe {
    /// Open the viewport on a thread of its own and wait until it is ready (or cannot be): Err says why.
    pub fn start(raw: PathBuf, period: Duration) -> Result<GpuFrameProbe, String> {
        use storylight_pipeline::{CancelFlag, Viewport};
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (tx, rx) = std::sync::mpsc::channel::<Result<(), String>>();
        let handle = std::thread::spawn(move || {
            crate::probe::raise_this_frame_thread();
            let frame = |v: &mut Viewport, i: usize| -> anyhow::Result<f64> {
                v.params.clarity = 0.4;
                v.params.texture = 0.3;
                v.params.dehaze = 0.2;
                v.params.exposure_ev = ((i % 40) as f32 - 20.0) / 20.0;
                let t = Instant::now();
                v.render()?;
                v.wait_gpu()?;
                Ok(t.elapsed().as_secs_f64() * 1000.0)
            };
            let setup = || -> anyhow::Result<Viewport> {
                let decoded = Viewport::decode_raw(&raw, None, &CancelFlag::default(), true)?;
                let mut v = Viewport::new_offscreen(1280, 800, wgpu::TextureFormat::Rgba8Unorm)?;
                v.load_decoded(&decoded)?;
                for i in 0..30 {
                    frame(&mut v, i)?; // the shaders are compiled and the device is warm before anything is measured
                }
                Ok(v)
            };
            let mut vp = match setup() {
                Ok(v) => v,
                Err(e) => {
                    let _ = tx.send(Err(format!("{e:#}")));
                    return Vec::new();
                }
            };
            let _ = tx.send(Ok(()));
            #[cfg(windows)]
            unsafe {
                windows::Win32::Media::timeBeginPeriod(1);
            }
            let mut frames = Vec::new();
            let origin = Instant::now();
            let mut k: u32 = 0;
            while !flag.load(Relaxed) {
                let due = origin + period * k;
                let now = Instant::now();
                if now < due {
                    std::thread::sleep(due - now);
                    continue;
                }
                match frame(&mut vp, k as usize) {
                    Ok(ms) => frames.push(ms),
                    Err(_) => break,
                }
                // a frame that ran past its next tick skips it, as the frame probe does
                k = ((origin.elapsed().as_secs_f64() / period.as_secs_f64()).floor() as u32 + 1).max(k + 1);
            }
            #[cfg(windows)]
            unsafe {
                windows::Win32::Media::timeEndPeriod(1);
            }
            frames
        });
        match rx.recv() {
            Ok(Ok(())) => Ok(GpuFrameProbe { stop, handle: Some(handle) }),
            Ok(Err(e)) => {
                let _ = handle.join();
                Err(e)
            }
            Err(_) => Err("the GPU probe's thread ended before it was ready".into()),
        }
    }

    /// Stop it; each frame's time in ms.
    pub fn stop(mut self) -> Vec<f64> {
        self.stop.store(true, Relaxed);
        self.handle.take().and_then(|h| h.join().ok()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs a raw and a GPU: `COSTHARNESS_TEST_RAW` names the raw (read only); without it the test says it skipped.
    #[test]
    fn the_reference_frame_is_timed_to_gpu_done_at_about_sixty_a_second() {
        let Ok(raw) = std::env::var("COSTHARNESS_TEST_RAW") else {
            eprintln!("skipped: COSTHARNESS_TEST_RAW is not set");
            return;
        };
        let p = GpuFrameProbe::start(PathBuf::from(raw), Duration::from_micros(16_667)).expect("a raw and a GPU");
        std::thread::sleep(Duration::from_millis(1000));
        let frames = p.stop();
        assert!(frames.len() >= 8 && frames.len() <= 70, "{} frames in 1 s", frames.len());
        assert!(frames.iter().all(|f| f.is_finite() && *f > 0.0 && *f < 500.0), "{frames:?}");
    }

    #[test]
    fn a_file_that_is_not_a_raw_is_an_error_not_a_hang() {
        let p = std::env::temp_dir().join(format!("sl-costharness-gpu-{}.cr3", std::process::id()));
        std::fs::write(&p, b"not a raw").unwrap();
        assert!(GpuFrameProbe::start(p.clone(), Duration::from_millis(16)).is_err());
        let _ = std::fs::remove_file(&p);
    }
}
