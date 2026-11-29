//! One step of the plan: run a kind's items on its workers while the probes watch, and turn what they saw into rows (#980).

use crate::catprobe::CatalogProbe;
use crate::diskprobe::DiskProbe;
use crate::gpuprobe::GpuFrameProbe;
use crate::plan::Step;
use crate::probe::{FrameProbe, FRAME_PERIOD, FRAME_WORK};
use crate::report::Row;
use crate::sampler::{summary_rows, Sampler};
use crate::stats::summarize;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// One kind of background work. `run_item` is told which item of the whole photo list to do (the step's slice and the item's place in it
/// make one number), so every run reads photos no other run read.
pub trait Kind: Sync {
    fn name(&self) -> &'static str;
    /// How many items run at once: what the app runs this kind with.
    fn workers(&self) -> usize;
    /// Whether this kind can run at all here (a model file, a raw among the photos); the harness leaves out one that says no.
    fn prepare(&self) -> anyhow::Result<()> {
        Ok(())
    }
    /// The most items a run of this kind takes, when 1,000 of them would take hours (a GPU fill takes seconds an item).
    fn max_items(&self) -> Option<usize> {
        None
    }
    fn run_item(&self, global_index: usize) -> anyhow::Result<()>;
}

/// What a step needs besides the kind.
#[derive(Clone)]
pub struct StepConfig {
    pub items: usize,
    /// How long a baseline (probe-only) run lasts.
    pub baseline: Duration,
    pub working_path: std::path::PathBuf,
    /// The throwaway catalog, when this run has one: the catalog read probe runs against it beside the frame probe.
    pub catalog: Option<std::sync::Arc<storylight_catalog::Catalog>>,
    /// Run the kinds' workers at the priority the app's chore pool runs at (the lowest), which is how the app does its background work.
    pub priority: crate::cli::Priority,
    /// Files the per-disk read probe reads small blocks from (their drives are the disks it reports); none, no disk probe.
    pub disk_files: Vec<std::path::PathBuf>,
    /// A raw for the reference Develop frame on the GPU; none, no GPU frame probe.
    pub gpu_raw: Option<std::path::PathBuf>,
}

/// How many finished items the "time to the first N" rows count: JW's "first thumbnails within one or two seconds" is about a screenful.
pub const FIRST_N: usize = 48;

/// When the `n`th item finished, in seconds from the step's start (items finish out of order across workers); None when fewer finished.
pub fn time_to_nth(finish_s: &[f64], n: usize) -> Option<f64> {
    let mut v: Vec<f64> = finish_s.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    v.get(n.checked_sub(1)?).copied()
}

/// Run `step` (a kind's, or the baseline when `kind` is None) and return its rows: the item times, the probe's frame times and the
/// resource readings, all taken at the same time.
/// Whether storylight.exe is running (JW's own app: a step it overlaps is contaminated and is rerun). Read-only: lists processes, touches none.
pub fn storylight_running() -> bool {
    std::process::Command::new("tasklist")
        .args(["/FI", "IMAGENAME eq storylight.exe", "/NH"])
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase().contains("storylight.exe"))
        .unwrap_or(false)
}

pub fn run_step(kind: Option<&dyn Kind>, step: &Step, cfg: &StepConfig) -> Vec<Row> {
    let sampler = Sampler::start(cfg.working_path.clone(), Duration::from_millis(250));
    let probe = FrameProbe::start(FRAME_PERIOD, FRAME_WORK);
    let cat_probe = cfg.catalog.clone().map(|c| CatalogProbe::start(c, Duration::from_millis(5)));
    let disk_probe = (!cfg.disk_files.is_empty()).then(|| DiskProbe::start(cfg.disk_files.clone(), Duration::from_millis(40)));
    let gpu_probe = cfg.gpu_raw.clone().and_then(|raw| match GpuFrameProbe::start(raw, FRAME_PERIOD) {
        Ok(p) => Some(p),
        Err(e) => {
            eprintln!("no GPU frame probe: {e}");
            None
        }
    });
    let app_at_start = storylight_running();
    let began = Instant::now();
    let (item_ms, errors, finish_s) = match kind {
        Some(k) => run_items(k, step.slice, k.max_items().map_or(cfg.items, |m| cfg.items.min(m)), cfg.priority),
        None => {
            std::thread::sleep(cfg.baseline);
            (Vec::new(), 0, Vec::new())
        }
    };
    let wall = began.elapsed().as_secs_f64();
    let frames = probe.stop();
    let cat_reads = cat_probe.map(|p| p.stop());
    let disk_reads = disk_probe.map(|p| p.stop());
    let gpu_frames = gpu_probe.map(|p| p.stop());
    let resources = sampler.stop();

    let app_ran = app_at_start || storylight_running();
    let mut rows = Vec::new();
    let mut put = |metric: &str, value: f64| rows.push(Row { kind: step.kind.clone(), cond: step.cond, run: step.run, metric: metric.to_string(), value });
    if kind.is_some() {
        put("items", item_ms.len() as f64);
        put("errors", errors as f64);
        put("wall_s", wall);
        put("items_per_s", item_ms.len() as f64 / wall.max(1e-9));
        if let Some(t) = time_to_nth(&finish_s, FIRST_N) {
            put(&format!("first_{FIRST_N}_s"), t);
        }
        if let Some(s) = summarize(&item_ms) {
            put("item_p50_ms", s.p50);
            put("item_p90_ms", s.p90);
            put("item_p99_ms", s.p99);
            put("item_max_ms", s.max);
        }
    }
    put("storylight_running", if app_ran { 1.0 } else { 0.0 });
    put("frame_n", frames.len() as f64);
    if let Some(s) = summarize(&frames) {
        put("frame_p50_ms", s.p50);
        put("frame_p90_ms", s.p90);
        put("frame_p99_ms", s.p99);
        put("frame_max_ms", s.max);
    }
    for (drive, reads) in disk_reads.iter().flatten() {
        put(&format!("disk_read_n[{drive}]"), reads.len() as f64);
        if let Some(s) = summarize(reads) {
            put(&format!("disk_read_p50_ms[{drive}]"), s.p50);
            put(&format!("disk_read_p99_ms[{drive}]"), s.p99);
            put(&format!("disk_read_max_ms[{drive}]"), s.max);
        }
    }
    if let Some(frames) = &gpu_frames {
        put("gpu_frame_n", frames.len() as f64);
        if let Some(s) = summarize(frames) {
            put("gpu_frame_p50_ms", s.p50);
            put("gpu_frame_p99_ms", s.p99);
            put("gpu_frame_max_ms", s.max);
        }
    }
    if let Some(reads) = &cat_reads {
        put("catalog_n", reads.len() as f64);
        if let Some(s) = summarize(reads) {
            put("catalog_p50_ms", s.p50);
            put("catalog_p99_ms", s.p99);
            put("catalog_max_ms", s.max);
        }
    }
    for (m, v) in summary_rows(&resources) {
        put(&m, v);
    }
    rows
}

/// Run `items` items of `slice` on the kind's workers; the items' own times, and how many failed.
/// How many of a kind's workers stay at normal priority whatever `--priority` says (`--normal-workers`, #1002): the first N to start. The Tech Lead's
/// "workers at normal" test: 1, 2 or 5 at normal and the rest at the lowest.
pub static NORMAL_WORKERS: AtomicUsize = AtomicUsize::new(0);

/// The priority worker number `w` (0-based, in the order they start) runs at.
pub fn priority_of_worker(w: usize, normal_workers: usize, priority: crate::cli::Priority) -> crate::cli::Priority {
    if w < normal_workers {
        crate::cli::Priority::Normal
    } else {
        priority
    }
}

fn run_items(kind: &dyn Kind, slice: usize, items: usize, priority: crate::cli::Priority) -> (Vec<f64>, usize, Vec<f64>) {
    let began = Instant::now();
    let finished = Mutex::new(Vec::with_capacity(items));
    let next = AtomicUsize::new(0);
    let errors = AtomicUsize::new(0);
    let times = Mutex::new(Vec::with_capacity(items));
    let started = AtomicUsize::new(0);
    std::thread::scope(|scope| {
        for _ in 0..kind.workers().max(1) {
            scope.spawn(|| {
                let w = started.fetch_add(1, Relaxed);
                match priority_of_worker(w, NORMAL_WORKERS.load(Relaxed), priority) {
                    crate::cli::Priority::Lowest => storylight_library::lowest_current_thread_priority(),
                    crate::cli::Priority::BelowNormal => storylight_pipeline::lower_current_thread_priority(),
                    crate::cli::Priority::Normal => {}
                }
                let mut mine = Vec::new();
                loop {
                    let i = next.fetch_add(1, Relaxed);
                    if i >= items {
                        break;
                    }
                    let t = Instant::now();
                    let r = kind.run_item(slice * items + i);
                    mine.push(t.elapsed().as_secs_f64() * 1000.0);
                    finished.lock().unwrap().push(began.elapsed().as_secs_f64());
                    if let Err(e) = r {
                        if errors.fetch_add(1, Relaxed) == 0 {
                            eprintln!("{}: first failure (item {}): {e:#}", kind.name(), slice * items + i);
                        }
                    }
                }
                times.lock().unwrap().extend(mine);
            });
        }
    });
    (times.into_inner().unwrap(), errors.into_inner(), finished.into_inner().unwrap())
}

/// A kind that spins for a set time per item: for the harness's own tests and `--selftest`.
pub struct FakeKind {
    pub spin: Duration,
    pub fail_every: usize,
}

impl Kind for FakeKind {
    fn name(&self) -> &'static str {
        "fake"
    }
    fn workers(&self) -> usize {
        2
    }
    fn run_item(&self, i: usize) -> anyhow::Result<()> {
        let t = std::time::Instant::now();
        while t.elapsed() < self.spin {
            std::hint::black_box(i);
        }
        if self.fail_every > 0 && i % self.fail_every == self.fail_every - 1 {
            anyhow::bail!("fake failure of item {i}");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::plan::{Condition, BASELINE};

    #[cfg(windows)]
    #[test]
    fn workers_run_at_the_chore_pools_priority_when_asked_and_at_normal_when_not() {
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
        struct Prio(Mutex<Vec<i32>>);
        impl Kind for Prio {
            fn name(&self) -> &'static str {
                "prio"
            }
            fn workers(&self) -> usize {
                2
            }
            fn run_item(&self, _: usize) -> anyhow::Result<()> {
                self.0.lock().unwrap().push(unsafe { GetThreadPriority(GetCurrentThread()) });
                Ok(())
            }
        }
        let k = Prio(Mutex::new(Vec::new()));
        run_items(&k, 0, 20, crate::cli::Priority::Lowest);
        assert_eq!(k.0.lock().unwrap().len(), 20);
        assert!(k.0.lock().unwrap().iter().all(|p| *p <= -2), "lowest: {:?}", k.0.lock().unwrap());
        let n = Prio(Mutex::new(Vec::new()));
        run_items(&n, 0, 20, crate::cli::Priority::Normal);
        assert!(n.0.lock().unwrap().iter().all(|p| *p == 0), "normal: {:?}", n.0.lock().unwrap());
    }

    #[test]
    fn the_first_n_workers_stay_at_normal_and_the_rest_take_the_priority() {
        use crate::cli::Priority::*;
        let got: Vec<_> = (0..5).map(|w| priority_of_worker(w, 2, Lowest)).collect();
        assert_eq!(got, vec![Normal, Normal, Lowest, Lowest, Lowest]);
        assert_eq!(priority_of_worker(0, 0, Lowest), Lowest, "none by default");
        assert_eq!(priority_of_worker(4, 5, BelowNormal), Normal, "all five at normal");
    }

    #[test]
    #[ignore = "times short windows: flakes when the machine is busy; run with --ignored on a quiet one"]
    fn a_step_with_files_for_the_disk_probe_adds_per_drive_read_rows() {
        let f = std::env::temp_dir().join(format!("sl-costharness-runner-disk-{}.bin", std::process::id()));
        std::fs::write(&f, vec![1u8; 4 * 1024 * 1024]).unwrap();
        let mut c = cfg(10);
        c.disk_files = vec![f.clone()];
        c.baseline = Duration::from_millis(600);
        let step = Step { kind: BASELINE.into(), cond: Condition::Idle, run: 0, slice: 0 };
        let rows = run_step(None, &step, &c);
        let drive = crate::diskprobe::drive_of(&f);
        assert!(get(&rows, &format!("disk_read_n[{drive}]")).unwrap_or(0.0) >= 5.0);
        assert!(get(&rows, &format!("disk_read_p99_ms[{drive}]")).is_some());
        assert!(run_step(None, &step, &cfg(10)).iter().all(|r| !r.metric.starts_with("disk_read")));
        let _ = std::fs::remove_file(&f);
    }

    #[test]
    #[ignore = "times short windows: flakes when the machine is busy; run with --ignored on a quiet one"]
    fn a_step_with_a_catalog_adds_the_catalog_read_rows() {
        let dir = std::env::temp_dir().join(format!("sl-costharness-runner-cat-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut c = cfg(10);
        c.catalog = Some(std::sync::Arc::new(storylight_catalog::Catalog::open_at(&dir.join("t.slcat"), None).unwrap().0));
        c.baseline = Duration::from_millis(400);
        let step = Step { kind: BASELINE.into(), cond: Condition::Idle, run: 0, slice: 0 };
        let rows = run_step(None, &step, &c);
        let get = |m: &str| rows.iter().find(|r| r.metric == m).map(|r| r.value);
        assert!(get("catalog_n").unwrap_or(0.0) >= 10.0, "{:?}", get("catalog_n"));
        assert!(get("catalog_p99_ms").is_some() && get("catalog_max_ms").is_some());
        let none = run_step(None, &step, &cfg(10));
        assert!(none.iter().all(|r| !r.metric.starts_with("catalog")), "no catalog, no catalog rows");
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn cfg(items: usize) -> StepConfig {
        StepConfig { items, baseline: Duration::from_millis(300), working_path: std::env::temp_dir(), catalog: None, priority: crate::cli::Priority::Normal, disk_files: Vec::new(), gpu_raw: None }
    }

    fn get(rows: &[Row], m: &str) -> Option<f64> {
        rows.iter().find(|r| r.metric == m).map(|r| r.value)
    }

    #[test]
    #[ignore = "times short windows: flakes when the machine is busy; run with --ignored on a quiet one"]
    fn a_kinds_step_reports_its_items_the_probe_and_the_resources() {
        let k = FakeKind { spin: Duration::from_millis(2), fail_every: 0 };
        let step = Step { kind: "fake".into(), cond: Condition::Idle, run: 3, slice: 1 };
        let rows = run_step(Some(&k), &step, &cfg(60));
        assert!(rows.iter().all(|r| r.kind == "fake" && r.cond == Condition::Idle && r.run == 3));
        for m in ["item_p50_ms", "item_p90_ms", "item_p99_ms", "item_max_ms", "items", "errors", "wall_s", "items_per_s", "frame_p50_ms", "frame_p99_ms", "frame_n"] {
            assert!(get(&rows, m).is_some(), "{m} is reported");
        }
        assert_eq!(get(&rows, "items"), Some(60.0));
        assert_eq!(get(&rows, "errors"), Some(0.0));
        let p50 = get(&rows, "item_p50_ms").unwrap();
        assert!((1.5..30.0).contains(&p50), "an item spins 2 ms, got {p50}");
        assert!(get(&rows, "cpu_busy_mean_pct").is_some());
    }

    #[test]
    fn a_kind_that_caps_its_items_runs_no_more_than_that() {
        struct Capped;
        impl Kind for Capped {
            fn name(&self) -> &'static str {
                "capped"
            }
            fn workers(&self) -> usize {
                1
            }
            fn max_items(&self) -> Option<usize> {
                Some(7)
            }
            fn run_item(&self, _: usize) -> anyhow::Result<()> {
                Ok(())
            }
        }
        let step = Step { kind: "capped".into(), cond: Condition::Idle, run: 0, slice: 0 };
        assert_eq!(get(&run_step(Some(&Capped), &step, &cfg(60)), "items"), Some(7.0));
        assert_eq!(get(&run_step(Some(&Capped), &step, &cfg(5)), "items"), Some(5.0), "a smaller ask is kept");
    }

    #[test]
    fn the_time_to_the_nth_item_is_the_nth_finish_whatever_order_they_were_reported_in() {
        assert_eq!(time_to_nth(&[0.5, 0.1, 0.3], 1), Some(0.1));
        assert_eq!(time_to_nth(&[0.5, 0.1, 0.3], 3), Some(0.5));
        assert_eq!(time_to_nth(&[0.5, 0.1, 0.3], 4), None, "fewer than n finished");
        assert_eq!(time_to_nth(&[], 1), None);
        assert_eq!(time_to_nth(&[1.0], 0), None, "there is no zeroth");
    }

    #[test]
    fn a_step_reports_the_time_to_the_first_48_only_when_that_many_finished() {
        let k = FakeKind { spin: Duration::from_micros(200), fail_every: 0 };
        let step = Step { kind: "fake".into(), cond: Condition::Idle, run: 0, slice: 0 };
        let rows = run_step(Some(&k), &step, &cfg(60));
        let (first, wall) = (get(&rows, "first_48_s"), get(&rows, "wall_s").unwrap());
        assert!(first.is_some_and(|f| f > 0.0 && f <= wall), "first 48 at {first:?} of {wall}");
        assert!(get(&run_step(Some(&k), &step, &cfg(30)), "first_48_s").is_none(), "30 items never reach 48");
    }

    #[test]
    fn a_failing_item_is_counted_not_fatal() {
        let k = FakeKind { spin: Duration::from_millis(1), fail_every: 10 };
        let step = Step { kind: "fake".into(), cond: Condition::Idle, run: 0, slice: 0 };
        let rows = run_step(Some(&k), &step, &cfg(50));
        assert_eq!(get(&rows, "errors"), Some(5.0));
        assert_eq!(get(&rows, "items"), Some(50.0));
    }

    #[test]
    fn the_baseline_runs_the_probes_alone_for_its_time_and_has_no_item_rows() {
        let step = Step { kind: BASELINE.into(), cond: Condition::Build, run: 1, slice: 3 };
        let t = std::time::Instant::now();
        let rows = run_step(None, &step, &cfg(0));
        assert!(t.elapsed() >= Duration::from_millis(280));
        assert!(rows.iter().all(|r| r.kind == BASELINE && r.cond == Condition::Build));
        assert!(get(&rows, "frame_p99_ms").is_some());
        assert!(get(&rows, "item_p50_ms").is_none());
        assert!(get(&rows, "frame_n").unwrap() > 5.0);
    }

    #[test]
    fn the_items_are_numbered_by_slice_so_runs_do_not_share_photos() {
        use std::sync::Mutex;
        struct Seen(Mutex<Vec<usize>>);
        impl Kind for Seen {
            fn name(&self) -> &'static str {
                "seen"
            }
            fn workers(&self) -> usize {
                3
            }
            fn run_item(&self, i: usize) -> anyhow::Result<()> {
                self.0.lock().unwrap().push(i);
                Ok(())
            }
        }
        let k = Seen(Mutex::new(Vec::new()));
        let step = Step { kind: "seen".into(), cond: Condition::Idle, run: 0, slice: 2 };
        run_step(Some(&k), &step, &cfg(10));
        let mut got = k.0.lock().unwrap().clone();
        got.sort();
        assert_eq!(got, (20..30).collect::<Vec<_>>(), "slice 2 of 10 items is items 20..30, each once");
    }
}
