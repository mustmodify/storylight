//! The cost harness's command line (#980). Usage: `cost_harness --help`, and docs/cost-harness.md.

use std::path::PathBuf;
use std::time::Duration;
use storylight_costharness::cli::{parse, USAGE};
use storylight_costharness::guard::{check_writable, real_roots};
use storylight_costharness::harness::{run_all, Settings};
use storylight_costharness::kinds::{self, Photos};
use storylight_costharness::runner::{FakeKind, Kind};
use std::sync::Arc;

// the way the app runs, which decodes raws: parallel decodes contend in the Windows heap (workspace Cargo.toml)
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // measured, then opted out of Windows' own throttling (Efficiency mode), so the harness and its burners run as JW's app does (#1002)
    let eco_before = storylight_costharness::eco::read();
    let powershells_at_start = storylight_costharness::eco::process_count("powershell.exe");
    storylight_costharness::eco::opt_out();
    // the red load's burner child (#1002): `--burn <threads> <seconds>`, nothing else runs
    if args.first().map(String::as_str) == Some("--burn") {
        let n: usize = args.get(1).and_then(|v| v.parse().ok()).unwrap_or(1);
        let secs: u64 = args.get(2).and_then(|v| v.parse().ok()).unwrap_or(60);
        // the burner's own priority class and throttling state, after its opt-out, for the harness's process-state.txt (#1007 relies on both staying Normal)
        if let Ok(path) = std::env::var("STORYLIGHT_BURN_STATE") {
            let line = storylight_costharness::eco::read().map_or("burner: state unreadable".to_string(), |s| format!("burner pid {}: priority class 0x{:X}, throttling control {} state {}, throttled {}", std::process::id(), s.priority_class, s.control, s.state, s.throttled()));
            if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
                use std::io::Write;
                let _ = writeln!(f, "{line}");
            }
        }
        storylight_costharness::burn::burn(n, Duration::from_secs(secs));
        return;
    }
    let a = match parse(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(if e == USAGE { 0 } else { 2 });
        }
    };
    if a.list {
        for n in kinds::all_names() {
            println!("{n}");
        }
        for (n, _) in kinds::SCALE_NAMES {
            println!("{n}   (only when named; thumb-scale names all six)");
        }
        return;
    }
    // where it writes: the dated results folder and its own scratch. Refused, before anything runs, if either is the real AppData folder
    // or holds it (the real roots are read BEFORE the environment is pointed away from them).
    if !a.merge.is_empty() {
        let stamp = chrono::Local::now().format("%Y-%m-%d-%H%M").to_string();
        let out = a.out.join(format!("{stamp}-merged"));
        if let Err(e) = check_writable(&[out.as_path()], &real_roots()) {
            eprintln!("{e}");
            std::process::exit(2);
        }
        match storylight_costharness::harness::merge(&a.merge, &out) {
            Ok(rows) => println!("merged {} rows into {}", rows.len(), out.display()),
            Err(e) => {
                eprintln!("merge failed: {e:#}");
                std::process::exit(1);
            }
        }
        return;
    }
    let roots = real_roots();
    let stamp = chrono::Local::now().format("%Y-%m-%d-%H%M").to_string();
    let out_dir = if a.selftest { std::env::temp_dir().join(format!("sl-costharness-selftest-{}", std::process::id())) } else { a.out.join(&stamp) };
    let scratch = std::env::temp_dir().join(format!("sl-costharness-{}", std::process::id()));
    if let Err(e) = check_writable(&[out_dir.as_path(), scratch.as_path()], &roots) {
        eprintln!("{e}");
        std::process::exit(2);
    }
    // anything that asks the environment where AppData is lands in the scratch folder, never the real one
    let fake_appdata: PathBuf = scratch.join("appdata");
    if let Err(e) = std::fs::create_dir_all(&fake_appdata) {
        eprintln!("cannot make {}: {e}", fake_appdata.display());
        std::process::exit(2);
    }
    std::env::set_var("APPDATA", &fake_appdata);
    std::env::set_var("LOCALAPPDATA", &fake_appdata);

    let catalog = if a.selftest {
        None
    } else {
        match kinds::make_catalog(&scratch.join("catalog")) {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("cannot make the throwaway catalog: {e:#}");
                std::process::exit(2);
            }
        }
    };
    let photos: Option<Arc<Photos>> = if a.selftest {
        None
    } else {
        let Some(dir) = a.photos.clone() else {
            eprintln!("--photos <dir> is needed");
            std::process::exit(2);
        };
        match Photos::scan(&[dir]) {
            Ok(p) => {
                eprintln!("{} photos ({} raw); a run past the end of them wraps round", p.len(), p.raw_count());
                Some(Arc::new(p))
            }
            Err(e) => {
                eprintln!("{e:#}");
                std::process::exit(2);
            }
        }
    };
    let kinds: Vec<Box<dyn Kind>> = if a.selftest {
        vec![Box::new(FakeKind { spin: Duration::from_millis(2), fail_every: 0 })]
    } else {
        let photos = photos.clone().expect("photos are scanned unless this is the selftest");
        let wanted: Vec<String> = if a.kinds.is_empty() { kinds::all_names().iter().map(|s| s.to_string()).collect() } else { kinds::expand_kinds(&a.kinds) };
        let mut made: Vec<Box<dyn Kind>> = Vec::new();
        for name in &wanted {
            let built = kinds::build(name, &photos).or_else(|| catalog.as_ref().and_then(|c| kinds::build_catalog(name, c)));
            let Some(k) = built else {
                eprintln!("unknown kind {name}; --list names them");
                std::process::exit(2);
            };
            match k.prepare() {
                Ok(()) => made.push(k),
                Err(e) => eprintln!("skipping {name}: {e:#}"),
            }
        }
        made
    };
    if kinds.is_empty() {
        eprintln!("nothing to run");
        std::process::exit(2);
    }
    // the per-disk read probe reads from a sample of the photos (their disk) and from a file of its own in the scratch folder (that disk)
    let mut disk_files: Vec<PathBuf> = photos.as_ref().map(|p| p.sample(48, 4 << 20)).unwrap_or_default();
    if !a.selftest {
        let own = scratch.join("disk-probe.bin");
        if std::fs::write(&own, vec![0x5Au8; 64 << 20]).is_ok() {
            disk_files.push(own);
        }
    }
    let gpu_raw = photos.as_ref().and_then(|p| p.first_raw());
    let s = if a.selftest {
        Settings { runs: 2, items: 30, baseline: Duration::from_secs(1), build_cmd: None, red_cmd: None, out_dir: out_dir.clone(), working_path: scratch.clone(), catalog: None, priority: storylight_costharness::cli::Priority::Normal, disk_files: Vec::new(), gpu_raw: None, warmup: Duration::from_millis(200), run_offset: 0 }
    } else {
        Settings {
            runs: a.runs,
            items: a.items,
            baseline: Duration::from_secs(a.baseline_secs),
            build_cmd: a.build_cmd.clone(),
            red_cmd: a.red_cmd.clone(),
            out_dir: out_dir.clone(),
            working_path: scratch.clone(),
            catalog: catalog.clone(),
            priority: a.priority,
            disk_files,
            gpu_raw,
            warmup: Duration::from_secs(15),
            run_offset: a.run_offset,
        }
    };
    storylight_costharness::probe::set_frames_above_normal(a.frame_above_normal);
    storylight_costharness::runner::NORMAL_WORKERS.store(a.normal_workers, std::sync::atomic::Ordering::Relaxed);
    std::env::set_var("STORYLIGHT_BURN_STATE", out_dir.join("burner-state.txt"));
    match run_all(&kinds, &s) {
        Ok(_) => {
            // the harness process's own throttling state at start and now (the burner child opts out the same way, in its own process)
            let show = |s: Option<storylight_costharness::eco::ProcState>| s.map_or("unreadable".to_string(), |s| format!("priority class 0x{:X}, throttling control {} state {}, throttled {}", s.priority_class, s.control, s.state, s.throttled()));
            let _ = std::fs::write(out_dir.join("process-state.txt"), format!("at start (before the opt-out): {}\nafter the opt-out: {}\npowershell.exe processes at start: {} (background wait loops of other sessions show here), at end: {}\n", show(eco_before), show(storylight_costharness::eco::read()), powershells_at_start, storylight_costharness::eco::process_count("powershell.exe")));
            println!("results: {}", out_dir.display())
        }
        Err(e) => {
            eprintln!("failed: {e:#}");
            std::process::exit(1);
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
