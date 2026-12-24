//! The XMP sidecar write-behind: the drain that writes every stale sidecar, its backoff for the ones that cannot be written,
//! and the debounced thread that runs it (#103). It lives here, not in the app, so any process that writes flags or edits
//! (the app today, a command-line tool later) drains the same way.
//!
//! What a caller supplies is a [`DrainSink`] (where the log line and the "N sidecars cannot be written" notice go) and a call
//! to [`SidecarWriter::wake`] when something dirtied a sidecar; the app wires the latter to the message bus.

use crate::Catalog;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// Where a drain reports to: the process's log, and whoever shows the user a notice.
pub trait DrainSink: Send + Sync {
    /// A sidecar's first failed write (later failures of the same path stay quiet).
    fn warn(&self, message: &str);
    /// The number of unwritable sidecars changed (0 clears the notice); `folders` are up to three folders holding them.
    fn unwritable(&self, count: usize, folders: &[String]);
}

/// The sidecars that could not be written, and when each may be tried again (#331). A failed write used
/// to be retried by every pass (about every 30 s, and once more at exit) for as long as the session ran,
/// on a locked card or a read-only share, with nobody told. Now each path waits 1 minute after its first
/// failure, then twice as long after each next one, up to 30 minutes; a write that works forgets it.
#[derive(Default)]
pub struct SidecarFailures {
    by_path: HashMap<String, (u32, Instant)>,
    /// The count last announced, so only a change is announced.
    announced: usize,
}

impl SidecarFailures {
    const FIRST_WAIT: Duration = Duration::from_secs(60);
    const MAX_WAIT: Duration = Duration::from_secs(30 * 60);

    /// May `path` be tried at `now`?
    pub fn due(&self, path: &str, now: Instant) -> bool {
        self.by_path.get(path).map_or(true, |(_, next)| now >= *next)
    }

    /// `path`'s write failed at `now`. True the first time (that is when it is logged).
    pub fn failed(&mut self, path: &str, now: Instant) -> bool {
        let n = self.by_path.get(path).map_or(0, |f| f.0) + 1;
        let wait = Self::FIRST_WAIT.saturating_mul(1u32 << (n - 1).min(16)).min(Self::MAX_WAIT);
        self.by_path.insert(path.to_string(), (n, now + wait));
        n == 1
    }

    pub fn written(&mut self, path: &str) {
        self.by_path.remove(path);
    }

    /// How many sidecars are waiting out a failure.
    pub fn len(&self) -> usize {
        self.by_path.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_path.is_empty()
    }

    /// Up to three folders holding unwritable sidecars, for the notice.
    fn folders(&self) -> Vec<String> {
        let mut dirs: Vec<String> = self
            .by_path
            .keys()
            .map(|p| std::path::Path::new(p).parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default())
            .collect();
        dirs.sort();
        dirs.dedup();
        dirs.truncate(3);
        dirs
    }

    /// Tell the sink when the number of unwritable sidecars changed (0 clears its notice).
    fn announce(&mut self, sink: &dyn DrainSink) {
        let count = self.by_path.len();
        if count != self.announced {
            self.announced = count;
            sink.unwritable(count, &self.folders());
        }
    }
}

/// The failures of this process's drains. Held for the whole of a drain, so the writer thread and an exit drain never run at
/// once (two drains at once would write the same sidecars over each other).
static FAILURES: Mutex<Option<SidecarFailures>> = Mutex::new(None);

/// The shared drain: this process's failures table, and a time budget if `budget` is given (the exit's: it runs on the event
/// loop's thread, and an offline share can make each file wait for the network's timeout). Returns how many were written.
pub fn drain_shared(cat: &Catalog, budget: Option<Duration>, sink: &dyn DrainSink) -> usize {
    let mut guard = FAILURES.lock().unwrap_or_else(|e| e.into_inner());
    let now = Instant::now();
    drain(cat, guard.get_or_insert_with(SidecarFailures::default), now, budget.map(|b| now + b), sink)
}

/// Write every stale sidecar (dirty flag or develop edit). Returns how many were written. Missing
/// media files (unplugged drive) stay dirty and retry on a later drain; a write that fails is logged
/// once, announced, and retried only when its backoff is over ([`SidecarFailures`]). Past
/// `deadline` the rest wait for the next drain.
pub fn drain(cat: &Catalog, failures: &mut SidecarFailures, now: Instant, deadline: Option<Instant>, sink: &dyn DrainSink) -> usize {
    // Settings live in the catalog, so this is re-read each drain rather than
    // captured once — toggling it in Settings takes effect on the next pass,
    // with no restart and no thread to tear down.
    if !cat.settings().store_lightroom_sidecars {
        return 0; // rows stay dirty, and are written if it is switched back on
    }
    let Ok(dirty) = cat.sidecar_dirty() else { return 0 };
    // A photo in an Overflow root is read in place: its flags and edits live in the catalog only (#870, F1). Its row stays dirty, so if that is
    // ever turned around the sidecars drain then.
    let settings = cat.settings();
    let dirty: Vec<String> = dirty.into_iter().filter(|p| !crate::is_read_only_in(&settings, p)).collect();
    // A photo that is no longer dirty (unflagged, forgotten) has nothing left to fail at.
    let still: std::collections::HashSet<&String> = dirty.iter().collect();
    failures.by_path.retain(|p, _| still.contains(p));
    let mut written = 0usize;
    for path in dirty.iter().cloned() {
        if deadline.is_some_and(|d| Instant::now() >= d) {
            break;
        }
        if !failures.due(&path, now) {
            continue; // it failed lately: not again yet
        }
        let media = PathBuf::from(&path);
        if !media.is_file() {
            continue; // removable-media path — recover when it comes back
        }
        let Ok((state, stamps)) = cat.sidecar_state(&path) else { continue };
        // Nothing worth a sidecar and none exists: just clear the mark
        // (an unflag on a photo that never had one).
        if state.flag == 0 && state.label.is_none() && state.params_json.is_none() && !crate::xmp::sidecar_path(&media).exists() {
            let _ = cat.sidecar_mark_clean(&path, &stamps);
            continue;
        }
        // Looked at again, now that the state is read: a move can take the photo (and its sidecar) between the first look and
        // here, and a write now would leave an orphan `.xmp` beside nothing (#486; the move also sweeps what slips past this).
        if !media.is_file() {
            continue;
        }
        match crate::xmp::write_sidecar(&media, &state) {
            Ok(()) => {
                let _ = cat.sidecar_mark_clean(&path, &stamps);
                failures.written(&path);
                written += 1;
            }
            Err(e) => {
                if failures.failed(&path, now) {
                    sink.warn(&format!("sidecar write failed for {path}: {e}"));
                }
            }
        }
    }
    failures.announce(sink);
    written
}

/// The debounced thread that drains. Woken by [`SidecarWriter::wake`] (a flag or an edit changed), not by a poll: an idle app
/// runs no queries. A long timeout is a backstop, not the mechanism: a row stays dirty when its write could not happen (media
/// missing, a failed write) and nothing announces its retry, so the loop must still come round on its own eventually. Missing a
/// wake therefore costs a late write, never a lost one, and the exit drain flushes once more regardless.
#[derive(Clone)]
pub struct SidecarWriter {
    wake: Arc<(Mutex<bool>, Condvar)>,
}

impl SidecarWriter {
    /// A burst of separate gestures still coalesces into one drain.
    const DEBOUNCE: Duration = Duration::from_secs(2);
    const BACKSTOP: Duration = Duration::from_secs(30);

    /// Start the thread. `written` is told how many sidecars each drain wrote (when more than none).
    pub fn spawn(cat: Arc<Catalog>, sink: Arc<dyn DrainSink>, written: impl Fn(usize) + Send + 'static) -> SidecarWriter {
        let writer = SidecarWriter { wake: Arc::new((Mutex::new(false), Condvar::new())) };
        let wake = writer.wake.clone();
        let _ = storylight_threads::spawn_named("storylight-sidecar", storylight_threads::Kind::Infrastructure, storylight_threads::Prio::Normal, move || {
            let (lock, cv) = &*wake;
            loop {
                {
                    let mut fired = lock.lock().expect("sidecar wake lock poisoned");
                    while !*fired {
                        let (g, timeout) = cv.wait_timeout(fired, Self::BACKSTOP).expect("sidecar wake poisoned");
                        fired = g;
                        if timeout.timed_out() {
                            break;
                        }
                    }
                    *fired = false;
                }
                // Still debounce: a rubber-band flag over 200 frames is one message, but a burst of separate gestures
                // should still coalesce into one drain.
                std::thread::sleep(Self::DEBOUNCE);
                *lock.lock().expect("sidecar wake lock poisoned") = false; // anything during the debounce is covered by this drain
                let n = drain_shared(&cat, None, sink.as_ref());
                if n > 0 {
                    written(n);
                }
            }
        });
        writer
    }

    /// Something dirtied a sidecar: drain once the debounce allows.
    pub fn wake(&self) {
        let (lock, cv) = &*self.wake;
        *lock.lock().expect("sidecar wake lock poisoned") = true;
        cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sink that remembers what it was told.
    #[derive(Default)]
    struct Told {
        warnings: Mutex<Vec<String>>,
        notices: Mutex<Vec<usize>>,
    }
    impl DrainSink for Told {
        fn warn(&self, message: &str) {
            self.warnings.lock().unwrap().push(message.to_string());
        }
        fn unwritable(&self, count: usize, _folders: &[String]) {
            self.notices.lock().unwrap().push(count);
        }
    }

    /// #331: a sidecar that cannot be written is tried again when its backoff is over, not on every pass.
    /// The write fails here because a folder stands where the sidecar goes.
    #[test]
    fn an_unwritable_sidecar_waits_out_its_backoff_and_is_written_when_it_can_be() {
        let dir = std::env::temp_dir().join(format!("sl-sidecar-backoff-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
        let media = dir.join("IMG_0001.CR3");
        std::fs::write(&media, b"raw").unwrap();
        let key = media.to_string_lossy().into_owned();
        cat.set_flag(&storylight_ingest::location::File::parse(&key).unwrap(), 1, crate::Actor::User, crate::SeqId::next()).unwrap();
        let blocker = crate::xmp::sidecar_path(&media);
        std::fs::create_dir_all(&blocker).unwrap();

        let told = Told::default();
        let (t0, mut failures) = (Instant::now(), SidecarFailures::default());
        assert_eq!(drain(&cat, &mut failures, t0, None, &told), 0, "the write fails");
        assert_eq!(failures.len(), 1);
        assert_eq!(cat.sidecar_dirty().unwrap().len(), 1, "it stays dirty");
        assert_eq!(told.warnings.lock().unwrap().len(), 1, "the first failure is logged");
        assert_eq!(*told.notices.lock().unwrap(), vec![1], "and announced");

        // The problem goes away, but the path is still inside its minute: not tried.
        std::fs::remove_dir_all(&blocker).unwrap();
        assert_eq!(drain(&cat, &mut failures, t0 + Duration::from_secs(10), None, &told), 0, "not retried inside its backoff");
        assert_eq!(cat.sidecar_dirty().unwrap().len(), 1);
        assert!(!blocker.exists());

        // Its time comes: written, and forgotten, and the notice clears.
        assert_eq!(drain(&cat, &mut failures, t0 + Duration::from_secs(61), None, &told), 1);
        assert!(cat.sidecar_dirty().unwrap().is_empty() && blocker.is_file());
        assert!(failures.is_empty());
        assert_eq!(*told.notices.lock().unwrap(), vec![1, 0]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// #331: the wait doubles with each failure, to a cap, and a photo that is no longer dirty is dropped.
    #[test]
    fn the_backoff_doubles_to_a_cap() {
        let t = Instant::now();
        let mut f = SidecarFailures::default();
        assert!(f.failed("a", t), "the first failure is the one that is logged");
        assert!(!f.due("a", t + Duration::from_secs(59)) && f.due("a", t + Duration::from_secs(60)));
        assert!(!f.failed("a", t), "the second is not logged again");
        assert!(!f.due("a", t + Duration::from_secs(119)) && f.due("a", t + Duration::from_secs(120)));
        for _ in 0..20 {
            f.failed("a", t);
        }
        assert!(!f.due("a", t + Duration::from_secs(30 * 60 - 1)) && f.due("a", t + Duration::from_secs(30 * 60)), "capped at 30 minutes");
        assert!(f.due("other", t), "a path that never failed is always due");
        f.written("a");
        assert!(f.due("a", t));
    }

    /// #103: a process that is not the app drains too. A flag set, the writer woken: the sidecar appears without the app.
    #[test]
    fn the_writer_thread_writes_a_flag_when_woken() {
        let dir = std::env::temp_dir().join(format!("sl-sidecar-writer-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
        let cat = Arc::new(cat);
        let media = dir.join("IMG_0002.CR3");
        std::fs::write(&media, b"raw").unwrap();
        cat.set_flag(&storylight_ingest::location::File::parse(&media.to_string_lossy()).unwrap(), 1, crate::Actor::User, crate::SeqId::next()).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let writer = SidecarWriter::spawn(cat.clone(), Arc::new(Told::default()), move |n| {
            let _ = tx.send(n);
        });
        writer.wake();
        // Waits for the drain's own signal, not for a time: the thread sleeps its 2 s debounce and then drains, and a machine running many
        // copies of this test at once took longer than the 10 s this used to allow (4 of 24 loaded runs, #814). The limit only ends a
        // test whose thread never drains.
        let n = rx.recv_timeout(Duration::from_secs(120)).expect("the thread drains after its debounce");
        assert_eq!(n, 1);
        assert!(crate::xmp::sidecar_path(&media).is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
