//! The one way the app starts a thread of its own (#983 D2b): `spawn_named(name, kind, prio, f)`.
//!
//! Every thread says what it IS where it starts, so the facts live at the call site and no hand-kept table can drift from the code
//! (`docs/design/thread-table.md` is the draft this replaces). `kind` is one of three things: a §11 place (a thread that is one piece
//! of work: sweeps, rollup, resume, held-purge), `Infrastructure` (how the app runs: never gated) or `Worker` (a thread that takes
//! ranked items: sl-work, the decode threads, render-fill, the deep worker; the helper never gates it as a whole, its items are gated
//! one at a time by the place function and the ranked gates). `prio` is the OS priority the thread sets for itself, by the same
//! functions the code called before, so moving a thread onto the helper changes no behaviour. D2b-1 gates nothing.

use std::io;
use std::thread::JoinHandle;
use storylight_metrics::place::Place;

/// What a thread is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// One piece of work, standing at this §11 place.
    Place(Place),
    /// How the app runs; never gated.
    Infrastructure,
    /// Takes ranked items; never gated as a whole.
    Worker,
}

impl Kind {
    /// Whether the helper may hold the thread as a whole (on the splash, on the band) by its place. Only a thread that IS one piece of work.
    pub fn gated_as_a_whole(self) -> bool {
        matches!(self, Kind::Place(_))
    }
}

/// The OS priority the thread sets for itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prio {
    Normal,
    /// `storylight_pipeline::lower_current_thread_priority`.
    Lower,
    /// `storylight_library::lowest_current_thread_priority`.
    Lowest,
}

fn apply(prio: Prio) {
    match prio {
        Prio::Normal => {}
        Prio::Lower => storylight_pipeline::lower_current_thread_priority(),
        Prio::Lowest => storylight_library::lowest_current_thread_priority(),
    }
}

/// Start a named thread of the app. The priority is set first, on the new thread, then `f` runs.
pub fn spawn_named(name: &str, kind: Kind, prio: Prio, f: impl FnOnce() + Send + 'static) -> io::Result<JoinHandle<()>> {
    let _ = kind; // D2b-1: recorded at the call site, gates nothing yet
    std::thread::Builder::new().name(name.into()).spawn(move || {
        apply(prio);
        f()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_gets_its_name_and_runs_its_work() {
        let (tx, rx) = std::sync::mpsc::channel();
        spawn_named("spawn-test", Kind::Infrastructure, Prio::Normal, move || {
            tx.send(std::thread::current().name().map(String::from)).unwrap();
        })
        .unwrap();
        assert_eq!(rx.recv().unwrap().as_deref(), Some("spawn-test"));
    }

    /// Only a thread that is one piece of work may be held as a whole; a Worker takes ranked items and never is.
    #[test]
    fn only_a_place_is_gated_as_a_whole_never_a_worker_or_infrastructure() {
        assert!(Kind::Place(Place::Upkeep).gated_as_a_whole());
        assert!(!Kind::Worker.gated_as_a_whole());
        assert!(!Kind::Infrastructure.gated_as_a_whole());
    }

    /// The source of a file with its test modules cut out (brace-matched), so a raw thread start inside a test does not count.
    fn without_test_modules(src: &str) -> String {
        let mut out = String::new();
        let mut rest = src;
        while let Some(at) = rest.find("#[cfg(test)]") {
            out.push_str(&rest[..at]);
            let after = &rest[at..];
            let Some(open) = after.find('{') else { return out };
            let (mut depth, mut end) = (0i32, after.len());
            for (i, c) in after[open..].char_indices() {
                match c {
                    '{' => depth += 1,
                    '}' => {
                        depth -= 1;
                        if depth == 0 {
                            end = open + i + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            rest = &after[end..];
        }
        out.push_str(rest);
        out
    }

    /// Files of the app that still start threads directly: each is on its way to `spawn_named` (D2b-2 on), and the list only shrinks.
    /// A thread started anywhere else fails this test.
    const NOT_YET_MIGRATED: &[&str] = &[
        "applog.rs",
        "bus_bridge.rs",
        "decodes.rs",
        "deep_worker.rs",
        "exif_queue.rs",
        "export.rs",
        "fill.rs",
        "health.rs",
        "library_cmds.rs",
        "main.rs",
        "mcp.rs",
        "pause.rs",
        "process_lock.rs",
        "render.rs",
        "rollup.rs",
        "splash.rs",
        "tag_index.rs",
        "tasks.rs",
        "timing.rs",
        "work.rs",
    ];

    /// D2b's guard: no raw `thread::spawn` or `thread::Builder` in the app's non-test code outside `NOT_YET_MIGRATED` (and spawn.rs itself).
    #[test]
    fn no_raw_thread_start_outside_the_list_of_files_not_yet_migrated() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let mut offenders = Vec::new();
        let mut stack = vec![root.clone()];
        while let Some(dir) = stack.pop() {
            for e in std::fs::read_dir(&dir).unwrap().flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x == "rs") {
                    let rel = p.strip_prefix(&root).unwrap().to_string_lossy().replace('\\', "/");
                    if rel == "spawn.rs" || NOT_YET_MIGRATED.contains(&rel.as_str()) {
                        continue;
                    }
                    let code = without_test_modules(&std::fs::read_to_string(&p).unwrap());
                    if code.contains("thread::spawn") || code.contains("thread::Builder") {
                        offenders.push(rel);
                    }
                }
            }
        }
        offenders.sort();
        assert!(offenders.is_empty(), "raw thread starts in: {offenders:?}");
    }

    #[test]
    fn the_migrated_files_are_not_on_the_list() {
        for f in ["resume.rs", "commands/photo_delete.rs"] {
            assert!(!NOT_YET_MIGRATED.contains(&f), "{f} starts its threads through spawn_named");
        }
    }
}
