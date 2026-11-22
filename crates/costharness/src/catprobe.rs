//! The catalog read probe (#980): what the UI feels of the catalog while background work writes to it.
//!
//! A thread that does a small read through the catalog's read pool every few milliseconds, as the page's requests do, and records how
//! long each took. Writers hold the single write connection; readers are meant not to wait for them, and this measures whether they do.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use storylight_catalog::Catalog;

pub struct CatalogProbe {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Vec<f64>>>,
}

impl CatalogProbe {
    pub fn start(cat: Arc<Catalog>, every: Duration) -> CatalogProbe {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::spawn(move || {
            #[cfg(windows)]
            unsafe {
                windows::Win32::Media::timeBeginPeriod(1);
            }
            let mut reads = Vec::new();
            let origin = Instant::now();
            let mut k: u32 = 0;
            while !flag.load(Relaxed) {
                let due = origin + every * k;
                let now = Instant::now();
                if now < due {
                    std::thread::sleep(due - now);
                    continue;
                }
                let t = Instant::now();
                // a small read through the read pool, as a page request is: the newest history row of a scope
                let _ = cat.history_list("cost-harness-probe", 1);
                reads.push(t.elapsed().as_secs_f64() * 1000.0);
                k += 1;
            }
            #[cfg(windows)]
            unsafe {
                windows::Win32::Media::timeEndPeriod(1);
            }
            reads
        });
        CatalogProbe { stop, handle: Some(handle) }
    }

    /// Stop it; the time of each read, in ms.
    pub fn stop(mut self) -> Vec<f64> {
        self.stop.store(true, Relaxed);
        self.handle.take().map(|h| h.join().unwrap_or_default()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "times short windows: flakes when the machine is busy; run with --ignored on a quiet one"]
    fn it_reads_the_catalog_about_as_often_as_asked_and_times_each_read() {
        let dir = std::env::temp_dir().join(format!("sl-costharness-catprobe-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let cat = Arc::new(Catalog::open_at(&dir.join("t.slcat"), None).unwrap().0);
        let p = CatalogProbe::start(cat.clone(), Duration::from_millis(5));
        std::thread::sleep(Duration::from_millis(400));
        let reads = p.stop();
        assert!(reads.len() >= 20 && reads.len() <= 90, "{} reads in 400 ms at 5 ms", reads.len());
        assert!(reads.iter().all(|r| r.is_finite() && *r >= 0.0 && *r < 200.0), "{reads:?}");
        drop(cat);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
