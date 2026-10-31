//! The three cache sweeps that run once per launch (#499): the thumbnail cache (#91), the analysis and signature records (#50) and the rendered
//! pictures of full-view and the preview-view (#605). Each only deletes our own disposable cache, so each is an `Io` chore that writes no
//! catalog and no photo (`writes_disk: false`): a task of its own in the Tasks panel, held at the health gate like every other chore, and run
//! on a thread of its own at the lowest OS priority with background I/O. Before this they were plain threads at normal priority, while their
//! comment called them low-priority.

use crate::tasks::{Class, Resource, Spec};

/// One sweep: what the Tasks panel calls it, and the work (how many files went, how many bytes were freed).
struct Sweep {
    kind: &'static str,
    label: &'static str,
    work: Box<dyn FnOnce() -> (usize, u64) + Send>,
}

/// Start the three sweeps as chores behind the real health gate. Returns their task ids.
pub fn start() -> Vec<u64> {
    // Nothing written from here on is taken by the rendered-picture sweep, however late its chore runs (see `rendered::sweep_now`).
    let launched = std::time::SystemTime::now();
    let sweeps = vec![
        Sweep {
            kind: "thumb-sweep",
            label: "Trimming the thumbnail cache",
            work: Box::new(|| {
                let (n, bytes) = storylight_ingest::thumb_cache_sweep(storylight_ingest::THUMB_CACHE_MAX_BYTES);
                if n > 0 {
                    crate::applog::sys(&format!("thumbnail cache swept: {n} file(s), {} MB freed", bytes / (1024 * 1024)));
                }
                (n, bytes)
            }),
        },
        Sweep {
            kind: "record-sweep",
            label: "Trimming the analysis records",
            work: Box::new(|| {
                let (n, bytes) = storylight_library::sweep_record_caches();
                if n > 0 {
                    crate::applog::sys(&format!("record caches swept: {n} file(s), {} MB freed", bytes / (1024 * 1024)));
                }
                (n, bytes)
            }),
        },
        Sweep {
            kind: "rendered-sweep",
            label: "Trimming the rendered pictures",
            work: Box::new(move || crate::rendered::sweep_now(storylight_ingest::rendered::RENDERED_MAX_BYTES, launched)),
        },
    ];
    sweeps
        .into_iter()
        .map(|s| {
            let gate = |task| crate::tasks::throttle_for_item(Resource::Io, task, false);
            run_as_chore(s, gate)
        })
        .collect()
}

/// One sweep as a chore, waiting at `gate` (the health gate; a test passes one it holds) before it runs.
fn run_as_chore(s: Sweep, gate: impl FnOnce(u64) + Send + 'static) -> u64 {
    let spec = Spec { kind: s.kind, label: s.label.into(), resource: Resource::Io, class: Class::Chore, total: 1, writes_disk: false };
    let work = s.work;
    crate::tasks::spawn_job_task_gated(spec, gate, move |task| {
        let (n, bytes) = crate::ingest_cmds::on_lowest_priority_thread(work);
        crate::tasks::progress(task, 1);
        Ok(format!("{n} files, {} MB freed", bytes / (1024 * 1024)))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    fn info(id: u64) -> crate::tasks::TaskInfo {
        crate::tasks::list().into_iter().find(|t| t.id == id).expect("the task is listed")
    }

    fn show(t: &crate::tasks::TaskInfo) -> String {
        format!("{} {:?} {:?} {} {}", t.kind, t.resource, t.class, t.state, t.detail)
    }

    fn wait_until(what: &str, f: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !f() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// #499: a launch sweep is a chore in the task system (Io, writes nothing, listed by its kind), it does not run while its health gate
    /// is held, and it runs once the gate opens and ends done with what it freed.
    #[test]
    fn a_launch_sweep_is_an_io_chore_that_waits_at_a_held_gate() {
        let (open, held) = mpsc::channel::<()>();
        let (ran_tx, ran) = mpsc::channel::<()>();
        let sweep = Sweep {
            kind: "test-sweep",
            label: "Trimming a test cache",
            work: Box::new(move || {
                ran_tx.send(()).unwrap();
                (3, 5 * 1024 * 1024)
            }),
        };
        let id = run_as_chore(sweep, move |_task| {
            held.recv().unwrap(); // the gate is held shut until the test opens it
        });
        let t = info(id);
        assert_eq!((t.kind.as_str(), t.resource, t.class, t.state.as_str()), ("test-sweep", Resource::Io, Class::Chore, "running"), "{}", show(&t));
        assert_eq!(t.label, "Trimming a test cache");
        assert!(ran.recv_timeout(Duration::from_millis(300)).is_err(), "held at the gate: the sweep has not run");
        assert_eq!(info(id).state, "running");
        open.send(()).unwrap();
        ran.recv_timeout(Duration::from_secs(10)).expect("the gate opened: the sweep ran");
        wait_until("the sweep did not end", || info(id).state != "running");
        let t = info(id);
        assert_eq!((t.state.as_str(), t.detail.as_str()), ("done", "3 files, 5 MB freed"), "{}", show(&t));
    }

    /// The three real sweeps are registered as chores of Io under their own names, none of which writes the catalog or a photo; with the
    /// real gate (no health sample in a test: not throttled) they run and end.
    #[test]
    fn the_three_launch_sweeps_register_as_chores() {
        let _cache = storylight_ingest::localdata::redirect_local_data(std::env::temp_dir().join(format!("sl-launch-sweeps-{}", std::process::id())));
        let ids = start();
        assert_eq!(ids.len(), 3);
        let mut kinds: Vec<String> = ids.iter().map(|id| info(*id).kind).collect();
        kinds.sort();
        assert_eq!(kinds, vec!["record-sweep", "rendered-sweep", "thumb-sweep"]);
        for id in &ids {
            let t = info(*id);
            assert_eq!((t.resource, t.class), (Resource::Io, Class::Chore), "{}", show(&t));
        }
        wait_until("a sweep did not end", || ids.iter().all(|id| info(*id).state != "running"));
        assert!(ids.iter().all(|id| info(*id).state == "done"), "{:?}", ids.iter().map(|id| show(&info(*id))).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(std::env::temp_dir().join(format!("sl-launch-sweeps-{}", std::process::id())));
    }
}
