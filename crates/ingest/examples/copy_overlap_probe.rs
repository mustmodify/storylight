//! #288: where does an import's copy time go: the card read, the disk write and its flush, or the serial hand-off between them?
//!
//! The audit's estimate (IMP-9): one thread reads 1 MB from the card, hashes it and writes it; at the end of a file it flushes, fsyncs,
//! publishes, and only then reads the next file's first byte. It said a reader/writer pipeline would save about a third, "probably smaller
//! because Windows write-back already overlaps part of each file. Measure before and after."
//!
//! This measures the BEFORE on real hardware without changing the product: for the same N card files (different files for each variant, so
//! the OS cache does not favour one),
//!   read    : the card read alone, 1 MB at a time, nothing written (the most a pipeline could ever hide the write behind)
//!   write   : the same number of bytes written to the destination in 1 MB chunks, hashed, with the per-file flush + fsync (the most it could
//!             hide the read behind)
//!   import  : the product's own import_group (read, hash, write, flush, check, rename; `verify` off, as the first phase), serial
//!   piped   : a two-thread pipeline of the same work (a reader thread feeding a bounded channel to the write+hash+fsync thread), the
//!             minimum a pipelined copy_to_temp would take
//! A serial hand-off is read + write; a perfect pipeline is max(read, write). The probe prints all four in MB/s, and writes only into a
//! scratch folder it removes. It never writes beside the photos.
//!
//! Usage: cargo run --release -p storylight-ingest --example copy_overlap_probe -- <card folder> <scratch folder on the library drive> [files per variant, default 8]

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::Instant;

use storylight_ingest as ing;

fn mbps(bytes: u64, secs: f64) -> f64 {
    bytes as f64 / 1e6 / secs.max(1e-9)
}

/// The card read alone.
fn read_only(files: &[PathBuf]) -> (u64, f64) {
    let t = Instant::now();
    let mut total = 0u64;
    let mut buf = vec![0u8; 1 << 20];
    for f in files {
        let mut r = std::fs::File::open(f).unwrap();
        loop {
            let n = r.read(&mut buf).unwrap();
            if n == 0 {
                break;
            }
            total += n as u64;
        }
    }
    (total, t.elapsed().as_secs_f64())
}

/// The destination write alone: the same bytes (zeros of each file's size), hashed, flushed and fsynced per file.
fn write_only(files: &[PathBuf], scratch: &Path) -> (u64, f64) {
    let sizes: Vec<u64> = files.iter().map(|f| std::fs::metadata(f).unwrap().len()).collect();
    let t = Instant::now();
    let mut total = 0u64;
    let chunk = vec![0x5Au8; 1 << 20];
    for (i, size) in sizes.iter().enumerate() {
        let p = scratch.join(format!("w{i}.bin"));
        let mut w = std::fs::File::create(&p).unwrap();
        let mut h = blake3::Hasher::new();
        let mut left = *size;
        while left > 0 {
            let n = left.min(chunk.len() as u64) as usize;
            h.update(&chunk[..n]);
            w.write_all(&chunk[..n]).unwrap();
            left -= n as u64;
        }
        w.flush().unwrap();
        w.sync_all().unwrap();
        total += size;
        let _ = h.finalize();
    }
    (total, t.elapsed().as_secs_f64())
}

/// The product's own import, serial.
fn product_import(files: &[PathBuf], scratch: &Path) -> (u64, f64) {
    let shots: Vec<ing::Shot> = files
        .iter()
        .map(|p| ing::Shot {
            path: p.to_string_lossy().into_owned(),
            filename: p.file_name().unwrap().to_string_lossy().into_owned(),
            captured: String::new(),
            epoch: 0,
            size: std::fs::metadata(p).unwrap().len(),
            is_raw: true,
        })
        .collect();
    let total: u64 = shots.iter().map(|s| s.size).sum();
    let t = Instant::now();
    let out = ing::import_group("probe", &shots, scratch, false, |_| {}, || {}).unwrap();
    assert!(out.failures.is_empty(), "{:?}", out.failures);
    (total, t.elapsed().as_secs_f64())
}

/// A reader thread feeds a bounded channel of 1 MB buffers; this thread hashes, writes, flushes and fsyncs, file by file. The next file's
/// reading starts while the previous one is still being flushed, because the reader thread does not wait for the writer between files.
fn piped(files: &[PathBuf], scratch: &Path, depth: usize, syncer: bool) -> (u64, f64) {
    let t = Instant::now();
    let (tx, rx) = mpsc::sync_channel::<(usize, Vec<u8>)>(depth); // (file index, bytes); an empty Vec ends a file
    let list: Vec<PathBuf> = files.to_vec();
    let reader = std::thread::spawn(move || {
        for (i, f) in list.iter().enumerate() {
            let mut r = std::fs::File::open(f).unwrap();
            loop {
                let mut buf = vec![0u8; 1 << 20];
                let n = r.read(&mut buf).unwrap();
                buf.truncate(n);
                let end = n == 0;
                if tx.send((i, buf)).is_err() || end {
                    break;
                }
            }
        }
    });
    let (sync_tx, sync_handle) = if syncer {
        let (stx, srx) = mpsc::channel::<std::fs::File>();
        (Some(stx), Some(std::thread::spawn(move || {
            for mut w in srx {
                w.flush().unwrap();
                w.sync_all().unwrap();
            }
        })))
    } else {
        (None, None)
    };
    let mut total = 0u64;
    let mut cur: Option<(usize, std::fs::File, blake3::Hasher)> = None;
    for (i, buf) in rx {
        if cur.as_ref().map_or(true, |(ci, ..)| *ci != i) {
            cur = Some((i, std::fs::File::create(scratch.join(format!("p{i}.bin"))).unwrap(), blake3::Hasher::new()));
        }
        let (_, w, h) = cur.as_mut().unwrap();
        if buf.is_empty() {
            let (_, w, h) = cur.take().unwrap();
            let _ = h.finalize();
            if let Some(tx) = &sync_tx {
                tx.send(w).unwrap(); // the flush and fsync happen on the syncer thread; this thread goes on to the next file
            } else {
                let mut w = w;
                w.flush().unwrap();
                w.sync_all().unwrap();
            }
        } else {
            h.update(&buf);
            w.write_all(&buf).unwrap();
            total += buf.len() as u64;
        }
    }
    reader.join().unwrap();
    drop(sync_tx);
    if let Some(h) = sync_handle {
        h.join().unwrap();
    }
    (total, t.elapsed().as_secs_f64())
}

/// `workers` copies in flight: each worker takes the next file and does what the product does for one file, serially (read, hash, write,
/// flush, fsync); while one worker flushes, another is already reading and writing the next file.
fn workers(files: &[PathBuf], scratch: &Path, n: usize) -> (u64, f64) {
    use std::sync::atomic::{AtomicUsize, Ordering};
    let next = AtomicUsize::new(0);
    let total = AtomicUsize::new(0);
    let t = Instant::now();
    std::thread::scope(|s| {
        for _ in 0..n {
            s.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::SeqCst);
                let Some(f) = files.get(i) else { break };
                let mut r = std::fs::File::open(f).unwrap();
                let mut w = std::fs::File::create(scratch.join(format!("k{i}.bin"))).unwrap();
                let mut h = blake3::Hasher::new();
                let mut buf = vec![0u8; 1 << 20];
                loop {
                    let got = r.read(&mut buf).unwrap();
                    if got == 0 {
                        break;
                    }
                    h.update(&buf[..got]);
                    w.write_all(&buf[..got]).unwrap();
                    total.fetch_add(got, Ordering::SeqCst);
                }
                w.flush().unwrap();
                w.sync_all().unwrap();
                let _ = h.finalize();
            });
        }
    });
    (total.load(Ordering::SeqCst) as u64, t.elapsed().as_secs_f64())
}

fn main() {
    let mut args = std::env::args().skip(1);
    let card = PathBuf::from(args.next().expect("usage: copy_overlap_probe <card folder> <scratch folder> [n]"));
    let scratch = PathBuf::from(args.next().expect("a scratch folder on the library drive"));
    let n: usize = args.next().and_then(|a| a.parse().ok()).unwrap_or(8);
    let mut raws: Vec<PathBuf> = std::fs::read_dir(&card)
        .expect("card folder")
        .filter_map(|e| e.ok())
        .map(|e| e.path())
        .filter(|p| ing::is_raw_path(p))
        .collect();
    raws.sort();
    let variants = 8usize;
    assert!(raws.len() >= n * variants, "need {} raws in the card folder, found {}", n * variants, raws.len());
    // four disjoint sets, spread over the folder, so no variant reads a file another variant has just cached
    let step = raws.len() / (n * variants);
    let pick = |k: usize| -> Vec<PathBuf> { (0..n).map(|j| raws[(j * variants + k) * step].clone()).collect() };
    for rep in 0..2 {
        println!("\nround {} (files are different in each variant and each round: {} per variant)", rep + 1, n);
        let order: [usize; 8] = if rep == 0 { [0, 1, 2, 3, 4, 5, 6, 7] } else { [7, 6, 5, 4, 3, 2, 1, 0] };
        for k in order {
            let files: Vec<PathBuf> = pick(k).into_iter().map(|p| if rep == 1 { raws[(raws.iter().position(|q| *q == p).unwrap() + 1).min(raws.len() - 1)].clone() } else { p }).collect();
            let dir = scratch.join(format!("v{k}"));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            let (name, (bytes, secs)) = match k {
                0 => ("read only      ", read_only(&files)),
                1 => ("write only     ", write_only(&files, &dir)),
                2 => ("product import ", product_import(&files, &dir)),
                3 => ("pipe, 8 MB deep", piped(&files, &dir, 8, false)),
                4 => ("pipe, 64 MB    ", piped(&files, &dir, 64, false)),
                5 => ("pipe 64 + syncer", piped(&files, &dir, 64, true)),
                6 => ("2 files at once ", workers(&files, &dir, 2)),
                _ => ("3 files at once ", workers(&files, &dir, 3)),
            };
            println!("{name}  {:>7.1} MB in {:>6.2} s = {:>7.1} MB/s", bytes as f64 / 1e6, secs, mbps(bytes, secs));
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
    let _ = std::fs::remove_dir(&scratch);
}
