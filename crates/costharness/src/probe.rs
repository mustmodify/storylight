//! The frame stand-in: what JW feels when the machine is busy, in a form that runs without the app (#980).
//!
//! A thread that does what a 60 Hz render thread does: wake at a tick, do a fixed 2 ms of work, sleep to the next tick. What it records
//! per tick is the time from the tick it was due at to the end of its work: about 2 ms on an idle machine, more by however late the
//! thread woke (contention for a core) and however much longer its work took (a core shared, a cache shared, a clock lowered).

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// One 60 Hz frame.
pub const FRAME_PERIOD: Duration = Duration::from_micros(16_667);
/// The fixed work of one stand-in frame, uncontended.
pub const FRAME_WORK: Duration = Duration::from_millis(2);

static ABOVE_NORMAL: AtomicBool = AtomicBool::new(false);

/// Run the frame probes' threads (this one and the GPU reference frame) above normal priority from now on (#1006; off by default).
pub fn set_frames_above_normal(on: bool) {
    ABOVE_NORMAL.store(on, Relaxed);
}

pub fn frames_above_normal() -> bool {
    ABOVE_NORMAL.load(Relaxed)
}

/// Called first thing on a probe's own thread: raises it to THREAD_PRIORITY_ABOVE_NORMAL when asked to.
pub fn raise_this_frame_thread() {
    #[cfg(windows)]
    if frames_above_normal() {
        unsafe {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
        }
    }
}

pub struct FrameProbe {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Vec<f64>>>,
}

impl FrameProbe {
    pub fn start(period: Duration, work: Duration) -> FrameProbe {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::spawn(move || {
            raise_this_frame_thread();
            // a 1 ms timer, as a render thread has: the default 15 ms sleep would be the whole measurement
            #[cfg(windows)]
            unsafe {
                windows::Win32::Media::timeBeginPeriod(1);
            }
            let iters = calibrate(work);
            let mut frames = Vec::new();
            let origin = Instant::now();
            let mut k: u32 = 0;
            while !flag.load(Relaxed) {
                let due = origin + period * k;
                let now = Instant::now();
                if now < due {
                    std::thread::sleep(due - now);
                    if flag.load(Relaxed) {
                        break;
                    }
                }
                spin(iters);
                let end = Instant::now();
                frames.push(end.saturating_duration_since(due).as_secs_f64() * 1000.0);
                // a frame that ran past its next tick skips it rather than firing a burst to catch up
                let elapsed = end.saturating_duration_since(origin).as_secs_f64();
                k = ((elapsed / period.as_secs_f64()).floor() as u32 + 1).max(k + 1);
            }
            #[cfg(windows)]
            unsafe {
                windows::Win32::Media::timeEndPeriod(1);
            }
            frames
        });
        FrameProbe { stop, handle: Some(handle) }
    }

    /// Stop it and return every tick's frame time, in ms.
    pub fn stop(mut self) -> Vec<f64> {
        self.stop.store(true, Relaxed);
        self.handle.take().and_then(|h| h.join().ok()).unwrap_or_default()
    }
}

/// How many turns of the work loop take `work` on this machine now (the best of a few trials, so a busy moment does not inflate it).
pub fn calibrate(work: Duration) -> u64 {
    let mut best = f64::MAX;
    for _ in 0..5 {
        let n = 200_000u64;
        let t = Instant::now();
        spin(n);
        best = best.min(t.elapsed().as_secs_f64() / n as f64);
    }
    (work.as_secs_f64() / best.max(1e-12)) as u64
}

/// The fixed work: `iters` turns of a loop the optimiser cannot remove.
pub fn spin(iters: u64) -> f64 {
    let mut x = 1.000_001_f64;
    for _ in 0..iters {
        x = std::hint::black_box(x * 1.000_000_1 + 1e-9);
    }
    x
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_work_is_calibrated_to_about_what_was_asked() {
        let iters = calibrate(Duration::from_millis(2));
        assert!(iters > 1000, "{iters}");
        let t = Instant::now();
        spin(iters);
        let ms = t.elapsed().as_secs_f64() * 1000.0;
        assert!((0.8..8.0).contains(&ms), "2 ms of work took {ms} ms");
    }

    #[test]
    #[ignore = "times short windows: flakes when the machine is busy; run with --ignored on a quiet one"]
    fn a_probe_on_a_quiet_thread_ticks_at_the_period_and_each_frame_is_near_its_work() {
        let p = FrameProbe::start(Duration::from_millis(10), Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(600));
        let frames = p.stop();
        assert!(frames.len() >= 15 && frames.len() <= 70, "about 60 ticks in 0.6 s, got {}", frames.len());
        let mut s = frames.clone();
        s.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let median = s[s.len() / 2];
        assert!((0.5..9.0).contains(&median), "the median frame is near its 1 ms of work, got {median}");
    }

    #[cfg(windows)]
    #[test]
    fn a_probe_thread_is_raised_only_when_asked() {
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL, THREAD_PRIORITY_NORMAL};
        let read = || {
            std::thread::spawn(|| {
                raise_this_frame_thread();
                unsafe { GetThreadPriority(GetCurrentThread()) }
            })
            .join()
            .unwrap()
        };
        set_frames_above_normal(false);
        assert_eq!(read(), THREAD_PRIORITY_NORMAL.0);
        set_frames_above_normal(true);
        assert_eq!(read(), THREAD_PRIORITY_ABOVE_NORMAL.0);
        set_frames_above_normal(false);
    }

    #[test]
    fn stopping_ends_the_thread() {
        let p = FrameProbe::start(Duration::from_millis(5), Duration::from_millis(1));
        std::thread::sleep(Duration::from_millis(50));
        let t = Instant::now();
        let _ = p.stop();
        assert!(t.elapsed() < Duration::from_millis(500));
    }
}
