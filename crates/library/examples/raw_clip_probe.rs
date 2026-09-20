//! What the raw blown-area check costs, and how its numbers compare with the
//! preview's, on a real shoot.
//!
//!   cargo run --release -p storylight-library --example raw_clip_probe -- <dir> <frames.tsv>
//!       [--n 30] [--timing 1,5] [--threads 5] [--clean K] [--csv out.csv]
//!
//! `frames.tsv` lists the shoot's frames, one per line:
//! `filename <tab> stack id <tab> shutter <tab> aperture <tab> iso [<tab> ...]`
//! (exported from the catalog). Each frame's preview blown area is read from
//! its stored analysis record, or measured here (not stored) when it has none.
//!
//! 1. Timing: for each thread count in `--timing`, a sample of `--n` frames
//!    (disjoint between counts, half flagged by the preview and half clean,
//!    spread over the blown range): the sensor-plane decode and the clip count
//!    per frame, and the wall time. The last sample is run again, now in the
//!    OS file cache, to separate the disk from the CPU.
//! 2. With `--clean K`: every flagged frame plus K clean ones are counted on
//!    `--threads` threads (the chore pool's size on this machine by default),
//!    then: how many preview-clean frames are clipped in the raw, and a run of
//!    the chore's plan ([`lib::rawcheck::next_round`]) with those counts
//!    standing in for the decodes: how many decodes it makes, and whether what
//!    it inferred matches each frame's own count.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::Instant;

use lib::rawcheck::{next_round, plan_stack, preview_flags, PlanFrame, Step};
use lib::rubric::blown::score_area;
use rayon::prelude::*;
use storylight_library as lib;

struct Row {
    name: String,
    stack: String,
    ev: Option<f64>,
    jpeg: lib::BlownArea,
}

fn ev100(shutter: &str, f: &str, iso: &str) -> Option<f64> {
    let facts = storylight_ingest::capture::ExifFacts {
        shutter: Some(shutter.into()),
        aperture: f.parse().ok(),
        iso: iso.parse().ok(),
        ..Default::default()
    };
    lib::rawcheck::ev100(&facts)
}

fn pct(v: f32) -> String {
    format!("{:.2}", v * 100.0)
}

fn median_p90(mut v: Vec<f64>) -> (f64, f64) {
    if v.is_empty() {
        return (f64::NAN, f64::NAN);
    }
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let at = |q: f64| v[((v.len() as f64 - 1.0) * q).round() as usize];
    (at(0.5), at(0.9))
}

fn any_area(c: &lib::RawClip) -> lib::BlownArea {
    lib::BlownArea { blown: c.any, largest_blown: c.largest_any, ..Default::default() }
}

fn pool(n: usize) -> rayon::ThreadPool {
    rayon::ThreadPoolBuilder::new().num_threads(n).build().unwrap()
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = PathBuf::from(args.next().expect("usage: raw_clip_probe <dir> <frames.tsv> [--n N] [--timing 1,5] [--threads T] [--clean K] [--csv F]"));
    let tsv = args.next().expect("frames.tsv");
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
    let (mut n, mut threads, mut clean_k, mut csv) = (30usize, (cores / 2).saturating_sub(1).max(1), 0usize, None::<String>);
    let mut timing: Vec<usize> = vec![1, threads];
    while let Some(a) = args.next() {
        match a.as_str() {
            "--n" => n = args.next().and_then(|s| s.parse().ok()).unwrap_or(n),
            "--threads" => threads = args.next().and_then(|s| s.parse().ok()).unwrap_or(threads),
            "--timing" => timing = args.next().map(|s| s.split(',').filter_map(|x| x.parse().ok()).collect()).unwrap_or(timing),
            "--clean" => clean_k = args.next().and_then(|s| s.parse().ok()).unwrap_or(0),
            "--csv" => csv = args.next(),
            _ => {}
        }
    }

    // Each frame's preview measure: its stored record's, or measured here
    // (decoding the preview, not storing it) when the record has none.
    let lines: Vec<Vec<String>> = std::fs::read_to_string(&tsv)
        .expect("read tsv")
        .lines()
        .map(|l| l.split('\t').map(String::from).collect::<Vec<_>>())
        .filter(|f| f.len() >= 5)
        .collect();
    let t = Instant::now();
    let fresh = std::sync::atomic::AtomicUsize::new(0);
    let jpegs: Vec<Option<lib::BlownArea>> = pool(threads).install(|| {
        lines
            .par_iter()
            .map(|f| {
                let p = dir.join(&f[0]).to_string_lossy().into_owned();
                lib::stored_record_probe(&p).and_then(|r| r.2).or_else(|| {
                    fresh.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    lib::blown_probe(&p).map(|x| x.0)
                })
            })
            .collect()
    });
    println!("preview measures: {} measured now (no stored record) in {:.0} s", fresh.into_inner(), t.elapsed().as_secs_f64());
    let mut rows = Vec::new();
    let mut unmeasured = 0;
    for (f, jpeg) in lines.iter().zip(jpegs) {
        match jpeg {
            Some(jpeg) => rows.push(Row { name: f[0].clone(), stack: f[1].clone(), ev: ev100(&f[2], &f[3], &f[4]), jpeg }),
            None => unmeasured += 1,
        }
    }
    let flagged: Vec<&Row> = rows.iter().filter(|r| preview_flags(&r.jpeg)).collect();
    let clean: Vec<&Row> = rows.iter().filter(|r| !preview_flags(&r.jpeg)).collect();
    println!(
        "{} frames with a preview measure ({} without), {} flagged by the preview, {} clean; {} logical cores, chore pool {} threads",
        rows.len(),
        unmeasured,
        flagged.len(),
        clean.len(),
        cores,
        threads
    );
    let by_name: BTreeMap<&str, &Row> = rows.iter().map(|r| (r.name.as_str(), r)).collect();
    let run = |sample: &[String], pool: &rayon::ThreadPool| -> (Vec<(String, Option<(lib::RawClip, f64, f64)>)>, f64) {
        let t = Instant::now();
        let out = pool.install(|| {
            sample.par_iter().map(|name| (name.clone(), lib::raw_clip_probe(&dir.join(name).to_string_lossy()))).collect::<Vec<_>>()
        });
        (out, t.elapsed().as_secs_f64() * 1000.0)
    };
    let header = || {
        println!(
            "\n{:<14} {:>7} {:>7} | {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} | {:>4} {:>4} {:>4} | {:>6} {:>6}",
            "file", "jpg%", "jpgL%", "R%", "G1%", "G2%", "B%", "all%", "any%", "allL%", "anyL%", "jpgS", "allS", "anyS", "decode", "count"
        )
    };
    let line = |name: &str, c: &lib::RawClip, d: f64, k: f64| {
        let j = by_name[name].jpeg;
        println!(
            "{:<14} {:>7} {:>7} | {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} {:>6} | {:>4.1} {:>4.1} {:>4.1} | {:>6.0} {:>6.1}",
            name,
            pct(j.blown),
            pct(j.largest_blown),
            pct(c.r),
            pct(c.g1),
            pct(c.g2),
            pct(c.b),
            pct(c.all),
            pct(c.any),
            pct(c.largest_all),
            pct(c.largest_any),
            score_area(&j).get(),
            score_area(&c.as_area()).get(),
            score_area(&any_area(c)).get(),
            d,
            k
        );
    };

    // 1. Timing.
    let half = n / 2;
    let k = timing.len().max(1);
    let pick = |v: &[&Row], m: usize, i: usize| -> Vec<String> {
        let mut v = v.to_vec();
        v.sort_by(|a, b| a.jpeg.blown.partial_cmp(&b.jpeg.blown).unwrap());
        let step = (v.len() / (k * m).max(1)).max(1);
        (0..m).filter_map(|j| v.get((j * k + i) * step).map(|r| r.name.clone())).collect()
    };
    let mut runs: Vec<(String, Vec<String>, usize)> = timing
        .iter()
        .enumerate()
        .map(|(i, &t)| (format!("{t} thread(s), cold"), pick(&flagged, half, i).into_iter().chain(pick(&clean, n - half, i)).collect(), t))
        .collect();
    if let Some((_, sample, t)) = runs.last().cloned() {
        runs.push((format!("{t} thread(s), the same frames again (in the OS file cache)"), sample, t));
    }
    let mut summary = Vec::new();
    for (label, sample, t) in &runs {
        header();
        let (res, wall) = run(sample, &pool(*t));
        let (mut dec, mut cnt) = (vec![], vec![]);
        for (name, r) in &res {
            match r {
                Some((c, d, k)) => {
                    dec.push(*d);
                    cnt.push(*k);
                    line(name, c, *d, *k);
                }
                None => println!("{name:<14} (no raw measure)"),
            }
        }
        let (dm, d9) = median_p90(dec);
        let (cm, c9) = median_p90(cnt);
        let per = wall / res.len().max(1) as f64;
        summary.push(format!(
            "{label}: {} frames in {:.1} s wall = {per:.0} ms/frame; per-frame decode median {dm:.0} p90 {d9:.0} ms; count median {cm:.1} p90 {c9:.1} ms",
            res.len(),
            wall / 1000.0
        ));
        summary.push(format!(
            "  at {per:.0} ms/frame: (a) all {} frames {:.1} min; (b) the {} flagged {:.1} min",
            rows.len(),
            rows.len() as f64 * per / 60000.0,
            flagged.len(),
            flagged.len() as f64 * per / 60000.0
        ));
    }
    println!();
    for s in &summary {
        println!("{s}");
    }
    if clean_k == 0 {
        return;
    }

    // 2. Every flagged frame and a spread of clean ones.
    let mut todo: Vec<String> = flagged.iter().map(|r| r.name.clone()).collect();
    let mut cl = clean.clone();
    cl.sort_by(|a, b| a.jpeg.blown.partial_cmp(&b.jpeg.blown).unwrap());
    let step = (cl.len() / clean_k.max(1)).max(1);
    todo.extend((0..clean_k).filter_map(|j| cl.get(j * step).map(|r| r.name.clone())));
    let (res, wall) = run(&todo, &pool(threads));
    println!("\ncounted {} frames on {threads} threads in {:.1} s ({:.0} ms/frame)", res.len(), wall / 1000.0, wall / res.len().max(1) as f64);
    let counted: BTreeMap<String, Option<lib::RawClip>> = res.iter().map(|(n, r)| (n.clone(), r.map(|x| x.0))).collect();
    if let Some(path) = &csv {
        let mut s = String::from("file,stack,ev,flagged,jpg_blown,jpg_largest,jpg_score,r,g1,g2,b,all,any,largest_all,largest_any,all_score,any_score\n");
        for (name, c) in &counted {
            let r = by_name[name.as_str()];
            let c = c.unwrap_or_default();
            s += &format!(
                "{name},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{},{}\n",
                r.stack,
                r.ev.map(|e| format!("{e:.2}")).unwrap_or_default(),
                preview_flags(&r.jpeg),
                r.jpeg.blown,
                r.jpeg.largest_blown,
                score_area(&r.jpeg).get(),
                c.r,
                c.g1,
                c.g2,
                c.b,
                c.all,
                c.any,
                c.largest_all,
                c.largest_any,
                score_area(&c.as_area()).get(),
                score_area(&any_area(&c)).get()
            );
        }
        std::fs::write(path, s).expect("write csv");
        println!("per-frame numbers: {path}");
    }

    // The JPEG-clean assumption.
    let (mut clean_all, mut clean_any, mut clean_n) = (0, 0, 0);
    for r in &clean {
        if let Some(Some(c)) = counted.get(&r.name) {
            clean_n += 1;
            clean_all += preview_flags(&c.as_area()) as usize;
            clean_any += preview_flags(&any_area(c)) as usize;
        }
    }
    println!("preview-clean frames counted: {clean_n}; flagged in the raw by all-channel clipping: {clean_all}; by any-channel: {clean_any}");
    let (mut fl_all, mut fl_any, mut fl_n) = (0, 0, 0);
    let mut grade_up = vec![];
    for r in &flagged {
        if let Some(Some(c)) = counted.get(&r.name) {
            fl_n += 1;
            fl_all += preview_flags(&c.as_area()) as usize;
            fl_any += preview_flags(&any_area(c)) as usize;
            grade_up.push((score_area(&c.as_area()).get() - score_area(&r.jpeg).get()) as f64);
        }
    }
    let (gm, g9) = median_p90(grade_up);
    println!(
        "preview-flagged frames counted: {fl_n}; still flagged in the raw by all-channel clipping: {fl_all}; by any-channel: {fl_any}; grade gain raw(all) - preview: median {gm:.2}, p90 {g9:.2}"
    );

    // The chore's plan, with the counts standing in for decodes.
    let mut stacks: BTreeMap<String, Vec<PlanFrame>> = BTreeMap::new();
    for r in &rows {
        let key = if r.stack.is_empty() { format!("solo:{}", r.name) } else { r.stack.clone() };
        stacks.entry(key).or_default().push(PlanFrame { name: r.name.clone(), jpeg: r.jpeg, ev: r.ev });
    }
    let stacks: Vec<Vec<PlanFrame>> = stacks.into_values().collect();
    let mut measured: BTreeMap<String, Option<lib::RawClip>> = BTreeMap::new();
    let (mut decodes, mut rounds, mut first_round) = (0, 0, 0);
    loop {
        let round = next_round(&stacks, &measured);
        if round.is_empty() {
            break;
        }
        if rounds == 0 {
            first_round = round.len();
        }
        rounds += 1;
        decodes += round.len();
        for name in round {
            measured.insert(name.clone(), counted.get(&name).copied().flatten());
        }
    }
    let (mut inf_clean, mut inf_clean_wrong) = (0, 0);
    for stack in &stacks {
        for (name, step) in plan_stack(stack, &measured) {
            if let Step::InferClean { from, .. } = step {
                inf_clean += 1;
                if let Some(Some(c)) = counted.get(&name) {
                    if preview_flags(&c.as_area()) {
                        inf_clean_wrong += 1;
                        println!("  inferred clean from {from} but clipped in its own raw: {name} (all {}%)", pct(c.all));
                    }
                }
            }
        }
    }
    let per = wall / res.len().max(1) as f64;
    println!(
        "chore plan: {} stacks; {decodes} decodes in {rounds} rounds (first round {first_round}); {inf_clean} frames inferred clean, {inf_clean_wrong} of them clipped in their own raw",
        stacks.len()
    );
    println!(
        "  at {per:.0} ms/frame: (c) flagged + stack plan {:.1} min (first round alone {:.1} min)",
        decodes as f64 * per / 60000.0,
        first_round as f64 * per / 60000.0
    );
}
