//! When a command asked for the catalog's writer and when it got it
//! (docs/design/command-timing.md: the `writer_requested` and `writer_acquired`
//! log events).
//!
//! A command opens a slot on its thread with [`begin`], and [`Catalog::writer`]
//! stamps the first request and the first acquisition into it; [`take`] hands
//! them back. The catalog keeps no dependency on the bus: these are two plain
//! stamps, unix seconds with fractions, in the same format the bus stamps use.
//! With no slot open (a background chore on another thread) the stamping is one
//! thread-local read.

use std::cell::Cell;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

/// Threads waiting for the catalog's writer now, and the most there were since [`writer_line`] last reset it (#765). The writer is
/// one lock, so this is the line for it: a command that is slow to start because of a long write shows up here.
static WAITING: AtomicUsize = AtomicUsize::new(0);
static WAITING_PEAK: AtomicUsize = AtomicUsize::new(0);

/// (waiting now, the most waiting since the last reset); `reset` starts the peak again from now.
pub fn writer_line(reset: bool) -> (usize, usize) {
    let depth = WAITING.load(Relaxed);
    let peak = WAITING_PEAK.load(Relaxed).max(depth);
    if reset {
        WAITING_PEAK.store(depth, Relaxed);
    }
    (depth, peak)
}

/// Held while a thread waits for the writer; dropping it (the lock is held, or the thread unwound) leaves the line.
pub(crate) struct WriterWait;

impl WriterWait {
    pub(crate) fn join() -> WriterWait {
        let now = WAITING.fetch_add(1, Relaxed) + 1;
        WAITING_PEAK.fetch_max(now, Relaxed);
        WriterWait
    }
}

impl Drop for WriterWait {
    fn drop(&mut self) {
        WAITING.fetch_sub(1, Relaxed);
    }
}

/// A wait for the writer longer than this is reported (#1005: a low-priority job holding the lock, and a command or a place-1 job waiting behind it).
pub const SLOW_WRITE_MS: f64 = 100.0;

/// Who held the writer last: the thread's name, the catalog method that took it (`file:line` of the call, through `#[track_caller]`), and how
/// long that hold lasted. Names are formatted only when a line is written.
#[derive(Clone, Debug, PartialEq)]
pub struct Holder {
    pub thread: String,
    pub site: String,
    pub held_ms: f64,
}

/// One slow wait for the writer: how long, and which thread waited. `last_holder` is the holder AT THE END of the wait: the last one to let go
/// before this thread got the lock. If the writer changed hands during the wait (A held, then B), it is B, not the one the wait began behind.
#[derive(Clone, Debug, PartialEq)]
pub struct SlowWrite {
    pub waited_ms: f64,
    pub thread: String,
    pub last_holder: Option<Holder>,
}

/// One hold of the writer over [`SLOW_WRITE_MS`] (#1014): who held it, where, and for how long.
#[derive(Clone, Debug, PartialEq)]
pub struct SlowHold {
    pub held_ms: f64,
    pub thread: String,
    pub site: String,
    /// Where a transaction's time went (#1051): the wait at BEGIN IMMEDIATE for another connection's write lock, the closure, and the commit (where
    /// SQLite runs the WAL autocheckpoint). All zero for a hold that was not a [`Catalog::transaction`].
    pub phases: Phases,
}

/// The three phases of one transaction, in milliseconds (#1051).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Phases {
    pub begin_ms: f64,
    pub body_ms: f64,
    pub commit_ms: f64,
}

static SLOW_WRITE_HOOK: std::sync::OnceLock<Box<dyn Fn(&SlowWrite) + Send + Sync>> = std::sync::OnceLock::new();
static SLOW_HOLD_HOOK: std::sync::OnceLock<Box<dyn Fn(&SlowHold) + Send + Sync>> = std::sync::OnceLock::new();

/// What the app does with a slow wait (it writes the `catalog.write.wait` line, adding the health band). Once per process. The catalog keeps no
/// dependency on the log or the health monitor.
pub fn set_slow_write_hook(hook: impl Fn(&SlowWrite) + Send + Sync + 'static) {
    let _ = SLOW_WRITE_HOOK.set(Box::new(hook));
}

/// What the app does with a slow hold (it writes the `catalog.write.held` line). Once per process. The hook runs on the holding thread AFTER it
/// let go of the writer, and should only queue a log line.
pub fn set_slow_hold_hook(hook: impl Fn(&SlowHold) + Send + Sync + 'static) {
    let _ = SLOW_HOLD_HOOK.set(Box::new(hook));
}

thread_local! {
    /// The phases of the transaction this thread just ran, left for the writer guard that lets go right after it ([`Hold::release`] takes them, which
    /// clears the slot, so a bare hold on the same thread never reports an earlier transaction's phases).
    static PHASES: Cell<Option<Phases>> = const { Cell::new(None) };
    /// The phases of the last hold THIS thread let go (tests read their own thread's).
    #[cfg(test)]
    pub(crate) static MY_LAST_PHASES: Cell<Option<Phases>> = const { Cell::new(None) };
}

/// A transaction leaves its phases for the hold that ends right after it.
pub(crate) fn set_phases(p: Phases) {
    PHASES.with(|c| c.set(Some(p)));
}

/// The last hold to end, kept as it is taken (a thread handle and a static location: no allocation); formatted into a [`Holder`] only for a line.
struct Released {
    thread: std::thread::Thread,
    site: &'static std::panic::Location<'static>,
    held: std::time::Duration,
}

#[cfg(test)]
thread_local! {
    /// The site of the last hold THIS thread let go: for a test that wants its own thread's and not whoever let go after it.
    pub(crate) static MY_LAST_SITE: Cell<Option<&'static std::panic::Location<'static>>> = const { Cell::new(None) };
}

/// One per catalog (one per writer, #1155). Written by a holder as it lets go, WHILE it still holds the writer, so the next thread to get the lock
/// reads it after the hand-over.
#[derive(Default)]
pub(crate) struct LastHolder(std::sync::Mutex<Option<Released>>);

fn format_site(site: &std::panic::Location<'_>) -> String {
    // (a Rust source file name, not a photo's path: the platform's own path type reads either separator)
    let name = std::path::Path::new(site.file()).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| site.file().to_string());
    format!("{name}:{}", site.line())
}

fn thread_name(t: &std::thread::Thread) -> String {
    t.name().unwrap_or("?").to_string()
}

impl LastHolder {
    /// The last holder to let go, as a line would name it.
    pub(crate) fn get(&self) -> Option<Holder> {
        let last = self.0.lock().unwrap_or_else(|p| p.into_inner());
        last.as_ref().map(|r| Holder { thread: thread_name(&r.thread), site: format_site(r.site), held_ms: r.held.as_secs_f64() * 1000.0 })
    }
}

/// The writer's guard keeps one of these: who took it, where, and when. [`Hold::release`] is called as the guard lets go.
pub(crate) struct Hold {
    thread: std::thread::Thread,
    site: &'static std::panic::Location<'static>,
    since: std::time::Instant,
}

impl Hold {
    pub(crate) fn begin(site: &'static std::panic::Location<'static>) -> Hold {
        Hold { thread: std::thread::current(), site, since: std::time::Instant::now() }
    }

    /// Record this as the last holder (the writer is still held) and return what to report once it is let go.
    pub(crate) fn release(&self, last: &LastHolder) -> HoldReport {
        let held = self.since.elapsed();
        #[cfg(test)]
        MY_LAST_SITE.with(|c| c.set(Some(self.site)));
        *last.0.lock().unwrap_or_else(|p| p.into_inner()) = Some(Released { thread: self.thread.clone(), site: self.site, held });
        let phases = PHASES.with(|c| c.take()).unwrap_or_default();
        #[cfg(test)]
        MY_LAST_PHASES.with(|c| c.set(Some(phases)));
        HoldReport { thread: self.thread.clone(), site: self.site, held, phases }
    }
}

/// Dropped after the writer is let go: a hold over [`SLOW_WRITE_MS`] is reported.
pub(crate) struct HoldReport {
    thread: std::thread::Thread,
    site: &'static std::panic::Location<'static>,
    held: std::time::Duration,
    phases: Phases,
}

impl HoldReport {
    pub(crate) fn none(site: &'static std::panic::Location<'static>) -> HoldReport {
        HoldReport { thread: std::thread::current(), site, held: std::time::Duration::ZERO, phases: Phases::default() }
    }
}

/// The report for a hold of `held`, when it is over [`SLOW_WRITE_MS`].
pub(crate) fn slow_hold(held: std::time::Duration, thread: &std::thread::Thread, site: &std::panic::Location<'_>, phases: Phases) -> Option<SlowHold> {
    let held_ms = held.as_secs_f64() * 1000.0;
    (held_ms > SLOW_WRITE_MS).then(|| SlowHold { held_ms, thread: thread_name(thread), site: format_site(site), phases })
}

impl Drop for HoldReport {
    fn drop(&mut self) {
        if let Some(s) = slow_hold(self.held, &self.thread, self.site, self.phases) {
            if let Some(h) = SLOW_HOLD_HOOK.get() {
                h(&s);
            }
        }
    }
}

/// The report for a wait of `waited` by the thread called `thread`, when it is over [`SLOW_WRITE_MS`]; `last_holder` is read only then.
pub(crate) fn slow_write(waited: std::time::Duration, thread: Option<&str>, last_holder: impl FnOnce() -> Option<Holder>) -> Option<SlowWrite> {
    let waited_ms = waited.as_secs_f64() * 1000.0;
    (waited_ms > SLOW_WRITE_MS).then(|| SlowWrite { waited_ms, thread: thread.unwrap_or("?").to_string(), last_holder: last_holder() })
}

/// `Catalog::writer` calls this, with the lock held, with how long it waited: one comparison unless the wait was slow.
pub(crate) fn note_wait(waited: std::time::Duration, last: &LastHolder) {
    if let Some(s) = slow_write(waited, std::thread::current().name(), || last.get()) {
        if let Some(h) = SLOW_WRITE_HOOK.get() {
            h(&s);
        }
    }
}

#[derive(Clone, Copy)]
struct Slot {
    requested_at: f64,
    acquired_at: Option<f64>,
}

thread_local! {
    /// `Some(None)`: a slot is open and nothing has asked for the writer yet.
    static SLOT: Cell<Option<Option<Slot>>> = const { Cell::new(None) };
}

fn now() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Open a slot on this thread (replacing one left open).
pub fn begin() {
    SLOT.with(|s| s.set(Some(None)));
}

/// Close the slot and return the `writer_requested` and `writer_acquired`
/// events of the first acquisition (in that order), or nothing if no slot was
/// open or the writer was never asked for.
pub fn take() -> Vec<(&'static str, f64)> {
    match SLOT.with(|s| s.replace(None)).flatten() {
        Some(Slot { requested_at, acquired_at: Some(acquired_at) }) => {
            vec![("writer_requested", requested_at), ("writer_acquired", acquired_at)]
        }
        _ => Vec::new(),
    }
}

/// `Catalog::writer` calls this just before it locks; the returned token is
/// handed to [`acquired`] just after.
pub(crate) fn requested() -> Option<f64> {
    SLOT.with(|s| match s.get() {
        Some(None) => {
            let at = now();
            s.set(Some(Some(Slot { requested_at: at, acquired_at: None })));
            Some(at)
        }
        _ => None,
    })
}

/// The lock is held. Only the first acquisition of a slot is kept.
pub(crate) fn acquired(token: Option<f64>) {
    if token.is_none() {
        return;
    }
    SLOT.with(|s| {
        if let Some(Some(mut slot)) = s.get() {
            if slot.acquired_at.is_none() {
                slot.acquired_at = Some(now());
                s.set(Some(Some(slot)));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// #765: a thread waiting for the writer is counted while it waits and not after. The counters are the process's, and other
    /// tests take the writer too, so this only claims what its own two waiters add.
    #[test]
    fn the_writer_line_counts_the_threads_waiting_for_it() {
        let (before, _) = writer_line(false);
        let a = WriterWait::join();
        let b = WriterWait::join();
        let (during, peak) = writer_line(false);
        assert!(during >= before + 2 && peak >= before + 2, "two waiting: {during} now, peak {peak}");
        drop(a);
        drop(b);
        let (after, _) = writer_line(true);
        assert!(after < during, "they left the line: {after} after, {during} during");
    }

    /// #1005: only a wait over 100 ms is reported, with the waiting thread's name.
    #[test]
    fn only_a_wait_over_100_ms_is_a_slow_write() {
        use std::time::Duration;
        assert_eq!(slow_write(Duration::from_millis(100), Some("a"), || None), None, "exactly the limit is not over it");
        assert_eq!(slow_write(Duration::from_millis(5), None, || None), None);
        let s = slow_write(Duration::from_millis(250), Some("sl-work-2"), || None).expect("over the limit");
        assert_eq!((s.thread.as_str(), s.waited_ms.round() as u64), ("sl-work-2", 250));
        assert_eq!(slow_write(Duration::from_millis(250), None, || None).unwrap().thread, "?");
    }
}
