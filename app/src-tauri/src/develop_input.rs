//! When did the user last act on the picture in Develop (#933 S3)? The deep-denoise task starts no tile within [`QUIET_MS`] of it, so a drag
//! (a slider, a pan, a zoom, the crop tool) never shares the GPU with a tile; the GPU time-slices in between, but the 512 px tile
//! is waited out, not raced.
//!
//! One atomic and one function. [`note`] is a single relaxed store, called by the handlers that carry Develop input (it takes no lock and blocks
//! nothing, on the window's thread, the page's or the render thread's). [`wait_for_quiet`] is the ONE yield: a worker calls it before each
//! tile. When #920's hold exists it replaces the body of this function, and nothing else changes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// How long after the last Develop input a tile may start (the Tech Lead's ruling, until #920's hold exists).
pub const QUIET_MS: u64 = 500;

/// How often a waiting worker looks again (and looks at its stop flag).
const POLL_MS: u64 = 50;

/// Milliseconds on the app's own clock at the last input; 0 = none yet. The clock starts at 1 ms so that "never" and "at once" differ.
static LAST_INPUT_MS: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

/// The user just did something in Develop. One relaxed store.
pub fn note() {
    LAST_INPUT_MS.store(now_ms(), Ordering::Relaxed);
}

/// How much longer a tile has to wait: `quiet` ms after `last`, from `now`; 0 when it may start (also when there has been no input).
pub fn remaining_ms(now: u64, last: u64, quiet: u64) -> u64 {
    if last == 0 {
        return 0;
    }
    (last + quiet).saturating_sub(now)
}

/// THE yield. Blocks the calling WORKER thread (never a window, page or render thread) until Develop has been quiet for [`QUIET_MS`]. Returns
/// false at once if `stop` says to stop, true when a tile may start.
#[allow(dead_code)] // the deep-denoise worker (S4) calls it
pub fn wait_for_quiet(stop: &dyn Fn() -> bool) -> bool {
    wait_for_quiet_with(&now_ms, &|| LAST_INPUT_MS.load(Ordering::Relaxed), &|ms| std::thread::sleep(Duration::from_millis(ms)), stop, QUIET_MS)
}

/// [`wait_for_quiet`] with its clock, its input time, its sleep and its quiet time passed in, for tests.
pub fn wait_for_quiet_with(now: &dyn Fn() -> u64, last: &dyn Fn() -> u64, sleep: &dyn Fn(u64), stop: &dyn Fn() -> bool, quiet: u64) -> bool {
    loop {
        if stop() {
            return false;
        }
        let left = remaining_ms(now(), last(), quiet);
        if left == 0 {
            return true;
        }
        sleep(left.min(POLL_MS));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    #[test]
    fn a_tile_waits_for_the_rest_of_the_quiet_time_and_not_at_all_without_input() {
        assert_eq!(remaining_ms(1000, 0, 500), 0, "no input yet");
        assert_eq!(remaining_ms(1000, 900, 500), 400, "input 100 ms ago: 400 more");
        assert_eq!(remaining_ms(1000, 500, 500), 0, "exactly quiet");
        assert_eq!(remaining_ms(1000, 100, 500), 0, "long ago");
        assert_eq!(remaining_ms(10, 20, 500), 510, "a clock that reads before the input (cannot happen) waits, it does not underflow");
    }

    /// A fake clock that moves only when the worker sleeps.
    #[test]
    fn no_tile_starts_within_500_ms_of_input_and_new_input_while_waiting_extends_the_wait() {
        let clock = Cell::new(10_000u64);
        let last = Cell::new(9_900u64); // input 100 ms ago
        let slept = Cell::new(0u64);
        let sleeps = Cell::new(0u32);
        let ok = {
            let now = || clock.get();
            let lastf = || last.get();
            let sleep = |ms: u64| {
                clock.set(clock.get() + ms);
                slept.set(slept.get() + ms);
                sleeps.set(sleeps.get() + 1);
            };
            // the user drags again after 200 ms of waiting
            let stop = || {
                if slept.get() >= 200 && last.get() < 10_200 {
                    last.set(clock.get());
                }
                false
            };
            wait_for_quiet_with(&now, &lastf, &sleep, &stop, 500)
        };
        assert!(ok);
        assert!(clock.get() >= last.get() + 500, "the tile starts only 500 ms after the LAST input: clock {} last {}", clock.get(), last.get());
        assert!(slept.get() >= 700, "100 ms ago + the 200 ms already waited + a fresh 500: slept {}", slept.get());
        assert!(sleeps.get() >= 14, "it looks again every 50 ms at most, not in one long sleep: {}", sleeps.get());
    }

    #[test]
    fn a_stop_ends_the_wait_at_once_and_it_does_not_wait_when_quiet() {
        let clock = Cell::new(10_000u64);
        let sleeps = Cell::new(0u32);
        let now = || clock.get();
        let sleep = |ms: u64| {
            clock.set(clock.get() + ms);
            sleeps.set(sleeps.get() + 1);
        };
        assert!(wait_for_quiet_with(&now, &|| 0, &sleep, &|| false, 500) && sleeps.get() == 0, "no input: no wait");
        assert!(wait_for_quiet_with(&now, &|| 1_000, &sleep, &|| false, 500) && sleeps.get() == 0, "long quiet: no wait");
        assert!(!wait_for_quiet_with(&now, &|| 9_999, &sleep, &|| true, 500) && sleeps.get() == 0, "stop first: false, no sleep");
        let n = Cell::new(0);
        let stop = || {
            n.set(n.get() + 1);
            n.get() > 3
        };
        assert!(!wait_for_quiet_with(&now, &|| 9_999, &sleep, &stop, 5_000), "stopped while waiting");
        assert!(sleeps.get() <= 3, "within a poll of the stop: {}", sleeps.get());
    }

    #[test]
    fn note_is_one_store_and_the_real_wait_sees_it() {
        LAST_INPUT_MS.store(0, Ordering::Relaxed);
        assert!(wait_for_quiet(&|| false), "no input yet: no wait");
        note();
        let t = Instant::now();
        assert!(!wait_for_quiet(&|| t.elapsed() > Duration::from_millis(120)), "an input just now: still waiting after 120 ms, stopped by the flag");
        assert!(t.elapsed() < Duration::from_millis(400), "and the stop was noticed within a poll");
        LAST_INPUT_MS.store(0, Ordering::Relaxed);
    }
}
