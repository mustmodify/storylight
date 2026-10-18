//! The content-key chore (#50): the background half of the switch to content-keyed caches. A file queued by
//! `storylight_ingest::contentkey::queue` (a collection opened, or a tile served from an older entry) gets its key computed and its
//! older thumbnails, analysis record and signature record linked under it. It is a registered chore like the other per-photo passes:
//! class Chore, resource Io, `writes_disk` (held at red health and on a full disk, #382), throttled per item, and a row in the Tasks
//! panel ("Updating cache keys"); it is not a thread of its own.

use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::tasks::{self, Class, Resource, Spec};
use storylight_ingest::contentkey;

/// A task is draining the queue now.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Wire the queue to the chore. Called once at startup.
pub fn init() {
    contentkey::set_on_queued(ensure);
}

/// What the chore declares about itself.
pub fn spec(total: usize) -> Spec {
    Spec { kind: "cache-keys", label: "Updating cache keys".into(), resource: Resource::Io, class: Class::Chore, total, writes_disk: true }
}

/// Start the chore if it is not running. Cheap; safe from any thread (it is called from a tile request's thread).
fn ensure() {
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    tasks::spawn_job_task(spec(contentkey::queued()), |task| drain(task, &|| tasks::throttle_for_item(Resource::Io, task, true), &|n| tasks::progress(task, n), &|n| tasks::set_total(task, n)));
}

/// Drain the queue: `throttle` before each file (the health and disk gate), one file at a time with a short rest. Returns the task's
/// result text. A file queued after the last check starts the loop again, so none is left waiting for a wake that already passed.
fn drain(_task: u64, throttle: &dyn Fn(), progress: &dyn Fn(usize), total: &dyn Fn(usize)) -> anyhow::Result<String> {
    let mut done = 0usize;
    loop {
        while contentkey::queued() > 0 {
            throttle();
            done += contentkey::run_queue(Some(1));
            total(done + contentkey::queued());
            progress(done);
            std::thread::sleep(Duration::from_millis(4));
        }
        RUNNING.store(false, Ordering::Release);
        if contentkey::queued() == 0 || RUNNING.swap(true, Ordering::AcqRel) {
            break;
        }
    }
    Ok(format!("{done} files"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// The chore is a registered chore: class Chore on Io, writes_disk, so the throttle holds it at red health and on a full disk and
    /// the disk banner counts it (the throttle's own behaviour is tested in tasks.rs).
    #[test]
    fn the_cache_key_chore_declares_itself_a_throttled_disk_writing_chore() {
        let s = spec(3);
        assert!(matches!(s.class, Class::Chore) && matches!(s.resource, Resource::Io) && s.writes_disk);
        assert_eq!((s.kind, s.total), ("cache-keys", 3));
    }

    /// The drain goes through the throttle once per file, empties the queue, reports its progress, and leaves nothing marked running.
    #[test]
    fn the_drain_is_throttled_per_file_and_empties_the_queue() {
        let dir = std::env::temp_dir().join(format!("sl-cachekeys-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let files: Vec<_> = (0..3u8)
            .map(|i| {
                let p = dir.join(format!("f{i}.cr3"));
                std::fs::write(&p, vec![i; 3000]).unwrap();
                p
            })
            .collect();
        for f in &files {
            contentkey::queue(f);
        }
        let (gated, last_done) = (AtomicUsize::new(0), AtomicUsize::new(0));
        RUNNING.store(true, Ordering::SeqCst); // as ensure() leaves it: the hook may not start a second drain
        let out = drain(
            0,
            &|| {
                gated.fetch_add(1, Ordering::SeqCst);
            },
            &|n| last_done.store(n, Ordering::SeqCst),
            &|_| {},
        )
        .unwrap();
        assert!(gated.load(Ordering::SeqCst) >= 3, "the throttle ran before every file");
        assert!(last_done.load(Ordering::SeqCst) >= 3 && out.ends_with("files"), "{out}");
        assert_eq!(contentkey::queued(), 0, "the queue is empty");
        assert!(!RUNNING.load(Ordering::SeqCst), "and nothing is marked running");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
