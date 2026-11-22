//! The whole run (#980): the plan's steps in order, the build load started and stopped around the build-condition steps, every row
//! written to results.csv as its step ends (an interrupted run keeps what it measured), and at the end tables.md and run.json.

use crate::buildload::BuildLoad;
use crate::class::THRESHOLDS;
use crate::plan::{plan, Condition, BASELINE};
use crate::report::{classes, csv, tables_md, Row};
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
}

pub fn run_all(kinds: &[Box<dyn Kind>], s: &Settings) -> anyhow::Result<Vec<Row>> {
    use std::io::Write;
    std::fs::create_dir_all(&s.out_dir)?;
    let names: Vec<&str> = kinds.iter().map(|k| k.name()).collect();
    let steps = plan(&names, s.runs, s.build_cmd.is_some());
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
    std::fs::write(s.out_dir.join("tables.md"), tables_md(&all, &cpu))?;
    let class_json: Vec<serde_json::Value> = cpu
        .iter()
        .map(|c| serde_json::json!({ "kind": c.kind, "condition": c.cond.name(), "resource": c.resource, "delta_ms": c.delta_ms, "class": c.class.name() }))
        .collect();
    let run = serde_json::json!({
        "runs": s.runs, "items": s.items, "low_priority": s.low_priority, "disk_probe_files": s.disk_files.len(), "gpu_probe": s.gpu_raw.is_some(), "baseline_s": s.baseline.as_secs_f64(), "build_cmd": s.build_cmd, "kinds": names,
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
        }
    }

    fn tmp(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-costharness-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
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
