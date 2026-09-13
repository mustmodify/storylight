//! How much of a raw does reading its camera facts and dimensions touch (#220)?
//!
//!   cargo run -p storylight-library --example header_bytes -- <raw> [<raw> ...]
//!
//! For each file: its size; the time of the first `read_exif` (which also gives the
//! dimensions, from the header) and of a second; the page faults that first call
//! took (rawler maps the file, so each page it touches is a fault: a whole 46 MB
//! file is ~11,000 of 4 KB; the OS may fault in clusters of up to 16 pages, so
//! read the number as "at most ~16x" pages); the bytes `ReadFile` was asked for (the
//! 16-byte signature check only: the mapping bypasses it); and the least a file
//! can be cut to, of 64 KB, 256 KB, 1 MB, 4 MB, and still give the same dimensions
//! and model (a CR3 does not survive a cut: rawler checks its box lengths, so
//! "none" there says nothing about the bytes it reads).
//! Run it on files not opened since boot to see the cold number.
#![cfg(windows)]

use std::path::Path;
use std::time::Instant;

use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessIoCounters, IO_COUNTERS};

fn read_bytes() -> u64 {
    let mut c = IO_COUNTERS::default();
    unsafe { GetProcessIoCounters(GetCurrentProcess(), &mut c).expect("GetProcessIoCounters") };
    c.ReadTransferCount
}

fn page_faults() -> u32 {
    let mut c = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb).expect("GetProcessMemoryInfo") };
    c.PageFaultCount
}

fn main() {
    storylight_ingest::install_panic_filter();
    println!(
        "{:<24} {:>8} {:>9} {:>9} {:>7} {:>9} {:>6}  {:<10} enough",
        "file", "size MB", "first ms", "again ms", "faults", "all pages", "read B", "dims"
    );
    for arg in std::env::args().skip(1) {
        let p = Path::new(&arg);
        let size = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
        let (b0, f0) = (read_bytes(), page_faults());
        let t = Instant::now();
        let facts = storylight_ingest::capture::read_exif(p);
        let first = t.elapsed().as_secs_f64() * 1000.0;
        let (bytes, faults) = (read_bytes() - b0, page_faults() - f0);
        let t = Instant::now();
        let _ = storylight_ingest::capture::read_exif(p);
        let again = t.elapsed().as_secs_f64() * 1000.0;
        let dims = facts
            .as_ref()
            .and_then(|f| f.width.zip(f.height))
            .map(|(w, h)| format!("{w}x{h}"))
            .unwrap_or_else(|| "none".into());
        let want = facts.as_ref().map(|f| (f.width, f.height, f.model.clone()));
        let tmp = std::env::temp_dir().join(format!(
            "sl-header-bytes-{}.{}",
            std::process::id(),
            p.extension().and_then(|e| e.to_str()).unwrap_or("raw")
        ));
        let mut least = "none".to_string();
        for cut in [64u64 << 10, 256 << 10, 1 << 20, 4 << 20] {
            if cut >= size {
                break;
            }
            let mut head = vec![0u8; cut as usize];
            if std::fs::File::open(p).and_then(|mut f| std::io::Read::read_exact(&mut f, &mut head)).is_err() {
                break;
            }
            let _ = std::fs::write(&tmp, &head);
            let got = storylight_ingest::capture::read_exif(&tmp).map(|f| (f.width, f.height, f.model));
            if got == want && want.is_some() {
                least = format!("{} KB", cut >> 10);
                break;
            }
        }
        let _ = std::fs::remove_file(&tmp);
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        println!(
            "{name:<24} {:>8.1} {first:>9.1} {again:>9.1} {faults:>7} {:>9} {bytes:>6}  {dims:<10} {least}",
            size as f64 / 1e6,
            size / 4096
        );
    }
}
