//! The per-disk small-read probe (#980): how long a small cold read takes on each disk while the work goes on.
//!
//! A thread reads 4 KiB at a random place in one of the files it was given, straight from the disk (no OS cache, so a read is a read of
//! the disk and not of memory), every few tens of milliseconds, and keeps each read's time under the disk's name (the drive letter).
//! It is what a click on a photo feels when the photo's disk is busy with the work.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const BLOCK: usize = 4096;

/// The disk a path is on, by its drive letter ("e:"), lower case; "" for a path with none.
pub fn drive_of(p: &Path) -> String {
    let s = p.to_string_lossy();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    let b = s.as_bytes();
    if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
        s[..2].to_ascii_lowercase()
    } else {
        String::new()
    }
}

/// Read one 4 KiB block at `block` (counted in blocks, wrapped to the file's size) from `path`, bypassing the OS cache. Ok(ms).
pub fn read_cold(path: &Path, block: u64) -> std::io::Result<f64> {
    // the buffer of an unbuffered read must sit on a sector boundary: 4096 covers every disk there is
    let mut backing = vec![0u8; BLOCK * 2];
    let pad = backing.as_ptr().align_offset(BLOCK);
    let buf = &mut backing[pad..pad + BLOCK];
    #[cfg(windows)]
    let file = {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_NO_BUFFERING
        std::fs::OpenOptions::new().read(true).custom_flags(0x2000_0000).open(path)?
    };
    #[cfg(not(windows))]
    let file = std::fs::File::open(path)?;
    let blocks = (file.metadata()?.len() / BLOCK as u64).max(1);
    let offset = (block % blocks) * BLOCK as u64;
    let t = Instant::now();
    #[cfg(windows)]
    {
        use std::os::windows::fs::FileExt;
        file.seek_read(buf, offset)?;
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::FileExt;
        file.read_at(buf, offset)?;
    }
    Ok(t.elapsed().as_secs_f64() * 1000.0)
}

pub struct DiskProbe {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<BTreeMap<String, Vec<f64>>>>,
}

impl DiskProbe {
    /// Read from `files` in turn (each file's drive is its disk), one read every `every`.
    pub fn start(files: Vec<PathBuf>, every: Duration) -> DiskProbe {
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let handle = std::thread::spawn(move || {
            let mut by_drive: BTreeMap<String, Vec<f64>> = BTreeMap::new();
            if files.is_empty() {
                return by_drive;
            }
            let mut rng: u64 = 0x9E37_79B9_7F4A_7C15;
            let mut next = || {
                rng ^= rng << 13;
                rng ^= rng >> 7;
                rng ^= rng << 17;
                rng
            };
            let mut k = 0usize;
            let origin = Instant::now();
            let mut tick: u32 = 0;
            while !flag.load(Relaxed) {
                let due = origin + every * tick;
                let now = Instant::now();
                if now < due {
                    std::thread::sleep((due - now).min(Duration::from_millis(5)));
                    continue;
                }
                tick += 1;
                let path = &files[k % files.len()];
                k += 1;
                if let Ok(ms) = read_cold(path, next() >> 20) {
                    by_drive.entry(drive_of(path)).or_default().push(ms);
                }
            }
            by_drive
        });
        DiskProbe { stop, handle: Some(handle) }
    }

    /// Stop it; the reads' times in ms by drive.
    pub fn stop(mut self) -> BTreeMap<String, Vec<f64>> {
        self.stop.store(true, Relaxed);
        self.handle.take().and_then(|h| h.join().ok()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(tag: &str, mb: usize) -> PathBuf {
        let p = std::env::temp_dir().join(format!("sl-costharness-disk-{tag}-{}.bin", std::process::id()));
        std::fs::write(&p, vec![7u8; mb * 1024 * 1024]).unwrap();
        p
    }

    #[test]
    fn the_disk_is_the_drive_letter() {
        assert_eq!(drive_of(Path::new(r"E:\Photography\a.cr3")), "e:");
        assert_eq!(drive_of(Path::new(r"\\?\C:\x\y")), "c:");
        assert_eq!(drive_of(Path::new("e:/p/a.cr3")), "e:");
        assert_eq!(drive_of(Path::new(r"\\server\share\a")), "");
        assert_eq!(drive_of(Path::new("relative")), "");
    }

    #[test]
    fn a_cold_read_comes_back_with_its_time_and_wraps_past_the_end() {
        let p = file("read", 2);
        let a = read_cold(&p, 0).unwrap();
        let b = read_cold(&p, 123_456_789).unwrap(); // far past the end of a 2 MiB file: wraps round
        assert!(a >= 0.0 && a < 1000.0 && b >= 0.0 && b < 1000.0, "{a} {b}");
        assert!(read_cold(Path::new(r"C:\no\such\file.bin"), 0).is_err());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    #[ignore = "times short windows: flakes when the machine is busy; run with --ignored on a quiet one"]
    fn the_probe_reads_each_drive_it_was_given_files_on_and_stops() {
        let p = file("probe", 4);
        let probe = DiskProbe::start(vec![p.clone()], Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(500));
        let got = probe.stop();
        let reads = got.get(&drive_of(&p)).expect("reads under the drive of the file");
        assert!(reads.len() >= 10 && reads.len() <= 60, "{} reads in 500 ms at 10 ms", reads.len());
        assert!(reads.iter().all(|v| v.is_finite() && *v >= 0.0));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn no_files_no_reads() {
        let probe = DiskProbe::start(Vec::new(), Duration::from_millis(10));
        std::thread::sleep(Duration::from_millis(50));
        assert!(probe.stop().is_empty());
    }
}
