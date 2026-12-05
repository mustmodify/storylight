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

/// Raise the calling thread one step above normal OS priority (the render thread, #1028). [`restore_current_thread_priority`] brings it
/// back. Non-fatal if it fails.
#[cfg(windows)]
pub fn raise_current_thread_priority() {
    use windows::Win32::System::Threading::{GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
    // SAFETY: as in lower_current_thread_priority.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_ABOVE_NORMAL);
    }
}

#[cfg(not(windows))]
pub fn raise_current_thread_priority() {}

/// Whether the calling thread is above normal OS priority now, read back from the OS (so a caller can show the change took).
#[cfg(windows)]
pub fn current_thread_is_above_normal() -> bool {
    use windows::Win32::System::Threading::{GetCurrentThread, GetThreadPriority, THREAD_PRIORITY_ABOVE_NORMAL};
    // SAFETY: as in lower_current_thread_priority.
    unsafe { GetThreadPriority(GetCurrentThread()) >= THREAD_PRIORITY_ABOVE_NORMAL.0 }
}

#[cfg(not(windows))]
pub fn current_thread_is_above_normal() -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// #1028: a thread raised above normal reads back as above normal, and as not after it is restored (Windows only: elsewhere both are no-ops).
    #[test]
    #[cfg(windows)]
    fn a_raised_thread_reads_back_above_normal_and_restores() {
        spawn_named("raise-test", Kind::Infrastructure, Prio::Normal, || {
            assert!(!current_thread_is_above_normal(), "a new thread is at normal");
            raise_current_thread_priority();
            assert!(current_thread_is_above_normal(), "raised");
            restore_current_thread_priority();
            assert!(!current_thread_is_above_normal(), "restored");
            lower_current_thread_priority();
            assert!(!current_thread_is_above_normal(), "below normal is not above");
        })
        .unwrap()
        .join()
        .unwrap();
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
