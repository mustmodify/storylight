//! One step of the plan: run a kind's items on its workers while the probes watch, and turn what they saw into rows (#980).

use crate::catprobe::CatalogProbe;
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
}

/// Run `step` (a kind's, or the baseline when `kind` is None) and return its rows: the item times, the probe's frame times and the
/// resource readings, all taken at the same time.
pub fn run_step(kind: Option<&dyn Kind>, step: &Step, cfg: &StepConfig) -> Vec<Row> {
    let sampler = Sampler::start(cfg.working_path.clone(), Duration::from_millis(250));
    let probe = FrameProbe::start(FRAME_PERIOD, FRAME_WORK);
    let cat_probe = cfg.catalog.clone().map(|c| CatalogProbe::start(c, Duration::from_millis(5)));
    let began = Instant::now();
    let (item_ms, errors) = match kind {
        Some(k) => run_items(k, step.slice, cfg.items),
        None => {
            std::thread::sleep(cfg.baseline);
            (Vec::new(), 0)
        }
    };
    let wall = began.elapsed().as_secs_f64();
    let frames = probe.stop();
    let cat_reads = cat_probe.map(|p| p.stop());
    let resources = sampler.stop();

    let mut rows = Vec::new();
    let mut put = |metric: &str, value: f64| rows.push(Row { kind: step.kind.clone(), cond: step.cond, run: step.run, metric: metric.to_string(), value });
    if kind.is_some() {
        put("items", item_ms.len() as f64);
        put("errors", errors as f64);
        put("wall_s", wall);
        put("items_per_s", item_ms.len() as f64 / wall.max(1e-9));
        if let Some(s) = summarize(&item_ms) {
            put("item_p50_ms", s.p50);
            put("item_p90_ms", s.p90);
            put("item_p99_ms", s.p99);
            put("item_max_ms", s.max);
        }
    }
    put("frame_n", frames.len() as f64);
    if let Some(s) = summarize(&frames) {
        put("frame_p50_ms", s.p50);
        put("frame_p90_ms", s.p90);
        put("frame_p99_ms", s.p99);
        put("frame_max_ms", s.max);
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
        put(m, v);
    }
    rows
}

/// Run `items` items of `slice` on the kind's workers; the items' own times, and how many failed.
fn run_items(kind: &dyn Kind, slice: usize, items: usize) -> (Vec<f64>, usize) {
    let next = AtomicUsize::new(0);
    let errors = AtomicUsize::new(0);
    let times = Mutex::new(Vec::with_capacity(items));
    std::thread::scope(|scope| {
        for _ in 0..kind.workers().max(1) {
            scope.spawn(|| {
                let mut mine = Vec::new();
                loop {
                    let i = next.fetch_add(1, Relaxed);
                    if i >= items {
                        break;
                    }
                    let t = Instant::now();
                    let r = kind.run_item(slice * items + i);
                    mine.push(t.elapsed().as_secs_f64() * 1000.0);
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
    (times.into_inner().unwrap(), errors.into_inner())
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

    #[test]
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
        StepConfig { items, baseline: Duration::from_millis(300), working_path: std::env::temp_dir(), catalog: None }
    }

    fn get(rows: &[Row], m: &str) -> Option<f64> {
        rows.iter().find(|r| r.metric == m).map(|r| r.value)
    }

    #[test]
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
