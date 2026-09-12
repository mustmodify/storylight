//! Scan a real collection with no Tauri app involved. Two things in one
//! tool, since the second is just the first plus a lookup:
//!
//! - Always: exercise `scan_collection_into` end to end, reporting whether
//!   the whole batch survives even if one file's decode panics inside a
//!   third-party dependency (rawler can panic on an unusual file; see
//!   crates/ingest/examples/thumb_sweep.rs).
//! - With two frame filenames given: also report which grouping(s) each
//!   lands in, with that grouping's time span and frame count — explains (or
//!   debugs) why the clustering pipeline did or didn't put them together.
//!
//! Usage: `cargo run -p storylight-library --example scan_smoke -- <dir> [frame-a] [frame-b]`

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("usage: scan_smoke <dir> [frame-a] [frame-b]");
    let pair = args.next().zip(args.next());

    let params = storylight_library::GroupingParams::default();
    let counter = std::sync::atomic::AtomicUsize::new(0);
    let buf = storylight_library::ScanBuffer::default();
    // A smoke run clusters everything from scratch and never pauses.
    let skip = std::collections::HashSet::new();
    let pause = std::sync::atomic::AtomicBool::new(false);
    let t = std::time::Instant::now();
    let groupings =
        match storylight_library::scan_collection_into(&dir, params, &counter, &buf, &skip, &pause) {
        Ok(g) => g,
        Err(e) => {
            println!("SCAN FAILED: {e}");
            std::process::exit(1);
        }
    };
    let total: usize = groupings.iter().map(|g| g.frames.len()).sum();
    println!(
        "OK: {} groupings, {} frames fingerprinted, in {:.1}s",
        groupings.len(),
        total,
        t.elapsed().as_secs_f64()
    );

    // HDR WP2: how the brackets landed.
    let all: Vec<storylight_library::Frame> = groupings.iter().flat_map(|g| g.frames.iter().cloned()).collect();
    let tags = storylight_library::brackets::detect(
        &storylight_library::brackets::shots_of_frames(&all),
        storylight_library::brackets::WINDOW_SECS,
        storylight_library::brackets::MIN_SPAN_EV,
    );
    let mut homes: std::collections::BTreeMap<&str, std::collections::BTreeSet<usize>> = Default::default();
    for (gi, g) in groupings.iter().enumerate() {
        for f in &g.frames {
            if let Some(tag) = tags.get(&f.filename).filter(|t| !t.id.is_empty()) {
                homes.entry(tag.id.as_str()).or_default().insert(gi);
            }
        }
    }
    let split = homes.values().filter(|h| h.len() > 1).count();
    let units = |g: &storylight_library::Grouping| {
        let ids: std::collections::BTreeSet<&str> =
            g.frames.iter().filter_map(|f| tags.get(&f.filename)).filter(|t| !t.id.is_empty()).map(|t| t.id.as_str()).collect();
        ids.len() + g.frames.iter().filter(|f| tags.get(&f.filename).is_none_or(|t| t.id.is_empty())).count()
    };
    let no_ev = all.iter().filter(|f| f.raw && f.ev.is_none()).count();
    println!(
        "brackets: {} found, {} split across stacks; biggest stack {} pictures; {} raws without an EV; {:.1} ms/frame",
        homes.len(),
        split,
        groupings.iter().map(units).max().unwrap_or(0),
        no_ev,
        t.elapsed().as_secs_f64() * 1000.0 / total.max(1) as f64
    );

    let Some((a, b)) = pair else { return };
    println!(
        "\nthresholds: gap_secs={} max_distance={} pass-2 reach={} s ({:.1} min)",
        params.gap_secs,
        params.max_distance,
        params.gap_secs * 4,
        (params.gap_secs * 4) as f64 / 60.0
    );
    for g in &groupings {
        let has_a = g.frames.iter().any(|f| f.filename.eq_ignore_ascii_case(&a));
        let has_b = g.frames.iter().any(|f| f.filename.eq_ignore_ascii_case(&b));
        if has_a || has_b {
            println!(
                "grouping \"{}\": {} frames, {} -> {}{}{}",
                g.name.as_deref().unwrap_or(&g.key),
                g.frames.len(),
                g.frames.first().map(|f| f.captured.as_str()).unwrap_or("?"),
                g.frames.last().map(|f| f.captured.as_str()).unwrap_or("?"),
                if has_a { "  [has A]" } else { "" },
                if has_b { "  [has B]" } else { "" },
            );
        }
    }
}
