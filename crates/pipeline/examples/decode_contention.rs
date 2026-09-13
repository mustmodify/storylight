//! Does a raw decode slow down when two more start beside it? For TODO #575:
//! the wanted list starts the opened photo's decode and two neighbours' in the
//! same millisecond, and JW's log shows the opened one at 2.8-3.3 s against
//! 0.8 s alone. A measurement tool, no product code. Every path it is given is
//! opened for reading only.
//!
//! Each run times `Viewport::decode_raw` of one photo three ways, each on files
//! this process has not read (so cold, as a first open is):
//!
//! - alone: the photo's decode by itself (mapped, as the app reads the current photo)
//! - with 2: the same kind of decode while two neighbours start on two more
//!   threads at the same instant (chunked, as the app reads a neighbour), the
//!   way the wanted list starts current, +1 and -1
//! - pool 1/3: the three decodes at once again, but each inside its own rayon
//!   pool of a third of the cores, to see whether sharing rayon's global pool
//!   (rawler's CRX decoder runs `par_iter` on whichever pool it is called from)
//!   is what they fight over
//!
//! then repeats the three on the same files, now in the OS cache (warm), to
//! tell the processor from the disk.
//!
//! Usage:
//! `cargo run -p storylight-pipeline [--features mimalloc-example] --example decode_contention -- [--runs 5] CR3...`
//! (needs 7 unread CR3 files a run, in order; read the Windows-heap and the
//! mimalloc numbers from the two builds on other files each).

use std::path::{Path, PathBuf};
use std::sync::Barrier;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use storylight_pipeline::{CancelFlag, Viewport};

/// With `--features mimalloc-example` the whole process allocates through
/// mimalloc, as the app does; without, through the Windows heap.
#[cfg(feature = "mimalloc-example")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn decode_ms(p: &Path, mapped: bool) -> Result<f64> {
    let t0 = Instant::now();
    let d = Viewport::decode_raw(p, None, &CancelFlag::default(), mapped)?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    std::hint::black_box(&d);
    Ok(ms)
}

/// The photo's decode while two neighbours start at the same instant on their
/// own threads; with `pool_threads`, each decode in a rayon pool of its own of
/// that many threads. Returns (the photo's ms, the neighbours' ms).
fn with_neighbours(photo: &Path, a: &Path, b: &Path, pool_threads: Option<usize>) -> Result<(f64, [f64; 2])> {
    let start = Barrier::new(3);
    let run = |p: &Path, mapped: bool| -> Result<f64> {
        let pool = pool_threads.map(|n| rayon::ThreadPoolBuilder::new().num_threads(n).build()).transpose()?;
        start.wait();
        match &pool {
            Some(pool) => pool.install(|| decode_ms(p, mapped)),
            None => decode_ms(p, mapped),
        }
    };
    std::thread::scope(|s| {
        let na = s.spawn(|| run(a, false));
        let nb = s.spawn(|| run(b, false));
        let mine = run(photo, true);
        let (na, nb) = (na.join().expect("neighbour a"), nb.join().expect("neighbour b"));
        Ok((mine?, [na?, nb?]))
    })
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 { v[n / 2] } else { (v[n / 2 - 1] + v[n / 2]) / 2.0 }
}

fn row(label: &str, v: &[f64]) {
    let mut s = v.to_vec();
    let m = median(&mut s);
    let list = v.iter().map(|x| format!("{x:.0}")).collect::<Vec<_>>().join(" ");
    println!("{label:<34} median {m:>6.0} ms   ({list})");
}

fn main() -> Result<()> {
    let mut runs = 5usize;
    let mut at: Option<u128> = None;
    let mut files: Vec<PathBuf> = vec![];
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--runs" => runs = args.next().context("--runs needs a number")?.parse()?,
            "--at" => at = Some(args.next().context("--at needs unix ms")?.parse()?),
            _ => files.push(a.into()),
        }
    }
    // `--at <unix ms> CR3...`: wait for that instant, decode each file once
    // (mapped) and print its ms. Several processes started with one instant
    // decode at the same time as each other, in separate address spaces.
    if let Some(at) = at {
        let now = || std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_millis();
        while now() < at {
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        for p in &files {
            println!("{} {:.0}", p.display(), decode_ms(p, true)?);
        }
        return Ok(());
    }
    if files.len() < runs * 7 {
        bail!("{runs} runs need {} unread CR3 files; got {}", runs * 7, files.len());
    }
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    let third = (cores / 3).max(1);
    println!(
        "decode_contention: {runs} runs, {cores} logical processors, rayon global pool {} threads, pool 1/3 = {third}",
        rayon::current_num_threads()
    );

    let (mut alone, mut with2, mut with2_nb, mut split, mut split_nb) = (vec![], vec![], vec![], vec![], vec![]);
    let (mut w_alone, mut w_with2, mut w_split) = (vec![], vec![], vec![]);
    for i in 0..runs {
        let f = &files[7 * i..7 * i + 7];
        let a = decode_ms(&f[0], true)?;
        let (w, nb) = with_neighbours(&f[1], &f[2], &f[3], None)?;
        let (s, snb) = with_neighbours(&f[4], &f[5], &f[6], Some(third))?;
        println!(
            "run {}: cold alone {a:.0}, with 2 {w:.0} (neighbours {:.0} {:.0}), pool 1/3 {s:.0} (neighbours {:.0} {:.0})",
            i + 1,
            nb[0],
            nb[1],
            snb[0],
            snb[1]
        );
        alone.push(a);
        with2.push(w);
        with2_nb.extend(nb);
        split.push(s);
        split_nb.extend(snb);

        let wa = decode_ms(&f[0], true)?;
        let (ww, _) = with_neighbours(&f[1], &f[2], &f[3], None)?;
        let (ws, _) = with_neighbours(&f[4], &f[5], &f[6], Some(third))?;
        println!("       warm alone {wa:.0}, with 2 {ww:.0}, pool 1/3 {ws:.0}");
        w_alone.push(wa);
        w_with2.push(ww);
        w_split.push(ws);
    }
    println!();
    row("cold: alone", &alone);
    row("cold: with 2 neighbours", &with2);
    row("cold:   the neighbours", &with2_nb);
    row("cold: with 2, pools of 1/3", &split);
    row("cold:   the neighbours", &split_nb);
    row("warm: alone", &w_alone);
    row("warm: with 2 neighbours", &w_with2);
    row("warm: with 2, pools of 1/3", &w_split);

    // Warm only, the disk out of it: how the time of one decode grows with how
    // many run at once (1, 2, 3, all mapped) and with the threads each one's
    // rayon work may use (its own pool of n; 0 = rayon's global pool, shared).
    println!("\nwarm matrix: ms of each decode (median of 3 rounds), all mapped, files of run 1");
    let warm = &files[0..3];
    println!("{:<14} {:>10} {:>10} {:>10} {:>12}", "rayon threads", "1 at once", "2 at once", "3 at once", "3 in a row");
    for threads in [0usize, 1, 2, 4, 6, cores] {
        let mut cells = vec![];
        for at_once in 1..=3usize {
            let mut per = vec![];
            for _ in 0..3 {
                per.extend(at_once_ms(&warm[..at_once], threads)?);
            }
            cells.push(median(&mut per));
        }
        let mut in_row = vec![];
        for _ in 0..3 {
            let t0 = Instant::now();
            for p in warm {
                in_pool(threads, || decode_ms(p, true))?;
            }
            in_row.push(t0.elapsed().as_secs_f64() * 1000.0);
        }
        let label = if threads == 0 { "global".to_string() } else { threads.to_string() };
        println!("{label:<14} {:>10.0} {:>10.0} {:>10.0} {:>12.0}", cells[0], cells[1], cells[2], median(&mut in_row));
    }
    Ok(())
}

/// `f` in a rayon pool of its own of `threads` threads; 0 runs it as it is, so
/// its rayon work goes to the global pool.
fn in_pool<T: Send>(threads: usize, f: impl FnOnce() -> T + Send) -> Result<T> {
    if threads == 0 {
        return Ok(f());
    }
    Ok(rayon::ThreadPoolBuilder::new().num_threads(threads).build()?.install(f))
}

/// Each of `paths` decoded (mapped) on a thread of its own, all started at the
/// same instant; each one's ms.
fn at_once_ms(paths: &[PathBuf], threads: usize) -> Result<Vec<f64>> {
    let start = Barrier::new(paths.len());
    std::thread::scope(|s| {
        let hs: Vec<_> = paths
            .iter()
            .map(|p| {
                let start = &start;
                s.spawn(move || -> Result<f64> {
                    let pool = (threads > 0).then(|| rayon::ThreadPoolBuilder::new().num_threads(threads).build()).transpose()?;
                    start.wait();
                    match &pool {
                        Some(pool) => pool.install(|| decode_ms(p, true)),
                        None => decode_ms(p, true),
                    }
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().expect("a decode thread")).collect()
    })
}
