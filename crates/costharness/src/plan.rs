//! The order of the runs (#980): which kind runs when, in which condition, on which slice of the photos.
//!
//! Each kind runs `runs` times idle and `runs` times during a build, plus the same number of probe-only baseline runs (the probes' own
//! overhead stays in the baseline and is subtracted). Within one run the idle steps come first and the build steps follow together, so the
//! build load starts and stops once per run, and the kinds are rotated each run so no kind always runs first, when the machine is
//! coolest, or last. Every run takes its own slice of the photos, so one run's reads are not the next run's page cache.

pub const BASELINE: &str = "(baseline)";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Condition {
    Idle,
    Build,
    /// A load that reaches red on the processor (#1002): checked by the baseline's busy % before any kind is labelled with it.
    Red,
    /// A "red" condition whose baseline stayed under the red floor: kept, but never labelled red.
    NotRed,
}

impl Condition {
    pub fn name(self) -> &'static str {
        match self {
            Condition::Idle => "idle",
            Condition::Build => "build",
            Condition::Red => "red",
            Condition::NotRed => "notred",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Step {
    /// The kind, or [`BASELINE`] for a probe-only run.
    pub kind: String,
    pub cond: Condition,
    pub run: usize,
    /// Which slice of the photos this step reads (distinct for every run and condition).
    pub slice: usize,
}

pub fn plan(kinds: &[&str], runs: usize, with_build: bool) -> Vec<Step> {
    plan_from(kinds, runs, 0, with_build)
}

/// [`plan`] for `runs` runs numbered from `offset`: a later chunk of one long measurement (a cold lease holds the machine 40 minutes at most). The
/// run number also picks the slice of the photos and rotates the kinds, so chunks that do not overlap in runs read different photos and
/// continue the rotation.
pub fn plan_from(kinds: &[&str], runs: usize, offset: usize, with_build: bool) -> Vec<Step> {
    let conds: &[Condition] = if with_build { &[Condition::Idle, Condition::Build] } else { &[Condition::Idle] };
    plan_conds(kinds, runs, offset, conds)
}

/// [`plan_from`] for any list of conditions (in the order given within a run).
pub fn plan_conds(kinds: &[&str], runs: usize, offset: usize, conds: &[Condition]) -> Vec<Step> {
    let mut out = Vec::new();
    for run in offset..offset + runs {
        for (ci, &cond) in conds.iter().enumerate() {
            let slice = run * 2 + ci;
            out.push(Step { kind: BASELINE.into(), cond, run, slice });
            for j in 0..kinds.len() {
                out.push(Step { kind: kinds[(j + run) % kinds.len()].into(), cond, run, slice });
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const KINDS: [&str; 4] = ["a", "b", "c", "d"];

    fn of<'a>(p: &'a [Step], kind: &str, cond: Condition) -> Vec<&'a Step> {
        p.iter().filter(|s| s.kind == kind && s.cond == cond).collect()
    }

    #[test]
    fn every_kind_and_the_baseline_runs_the_asked_number_of_times_in_each_condition() {
        let p = plan(&KINDS, 5, true);
        for k in KINDS.iter().copied().chain([BASELINE]) {
            for c in [Condition::Idle, Condition::Build] {
                assert_eq!(of(&p, k, c).len(), 5, "{k} {c:?}");
            }
        }
        assert_eq!(p.len(), 5 * 2 * 5);
    }

    #[test]
    fn a_chunk_numbers_its_runs_and_slices_from_its_offset_and_shares_none_with_the_earlier_chunk() {
        let first = plan_from(&KINDS, 2, 0, true);
        let second = plan_from(&KINDS, 2, 3, true);
        assert_eq!(first, plan(&KINDS, 2, true), "offset 0 is the plain plan");
        assert!(second.iter().all(|s| (3..5).contains(&s.run)), "runs 3 and 4");
        let slices = |p: &[Step]| p.iter().map(|s| s.slice).collect::<HashSet<_>>();
        assert!(slices(&first).is_disjoint(&slices(&second)), "no photos read twice: {:?} {:?}", slices(&first), slices(&second));
        // the rotation goes on from the run number, as in one long plan
        let long = plan_from(&KINDS, 5, 0, true);
        let tail: Vec<&Step> = long.iter().filter(|s| s.run >= 3).collect();
        assert_eq!(tail.len(), second.len());
        assert!(tail.iter().zip(&second).all(|(a, b)| *a == b), "chunk 2 is the tail of the long plan");
    }

    #[test]
    fn a_red_condition_comes_after_idle_and_build_with_its_own_slice() {
        let p = plan_conds(&KINDS, 2, 0, &[Condition::Idle, Condition::Red]);
        assert_eq!(of(&p, BASELINE, Condition::Red).len(), 2);
        let slices: HashSet<usize> = p.iter().filter(|s| s.kind == "a").map(|s| s.slice).collect();
        assert_eq!(slices.len(), 4);
        assert_eq!(Condition::Red.name(), "red");
        assert_eq!(Condition::NotRed.name(), "notred");
    }

    #[test]
    fn without_a_build_there_are_only_idle_steps() {
        let p = plan(&KINDS, 3, false);
        assert!(p.iter().all(|s| s.cond == Condition::Idle));
        assert_eq!(p.len(), 3 * 5);
    }

    #[test]
    fn no_two_runs_read_the_same_slice() {
        let p = plan(&KINDS, 5, true);
        for k in KINDS {
            let slices: HashSet<usize> = p.iter().filter(|s| s.kind == k).map(|s| s.slice).collect();
            assert_eq!(slices.len(), 10, "{k}: five idle and five build runs, ten slices");
        }
    }

    #[test]
    fn a_runs_build_steps_are_together_after_its_idle_steps() {
        let p = plan(&KINDS, 3, true);
        for r in 0..3 {
            let conds: Vec<Condition> = p.iter().filter(|s| s.run == r).map(|s| s.cond).collect();
            let first_build = conds.iter().position(|c| *c == Condition::Build).unwrap();
            assert!(conds[..first_build].iter().all(|c| *c == Condition::Idle));
            assert!(conds[first_build..].iter().all(|c| *c == Condition::Build), "run {r}");
        }
    }

    #[test]
    fn the_baseline_leads_each_condition_of_a_run_and_the_kinds_rotate() {
        let p = plan(&KINDS, 4, true);
        let first_kind = |r: usize| p.iter().filter(|s| s.run == r && s.cond == Condition::Idle && s.kind != BASELINE).next().unwrap().kind.clone();
        for r in 0..4 {
            let idle: Vec<&Step> = p.iter().filter(|s| s.run == r && s.cond == Condition::Idle).collect();
            assert_eq!(idle[0].kind, BASELINE);
        }
        let firsts: HashSet<String> = (0..4).map(first_kind).collect();
        assert_eq!(firsts.len(), 4, "a different kind first each run");
    }
}
