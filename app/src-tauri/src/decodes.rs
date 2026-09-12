//! The wanted list: which photos are worth decoding next, where the decodes are
//! kept and how many workers make them (docs/design/wanted-list-decodes.md).
//!
//! The pieces here are pure: no I/O, no clock, no thread. [`next_to_decode`] turns
//! where the user is and what is already decoded into the photos to decode, best
//! first; [`DecodeStore`] holds the decodes within a byte budget ([`budget_bytes`])
//! and evicts the ones the list ranks last; [`DecodePool::workers`] says how many
//! decoders the processor can spare. Nothing outside this module's tests calls
//! them yet.

// The module is not wired into `open_image` yet, so its items are unused outside the tests.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::ops::Deref;

use storylight_pipeline::Decoded;

/// A photo's key: its canonical path (`storylight_ingest::pathkey::canon`), so
/// the same file is one entry however its path was spelled.
pub type PathKey = String;

/// The part of the app the user is in, as the UI reports it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Screen {
    Develop,
    Stack,
    Library,
    Home,
}

/// Where the user is.
#[derive(Clone, Debug)]
pub struct Position {
    pub screen: Screen,
    /// The Develop photo, or the drawer's focus.
    pub current: Option<PathKey>,
    /// The pile in Develop; the open stack's frames; the Library's visible frames.
    pub sequence: Vec<PathKey>,
    /// Where `current` sits in `sequence`.
    pub index: Option<usize>,
}

/// What is worth decoding next, best first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DecodeQueue(Vec<PathKey>);

impl DecodeQueue {
    pub fn into_vec(self) -> Vec<PathKey> {
        self.0
    }
}

impl Deref for DecodeQueue {
    type Target = [PathKey];
    fn deref(&self) -> &[PathKey] {
        &self.0
    }
}

/// The indexes around `i` in a sequence of `len`, in the order they are wanted:
/// `+1, -1, +2, -2`, then two forward for one back (`+3, +4, -3, +5, +6, -4, ...`;
/// the user steps forward more than back). A side that has run out of photos is
/// skipped, not padded: at the end of a pile the rest is all behind.
fn around(i: usize, len: usize) -> Vec<usize> {
    let (ahead, behind) = (len.saturating_sub(i + 1), i.min(len));
    let (mut forward, mut back) = (1, 1);
    let mut out = Vec::with_capacity(ahead + behind);
    let mut step = 0usize;
    while forward <= ahead || back <= behind {
        let want_forward = if step < 4 { step % 2 == 0 } else { (step - 4) % 3 != 2 };
        step += 1;
        if want_forward && forward <= ahead {
            out.push(i + forward);
            forward += 1;
        } else if !want_forward && back <= behind {
            out.push(i - back);
            back += 1;
        }
    }
    out
}

/// Every photo the position could want, best first, with no budget applied: the
/// current one, then the ones around it in the sequence. Empty on Home and with
/// no current photo; only the current one in the Library, where the grid's
/// thumbnails are not this list's business.
fn wanted_order(pos: &Position) -> Vec<&PathKey> {
    let Some(current) = &pos.current else { return vec![] };
    match pos.screen {
        Screen::Home => return vec![],
        Screen::Library => return vec![current],
        Screen::Develop | Screen::Stack => {}
    }
    let mut order = vec![current];
    if let Some(i) = pos.index.filter(|i| *i < pos.sequence.len()) {
        let mut seen: HashSet<&PathKey> = HashSet::from([current]);
        for k in around(i, pos.sequence.len()) {
            if seen.insert(&pos.sequence[k]) {
                order.push(&pos.sequence[k]);
            }
        }
    }
    order
}

/// What is worth decoding next, best first. `decoded` says how many bytes a photo
/// already holds in the store (`None`: not decoded); `bytes_of` estimates what
/// decoding one will hold.
///
/// Walks the photos in the order of [`around`], skipping the ones already
/// decoded, and stops where the bytes of the decoded ones (they stay, so they
/// count) plus the next to decode would pass `budget_bytes`. The current photo is
/// always on the list unless it is decoded already, whatever the budget.
pub fn next_to_decode(
    pos: &Position,
    decoded: &dyn Fn(&PathKey) -> Option<usize>,
    budget_bytes: usize,
    bytes_of: &dyn Fn(&PathKey) -> usize,
) -> DecodeQueue {
    let mut queue = Vec::new();
    let mut used = 0usize;
    for (rank, key) in wanted_order(pos).into_iter().enumerate() {
        if let Some(bytes) = decoded(key) {
            used = used.saturating_add(bytes);
            continue;
        }
        let cost = bytes_of(key);
        if rank > 0 && used.saturating_add(cost) > budget_bytes {
            break;
        }
        used = used.saturating_add(cost);
        queue.push(key.clone());
    }
    DecodeQueue(queue)
}

/// What the store may hold: 40% of the memory that would be free if the store
/// were empty, i.e. of what is available now plus what the store holds itself.
/// The store's own decodes are part of the used memory, so plain `available`
/// would fall as it filled and take the newest decodes with it.
pub fn budget_bytes(available: usize, cache_bytes_now: usize) -> usize {
    ((available as u128 + cache_bytes_now as u128) * 2 / 5) as usize
}

/// The decodes held in memory, keyed by photo, within a byte budget. Nothing
/// evicts by itself: an insert never does, and there is no timer. The store
/// shrinks when the list is recomputed ([`DecodeStore::recompute`]), so it
/// shrinks when the user moves, not while they look.
#[derive(Default)]
pub struct DecodeStore {
    entries: HashMap<PathKey, Decoded>,
}

impl DecodeStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Keep `decoded` for `key`, in place of any earlier one.
    pub fn insert(&mut self, key: PathKey, decoded: Decoded) {
        self.entries.insert(key, decoded);
    }

    /// The decode for `key` (a clone shares it).
    pub fn get(&self, key: &PathKey) -> Option<Decoded> {
        self.entries.get(key).cloned()
    }

    /// Bytes the decode for `key` holds, if there is one.
    pub fn bytes_of(&self, key: &PathKey) -> Option<usize> {
        self.entries.get(key).map(Decoded::bytes)
    }

    /// Bytes held in all.
    pub fn bytes(&self) -> usize {
        self.entries.values().map(Decoded::bytes).sum()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Evict until the store fits `budget_bytes`, the entries the list ranks last
    /// first: the photos that are not on the list at all (moved, removed, or the
    /// sequence is another), then the farthest in [`next_to_decode`]'s order from
    /// the current one, which is the list's own recency, not the oldest. The
    /// current photo is never evicted. Returns the keys evicted.
    pub fn recompute(&mut self, pos: &Position, budget_bytes: usize) -> Vec<PathKey> {
        let order = wanted_order(pos);
        let rank: HashMap<&PathKey, usize> = order.iter().enumerate().map(|(i, k)| (*k, i)).collect();
        let mut keys: Vec<PathKey> = self.entries.keys().cloned().collect();
        keys.sort_by(|a, b| {
            let (ra, rb) = (rank.get(a).copied().unwrap_or(usize::MAX), rank.get(b).copied().unwrap_or(usize::MAX));
            rb.cmp(&ra).then_with(|| a.cmp(b))
        });
        let mut held = self.bytes();
        let mut evicted = Vec::new();
        for key in keys {
            if held <= budget_bytes {
                break;
            }
            if pos.current.as_ref() == Some(&key) {
                continue;
            }
            held -= self.entries.remove(&key).map_or(0, |d| d.bytes());
            evicted.push(key);
        }
        evicted
    }
}

/// The decoder workers: so far only how many there should be.
pub struct DecodePool;

impl DecodePool {
    /// The most decoders that run at once, however many cores there are.
    pub const MOST_WORKERS: usize = 3;

    /// How many decoders to run: `cores / 4 x processor_score / 4`, rounded, at
    /// least 1 and at most [`Self::MOST_WORKERS`]. `processor_score` is the health
    /// monitor's 0 to 4 reading of how free the processor is (4 is idle). On a
    /// 12-thread machine that is 3 at an idle processor, 2 at a busy one (2.0)
    /// and 1 at a saturated one.
    pub fn workers(cores: usize, processor_score: f32) -> usize {
        let free = (cores as f32 / 4.0) * (processor_score.clamp(0.0, 4.0) / 4.0);
        (free.round() as usize).clamp(1, Self::MOST_WORKERS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use storylight_pipeline::{DecodedImage, Samples};

    fn keys(n: usize) -> Vec<PathKey> {
        (0..n).map(|i| format!("p{i:02}")).collect()
    }

    fn at(screen: Screen, n: usize, index: usize) -> Position {
        let sequence = keys(n);
        Position { screen, current: Some(sequence[index].clone()), sequence, index: Some(index) }
    }

    /// The numbers in a queue's keys, `p08` as 8.
    fn numbers(queue: &[PathKey]) -> Vec<usize> {
        queue.iter().map(|k| k[1..].parse().unwrap()).collect()
    }

    const NOTHING_DECODED: &dyn Fn(&PathKey) -> Option<usize> = &|_| None;
    const EACH_100: &dyn Fn(&PathKey) -> usize = &|_| 100;

    /// Plan test 1. A pile of 20 at index 8: the first ten are [8, 9, 7, 10, 6, 11,
    /// 12, 5, 13, 14], i.e. after six beyond the current one the set is {-2..+4}
    /// and after nine it is {-3..+6}, JW's two examples. The budget stops the list
    /// (room for three entries: [8, 9, 7]), the current one stays on it even with
    /// no room at all, a side that runs out is skipped and not padded, and a stack
    /// is ordered the same way as a pile.
    #[test]
    fn next_to_decode_orders_current_then_two_forward_for_one_back_and_stops_at_the_budget() {
        for screen in [Screen::Develop, Screen::Stack] {
            let pos = at(screen, 20, 8);
            let all = next_to_decode(&pos, NOTHING_DECODED, usize::MAX, EACH_100);
            assert_eq!(numbers(&all)[..10], [8, 9, 7, 10, 6, 11, 12, 5, 13, 14], "{screen:?}");
            assert_eq!(all.len(), 20, "{screen:?}: with room for all, every photo once");
            let six_beyond: HashSet<usize> = numbers(&all)[1..7].iter().copied().collect();
            assert_eq!(six_beyond, (6..=12).filter(|n| *n != 8).collect::<HashSet<usize>>(), "{screen:?}: {{-2..+4}}");

            let three = next_to_decode(&pos, NOTHING_DECODED, 300, EACH_100);
            assert_eq!(numbers(&three), [8, 9, 7], "{screen:?}: room for three");
            let none = next_to_decode(&pos, NOTHING_DECODED, 0, EACH_100);
            assert_eq!(numbers(&none), [8], "{screen:?}: the current photo is wanted whatever the budget");
        }

        let front = next_to_decode(&at(Screen::Develop, 20, 1), NOTHING_DECODED, usize::MAX, EACH_100);
        assert_eq!(numbers(&front)[..7], [1, 2, 0, 3, 4, 5, 6], "no -2: skipped, not padded");
        let end = next_to_decode(&at(Screen::Develop, 20, 18), NOTHING_DECODED, usize::MAX, EACH_100);
        assert_eq!(numbers(&end)[..6], [18, 19, 17, 16, 15, 14], "no +2: the rest is behind");
        let first = next_to_decode(&at(Screen::Develop, 20, 0), NOTHING_DECODED, 500, EACH_100);
        assert_eq!(numbers(&first), [0, 1, 2, 3, 4], "nothing behind the first photo");

        let mut strayed = at(Screen::Develop, 20, 8);
        strayed.index = Some(40);
        assert_eq!(numbers(&next_to_decode(&strayed, NOTHING_DECODED, usize::MAX, EACH_100)), [8], "an index off the end");
        strayed.index = None;
        assert_eq!(numbers(&next_to_decode(&strayed, NOTHING_DECODED, usize::MAX, EACH_100)), [8], "no index");
        strayed.current = None;
        assert!(next_to_decode(&strayed, NOTHING_DECODED, usize::MAX, EACH_100).is_empty(), "no current photo");
    }

    /// Plan test 2. What is already decoded is left off the list but counts
    /// against the budget with the bytes it holds, so it takes room from the
    /// photos behind it.
    #[test]
    fn next_to_decode_skips_what_is_already_decoded_and_counts_it_against_the_budget() {
        let pos = at(Screen::Develop, 20, 8);
        let held = |k: &PathKey| match k.as_str() {
            "p09" => Some(100),
            "p07" => Some(250),
            _ => None,
        };
        // 8 costs 100, 9 holds 100, 7 holds 250 (450 so far), 10 makes 550, 6 makes 650.
        let q = next_to_decode(&pos, &held, 650, EACH_100);
        assert_eq!(numbers(&q), [8, 10, 6], "9 and 7 are left off the list and take 350 of the 650");
        let q = next_to_decode(&pos, &held, 649, EACH_100);
        assert_eq!(numbers(&q), [8, 10], "one byte less and 6 does not fit");

        let current_held = |k: &PathKey| (k == "p08").then_some(100);
        let q = next_to_decode(&pos, &current_held, 300, EACH_100);
        assert_eq!(numbers(&q), [9, 7], "the current photo is decoded: it is not listed but it holds 100 of the 300");
        let q = next_to_decode(&pos, &|_: &PathKey| Some(100), usize::MAX, EACH_100);
        assert!(q.is_empty(), "everything decoded: nothing to decode");
    }

    /// Plan test 3. In the Library with no stack open the list is the current
    /// photo and nothing beyond it, however many frames are visible; on Home it is
    /// empty even with a current photo; with no current photo there is nothing.
    #[test]
    fn next_to_decode_is_empty_beyond_current_in_the_library_grid_and_empty_on_home() {
        let library = at(Screen::Library, 20, 8);
        assert_eq!(numbers(&next_to_decode(&library, NOTHING_DECODED, usize::MAX, EACH_100)), [8]);
        let mut grid = library.clone();
        grid.current = None;
        assert!(next_to_decode(&grid, NOTHING_DECODED, usize::MAX, EACH_100).is_empty(), "the grid with no focus");
        assert!(next_to_decode(&at(Screen::Home, 20, 8), NOTHING_DECODED, usize::MAX, EACH_100).is_empty(), "Home");
    }

    fn image(bytes: usize) -> Decoded {
        Decoded::Image(Arc::new(DecodedImage {
            samples: Samples::Rgba8(vec![0; bytes]),
            w: 1,
            h: 1,
            full_w: 1,
            full_h: 1,
            orientation: 1,
            decode_ms: 0.0,
        }))
    }

    fn store_of(entries: &[&str]) -> DecodeStore {
        let mut s = DecodeStore::new();
        for k in entries {
            s.insert(k.to_string(), image(100));
        }
        s
    }

    fn held(s: &DecodeStore, from: &[PathKey]) -> Vec<usize> {
        numbers(&from.iter().filter(|k| s.get(k).is_some()).cloned().collect::<Vec<_>>())
    }

    /// Plan test 5. An insert never evicts. A recompute evicts the entries the list
    /// ranks last first, down to the budget: the ones off the list, then the
    /// farthest from the current photo (at equal distance the one behind it, as the
    /// list wants the one ahead sooner), and never the current photo, whatever the
    /// budget.
    #[test]
    fn the_store_evicts_farthest_from_current_first_and_never_the_current() {
        let pos = at(Screen::Develop, 20, 8);
        let mut s = store_of(&["p08", "p09", "p07", "p10", "p06", "p11", "p12", "gone"]);
        assert_eq!(s.len(), 8, "inserting evicts nothing");
        assert_eq!(s.bytes(), 800);
        s.insert("p08".into(), image(100));
        assert_eq!(s.bytes(), 800, "an insert replaces the earlier decode of that photo");

        let evicted = s.recompute(&pos, 700);
        assert_eq!(evicted, ["gone"], "a photo that is not on the list goes first");
        let evicted = s.recompute(&pos, 400);
        assert_eq!(evicted, ["p12", "p11", "p06"], "then the farthest, one at a time, until it fits");
        assert_eq!(held(&s, &pos.sequence), [7, 8, 9, 10]);
        assert!(s.recompute(&pos, 400).is_empty(), "already within the budget: nothing to do");

        let mut s = store_of(&["p05", "p12", "p08"]);
        s.recompute(&pos, 200);
        assert_eq!(held(&s, &pos.sequence), [8, 12], "-3 is wanted after +4: it goes first");

        let mut s = store_of(&["p07", "p08", "p09"]);
        let evicted = s.recompute(&pos, 0);
        assert_eq!(evicted, ["p07", "p09"], "everything but the current photo, the farthest first");
        assert_eq!(held(&s, &pos.sequence), [8], "the current photo stays at a budget of nothing");

        let mut s = store_of(&["p07", "p09"]);
        assert_eq!(s.recompute(&pos, 0), ["p07", "p09"], "the current photo is not decoded: everything else goes");
        assert_eq!(s.len(), 0);
    }

    /// Plan test 6. 40% of what would be free with the cache empty: with 4 GB
    /// available and 93 MB entries the budget holds 17; another app takes 3 GB and
    /// it holds 4; and the cache filling itself (its decodes count as used memory,
    /// so available falls by what it holds) leaves the budget where it was.
    #[test]
    fn budget_follows_available_memory_and_filling_the_cache_does_not_shrink_it() {
        const MB: usize = 1 << 20;
        const GB: usize = 1 << 30;
        let entry = 93 * MB;
        let entries = |budget: usize| budget / entry;
        assert_eq!(entries(budget_bytes(4 * GB, 0)), 17, "40% of 4 GB, 93 MB entries");
        assert_eq!(entries(budget_bytes(GB, 0)), 4, "another app took 3 GB");

        let empty = budget_bytes(4 * GB, 0);
        let filled = budget_bytes(4 * GB - 3 * GB / 2, 3 * GB / 2);
        assert_eq!(filled, empty, "the cache holds 1.5 GB and available is 1.5 GB lower: the same budget");
        assert_eq!(budget_bytes(0, 0), 0);
        assert!(budget_bytes(usize::MAX, usize::MAX) > usize::MAX / 2, "no overflow at the top");
    }

    /// Plan test 7. `round(cores / 4 x score / 4)`, at least 1 and at most 3: a
    /// 12-thread machine runs 3 at an idle processor (4.0), 2 at a busy one (2.0)
    /// and 1 at a saturated one (0.5); a 4-thread machine never more than 1.
    #[test]
    fn decode_pool_size_follows_cores_and_processor_score() {
        // (cores, score, workers)
        let table = [
            (12, 4.0, 3),   // idle
            (12, 3.0, 2),   // 2.25, rounded down
            (12, 2.0, 2),   // busy: 1.5, rounded up
            (12, 0.5, 1),   // saturated: 0.375 rounds to 0, but there is always one worker
            (8, 4.0, 2),
            (6, 4.0, 2),    // 1.5, rounded up
            (4, 4.0, 1),    // never above 1 on four threads
            (4, 0.0, 1),
            (1, 4.0, 1),
            (64, 4.0, 3),   // never above 3
            (12, 7.0, 3),   // a score past 4 counts as 4
            (12, f32::NAN, 1),
        ];
        for (cores, score, want) in table {
            assert_eq!(DecodePool::workers(cores, score), want, "{cores} cores at a processor score of {score}");
        }
    }
}
