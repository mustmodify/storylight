//! The one way Storylight starts a thread of its own (#983 D2b): `spawn_named(name, kind, prio, f)`.
//!
//! Every thread says what it IS where it starts, so the facts live at the call site and no hand-kept table can drift from the code
//! (`docs/design/thread-table.md` is the draft this replaces). `kind` is one of three things: a §11 place (a thread that is one piece
//! of work: sweeps, rollup, resume, held-purge), `Infrastructure` (how the app runs: never gated) or `Worker` (a thread that takes
//! ranked items: sl-work, the decode threads, render-fill, the deep worker; the helper never gates it as a whole, its items are gated
//! one at a time by the place function and the ranked gates). `prio` is the OS priority the thread sets for itself, by the functions
//! below, which are the one copy of what pipeline and library each had. Moving a thread onto the helper changes no behaviour; D2b gates
//! nothing.

use std::io;
use std::thread::JoinHandle;

/// Where work stands in line, best first (the derived order is the serving order). The names in the code are these; the Tasks panel
/// may show others once JW has chosen them (§11.8). The place functions live in `storylight-metrics`; the type is here so a thread can
/// say where it stands without that crate.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Place {
    /// 1. The photo in front, and any request JW is visibly waiting on, whatever its subject.
    Now = 1,
    /// 2. Subjects that are visible: the open stack, tiles in view, the open collection while it has nothing to show yet.
    OnScreen = 2,
    /// 3. What the likely next step needs (the next photo's decode): bounded.
    Next = 3,
    /// 4. An outstanding assistant call, wherever its subject is.
    AssistantCall = 4,
    /// 5. The rest of the open collection.
    ThisCollection = 5,
    /// 6. Other collections, import follow-ups.
    Elsewhere = 6,
    /// 7. No subject: sweeps, indexing, cleanup.
    Upkeep = 7,
}

impl Place {
    /// The number, 1 to 7.
    pub fn number(self) -> u8 {
        self as u8
    }

    /// For the log lines.
    pub fn name(self) -> &'static str {
        match self {
            Place::Now => "now",
            Place::OnScreen => "on screen",
            Place::Next => "next",
            Place::AssistantCall => "assistant call",
            Place::ThisCollection => "this collection",
            Place::Elsewhere => "elsewhere",
            Place::Upkeep => "upkeep",
        }
    }
}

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
    /// [`lower_current_thread_priority`].
    Lower,
    /// [`lowest_current_thread_priority`].
    Lowest,
}

fn apply(prio: Prio) {
    match prio {
        Prio::Normal => {}
        Prio::Lower => lower_current_thread_priority(),
        Prio::Lowest => lowest_current_thread_priority(),
    }
}

/// Start a named thread. The priority is set first, on the new thread, then `f` runs.
pub fn spawn_named<T: Send + 'static>(name: &str, kind: Kind, prio: Prio, f: impl FnOnce() -> T + Send + 'static) -> io::Result<JoinHandle<T>> {
    let _ = kind; // D2b: recorded at the call site, gates nothing yet
    std::thread::Builder::new().name(name.into()).spawn(move || {
        apply(prio);
        f()
    })
}

/// Drop the calling thread to below-normal OS priority (a chore yields to actions and stays a good neighbour). Non-fatal if it fails.
#[cfg(windows)]
pub fn lower_current_thread_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL};
    // SAFETY: GetCurrentThread is a pseudo-handle to the calling thread; calling SetThreadPriority on it is always valid.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}

#[cfg(not(windows))]
pub fn lower_current_thread_priority() {}

/// Drop the calling thread to the lowest OS priority: what every chore thread runs at, so the machine's other apps come first.
/// Non-fatal if it fails.
#[cfg(windows)]
pub fn lowest_current_thread_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_LOWEST};
    // SAFETY: as in lower_current_thread_priority.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_LOWEST);
    }
}

#[cfg(not(windows))]
pub fn lowest_current_thread_priority() {}

/// Return the calling thread to normal OS priority, for a thread that is below normal for some of its work. Non-fatal if it fails.
#[cfg(windows)]
pub fn restore_current_thread_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_NORMAL};
    // SAFETY: as in lower_current_thread_priority.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_NORMAL);
    }
}

#[cfg(not(windows))]
pub fn restore_current_thread_priority() {}

/// What [`normal_while_held`] puts back.
enum Undo {
    Nothing,
    /// The ordinary priority the thread had (below normal -1, lowest -2).
    Priority(i32),
    /// The thread was in background mode (low CPU and I/O priority): the ordinary priority it has outside the mode.
    Background(i32),
}

/// The calling thread's OS priority as Windows numbers it (-15 in background mode, -2 lowest, -1 below normal, 0 normal), for tests and logs; 0 elsewhere.
#[cfg(windows)]
pub fn current_priority() -> i32 {
    use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
    // SAFETY: GetCurrentThread is a pseudo-handle to the calling thread.
    unsafe { GetThreadPriority(GetCurrentThread()) }
}

#[cfg(not(windows))]
pub fn current_priority() -> i32 {
    0
}

/// A thread that holds something others wait for (the catalog's writer, a tasks permit) runs at normal while it holds it, then goes back to
/// what it was (#1005, §11.4): a lowest-priority job holding the lock otherwise stops running when the machine is busy, and whoever waits for the
/// lock (JW's command, a place-1 job) waits behind it; Windows only boosts a starved thread after seconds, and the catalog's busy timeout is 5 s.
///
/// It reads the thread's own priority and puts THAT back, never a fixed lowest. A thread already at normal or above is left alone (so nested holds
/// are no-ops). A thread in background mode has the mode ended for the hold and begun again after it. Dropped out of order (an outer raised guard
/// before an inner no-op guard) it restores early; the guards are scoped, so the two call sites do not.
pub struct NormalWhileHeld {
    undo: Undo,
}

#[cfg(windows)]
pub fn normal_while_held() -> NormalWhileHeld {
    use windows::Win32::System::Threading::{
        GetCurrentThread, GetThreadPriority, SetThreadPriority, THREAD_MODE_BACKGROUND_END, THREAD_PRIORITY, THREAD_PRIORITY_LOWEST, THREAD_PRIORITY_NORMAL,
    };
    // SAFETY: GetCurrentThread is a pseudo-handle to the calling thread; reading and setting its priority is always valid.
    unsafe {
        let me = GetCurrentThread();
        let p = GetThreadPriority(me);
        // THREAD_PRIORITY_ERROR_RETURN is i32::MAX: leave it alone, as at normal and above
        if p >= THREAD_PRIORITY_NORMAL.0 {
            return NormalWhileHeld { undo: Undo::Nothing };
        }
        if p < THREAD_PRIORITY_LOWEST.0 {
            // background mode reports idle (-15): end it, which gives back the priority the thread had before it began
            if SetThreadPriority(me, THREAD_MODE_BACKGROUND_END).is_err() {
                return NormalWhileHeld { undo: Undo::Nothing };
            }
            let p0 = GetThreadPriority(me);
            if p0 < THREAD_PRIORITY_NORMAL.0 {
                let _ = SetThreadPriority(me, THREAD_PRIORITY_NORMAL);
            }
            return NormalWhileHeld { undo: Undo::Background(p0) };
        }
        let _ = SetThreadPriority(me, THREAD_PRIORITY_NORMAL);
        NormalWhileHeld { undo: Undo::Priority(p) }
    }
}

#[cfg(not(windows))]
pub fn normal_while_held() -> NormalWhileHeld {
    NormalWhileHeld { undo: Undo::Nothing }
}

impl Drop for NormalWhileHeld {
    fn drop(&mut self) {
        #[cfg(windows)]
        {
            use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_PRIORITY};
            // SAFETY: as in normal_while_held.
            unsafe {
                let me = GetCurrentThread();
                match self.undo {
                    Undo::Nothing => {}
                    Undo::Priority(p) => {
                        let _ = SetThreadPriority(me, THREAD_PRIORITY(p));
                    }
                    Undo::Background(p0) => {
                        let _ = SetThreadPriority(me, THREAD_PRIORITY(p0));
                        let _ = SetThreadPriority(me, THREAD_MODE_BACKGROUND_BEGIN);
                    }
                }
            }
        }
        #[cfg(not(windows))]
        let _ = &self.undo;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The calling thread's OS priority: -15 in background mode, -2 lowest, -1 below normal, 0 normal.
    #[cfg(windows)]
    fn priority_now() -> i32 {
        use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority};
        // SAFETY: a pseudo-handle to the calling thread.
        unsafe { GetThreadPriority(GetCurrentThread()) }
    }

    #[cfg(windows)]
    fn on_a_thread<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> T {
        std::thread::spawn(f).join().unwrap()
    }

    /// #1005: a lowest thread runs at normal while it holds, and is lowest again after (its own value back, not a fixed one).
    #[cfg(windows)]
    #[test]
    fn a_lowest_thread_holding_runs_at_normal_and_goes_back_to_lowest() {
        let (before, inside, after) = on_a_thread(|| {
            lowest_current_thread_priority();
            let before = priority_now();
            let g = normal_while_held();
            let inside = priority_now();
            drop(g);
            (before, inside, priority_now())
        });
        assert_eq!((before, inside, after), (-2, 0, -2));
    }

    #[cfg(windows)]
    #[test]
    fn a_below_normal_thread_goes_back_to_below_normal_not_to_lowest() {
        let (inside, after) = on_a_thread(|| {
            lower_current_thread_priority();
            let g = normal_while_held();
            let inside = priority_now();
            drop(g);
            (inside, priority_now())
        });
        assert_eq!((inside, after), (0, -1));
    }

    #[cfg(windows)]
    #[test]
    fn a_normal_thread_is_left_alone() {
        let (inside, after) = on_a_thread(|| {
            let g = normal_while_held();
            let inside = priority_now();
            drop(g);
            (inside, priority_now())
        });
        assert_eq!((inside, after), (0, 0));
    }

    /// A background-mode thread (a chore thread: low CPU and I/O priority) has the mode ended for the hold and begun again after it.
    #[cfg(windows)]
    #[test]
    fn a_background_mode_thread_is_ordinary_while_it_holds_and_in_the_mode_after() {
        use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_MODE_BACKGROUND_BEGIN, THREAD_MODE_BACKGROUND_END};
        let (before, inside, after) = on_a_thread(|| {
            // SAFETY: a pseudo-handle to the calling thread.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_BEGIN);
            }
            let before = priority_now();
            let g = normal_while_held();
            let inside = priority_now();
            drop(g);
            let after = priority_now();
            // SAFETY: as above.
            unsafe {
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_MODE_BACKGROUND_END);
            }
            (before, inside, after)
        });
        assert!(before < -2, "in background mode it reads idle: {before}");
        assert_eq!(inside, 0, "ordinary and normal while it holds");
        assert!(after < -2, "in the mode again after: {after}");
    }

    /// Nested holds: the inner one is a no-op, and the thread goes back to its own priority only when the outer one drops.
    #[cfg(windows)]
    #[test]
    fn nested_holds_restore_at_the_outer_drop() {
        let (inner_in, after_inner, after_outer) = on_a_thread(|| {
            lowest_current_thread_priority();
            let outer = normal_while_held();
            let inner = normal_while_held();
            let inner_in = priority_now();
            drop(inner);
            let after_inner = priority_now();
            drop(outer);
            (inner_in, after_inner, priority_now())
        });
        assert_eq!((inner_in, after_inner, after_outer), (0, 0, -2));
    }

    #[cfg(not(windows))]
    #[test]
    fn the_guard_is_a_no_op_elsewhere() {
        drop(normal_while_held());
    }

    #[test]
    fn a_thread_gets_its_name_and_runs_its_work_and_hands_back_its_result() {
        let h = spawn_named("spawn-test", Kind::Infrastructure, Prio::Normal, || std::thread::current().name().map(String::from)).unwrap();
        assert_eq!(h.join().unwrap().as_deref(), Some("spawn-test"));
    }

    /// Only a thread that is one piece of work may be held as a whole; a Worker takes ranked items and never is.
    #[test]
    fn only_a_place_is_gated_as_a_whole_never_a_worker_or_infrastructure() {
        assert!(Kind::Place(Place::Upkeep).gated_as_a_whole());
        assert!(!Kind::Worker.gated_as_a_whole());
        assert!(!Kind::Infrastructure.gated_as_a_whole());
    }

    #[test]
    fn the_places_keep_their_order_and_names() {
        assert!(Place::Now < Place::OnScreen && Place::ThisCollection < Place::Upkeep);
        assert_eq!((Place::Now.number(), Place::Upkeep.number(), Place::Upkeep.name()), (1, 7, "upkeep"));
    }

    /// A lowered thread comes back to normal: the functions are the one copy and do not panic on any platform.
    #[test]
    fn the_priority_functions_run_on_a_thread_of_their_own() {
        spawn_named("prio-test", Kind::Infrastructure, Prio::Lowest, || {
            lower_current_thread_priority();
            restore_current_thread_priority();
        })
        .unwrap()
        .join()
        .unwrap();
    }
}
