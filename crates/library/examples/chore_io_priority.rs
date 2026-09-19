//! #469 MSG-48: does a background chore's disk reading slow a foreground read, and does
//! `THREAD_MODE_BACKGROUND_BEGIN` (low I/O and memory priority) help over the CPU-only
//! `THREAD_PRIORITY_LOWEST` the chore pool uses today?
//!
//!   cargo run -p storylight-library --release --example chore_io_priority -- <folder of raws> [workers=4] [seconds=8]
//!
//! Every mode reads files nobody has read in this run (a different slice of the folder each
//! time, so the file cache cannot answer): `workers` threads read whole files back to back,
//! in the given priority mode, while this thread reads the first 3 MB of one more unseen
//! file every 150 ms, as opening a photo's embedded preview does. Printed: the foreground
//! read's median, 95th percentile and worst, per mode. Read-only; nothing is written.
//! Measured 2026-09-13 (E:, 4 workers, 8 s a mode, two rounds of unseen files; median / p95 / worst ms):
//!   idle disk                25-30 / 29-154 / 31-212
//!   normal priority          61-88 / 215-235 / 239-705
//!   THREAD_PRIORITY_LOWEST   70-87 / 183-279 / 264-568   (what the chore pool does today: CPU only)
//!   BACKGROUND_BEGIN         28-30 / 75-148 / 194-376    (back to the idle disk's median)
#[cfg(not(windows))]
fn main() {
    eprintln!("Windows only");
}

#[cfg(windows)]
fn main() {
    imp::main();
}

#[cfg(windows)]
mod imp {
    use std::io::Read;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use windows::Win32::System::Threading::{
        GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY_LOWEST,
    };

    #[derive(Clone, Copy)]
    enum Mode {
        Idle,
        Normal,
        Lowest,
        Background,
    }

    fn files(dir: &std::path::Path, out: &mut Vec<PathBuf>, depth: usize) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() && depth < 3 {
                files(&p, out, depth + 1);
            } else if storylight_ingest::is_raw_path(&p) {
                out.push(p);
            }
        }
    }

    fn read_all(p: &PathBuf) {
        if let Ok(mut f) = std::fs::File::open(p) {
            let mut buf = vec![0u8; 1 << 20];
            while f.read(&mut buf).map(|n| n > 0).unwrap_or(false) {}
        }
    }

    pub fn main() {
        let mut args = std::env::args().skip(1);
        let dir = PathBuf::from(args.next().expect("usage: chore_io_priority <folder of raws> [workers] [seconds]"));
        let workers: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(4);
        let secs: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(8);
        let mut all = Vec::new();
        files(&dir, &mut all, 0);
        all.sort();
        // Spread over the folder, then deal out: each (round, mode) reads its own files.
        let per_mode = 60 + workers * 120;
        let modes = [Mode::Idle, Mode::Normal, Mode::Lowest, Mode::Background];
        let rounds = 2;
        println!("{} raws found; {workers} workers, {secs} s a mode\n", all.len());
        println!("{:<26} {:>10} {:>10} {:>10} {:>7}", "chore workers", "median ms", "p95 ms", "worst ms", "reads");
        if all.len() < per_mode * modes.len() * rounds {
            println!("(only {} files: slices will overlap, the file cache may answer some reads)", all.len());
        }
        let mut slice = 0usize;
        for round in 0..rounds {
            for mode in modes {
                let take = |n: usize, at: &mut usize| -> Vec<PathBuf> {
                    let v: Vec<PathBuf> = (0..n).map(|i| all[(*at + i * 7 + round * 3) % all.len()].clone()).collect();
                    *at += n * 7 + 1;
                    v
                };
                let mut at = slice * 977;
                slice += 1;
                let fg_files = take(60, &mut at);
                let work_files = Arc::new(take(workers * 120, &mut at));
                let stop = Arc::new(AtomicBool::new(false));
                let next = Arc::new(AtomicUsize::new(0));
                let mut handles = Vec::new();
                if !matches!(mode, Mode::Idle) {
                    for _ in 0..workers {
                        let (stop, next, wf) = (stop.clone(), next.clone(), work_files.clone());
                        handles.push(std::thread::spawn(move || unsafe {
                            match mode {
                                Mode::Lowest => {
                                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
                                }
                                Mode::Background => {
                                    let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
                                }
                                _ => {}
                            }
                            while !stop.load(SeqCst) {
                                let i = next.fetch_add(1, SeqCst);
                                if i >= wf.len() {
                                    break;
                                }
                                read_all(&wf[i]);
                            }
                        }));
                    }
                    std::thread::sleep(Duration::from_millis(500)); // let the workers get going
                }
                let mut lat = Vec::new();
                let start = Instant::now();
                let mut k = 0;
                while start.elapsed() < Duration::from_secs(secs) && k < fg_files.len() {
                    let t = Instant::now();
                    if let Ok(mut f) = std::fs::File::open(&fg_files[k]) {
                        let mut buf = vec![0u8; 3 << 20];
                        let mut got = 0;
                        while got < buf.len() {
                            match f.read(&mut buf[got..]) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => got += n,
                            }
                        }
                    }
                    lat.push(t.elapsed().as_secs_f64() * 1000.0);
                    k += 1;
                    std::thread::sleep(Duration::from_millis(150));
                }
                stop.store(true, SeqCst);
                for h in handles {
                    let _ = h.join();
                }
                lat.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let label = match mode {
                    Mode::Idle => "none (idle disk)",
                    Mode::Normal => "normal priority",
                    Mode::Lowest => "THREAD_PRIORITY_LOWEST",
                    Mode::Background => "BACKGROUND_BEGIN",
                };
                println!(
                    "{label:<26} {:>10.1} {:>10.1} {:>10.1} {:>7}",
                    lat[lat.len() / 2],
                    lat[lat.len() * 95 / 100],
                    lat[lat.len() - 1],
                    lat.len()
                );
            }
            println!();
        }
    }
}
