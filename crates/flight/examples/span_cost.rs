//! What one span costs (#763 S5): the recorder off, on with one thread, and on with many threads at once (the ring is one mutex).
//!
//!   scripts\test.ps1 example span_cost -p storylight-flight -- [threads]
//!
//! Printed: nanoseconds a span takes (start and drop, nothing inside), each way, and what that is as a share of one core at 1,000 and at
//! 10,000 spans a second (more than the hot paths make: a flag press is two spans, a frame's measuring five).
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Instant;

fn ns_per_span(threads: usize, per_thread: usize) -> f64 {
    let barrier = Arc::new(std::sync::Barrier::new(threads));
    let total = Arc::new(AtomicUsize::new(0));
    let handles: Vec<_> = (0..threads)
        .map(|_| {
            let (b, total) = (barrier.clone(), total.clone());
            std::thread::spawn(move || {
                b.wait();
                let t = Instant::now();
                for _ in 0..per_thread {
                    let _s = storylight_flight::span("bench.span", "bench");
                }
                total.fetch_add(t.elapsed().as_nanos() as usize, Ordering::Relaxed);
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    total.load(Ordering::Relaxed) as f64 / (threads * per_thread) as f64
}

fn main() {
    let many: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(8);
    println!("size of a Span: {} bytes; the ring's cap {} spans = at most {:.1} MB", std::mem::size_of::<storylight_flight::Span>(), storylight_flight::CAP, (std::mem::size_of::<storylight_flight::Span>() * storylight_flight::CAP) as f64 / 1e6);
    storylight_flight::set_enabled(false);
    let off = ns_per_span(1, 5_000_000);
    storylight_flight::set_enabled(true);
    let one = ns_per_span(1, 1_000_000);
    let busy = ns_per_span(many, 250_000);
    storylight_flight::set_enabled(false);
    println!("off:                      {off:8.1} ns a span");
    println!("on, 1 thread:             {one:8.1} ns a span   = {:.4}% of a core at 1,000 spans/s, {:.3}% at 10,000/s", one * 1_000.0 / 1e9 * 100.0, one * 10_000.0 / 1e9 * 100.0);
    println!("on, {many} threads at once:  {busy:8.1} ns a span   = {:.4}% of a core at 1,000 spans/s, {:.3}% at 10,000/s (each thread flat out: worst case for the mutex)", busy * 1_000.0 / 1e9 * 100.0, busy * 10_000.0 / 1e9 * 100.0);
}
