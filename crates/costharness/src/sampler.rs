//! The resources, sampled while a run goes on (#980): the machine's CPU and this process's share, the memory still free, and the disk's
//! and GPU's busy readings from storylight-metrics (the #975 counters). Readings only; nothing here changes what runs.

use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ResSample {
    pub cpu_busy: f32,
    pub own_cpu: f32,
    pub avail_mem_mb: f64,
    pub disk_busy: Option<f32>,
    pub disk_queue: Option<f32>,
    pub gpu_busy: Option<f32>,
}

pub struct Sampler {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<Vec<ResSample>>>,
}

impl Sampler {
    /// Sample every `every` on a thread of its own (the counters must be read from one thread).
    pub fn start(working_path: std::path::PathBuf, every: Duration) -> Sampler {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let handle = std::thread::spawn(move || {
            let mut mon = storylight_metrics::Monitor::new(working_path);
            let _ = mon.sample(); // the first reading of a delta is nothing
            let _ = mon.read_load();
            let _ = ready_tx.send(()); // opening the counters takes a while: the run starts after it
            let mut out = Vec::new();
            let mut last = false;
            while !last {
                let began = std::time::Instant::now();
                while began.elapsed() < every && !flag.load(Relaxed) {
                    std::thread::sleep(Duration::from_millis(20).min(every));
                }
                last = flag.load(Relaxed); // one more reading at the end, so a short run has one
                let h = mon.sample();
                let (cpu_busy, own_cpu) = mon.cpu_shares();
                let load = mon.read_load();
                out.push(ResSample {
                    cpu_busy,
                    own_cpu,
                    avail_mem_mb: h.available_memory as f64 / (1024.0 * 1024.0),
                    disk_busy: load.disk_busy,
                    disk_queue: load.disk_queue,
                    gpu_busy: load.gpu_busy,
                });
            }
            out
        });
        let _ = ready_rx.recv();
        Sampler { stop, handle: Some(handle) }
    }

    pub fn stop(mut self) -> Vec<ResSample> {
        self.stop.store(true, Relaxed);
        self.handle.take().and_then(|h| h.join().ok()).unwrap_or_default()
    }
}

/// The run's resource numbers as (metric, value): the means and the extremes that say how hard it leaned on each resource.
pub fn summary_rows(samples: &[ResSample]) -> Vec<(&'static str, f64)> {
    let mut out = Vec::new();
    if samples.is_empty() {
        return out;
    }
    let n = samples.len() as f64;
    let max = |it: &mut dyn Iterator<Item = f32>| it.fold(None, |m: Option<f32>, v| Some(m.map_or(v, |m| m.max(v))));
    out.push(("cpu_busy_mean_pct", samples.iter().map(|s| f64::from(s.cpu_busy)).sum::<f64>() / n));
    out.push(("cpu_busy_max_pct", f64::from(max(&mut samples.iter().map(|s| s.cpu_busy)).unwrap_or(0.0))));
    out.push(("own_cpu_mean_pct", samples.iter().map(|s| f64::from(s.own_cpu)).sum::<f64>() / n));
    out.push(("mem_available_min_mb", samples.iter().map(|s| s.avail_mem_mb).fold(f64::MAX, f64::min)));
    if let Some(v) = max(&mut samples.iter().filter_map(|s| s.disk_busy)) {
        out.push(("disk_busy_max_pct", f64::from(v)));
    }
    if let Some(v) = max(&mut samples.iter().filter_map(|s| s.disk_queue)) {
        out.push(("disk_queue_max", f64::from(v)));
    }
    if let Some(v) = max(&mut samples.iter().filter_map(|s| s.gpu_busy)) {
        out.push(("gpu_busy_max_pct", f64::from(v)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(cpu: f32, own: f32, mem: f64, busy: Option<f32>, queue: Option<f32>, gpu: Option<f32>) -> ResSample {
        ResSample { cpu_busy: cpu, own_cpu: own, avail_mem_mb: mem, disk_busy: busy, disk_queue: queue, gpu_busy: gpu }
    }

    fn get(rows: &[(&'static str, f64)], k: &str) -> Option<f64> {
        rows.iter().find(|(n, _)| *n == k).map(|(_, v)| *v)
    }

    #[test]
    fn the_summary_is_the_means_and_the_extremes() {
        let rows = summary_rows(&[s(20.0, 10.0, 9000.0, Some(10.0), Some(0.5), None), s(60.0, 40.0, 8000.0, Some(90.0), Some(3.0), None)]);
        assert_eq!(get(&rows, "cpu_busy_mean_pct"), Some(40.0));
        assert_eq!(get(&rows, "cpu_busy_max_pct"), Some(60.0));
        assert_eq!(get(&rows, "own_cpu_mean_pct"), Some(25.0));
        assert_eq!(get(&rows, "mem_available_min_mb"), Some(8000.0));
        assert_eq!(get(&rows, "disk_busy_max_pct"), Some(90.0));
        assert_eq!(get(&rows, "disk_queue_max"), Some(3.0));
        assert_eq!(get(&rows, "gpu_busy_max_pct"), None, "a counter that read nothing gives no row, not a zero");
    }

    #[test]
    fn no_samples_no_rows() {
        assert!(summary_rows(&[]).is_empty());
    }

    #[test]
    fn a_sampler_takes_samples_and_stops() {
        let p = Sampler::start(std::env::temp_dir(), Duration::from_millis(100));
        std::thread::sleep(Duration::from_millis(700));
        let got = p.stop();
        assert!(got.len() >= 3, "got {}", got.len());
        assert!(got.iter().all(|x| x.cpu_busy >= 0.0 && x.cpu_busy <= 100.0 && x.avail_mem_mb > 0.0));
    }
}
