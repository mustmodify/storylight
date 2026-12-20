//! One budget of running work per resource, across every pool (docs/design/work-scheduling.md §11.3 "Workers", #983 S3).
//!
//! Each pool used to size itself (the work queue, the index pool, the decode threads, rayon, the model threads), so at green they could add up to
//! more threads than the machine has cores. A [`Budget`] is the one count they all take from. It is a counter and a number, nothing else: it
//! starts no thread and sleeps nowhere.
//!
//! The rule for who may take: work in places 1 and 2 (what JW is looking at) takes at once, whatever the count, so it never waits behind
//! lower work; every other place takes only while it fits under the cap. So when top-place work pushes the count over the cap, the lower
//! places give way until enough of it ends. At red the cap falls ([`processor_cap`]), and what is running finishes: nothing is revoked.

use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use storylight_threads::Place;

/// What a budget counts. One budget per resource.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resource {
    Processor,
    Graphics,
    Disk,
}

/// A count of running work and the most that lower places may add to it.
pub struct Budget {
    cap: AtomicUsize,
    used: AtomicUsize,
}

impl Budget {
    pub const fn new(cap: usize) -> Budget {
        Budget { cap: AtomicUsize::new(cap), used: AtomicUsize::new(0) }
    }

    pub fn cap(&self) -> usize {
        self.cap.load(SeqCst)
    }

    pub fn used(&self) -> usize {
        self.used.load(SeqCst)
    }

    /// The cap moves with the machine's health; what already runs is not revoked.
    pub fn set_cap(&self, cap: usize) {
        self.cap.store(cap, SeqCst);
    }

    /// Take `n` units for work in `place`. Places 1 and 2 always get them (the count may then pass the cap); any other place gets them only
    /// when they fit under the cap, and takes nothing when they do not.
    pub fn try_take(&self, place: Place, n: usize) -> bool {
        if matches!(place, Place::Now | Place::OnScreen) {
            self.used.fetch_add(n, SeqCst);
            return true;
        }
        let mut now = self.used.load(SeqCst);
        loop {
            if now + n > self.cap() {
                return false;
            }
            match self.used.compare_exchange(now, now + n, SeqCst, SeqCst) {
                Ok(_) => return true,
                Err(seen) => now = seen,
            }
        }
    }

    /// Count `n` units of running work that was admitted by its own pool's limit (no refusal): how a pool reports what it runs.
    pub fn add(&self, n: usize) {
        self.used.fetch_add(n, SeqCst);
    }

    /// Give `n` units back (never below zero).
    pub fn release(&self, n: usize) {
        let _ = self.used.fetch_update(SeqCst, SeqCst, |u| Some(u.saturating_sub(n)));
    }
}

/// How large Storylight's own share of the processor may be, as a fraction of the machine, when nobody else is using it. CALIBRATE from #983 S1's
/// measurements (a first estimate: half the machine's threads).
pub const OWN_SHARE_WHEN_IDLE: f32 = 0.5;

/// The processor budget: Storylight's threads running at once, from the machine's thread count and the share of it other programs use now
/// (0 to 1). More others, fewer ours; never fewer than one, never more than the machine has.
pub fn processor_cap(cores: usize, others_share: f32) -> usize {
    let free = (1.0 - others_share.clamp(0.0, 1.0)).max(0.0);
    ((cores as f32 * OWN_SHARE_WHEN_IDLE * free).round() as usize).clamp(1, cores.max(1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOW: [Place; 5] = [Place::Next, Place::AssistantCall, Place::ThisCollection, Place::Elsewhere, Place::Upkeep];

    /// #983: work in front of JW never waits on the budget, whatever else is running.
    #[test]
    fn a_place_1_or_2_request_takes_at_once_even_when_the_budget_is_full() {
        let b = Budget::new(4);
        for _ in 0..4 {
            assert!(b.try_take(Place::Upkeep, 1));
        }
        assert!(!b.try_take(Place::Upkeep, 1), "the lower place is refused at the cap");
        assert!(b.try_take(Place::Now, 1), "the photo in front is not");
        assert!(b.try_take(Place::OnScreen, 1), "nor what is on screen");
        assert_eq!(b.used(), 6, "the count passed the cap by what the top places took");
    }

    #[test]
    fn lower_places_give_way_until_enough_ends() {
        let b = Budget::new(2);
        assert!(b.try_take(Place::Now, 3));
        for p in LOW {
            assert!(!b.try_take(p, 1), "{p:?} must wait while the top places hold more than the cap");
        }
        b.release(2); // 1 used, cap 2
        assert!(b.try_take(Place::ThisCollection, 1));
        assert!(!b.try_take(Place::Elsewhere, 1), "full again");
    }

    #[test]
    fn a_lowered_cap_revokes_nothing_and_a_raised_one_admits_more() {
        let b = Budget::new(4);
        assert!(b.try_take(Place::Next, 4));
        b.set_cap(1);
        assert_eq!(b.used(), 4, "what runs finishes");
        assert!(!b.try_take(Place::Next, 1));
        b.set_cap(6);
        assert!(b.try_take(Place::Next, 2));
        b.release(100);
        assert_eq!(b.used(), 0, "released never goes below zero");
    }

    #[test]
    fn the_processor_cap_falls_as_others_use_more_and_stays_between_one_and_the_cores() {
        let caps: Vec<usize> = [0.0, 0.25, 0.5, 0.75, 1.0].iter().map(|s| processor_cap(12, *s)).collect();
        assert!(caps.windows(2).all(|w| w[0] >= w[1]), "{caps:?}");
        assert_eq!(caps[0], 6, "half of 12 when idle");
        assert_eq!(caps[4], 1, "never none");
        assert_eq!(processor_cap(1, 0.0), 1);
        assert_eq!(processor_cap(0, 0.0), 1);
        assert!(processor_cap(64, 0.0) <= 64);
    }
}
