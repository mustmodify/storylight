//! The WAL checkpoint, off the write path (#595).
//!
//! SQLite runs its automatic checkpoint inside whichever commit pushes the log past 1000
//! pages, with the writer held, so a flag press behind that commit waited for 4 MB to be
//! copied (20-45 ms, measured by `examples/wal_probe.rs`). Here the write connection's
//! automatic checkpoint is only a safety net ([`SAFETY_PAGES`]), and a thread with a
//! connection of its own runs a PASSIVE checkpoint, which never blocks the writer, once the
//! log passes [`CHECKPOINT_PAGES`].
//!
//! The thread is **event-driven**: the writer's guard tells it, as it lets the write
//! connection go, that a write may have happened, and the thread sleeps on a condvar
//! otherwise. An idle catalog wakes nothing.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};
use std::time::Duration;

use rusqlite::Connection;

/// A page of the log, in bytes (SQLite's default page size).
const PAGE: u64 = 4096;
/// The log size, in pages, past which the background checkpoint runs (1 MB).
pub(crate) const CHECKPOINT_PAGES: u64 = 250;
/// The write connection's own automatic checkpoint: a safety net at 64 MB (what a
/// 4000-photo first open writes), cheap when the background checkpoint has been keeping up.
pub(crate) const SAFETY_PAGES: i64 = 16_000;
/// After the log restarts its file is cut back to this many bytes.
pub(crate) const JOURNAL_LIMIT: i64 = 8 * 1024 * 1024;

#[derive(Default)]
struct State {
    /// A write may have happened since the thread last looked.
    wake: bool,
    /// The thread has taken a wake and is working on it (looking at the log, or checkpointing): it is not asleep yet.
    working: bool,
    stop: bool,
}

/// What the writer's guard and the checkpoint thread share.
pub(crate) struct Checkpointer {
    wal: PathBuf,
    db: PathBuf,
    state: Mutex<State>,
    cv: Condvar,
    /// Checkpoints run, and times the thread woke: for the tests (an idle catalog changes neither).
    runs: AtomicU64,
    wakes: AtomicU64,
    /// Times the writer's guard said a write may have happened. A wake needs one: the tests hold `wakes` to `notes`, which
    /// needs no clock (an idle catalog gets none, so it wakes nothing).
    notes: AtomicU64,
    /// Set when the thread has exited.
    ended: AtomicBool,
    /// A pause inside a checkpoint, in milliseconds, so a test can show the writer is free meanwhile.
    #[cfg(test)]
    pause_ms: AtomicU64,
    /// A hold inside a checkpoint that ends when the test says so, not after a time: while it is set the thread stays inside.
    #[cfg(test)]
    hold: AtomicBool,
    /// True while the thread is inside such a pause: a test waits on this, not on a count, so it
    /// knows the thread really is stuck before it presses.
    #[cfg(test)]
    paused: AtomicBool,
}

impl Checkpointer {
    pub(crate) fn new(db: &Path) -> Checkpointer {
        let mut wal = db.as_os_str().to_owned();
        wal.push("-wal");
        Checkpointer {
            wal: PathBuf::from(wal),
            db: db.to_path_buf(),
            state: Mutex::default(),
            cv: Condvar::new(),
            runs: AtomicU64::new(0),
            wakes: AtomicU64::new(0),
            notes: AtomicU64::new(0),
            ended: AtomicBool::new(false),
            #[cfg(test)]
            pause_ms: AtomicU64::new(0),
            #[cfg(test)]
            hold: AtomicBool::new(false),
            #[cfg(test)]
            paused: AtomicBool::new(false),
        }
    }

    /// The write connection was let go: a write may have grown the log. Cheap, and it never
    /// waits for the thread.
    pub(crate) fn note_write(&self) {
        self.notes.fetch_add(1, Relaxed);
        let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        if !s.wake {
            s.wake = true;
            self.cv.notify_one();
        }
    }

    pub(crate) fn stop(&self) {
        self.state.lock().unwrap_or_else(|p| p.into_inner()).stop = true;
        self.cv.notify_all();
    }

    pub(crate) fn runs(&self) -> u64 {
        self.runs.load(Relaxed)
    }

    pub(crate) fn wakes(&self) -> u64 {
        self.wakes.load(Relaxed)
    }

    /// Times a write was announced to the thread (see the field).
    #[cfg(test)]
    pub(crate) fn notes(&self) -> u64 {
        self.notes.load(Relaxed)
    }

    pub(crate) fn ended(&self) -> bool {
        self.ended.load(Relaxed)
    }

    #[cfg(test)]
    pub(crate) fn pause_inside_checkpoints(&self, ms: u64) {
        self.pause_ms.store(ms, Relaxed);
    }

    /// Keep the thread inside its next checkpoint until [`Self::release`] (or the catalog drops): a test that needs the thread
    /// stuck for exactly as long as it takes to look, however loaded the machine is, holds it and lets go.
    #[cfg(test)]
    pub(crate) fn hold_inside_checkpoints(&self) {
        self.hold.store(true, Relaxed);
    }

    #[cfg(test)]
    pub(crate) fn release(&self) {
        self.hold.store(false, Relaxed);
    }

    /// The thread is asleep with nothing pending: no wake waiting and none being worked on. A test that wants "nothing more will happen"
    /// waits for this, not for the counts to hold still: a long checkpoint changes no count while it runs, and a write that arrived
    /// meanwhile counts a wake the moment it ends (#659).
    #[cfg(test)]
    pub(crate) fn is_idle(&self) -> bool {
        let s = self.state.lock().unwrap_or_else(|p| p.into_inner());
        !s.wake && !s.working
    }

    #[cfg(test)]
    pub(crate) fn is_paused(&self) -> bool {
        self.paused.load(Relaxed)
    }

    fn log_pages(&self) -> u64 {
        std::fs::metadata(&self.wal).map(|m| m.len() / PAGE).unwrap_or(0)
    }

    /// The thread: sleep until a write may have happened, then, if the log is past the
    /// threshold, checkpoint it on this thread's own connection.
    pub(crate) fn run(&self, busy: Duration) {
        let mut conn: Option<Connection> = None;
        loop {
            {
                let mut s = self.state.lock().unwrap_or_else(|p| p.into_inner());
                s.working = false;
                while !s.wake && !s.stop {
                    s = self.cv.wait(s).unwrap_or_else(|p| p.into_inner());
                }
                if s.stop {
                    break;
                }
                s.wake = false;
                s.working = true;
            }
            self.wakes.fetch_add(1, Relaxed);
            if self.log_pages() < CHECKPOINT_PAGES {
                continue;
            }
            if conn.is_none() {
                conn = Connection::open(&self.db).ok().and_then(|c| c.busy_timeout(busy).ok().map(|()| c));
            }
            let Some(c) = conn.as_ref() else { continue };
            #[cfg(test)]
            {
                let ms = self.pause_ms.load(Relaxed);
                let t = std::time::Instant::now();
                self.paused.store(ms > 0 || self.hold.load(Relaxed), Relaxed);
                while (t.elapsed() < Duration::from_millis(ms) || self.hold.load(Relaxed)) && !self.state.lock().unwrap_or_else(|p| p.into_inner()).stop {
                    std::thread::sleep(Duration::from_millis(10));
                }
                self.paused.store(false, Relaxed);
            }
            // PASSIVE: copies what it can and never waits for a reader or the writer. A
            // pass that could not finish is tried again at the next write.
            let _ = c.query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |r| r.get::<_, i64>(0));
            self.runs.fetch_add(1, Relaxed);
        }
        self.ended.store(true, Relaxed);
    }
}
