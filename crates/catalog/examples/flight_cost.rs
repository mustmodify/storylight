//! What the flight recorder costs a flag run (#763 S5): 100 flag presses on 100 photos of a throwaway catalog, the recorder off and on,
//! interleaved round by round so drift in the machine cancels out. Each press is one catalog write, so the recorder's span there is the
//! `catalog.write` hold; every other hot-path span costs about the same as that one.
//!
//!   scripts\test.ps1 example flight_cost -p storylight-catalog -- [rounds]
//!
//! Printed: the median and the mean wall time of a 100-press round with the recorder off and on, the difference as a percentage, and the
//! spans the ring holds after the on rounds. JW's catalog is never opened.
use std::time::Instant;

use storylight_catalog::{Actor, Catalog, SeqId};

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn main() {
    let rounds: usize = std::env::args().nth(1).and_then(|a| a.parse().ok()).unwrap_or(40);
    let dir = std::env::temp_dir().join(format!("sl-flight-cost-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let (cat, _) = Catalog::open_at(&dir.join("t.slcat"), None).unwrap();
    let paths: Vec<String> = (0..100).map(|i| format!("c:/bench/shoot/IMG_{i:05}.cr3")).collect();
    let press = |round: usize| {
        let t = Instant::now();
        for (i, p) in paths.iter().enumerate() {
            cat.set_flag(&storylight_ingest::location::File::parse(p).unwrap(), ((i + round) % 3) as i8 - 1, Actor::User, SeqId::next()).unwrap();
        }
        t.elapsed().as_secs_f64() * 1000.0
    };
    // warm up: the connection, the page cache, the first inserts
    storylight_flight::set_enabled(false);
    for r in 0..3 {
        press(r);
    }
    let (mut off, mut on) = (Vec::new(), Vec::new());
    for r in 0..rounds {
        // alternate which goes first, so neither is always the warmer
        let order = if r % 2 == 0 { [false, true] } else { [true, false] };
        for enabled in order {
            storylight_flight::set_enabled(enabled);
            let ms = press(r + 3);
            if enabled { on.push(ms) } else { off.push(ms) }
        }
    }
    storylight_flight::set_enabled(false);
    let (mo, mn) = (median(&mut off.clone()), median(&mut on.clone()));
    let (ao, an) = (off.iter().sum::<f64>() / off.len() as f64, on.iter().sum::<f64>() / on.len() as f64);
    let spans = storylight_flight::last(std::time::Duration::from_secs(120)).len();
    println!("{rounds} rounds of 100 flag presses, interleaved (recorder off / on):");
    println!("  median {mo:.2} ms / {mn:.2} ms  ({:+.2}%)", (mn - mo) / mo * 100.0);
    println!("  mean   {ao:.2} ms / {an:.2} ms  ({:+.2}%)", (an - ao) / ao * 100.0);
    println!("  spans in the ring after the on rounds: {spans}");
    drop(cat);
    let _ = std::fs::remove_dir_all(&dir);
}
