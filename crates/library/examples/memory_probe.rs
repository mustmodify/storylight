//! #296 / #369: time and peak memory of one frame's cold thumbnail or first measure, in a process of its own (the
//! peak is the process's, so one variant per run). Read only on the photo; every cache goes to a throwaway folder.
//!
//!   cargo run -p storylight-library --example memory_probe --release -- thumb|measure <photo>
//!
//! Prints the wall time, the peak working set and the peak pagefile use of the process (MB). `measure` runs with the
//! detectors off (STORYLIGHT_MODELS at an empty folder), so it is the sharpness, tone, blown and thumbnail work.

#[cfg(windows)]
mod mem {
    #[repr(C)]
    #[derive(Default)]
    pub struct Counters {
        pub cb: u32,
        pub page_fault_count: u32,
        pub peak_working_set: usize,
        pub working_set: usize,
        pub quota_peak_paged_pool: usize,
        pub quota_paged_pool: usize,
        pub quota_peak_non_paged_pool: usize,
        pub quota_non_paged_pool: usize,
        pub pagefile: usize,
        pub peak_pagefile: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        pub fn GetCurrentProcess() -> isize;
        #[link_name = "K32GetProcessMemoryInfo"]
        pub fn GetProcessMemoryInfo(p: isize, c: *mut Counters, cb: u32) -> i32;
    }
    pub fn peaks_mb() -> (f64, f64) {
        let mut c = Counters::default();
        c.cb = std::mem::size_of::<Counters>() as u32;
        unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
        (c.peak_working_set as f64 / 1048576.0, c.peak_pagefile as f64 / 1048576.0)
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (variant, path) = (args.get(1).expect("thumb|measure"), args.get(2).expect("a photo"));
    let scratch = std::env::temp_dir().join(format!("sl-memory-probe-{}", std::process::id()));
    std::fs::create_dir_all(scratch.join("no-models")).unwrap();
    std::env::set_var("LOCALAPPDATA", &scratch);
    std::env::set_var("APPDATA", &scratch);
    std::env::set_var("STORYLIGHT_MODELS", scratch.join("no-models"));
    let t = std::time::Instant::now();
    match variant.as_str() {
        "thumb" => {
            storylight_ingest::thumbnail_jpeg(path, 320).expect("thumbnail");
        }
        "measure" => {
            let issues = storylight_library::frame_issues(path);
            std::hint::black_box(issues);
        }
        other => panic!("unknown variant {other}"),
    }
    let ms = t.elapsed().as_secs_f64() * 1000.0;
    #[cfg(windows)]
    {
        let (ws, pf) = mem::peaks_mb();
        println!("{variant:<8} {ms:>7.0} ms   peak working set {ws:>6.0} MB   peak pagefile {pf:>6.0} MB   {path}");
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
