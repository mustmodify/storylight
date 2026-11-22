//! The cost harness's command line (#980). Usage: `cost_harness --help`, and docs/cost-harness.md.

use std::path::PathBuf;
use std::time::Duration;
use storylight_costharness::cli::{parse, USAGE};
use storylight_costharness::guard::{check_writable, real_roots};
use storylight_costharness::harness::{run_all, Settings};
use storylight_costharness::runner::{FakeKind, Kind};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let a = match parse(&args) {
        Ok(a) => a,
        Err(e) => {
            eprintln!("{e}");
            std::process::exit(if e == USAGE { 0 } else { 2 });
        }
    };
    let all_names = ["fake"];
    if a.list {
        for n in all_names {
            println!("{n}");
        }
        return;
    }
    // where it writes: the dated results folder and its own scratch. Refused, before anything runs, if either is the real AppData folder
    // or holds it (the real roots are read BEFORE the environment is pointed away from them).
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

    let wanted: Vec<String> = if a.selftest { vec!["fake".into()] } else { a.kinds.clone() };
    let unknown: Vec<&String> = wanted.iter().filter(|k| !all_names.contains(&k.as_str())).collect();
    if !unknown.is_empty() {
        eprintln!("unknown kind(s) {unknown:?}; --list names them");
        std::process::exit(2);
    }
    let kinds: Vec<Box<dyn Kind>> = vec![Box::new(FakeKind { spin: Duration::from_millis(2), fail_every: 0 })];
    let kinds: Vec<Box<dyn Kind>> = if wanted.is_empty() { kinds } else { kinds.into_iter().filter(|k| wanted.iter().any(|w| w == k.name())).collect() };
    if !a.selftest && kinds.iter().any(|k| k.name() != "fake") && a.photos.is_none() {
        eprintln!("--photos <dir> is needed for these kinds");
        std::process::exit(2);
    }
    let s = if a.selftest {
        Settings { runs: 2, items: 30, baseline: Duration::from_secs(1), build_cmd: None, out_dir: out_dir.clone(), working_path: scratch.clone(), warmup: Duration::from_millis(200) }
    } else {
        Settings {
            runs: a.runs,
            items: a.items,
            baseline: Duration::from_secs(a.baseline_secs),
            build_cmd: a.build_cmd.clone(),
            out_dir: out_dir.clone(),
            working_path: scratch.clone(),
            warmup: Duration::from_secs(15),
        }
    };
    match run_all(&kinds, &s) {
        Ok(_) => println!("results: {}", out_dir.display()),
        Err(e) => {
            eprintln!("failed: {e:#}");
            std::process::exit(1);
        }
    }
    let _ = std::fs::remove_dir_all(&scratch);
}
