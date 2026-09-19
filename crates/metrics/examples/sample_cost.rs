//! #469 MSG-47: what does the health sample cost, and how much of it is refreshing every disk
//! when only the working disk is scored?
//!
//!   cargo run -p storylight-metrics --release --example sample_cost -- [working path]
//!
//! Printed: the disks found, the time of a whole `Monitor::sample`, of refreshing every disk,
//! and of refreshing only the disk the working path is on. Read-only; JW's folders are only
//! listed by the OS, never opened.
use std::time::Instant;

use storylight_metrics::{gpu, Monitor};

fn ms(f: impl FnOnce()) -> f64 {
    let t = Instant::now();
    f();
    t.elapsed().as_secs_f64() * 1000.0
}

fn main() {
    let working = std::env::args().nth(1).unwrap_or_else(|| std::env::temp_dir().to_string_lossy().into_owned());
    let mut disks = sysinfo::Disks::new_with_refreshed_list();
    println!("{} disks:", disks.list().len());
    for d in disks.list() {
        println!("  {:<12} {:<10} removable={} total {:>7.1} GiB", d.mount_point().display(), d.file_system().to_string_lossy(), d.is_removable(), d.total_space() as f64 / (1u64 << 30) as f64);
    }
    let mut mon = Monitor::new(&working).with_probe(Box::new(gpu::NullProbe));
    let _ = mon.sample();
    let mut sample: Vec<f64> = (0..40).map(|_| ms(|| { let _ = mon.sample(); })).collect();
    let mut all: Vec<f64> = (0..40).map(|_| ms(|| disks.refresh(false))).collect();
    let work = std::path::Path::new(&working);
    let mut one: Vec<f64> = (0..40)
        .map(|_| {
            ms(|| {
                for d in disks.list_mut() {
                    if work.starts_with(d.mount_point()) {
                        d.refresh();
                    }
                }
            })
        })
        .collect();
    let mut stat = |label: &str, v: &mut Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        println!("{label:<40} median {:>6.2} ms  max {:>6.2} ms", v[v.len() / 2], v[v.len() - 1]);
    };
    stat("Monitor::sample (all of it)", &mut sample);
    stat("refresh every disk", &mut all);
    stat("refresh only the working disk", &mut one);
}
