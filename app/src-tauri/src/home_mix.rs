//! Which collections Welcome draws from (#919): a mix of recent, less recent and older shoots, not the ones opened last.
//!
//! JW: "Too many of the images in 'Welcome' right now are [one shoot]. I have many collections, should be more diverse. Let's say 50% recent,
//! 25% somewhat more recent, 25% random from the past." The ruling (Tech Lead), by the collection's CAPTURE date, the date of its newest photo:
//!
//! - RECENT: the N most recently shot collections, N = max(8, ceil(recent tiles / 2)) so that the 2-per-collection cap leaves room for the 50% at
//!   any window size (the re-ruling: "JW's words are the 50/25/25 split; the 8 collections was my means, not his number"). LESS RECENT: the
//!   collections shot in the 12 months before the oldest of those N ("somewhat more recent" is read as the band just before the most recent).
//!   OLDER: everything else, drawn at random.
//! - A tile is in the tier of its collection. The tiles of a list (collections, stacks, photos) go in the pattern recent, less, recent, older, so
//!   any first part of a list is about 50/25/25, and the page may draw as many as fit.
//! - At most [`CAP`] tiles from one collection (its tile, its stacks and its photos all count), and a tile is not from the same collection as the
//!   one before it. Never blank: a tier that cannot fill its share passes the slot to the older one, then the less recent, then the recent; a
//!   small catalog that cannot fill under the cap raises the cap before it leaves a slot empty.
//! - Random changes with the seed (one per visit to Welcome) and with nothing else: the same seed and catalog give the same tiles.
//!
//! Everything here is plain data and functions, no catalog and no disk, so the tests run the whole choice over invented collections.

/// The most tiles from one collection, until a catalog too small for that is given more.
pub const CAP: u32 = 2;
/// The fewest of the most recently shot collections that are RECENT.
pub const RECENT_COLLECTIONS: usize = 8;

/// How many collections are RECENT when Welcome is given `slots` tiles to draw from: half of the tiles are RECENT, and under the cap each
/// collection holds [`CAP`] of them, so max(8, ceil(slots / 2 / CAP)).
pub fn recent_count(slots: usize) -> usize {
    RECENT_COLLECTIONS.max((slots / 2).div_ceil(CAP as usize))
}
/// The band before them that is LESS RECENT: twelve months, in seconds.
pub const LESS_RECENT_SECS: i64 = 365 * 24 * 3600;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Tier {
    Recent,
    Less,
    Older,
}

impl Tier {
    pub fn name(self) -> &'static str {
        match self {
            Tier::Recent => "recent",
            Tier::Less => "less_recent",
            Tier::Older => "older",
        }
    }
    fn index(self) -> usize {
        match self {
            Tier::Recent => 0,
            Tier::Less => 1,
            Tier::Older => 2,
        }
    }
}

/// The tier a slot of a list is for: recent, less recent, recent, older, round again.
pub fn slot_tier(k: usize) -> Tier {
    [Tier::Recent, Tier::Less, Tier::Recent, Tier::Older][k % 4]
}

/// The tiers of collections whose newest photos were taken at `newest` (Unix seconds; `None` for a collection with no capture date known,
/// which counts as older than any that has one), the `recent_n` most recently shot being RECENT ([`recent_count`]). Answers each collection's
/// tier, in the order given.
pub fn tiers_of(newest: &[Option<i64>], recent_n: usize) -> Vec<Tier> {
    let mut order: Vec<usize> = (0..newest.len()).collect();
    // newest first; a collection without a date after every one with a date
    order.sort_by_key(|&i| std::cmp::Reverse(newest[i].unwrap_or(i64::MIN)));
    let mut out = vec![Tier::Older; newest.len()];
    let recent = &order[..recent_n.min(order.len())];
    for &i in recent {
        out[i] = Tier::Recent;
    }
    let Some(&last) = recent.last() else { return out };
    let Some(edge) = newest[last] else { return out };
    for &i in &order[recent.len()..] {
        if newest[i].is_some_and(|t| t >= edge - LESS_RECENT_SECS) {
            out[i] = Tier::Less;
        }
    }
    out
}

/// A small, seedable generator (splitmix64): the choice must be the same for the same seed on any build.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = (self.next() % (i as u64 + 1)) as usize;
            v.swap(i, j);
        }
    }
}

/// Hands out collections for the slots of Welcome: the tiers, the cap and the neighbour rule.
pub struct Mixer {
    tiers: Vec<Tier>,
    /// The collections of each tier, in this visit's random order.
    by_tier: [Vec<usize>; 3],
    used: Vec<u32>,
    last: Option<usize>,
}

impl Mixer {
    pub fn new(tiers: Vec<Tier>, seed: u64) -> Mixer {
        let mut rng = Rng::new(seed);
        let mut by_tier: [Vec<usize>; 3] = Default::default();
        for (i, t) in tiers.iter().enumerate() {
            by_tier[t.index()].push(i);
        }
        for list in by_tier.iter_mut() {
            rng.shuffle(list);
        }
        let used = vec![0; tiers.len()];
        Mixer { tiers, by_tier, used, last: None }
    }

    pub fn tier(&self, i: usize) -> Tier {
        self.tiers[i]
    }

    /// How many tiles the collection has been given.
    pub fn used(&self, i: usize) -> u32 {
        self.used[i]
    }

    /// A new list starts: its first tile has no neighbour before it.
    pub fn new_list(&mut self) {
        self.last = None;
    }

    /// The collection for a slot that wants `wanted`, for which `ok(i)` says the collection can give the kind of tile the slot is. Answers the
    /// collection and the tier it is in (not `wanted`, when that tier had nothing); None only when no collection can give one at any cap.
    /// The tile is counted against the collection.
    pub fn pick(&mut self, wanted: Tier, mut ok: impl FnMut(usize) -> bool) -> Option<(usize, Tier)> {
        let spill = [wanted, Tier::Older, Tier::Less, Tier::Recent];
        let mut tried: Vec<Tier> = Vec::new();
        for t in spill {
            if !tried.contains(&t) {
                tried.push(t);
            }
        }
        let most = self.used.iter().copied().max().unwrap_or(0).max(CAP);
        for cap in CAP..=most + 1 {
            for &tier in &tried {
                // the ones not used yet first, then any under the cap; never the one just before when another will do
                for (floor, allow_last) in [(0, false), (CAP, false), (0, true), (CAP, true)] {
                    let limit = if floor == 0 { 1 } else { cap };
                    let found = self.by_tier[tier.index()].iter().copied().find(|&i| {
                        self.used[i] < limit && (allow_last || self.last != Some(i)) && ok(i)
                    });
                    if let Some(i) = found {
                        self.used[i] += 1;
                        self.last = Some(i);
                        return Some((i, tier));
                    }
                }
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 24 * 3600;

    /// 40 collections over five years, one shoot every 45 days, the newest at day 0.
    fn forty() -> Vec<Option<i64>> {
        (0..40).map(|i| Some(1_800_000_000 - i * 45 * DAY)).collect()
    }

    #[test]
    fn the_eight_newest_are_recent_the_year_before_them_is_less_recent_and_the_rest_older() {
        let t = tiers_of(&forty(), 8);
        assert_eq!(t.iter().filter(|x| **x == Tier::Recent).count(), 8);
        assert!(t[..8].iter().all(|x| *x == Tier::Recent));
        // the 8th was shot 7 * 45 days back; the year before it holds the next 365 / 45 = 8 shoots
        let less = t.iter().filter(|x| **x == Tier::Less).count();
        assert_eq!(less, 8, "{t:?}");
        assert!(t[8..16].iter().all(|x| *x == Tier::Less));
        assert!(t[16..].iter().all(|x| *x == Tier::Older));
    }

    #[test]
    fn a_collection_without_a_capture_date_is_older_than_any_with_one() {
        let mut n = forty();
        n[0] = None; // the newest has no date known
        let t = tiers_of(&n, 8);
        assert_eq!(t[0], Tier::Older);
        assert_eq!(t[8], Tier::Recent, "the next newest takes its place");
    }

    #[test]
    fn a_catalog_of_three_is_all_recent() {
        assert_eq!(tiers_of(&[Some(5), Some(9), None], 8), [Tier::Recent; 3]);
        assert!(tiers_of(&[], 8).is_empty());
    }

    /// Walks Welcome's lists the way the app does: 10 collection tiles, 10 stack tiles, 48 photos.
    fn walk(tiers: Vec<Tier>, seed: u64, lists: &[usize]) -> Vec<Vec<(usize, Tier)>> {
        let mut m = Mixer::new(tiers, seed);
        lists
            .iter()
            .map(|&n| {
                m.new_list();
                (0..n).filter_map(|k| m.pick(slot_tier(k), |_| true)).collect()
            })
            .collect()
    }

    #[test]
    fn forty_collections_give_about_half_recent_a_quarter_less_and_a_quarter_older_with_none_over_the_cap() {
        // a window's worth of tiles: 10 collections, 6 stacks, 16 photos (the 8 recent collections hold 16 tiles under the cap, half of 32)
        let tiers = tiers_of(&forty(), 8);
        let got = walk(tiers, 7, &[10, 6, 16]);
        let all: Vec<_> = got.iter().flatten().collect();
        assert_eq!(all.len(), 32, "no slot is left empty");
        let n = |t: Tier| all.iter().filter(|(_, x)| *x == t).count() as f32 / all.len() as f32;
        assert!((n(Tier::Recent) - 0.5).abs() < 0.08, "recent {}", n(Tier::Recent));
        assert!((n(Tier::Less) - 0.25).abs() < 0.08, "less {}", n(Tier::Less));
        assert!((n(Tier::Older) - 0.25).abs() < 0.08, "older {}", n(Tier::Older));
        let mut per = std::collections::HashMap::new();
        for (i, _) in all.iter().copied() {
            *per.entry(*i).or_insert(0) += 1;
        }
        assert!(per.values().all(|&c| c <= CAP as usize), "no collection more than twice: {per:?}");
        // and the whole supply (68 tiles) is under the cap too, the surplus going to the older tiers
        let big = walk(tiers_of(&forty(), 8), 7, &[10, 10, 48]);
        let mut per = std::collections::HashMap::new();
        for (i, _) in big.iter().flatten() {
            *per.entry(*i).or_insert(0) += 1;
        }
        assert_eq!(big.iter().map(Vec::len).sum::<usize>(), 68);
        assert!(per.values().all(|&c| c <= CAP as usize), "{per:?}");
    }

    #[test]
    fn the_recent_tier_widens_with_the_window_so_the_split_holds_at_any_size() {
        assert_eq!(recent_count(0), 8);
        assert_eq!(recent_count(32), 8);
        assert_eq!(recent_count(64), 16);
        assert_eq!(recent_count(68), 17);
        // 64 tiles over 40 collections: 10 collections, 10 stacks, 44 photos; the 16 most recent are RECENT (32 tiles under the cap = 50%)
        let tiers = tiers_of(&forty(), recent_count(64));
        assert_eq!(tiers.iter().filter(|t| **t == Tier::Recent).count(), 16);
        for seed in 0..10 {
            let got = walk(tiers.clone(), seed, &[10, 10, 44]);
            let all: Vec<_> = got.iter().flatten().collect();
            assert_eq!(all.len(), 64, "seed {seed}: no slot is empty");
            let n = |t: Tier| all.iter().filter(|(_, x)| *x == t).count() as f32 / all.len() as f32;
            assert!((n(Tier::Recent) - 0.5).abs() < 0.06, "seed {seed}: recent {}", n(Tier::Recent));
            assert!((n(Tier::Less) - 0.25).abs() < 0.06, "seed {seed}: less {}", n(Tier::Less));
            assert!((n(Tier::Older) - 0.25).abs() < 0.06, "seed {seed}: older {}", n(Tier::Older));
            let mut per = std::collections::HashMap::new();
            for (i, _) in all.iter().copied() {
                *per.entry(*i).or_insert(0) += 1;
            }
            assert!(per.values().all(|&c| c <= CAP as usize), "seed {seed}: {per:?}");
        }
    }

    #[test]
    fn the_first_part_of_a_list_is_already_the_mix() {
        let got = walk(tiers_of(&forty(), 8), 3, &[48]);
        let first: Vec<_> = got[0].iter().take(20).collect();
        let recent = first.iter().filter(|(_, t)| *t == Tier::Recent).count();
        assert!((9..=11).contains(&recent), "of the first 20, {recent} are recent");
    }

    #[test]
    fn a_tile_is_never_from_the_same_collection_as_the_one_before() {
        for seed in 0..20 {
            let got = walk(tiers_of(&forty(), 8), seed, &[10, 10, 48]);
            for list in &got {
                for w in list.windows(2) {
                    assert_ne!(w[0].0, w[1].0, "seed {seed}");
                }
            }
        }
    }

    #[test]
    fn three_collections_fill_every_slot_by_raising_the_cap() {
        let got = walk(tiers_of(&[Some(3), Some(2), Some(1)], 8), 1, &[10, 10, 48]);
        assert_eq!(got.iter().map(Vec::len).collect::<Vec<_>>(), [10, 10, 48], "no blanks");
    }

    #[test]
    fn a_tier_that_cannot_fill_its_share_passes_the_slots_on() {
        // 9 collections: 8 recent and 1 less recent, nothing older: the older slots go to the less recent, then the recent
        let n: Vec<_> = (0..9).map(|i| Some(1_000_000_000 - i * 10 * DAY)).collect();
        let got = walk(tiers_of(&n, 8), 4, &[10]);
        assert_eq!(got[0].len(), 10);
    }

    #[test]
    fn a_collection_that_cannot_give_the_kind_is_passed_over() {
        let tiers = tiers_of(&forty(), 8);
        let mut m = Mixer::new(tiers, 2);
        // only the odd ones can give a stack
        for k in 0..10 {
            let (i, _) = m.pick(slot_tier(k), |i| i % 2 == 1).unwrap();
            assert_eq!(i % 2, 1);
        }
        assert!(m.pick(Tier::Recent, |_| false).is_none(), "nothing can give: no slot is invented");
    }

    #[test]
    fn the_same_seed_gives_the_same_tiles_and_another_seed_a_different_older_tier() {
        let t = tiers_of(&forty(), 8);
        let a = walk(t.clone(), 11, &[10, 10, 48]);
        let b = walk(t.clone(), 11, &[10, 10, 48]);
        assert_eq!(a, b, "one visit draws one set");
        let older = |g: &Vec<Vec<(usize, Tier)>>| -> Vec<usize> { g.iter().flatten().filter(|(_, t)| *t == Tier::Older).map(|(i, _)| *i).collect() };
        let c = walk(t, 12, &[10, 10, 48]);
        assert_ne!(older(&a), older(&c), "a new visit draws other old shoots");
    }
}
