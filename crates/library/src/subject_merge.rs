//! Subject continuity across a stack boundary (#1031): a post-merge on the stacks the clustering made. It only ever MERGES two neighbouring stacks, never splits one
//! or moves a frame, and it leaves `cluster_items` and the signatures as they are.
//!
//! JW's dog walks across the rocks: each step moves the whole-frame signature too far for the clustering, but it is the same subject, in about the same place, a
//! fraction of a second later. So when the last frame of one stack and the first of the next are at most [`SECS`] apart, both have subject boxes covering at least
//! [`MIN_BOX_SHARE`] of the frame (the guard that keeps a bird in the sky, or a flight row, apart), share a subject class, their boxes cover about the same cells of a
//! [`COLS`] x [`ROWS`] grid ([`MIN_CELL_OVERLAP`]), and today's whole-frame distance is at most [`MAX_DISTANCE`], the two stacks are one. Measured on JW's collections
//! (board 4090): the walkers join, the lying nine stay one stack apart from them, Alderbrook's flight rows stay apart, 7 same-bird bursts join.
//!
//! Pure: it is given the folder's frames in capture order (their stack, capture second, subject boxes if measured, distance to the frame before) and says which stacks
//! join and which frame pairs still wait for a measurement. Who measures, when it runs and what is written are the caller's (app `stacking.rs`).

/// The version of the rule as a whole (the constants below and how boxes are read). A collection the later pass has been run on is marked with it; a change to any
/// constant that can change what joins raises it, and every collection is looked at once more on its next open.
pub const RULE_VERSION: u32 = 1;
/// Two boundary frames are neighbours when at most this many seconds apart.
pub const SECS: i64 = 1;
/// Both frames' subject boxes together must cover at least this share of the frame (0..1). 2% still let pieces of a flight row join; 10% broke the walkers.
pub const MIN_BOX_SHARE: f32 = 0.05;
/// The boxes' cells in common over the cells of either (0..1).
pub const MIN_CELL_OVERLAP: f32 = 0.35;
/// Today's whole-frame distance (the clustering's own scale, 0..64) across the boundary must be at most this.
pub const MAX_DISTANCE: f32 = 29.0;
/// The grid the boxes are compared on.
pub const COLS: usize = 6;
pub const ROWS: usize = 5;
/// A box is grown by this share of its size on each side before its cells are taken.
pub const GROW: f32 = 0.10;

/// One subject the detector found: a box in fractions of the frame (x1, y1, x2, y2) and its class.
#[derive(Clone, Debug, PartialEq)]
pub struct SubjectBox {
    pub rect: [f32; 4],
    pub class: String,
}

/// One frame as the rule sees it, in capture order: which stack the clustering put it in (any id, equal ids are one stack: a stack's frames need not be next to each
/// other in time, the clustering's second pass can leave a frame of another stack between them), whether that stack is the clustering's alone (`mergeable` is
/// false for anything a person made or touched: a kept stack, a named one, a manual one), the capture second, what is known of the frame's subjects (`None`: not
/// measured yet; `Some(&[])`: measured, none found) and the whole-frame distance from the frame before it.
#[derive(Clone, Copy, Debug)]
pub struct FrameFacts<'a> {
    pub stack: usize,
    pub mergeable: bool,
    pub epoch: i64,
    pub boxes: Option<&'a [SubjectBox]>,
    pub dist_prev: f32,
}

/// What the rule says.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    /// Sets of stack ids that become one stack each (2 or more ids, in the order their first frames come).
    pub joins: Vec<Vec<usize>>,
    /// Frames `i` that could still join their stack to the one before (the pair `i - 1`, `i` passes the cheap tests) but lack a measured box on one side: both frames
    /// of the pair are the ones to measure.
    pub waiting: Vec<usize>,
}

/// The cells of the grid the boxes cover (bit `row * COLS + col`).
fn cells_of(boxes: &[SubjectBox]) -> u32 {
    let mut m = 0u32;
    for b in boxes {
        let r = b.rect;
        let (w, h) = (r[2] - r[0], r[3] - r[1]);
        let r = [(r[0] - w * GROW).max(0.0), (r[1] - h * GROW).max(0.0), (r[2] + w * GROW).min(1.0), (r[3] + h * GROW).min(1.0)];
        for cy in 0..ROWS {
            for cx in 0..COLS {
                let (u, v) = ((cx as f32 + 0.5) / COLS as f32, (cy as f32 + 0.5) / ROWS as f32);
                if u >= r[0] && u <= r[2] && v >= r[1] && v <= r[3] {
                    m |= 1 << (cy * COLS + cx);
                }
            }
        }
    }
    m
}

/// The share of the frame the boxes cover, summed and capped at 1.
fn share_of(boxes: &[SubjectBox]) -> f32 {
    boxes
        .iter()
        .map(|b| (b.rect[2].min(1.0) - b.rect[0].max(0.0)).max(0.0) * (b.rect[3].min(1.0) - b.rect[1].max(0.0)).max(0.0))
        .sum::<f32>()
        .min(1.0)
}

fn overlap(a: u32, b: u32) -> f32 {
    let u = (a | b).count_ones();
    if u == 0 {
        1.0
    } else {
        (a & b).count_ones() as f32 / u as f32
    }
}

fn shares_a_class(a: &[SubjectBox], b: &[SubjectBox]) -> bool {
    a.iter().any(|x| b.iter().any(|y| x.class == y.class))
}

/// Whether the two measured edges are one subject by the rule (the cheap tests, time and distance, have passed already).
fn same_subject(a: &[SubjectBox], b: &[SubjectBox]) -> bool {
    !a.is_empty() && !b.is_empty() && share_of(a) >= MIN_BOX_SHARE && share_of(b) >= MIN_BOX_SHARE && shares_a_class(a, b) && overlap(cells_of(a), cells_of(b)) >= MIN_CELL_OVERLAP
}

/// Which stacks join. A pair of frames next to each other in capture order that are in different stacks is looked at only when both stacks are mergeable, the
/// frames are at most [`SECS`] apart and the distance is at most [`MAX_DISTANCE`] (so the detector is asked for no frame the cheap tests already rule out); with a
/// box missing the pair is `waiting`, with both measured it is decided. Joins are transitive.
pub fn plan(frames: &[FrameFacts]) -> Plan {
    let top = frames.iter().map(|f| f.stack).max().map_or(0, |m| m + 1);
    let mut parent: Vec<usize> = (0..top).collect();
    fn find(p: &mut [usize], i: usize) -> usize {
        if p[i] != i {
            let r = find(p, p[i]);
            p[i] = r;
        }
        p[i]
    }
    let mut waiting = Vec::new();
    let mut joined = std::collections::BTreeSet::new();
    for i in 1..frames.len() {
        let (a, b) = (&frames[i - 1], &frames[i]);
        if a.stack == b.stack || !a.mergeable || !b.mergeable || b.epoch - a.epoch > SECS || b.dist_prev > MAX_DISTANCE {
            continue;
        }
        match (a.boxes, b.boxes) {
            (Some(x), Some(y)) => {
                if same_subject(x, y) {
                    let (ra, rb) = (find(&mut parent, a.stack), find(&mut parent, b.stack));
                    parent[ra] = rb;
                    joined.insert(a.stack);
                    joined.insert(b.stack);
                }
            }
            _ => waiting.push(i),
        }
    }
    let mut sets: Vec<Vec<usize>> = Vec::new();
    let mut root_at: std::collections::HashMap<usize, usize> = std::collections::HashMap::new();
    for f in frames {
        if !joined.contains(&f.stack) {
            continue;
        }
        let r = find(&mut parent, f.stack);
        let at = *root_at.entry(r).or_insert_with(|| {
            sets.push(Vec::new());
            sets.len() - 1
        });
        if !sets[at].contains(&f.stack) {
            sets[at].push(f.stack);
        }
    }
    Plan { joins: sets, waiting }
}

/// The subject boxes of one frame, from its stored analysis record: `None` when it has none (not measured, or the person model was not there to look), else the
/// persons and objects found (possibly none).
pub fn stored_boxes(path: &str) -> Option<Vec<SubjectBox>> {
    let s = crate::analysis::stored(std::path::Path::new(path))?.subjects.filter(|s| s.persons_searched)?;
    let mut v: Vec<SubjectBox> = s.persons.iter().map(|p| SubjectBox { rect: [p.rect.x1, p.rect.y1, p.rect.x2, p.rect.y2], class: "person".into() }).collect();
    v.extend(s.objects.iter().map(|o| SubjectBox { rect: [o.rect.x1, o.rect.y1, o.rect.x2, o.rect.y2], class: o.class.clone() }));
    Some(v)
}

/// What [`find`] found.
#[derive(Debug, Default)]
pub struct Found {
    /// Indexes into the groupings given: sets that become one stack each (earliest first).
    pub joins: Vec<Vec<usize>>,
    /// Frames, in capture order, whose subject boxes are not stored yet and that a pair still waiting on them needs measured.
    pub to_measure: Vec<String>,
}

/// Run the rule over the clustering's groupings. `sigs` are the frames' signatures by path (a frame without one never pairs), `mergeable` says which groupings the
/// clustering alone made (not named, kept, manual or touched by a user merge or split), `boxes` gives a frame's boxes ([`stored_boxes`] in the app; called only for
/// frames of pairs that pass the cheap tests).
pub fn find(
    groupings: &[crate::Grouping],
    sigs: &std::collections::HashMap<String, crate::Signature>,
    mergeable: impl Fn(&crate::Grouping) -> bool,
    boxes: impl Fn(&str) -> Option<Vec<SubjectBox>>,
) -> Found {
    // the frames of all stacks in capture order, each with its grouping's index
    let mut order: Vec<(usize, &crate::Frame)> = groupings.iter().enumerate().flat_map(|(k, g)| g.frames.iter().map(move |f| (k, f))).collect();
    order.sort_by(|a, b| (a.1.epoch, &a.1.filename).cmp(&(b.1.epoch, &b.1.filename)));
    let ok: Vec<bool> = groupings.iter().map(&mergeable).collect();
    let n = order.len();
    let near = |i: usize| i > 0 && order[i - 1].0 != order[i].0 && ok[order[i - 1].0] && ok[order[i].0] && order[i].1.epoch - order[i - 1].1.epoch <= SECS;
    let dist = |i: usize| match (sigs.get(&order[i - 1].1.path), sigs.get(&order[i].1.path)) {
        (Some(a), Some(b)) => crate::distance(a, b),
        _ => f32::MAX,
    };
    // Only a pair that passes the cheap tests needs boxes: the facts carry the boxes of those frames only.
    let held: Vec<Option<Vec<SubjectBox>>> = (0..n)
        .map(|i| if (near(i) && dist(i) <= MAX_DISTANCE) || (i + 1 < n && near(i + 1) && dist(i + 1) <= MAX_DISTANCE) { boxes(&order[i].1.path) } else { None })
        .collect();
    let facts: Vec<FrameFacts> = (0..n)
        .map(|i| FrameFacts { stack: order[i].0, mergeable: ok[order[i].0], epoch: order[i].1.epoch, boxes: held[i].as_deref(), dist_prev: if i == 0 { 0.0 } else { dist(i) } })
        .collect();
    let p = plan(&facts);
    let mut to_measure: Vec<String> = Vec::new();
    for &i in &p.waiting {
        for j in [i - 1, i] {
            if held[j].is_none() && !to_measure.contains(&order[j].1.path) {
                to_measure.push(order[j].1.path.clone());
            }
        }
    }
    let mut joins = p.joins;
    for j in &mut joins {
        j.sort_by_key(|&k| groupings[k].frames.iter().map(|f| f.epoch).min());
    }
    Found { joins, to_measure }
}

/// What [`merge`] did.
#[derive(Debug, Default)]
pub struct Merged {
    /// How many stacks joined another (stacks before minus stacks after).
    pub joined: usize,
    pub to_measure: Vec<String>,
}

/// [`find`], and the joins made with `merge_groupings` (the earliest stack's key survives); nothing else changes.
pub fn merge(
    dir: &str,
    groupings: Vec<crate::Grouping>,
    sigs: &std::collections::HashMap<String, crate::Signature>,
    mergeable: impl Fn(&crate::Grouping) -> bool,
    boxes: impl Fn(&str) -> Option<Vec<SubjectBox>>,
) -> (Vec<crate::Grouping>, Merged) {
    let found = find(&groupings, sigs, mergeable, boxes);
    if found.joins.is_empty() {
        return (groupings, Merged { joined: 0, to_measure: found.to_measure });
    }
    let keys: Vec<Vec<String>> = found.joins.iter().map(|j| j.iter().map(|&k| groupings[k].key.clone()).collect()).collect();
    let before = groupings.len();
    let mut out = groupings;
    for k in &keys {
        out = crate::merge_groupings(out, k, dir);
    }
    let joined = before - out.len();
    (out, Merged { joined, to_measure: found.to_measure })
}

#[cfg(test)]
mod tests {
    use super::*;

    const COURTHOUSE: &str = include_str!("subject_merge_fixtures/courthouse.csv");
    const ALDERBROOK: &str = include_str!("subject_merge_fixtures/alderbrook.csv");

    struct Row {
        file: String,
        epoch: i64,
        stack: usize,
        dist_prev: f32,
        boxes: Vec<SubjectBox>,
    }

    fn rows(csv: &str) -> Vec<Row> {
        csv.lines()
            .skip(1)
            .map(|l| {
                let c: Vec<&str> = l.splitn(5, ',').collect();
                let boxes = c[4]
                    .split('|')
                    .filter(|b| !b.is_empty())
                    .map(|b| {
                        let (class, r) = b.split_once(':').unwrap();
                        let v: Vec<f32> = r.split(',').map(|x| x.parse().unwrap()).collect();
                        SubjectBox { rect: [v[0], v[1], v[2], v[3]], class: class.to_string() }
                    })
                    .collect();
                Row { file: c[0].to_string(), epoch: c[1].parse().unwrap(), stack: c[2].parse().unwrap(), dist_prev: c[3].parse().unwrap_or(0.0), boxes }
            })
            .collect()
    }

    /// The fixture's frames as the rule sees them.
    fn facts<'a>(rows: &'a [Row], mergeable: impl Fn(usize) -> bool) -> Vec<FrameFacts<'a>> {
        rows.iter().map(|r| FrameFacts { stack: r.stack, mergeable: mergeable(r.stack), epoch: r.epoch, boxes: Some(&r.boxes), dist_prev: r.dist_prev }).collect()
    }

    /// Frames in each join.
    fn frame_counts(plan: &Plan, rows: &[Row]) -> Vec<usize> {
        plan.joins.iter().map(|j| rows.iter().filter(|r| j.contains(&r.stack)).count()).collect()
    }

    fn stem(file: &str) -> u32 {
        let s = file.rsplit_once('.').map_or(file, |x| x.0);
        s[4..8].parse().unwrap() // _T1A4737-2 -> 4737
    }

    /// The acceptance on JW's Courthouse Falls frames (board 4083): the walkers (17:21:35-38, frames 2983-2991) are one stack, the lying nine (2972-2980) are one stack,
    /// and the two are apart. Numbers only: capture seconds, distances and boxes, no pictures.
    #[test]
    fn the_walkers_join_the_lying_nine_stay_one_stack_and_the_two_stay_apart() {
        let r = rows(COURTHOUSE);
        let p = plan(&facts(&r, |_| true));
        // a frame's stack after the joins: its own id, or the id of the first stack in its join
        let stack_of = |n: u32| -> usize {
            let s = r.iter().find(|x| stem(&x.file) == n).unwrap().stack;
            p.joins.iter().find(|j| j.contains(&s)).map_or(s, |j| j[0])
        };
        let walkers: std::collections::BTreeSet<usize> = (2983..=2991).map(stack_of).collect();
        assert_eq!(walkers.len(), 1, "the walkers are one stack: {walkers:?}");
        let lying: std::collections::BTreeSet<usize> = (2972..=2980).map(stack_of).collect();
        assert_eq!(lying.len(), 1, "the lying nine are one stack: {lying:?}");
        assert_ne!(stack_of(2975), stack_of(2985), "and the two are apart");
    }

    /// Alderbrook's 512 frames: exactly the 7 same-bird merges, none of the flight rows. The 13-frame small-bird row (_T1A4998..5033) and the 11-frame mud-flat flight row
    /// (_T1A4737..4747) stay apart, in whole and in pieces.
    #[test]
    fn alderbrook_joins_the_seven_same_bird_bursts_and_no_flight_row() {
        let r = rows(ALDERBROOK);
        let p = plan(&facts(&r, |_| true));
        assert_eq!(frame_counts(&p, &r), vec![2, 4, 7, 2, 3, 4, 3], "the merges, in frames each: {:?}", p.joins);
        let joined: std::collections::HashSet<usize> = p.joins.iter().flatten().copied().collect();
        for (from, to) in [(4737u32, 4747u32), (4998, 5033)] {
            let any = r.iter().any(|x| (from..=to).contains(&stem(&x.file)) && joined.contains(&x.stack));
            assert!(!any, "no frame of {from}..{to} joins");
        }
        assert!(p.waiting.is_empty(), "every box is measured here, so nothing waits");
    }

    /// Merge-only: the rule only names stacks to join; each stack is in at most one join, and every join has two or more.
    #[test]
    fn a_stack_is_in_at_most_one_join() {
        let r = rows(ALDERBROOK);
        let p = plan(&facts(&r, |_| true));
        let mut seen = std::collections::HashSet::new();
        for j in &p.joins {
            assert!(j.len() >= 2, "{j:?}");
            for s in j {
                assert!(seen.insert(*s), "stack {s} is in two joins");
            }
        }
    }

    /// A stack a person made or touched (kept, named, manual: `mergeable` false) never joins another, whatever the pictures say.
    #[test]
    fn a_hand_edited_stack_never_joins() {
        let r = rows(ALDERBROOK);
        let every = plan(&facts(&r, |_| true));
        let joining: Vec<usize> = every.joins.iter().flatten().copied().collect();
        // every stack that would join is hand-edited: nothing joins
        assert!(plan(&facts(&r, |s| !joining.contains(&s))).joins.is_empty(), "with each joining stack hand-edited, nothing joins");
        // one stack of one join hand-edited: it is in no join, and the other joins stand
        let one = every.joins[0][0];
        let p = plan(&facts(&r, |s| s != one));
        assert!(p.joins.iter().all(|j| !j.contains(&one)), "the hand-edited stack is in no join");
        assert!(p.joins.len() >= every.joins.len() - 1, "the other joins stand");
    }

    /// A pair that passes the cheap tests but has no measured box on a side waits and joins nothing; one that fails them (a gap over a second, a distance over the limit)
    /// does not even wait, so the detector is asked for no frame it need not.
    #[test]
    fn a_missing_box_waits_and_a_pair_the_cheap_tests_rule_out_does_not() {
        let big = vec![SubjectBox { rect: [0.2, 0.2, 0.8, 0.8], class: "dog".into() }];
        let pair = |gap: i64, d: f32, second: Option<&[SubjectBox]>| -> Plan {
            let f = [
                FrameFacts { stack: 0, mergeable: true, epoch: 0, boxes: Some(&big), dist_prev: 0.0 },
                FrameFacts { stack: 1, mergeable: true, epoch: gap, boxes: second, dist_prev: d },
            ];
            plan(&f)
        };
        assert_eq!(pair(1, 20.0, None), Plan { joins: vec![], waiting: vec![1] }, "a missing box waits");
        assert_eq!(pair(1, 20.0, Some(&big)), Plan { joins: vec![vec![0, 1]], waiting: vec![] }, "measured and alike: joined");
        assert!(pair(2, 20.0, None).waiting.is_empty(), "two seconds apart: no question to ask");
        assert!(pair(1, 30.0, None).waiting.is_empty(), "too far apart by the whole-frame distance: no question to ask");
        assert!(pair(1, 20.0, Some(&[])).joins.is_empty(), "measured, no subject found: nothing joins");
        let bird = vec![SubjectBox { rect: [0.2, 0.2, 0.8, 0.8], class: "bird".into() }];
        assert!(pair(1, 20.0, Some(&bird)).joins.is_empty(), "a different class does not join");
        let small = vec![SubjectBox { rect: [0.4, 0.4, 0.5, 0.5], class: "dog".into() }];
        assert!(pair(1, 20.0, Some(&small)).joins.is_empty(), "a box under the share guard does not join (1% of the frame)");
    }

    fn stack_of_frames(names: &[(&str, i64)]) -> crate::Grouping {
        let items: Vec<(crate::Frame, u64)> = names
            .iter()
            .map(|(n, e)| {
                (
                    crate::Frame {
                        path: format!("c:/p/{n}"),
                        filename: n.to_string(),
                        captured: String::new(),
                        epoch: *e,
                        mtime: 0,
                        size: 0,
                        phash: String::new(),
                        raw: true,
                        ev: None,
                        iso: None,
                        unreadable: false,
                    },
                    0,
                )
            })
            .collect();
        crate::build_grouping("c:/p", items)
    }

    /// `merge` on real groupings: two stacks a second apart with the same big dog join into one that keeps the earlier stack's key; a named stack in the same place does
    /// not join; with a box not stored the pair is asked for, nothing joins.
    #[test]
    fn merge_joins_groupings_keeps_the_earlier_key_and_leaves_named_ones_and_asks_for_missing_boxes() {
        let dog = || Some(vec![SubjectBox { rect: [0.2, 0.2, 0.8, 0.8], class: "dog".into() }]);
        let sigs: std::collections::HashMap<String, crate::Signature> = ["a1", "a2", "b1", "b2"].iter().map(|n| (format!("c:/p/{n}.cr3"), crate::Signature::default())).collect();
        let mk = || vec![stack_of_frames(&[("a1.cr3", 10), ("a2.cr3", 11)]), stack_of_frames(&[("b1.cr3", 12), ("b2.cr3", 13)])];
        let (out, m) = merge("c:/p", mk(), &sigs, |_| true, |_| dog());
        assert_eq!((out.len(), m.joined, out[0].frames.len()), (1, 1, 4));
        assert_eq!(out[0].key, mk()[0].key, "the earlier stack's key survives");
        let (out, m) = merge("c:/p", mk(), &sigs, |g| g.frames[0].filename != "b1.cr3", |_| dog());
        assert_eq!((out.len(), m.joined), (2, 0), "a stack the clustering did not make alone never joins");
        let (out, m) = merge("c:/p", mk(), &sigs, |_| true, |p| if p.ends_with("b1.cr3") { None } else { dog() });
        assert_eq!((out.len(), m.joined, m.to_measure.clone()), (2, 0, vec!["c:/p/b1.cr3".to_string()]), "only the frame without boxes is asked for");
        let (out, _) = merge("c:/p", mk(), &std::collections::HashMap::new(), |_| true, |_| dog());
        assert_eq!(out.len(), 2, "no signatures, no pairs");
    }
}
