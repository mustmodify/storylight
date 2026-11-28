//! The whole run (#980): the plan's steps in order, the build load started and stopped around the build-condition steps, every row
//! written to results.csv as its step ends (an interrupted run keeps what it measured), and at the end tables.md and run.json.

use crate::buildload::BuildLoad;
use crate::class::THRESHOLDS;
use crate::plan::{plan_from, Condition, BASELINE};
use crate::report::{classes, csv, read_csv, tables_md, Row};
use crate::runner::{run_step, Kind, StepConfig};
use std::path::PathBuf;
use std::time::Duration;

#[derive(Clone)]
pub struct Settings {
    pub runs: usize,
    pub items: usize,
    pub baseline: Duration,
    pub build_cmd: Option<String>,
    /// The folder the three result files go in (made if it is not there).
    pub out_dir: PathBuf,
    pub working_path: PathBuf,
    /// The throwaway catalog the catalog kinds write to and the catalog read probe reads.
    pub catalog: Option<std::sync::Arc<storylight_catalog::Catalog>>,
    pub low_priority: bool,
    pub disk_files: Vec<PathBuf>,
    pub gpu_raw: Option<PathBuf>,
    /// How long the build runs before the first build-condition step is measured.
    pub warmup: Duration,
    /// The first run's number (a later chunk of one long measurement).
    pub run_offset: usize,
}

/// Merge the results of several chunks of one measurement (result folders, each with its results.csv) into one folder: the rows together, one
/// tables.md that lists each chunk's start so mixed times are visible, one run.json with the classes of the whole. Returns the merged rows.
pub fn merge(dirs: &[PathBuf], out: &std::path::Path) -> anyhow::Result<Vec<Row>> {
    use std::fmt::Write as _;
    std::fs::create_dir_all(out)?;
    let mut all = Vec::new();
    let mut chunks = String::new();
    let mut from = Vec::new();
    for d in dirs {
        let rows = read_csv(&std::fs::read_to_string(d.join("results.csv"))?);
        let name = d.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let run_json: Option<serde_json::Value> = std::fs::read_to_string(d.join("run.json")).ok().and_then(|t| serde_json::from_str(&t).ok());
        // a chunk that was stopped early has no run.json: its folder name is its start (yyyy-mm-dd-hhmm)
        let started = run_json.as_ref().and_then(|j| j["started"].as_str().map(str::to_string)).unwrap_or_else(|| name.clone());
        let mut runs: Vec<(usize, Condition)> = rows.iter().map(|r| (r.run, r.cond)).collect();
        runs.sort_by_key(|(r, c)| (*r, *c == Condition::Build));
        runs.dedup();
        let _ = writeln!(chunks, "- {name}: started {started}, {} rows, runs {}", rows.len(), runs.iter().map(|(r, c)| format!("{r}{}", if *c == Condition::Build { "b" } else { "i" })).collect::<Vec<_>>().join(" "));
        from.push(d.display().to_string());
        all.extend(rows);
    }
    std::fs::write(out.join("results.csv"), csv(&all))?;
    let cpu = classes(&all, "cpu", "frame_p99_ms", THRESHOLDS);
    std::fs::write(out.join("tables.md"), format!("Merged from {} chunks (run numbers are the chunks' own; i = idle, b = build):\n\n{chunks}\n{}", dirs.len(), tables_md(&all, &cpu)))?;
    let class_json: Vec<serde_json::Value> = cpu.iter().map(|c| serde_json::json!({ "kind": c.kind, "condition": c.cond.name(), "resource": c.resource, "delta_ms": c.delta_ms, "class": c.class.name() })).collect();
    std::fs::write(out.join("run.json"), serde_json::to_string_pretty(&serde_json::json!({ "merged_from": from, "thresholds": { "free_ms": THRESHOLDS.free_ms, "light_ms": THRESHOLDS.light_ms }, "classes": class_json }))?)?;
    Ok(all)
}

pub fn run_all(kinds: &[Box<dyn Kind>], s: &Settings) -> anyhow::Result<Vec<Row>> {
    use std::io::Write;
    std::fs::create_dir_all(&s.out_dir)?;
    let names: Vec<&str> = kinds.iter().map(|k| k.name()).collect();
    let steps = plan_from(&names, s.runs, s.run_offset, s.build_cmd.is_some());
    let started = chrono::Local::now().format("%Y-%m-%d %H:%M").to_string();
    let csv_path = s.out_dir.join("results.csv");
    std::fs::write(&csv_path, csv(&[]))?;
    let cfg = StepConfig { items: s.items, baseline: s.baseline, working_path: s.working_path.clone(), catalog: s.catalog.clone(), low_priority: s.low_priority, disk_files: s.disk_files.clone(), gpu_raw: s.gpu_raw.clone() };
    let mut all: Vec<Row> = Vec::new();
    let mut load: Option<BuildLoad> = None;
    for (n, step) in steps.iter().enumerate() {
        match (step.cond, load.is_some(), s.build_cmd.as_deref()) {
            (Condition::Build, false, Some(cmd)) => {
                eprintln!("starting the build load: {cmd}");
                load = Some(BuildLoad::start(cmd)?);
                std::thread::sleep(s.warmup);
            }
            (Condition::Idle, true, _) => {
                load.take();
                std::thread::sleep(s.warmup); // what the build left running dies down before an idle measurement
            }
            _ => {}
        }
        let kind: Option<&dyn Kind> = if step.kind == BASELINE { None } else { kinds.iter().find(|k| k.name() == step.kind).map(|k| k.as_ref()) };
        eprintln!("[{}/{}] {} {} run {}", n + 1, steps.len(), step.kind, step.cond.name(), step.run);
        let rows = run_step(kind, step, &cfg);
        // every step's rows are on disk as it ends: an interrupted run keeps what it measured
        let mut f = std::fs::OpenOptions::new().append(true).open(&csv_path)?;
        f.write_all(csv(&rows).lines().skip(1).map(|l| format!("{l}\n")).collect::<String>().as_bytes())?;
        all.extend(rows);
    }
    drop(load);

    let cpu = classes(&all, "cpu", "frame_p99_ms", THRESHOLDS);
    std::fs::write(s.out_dir.join("tables.md"), format!("Chunk started {started}, runs {}..{}.\n\n{}", s.run_offset, s.run_offset + s.runs, tables_md(&all, &cpu)))?;
    let class_json: Vec<serde_json::Value> = cpu
        .iter()
        .map(|c| serde_json::json!({ "kind": c.kind, "condition": c.cond.name(), "resource": c.resource, "delta_ms": c.delta_ms, "class": c.class.name() }))
        .collect();
    let run = serde_json::json!({
        "started": started, "run_offset": s.run_offset, "runs": s.runs, "items": s.items, "low_priority": s.low_priority, "disk_probe_files": s.disk_files.len(), "gpu_probe": s.gpu_raw.is_some(), "baseline_s": s.baseline.as_secs_f64(), "build_cmd": s.build_cmd, "kinds": names,
        "thresholds": { "free_ms": THRESHOLDS.free_ms, "light_ms": THRESHOLDS.light_ms },
        "cpus": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0), "classes": class_json,
    });
    std::fs::write(s.out_dir.join("run.json"), serde_json::to_string_pretty(&run)?)?;
    Ok(all)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::runner::FakeKind;

    fn settings(dir: &std::path::Path, build: Option<&str>) -> Settings {
        Settings {
            runs: 2,
            items: 20,
            baseline: Duration::from_millis(150),
            build_cmd: build.map(str::to_string),
            out_dir: dir.to_path_buf(),
            working_path: dir.to_path_buf(),
            catalog: None,
            low_priority: false,
            disk_files: Vec::new(),
            gpu_raw: None,
            warmup: Duration::from_millis(100),
            run_offset: 0,
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-costharness-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn chunks_merge_into_one_folder_that_says_when_each_started() {
        use crate::report::Row;
        let (a, b, out) = (tmp("merge-a"), tmp("merge-b"), tmp("merge-out"));
        let row = |kind: &str, cond: Condition, run: usize, v: f64| Row { kind: kind.into(), cond, run, metric: "frame_p99_ms".into(), value: v };
        std::fs::create_dir_all(&a).unwrap();
        std::fs::create_dir_all(&b).unwrap();
        let ra = vec![row(BASELINE, Condition::Idle, 0, 3.0), row("thumb", Condition::Idle, 0, 4.0)];
        let rb = vec![row(BASELINE, Condition::Idle, 3, 3.0), row("thumb", Condition::Idle, 3, 5.0)];
        std::fs::write(a.join("results.csv"), csv(&ra)).unwrap();
        std::fs::write(b.join("results.csv"), csv(&rb)).unwrap();
        std::fs::write(b.join("run.json"), r#"{"started":"2026-12-12 02:10"}"#).unwrap();
        let merged = merge(&[a.clone(), b.clone()], &out).unwrap();
        assert_eq!(merged.len(), 4);
        let md = std::fs::read_to_string(out.join("tables.md")).unwrap();
        assert!(md.contains("2026-12-12 02:10"), "a chunk's recorded start is listed: {md}");
        assert!(md.contains(&a.file_name().unwrap().to_string_lossy().into_owned()), "a chunk without a run.json is listed by its folder name");
        assert!(md.contains("## thumb"), "the tables are of the whole");
        assert_eq!(read_csv(&std::fs::read_to_string(out.join("results.csv")).unwrap()).len(), 4);
        assert!(out.join("run.json").exists());
        for d in [&a, &b, &out] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    #[ignore = "times short windows: flakes when the machine is busy; run with --ignored on a quiet one"]
    fn a_run_writes_the_csv_the_tables_and_the_run_file() {
        let dir = tmp("run");
        let kinds: Vec<Box<dyn Kind>> = vec![Box::new(FakeKind { spin: Duration::from_millis(1), fail_every: 0 })];
        let rows = run_all(&kinds, &settings(&dir, None)).unwrap();
        let csv = std::fs::read_to_string(dir.join("results.csv")).unwrap();
        assert!(csv.starts_with("kind,condition,run,metric,value"));
        assert!(csv.contains("fake,idle,0,item_p50_ms") && csv.contains("fake,idle,1,item_p50_ms"));
        assert!(csv.contains(&format!("{BASELINE},idle,0,frame_p99_ms")));
        assert!(!csv.contains(",build,"), "no build command, no build condition");
        assert!(rows.iter().any(|r| r.kind == "fake"));
        let md = std::fs::read_to_string(dir.join("tables.md")).unwrap();
        assert!(md.contains("## fake") && md.contains("| idle |"), "{md}");
        let run: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(dir.join("run.json")).unwrap()).unwrap();
        assert_eq!(run["runs"], 2);
        assert_eq!(run["items"], 20);
        assert!(run["classes"].is_array());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "times short windows: flakes when the machine is busy; run with --ignored on a quiet one"]
    fn with_a_build_command_the_build_condition_runs_too_and_the_load_is_stopped_after() {
        let dir = tmp("build");
        let kinds: Vec<Box<dyn Kind>> = vec![Box::new(FakeKind { spin: Duration::from_millis(1), fail_every: 0 })];
        run_all(&kinds, &settings(&dir, Some("Start-Sleep -Seconds 1"))).unwrap();
        let csv = std::fs::read_to_string(dir.join("results.csv")).unwrap();
        assert!(csv.contains("fake,build,0,item_p50_ms") && csv.contains("fake,build,1,item_p50_ms"));
        assert!(csv.contains(&format!("{BASELINE},build,1,frame_p99_ms")));
        let md = std::fs::read_to_string(dir.join("tables.md")).unwrap();
        assert!(md.contains("| build |"), "{md}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
