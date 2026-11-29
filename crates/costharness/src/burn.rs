//! CPU burners for the red condition (#1002): `n` threads that spin flat out for `dur`, in a child process of the harness (so the harness's own
//! processor share is not counted as theirs) run by `--red-burners`. Other programs on JW's machine look like this to the app: the processor
//! busy and nobody asking for anything in particular. Stopped by the harness the way the build load is (the process and its children, by id).

use std::time::{Duration, Instant};

/// Spin `n` threads until `dur` has passed. Returns how many loops they did in all (so the work cannot be optimised away).
pub fn burn(n: usize, dur: Duration) -> u64 {
    let end = Instant::now() + dur;
    let handles: Vec<_> = (0..n.max(1))
        .map(|_| {
            std::thread::spawn(move || {
                let mut x = 0x9E3779B97F4A7C15u64;
                let mut loops = 0u64;
                while Instant::now() < end {
                    for _ in 0..10_000 {
                        x = x.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                    }
                    loops += 1;
                }
                std::hint::black_box(x);
                loops
            })
        })
        .collect();
    handles.into_iter().map(|h| h.join().unwrap_or(0)).sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_burners_run_for_about_the_time_asked_and_do_work() {
        let t = Instant::now();
        let loops = burn(2, Duration::from_millis(200));
        assert!(t.elapsed() >= Duration::from_millis(200) && t.elapsed() < Duration::from_secs(3));
        assert!(loops > 0);
    }
}
