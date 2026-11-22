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
}

impl Condition {
    pub fn name(self) -> &'static str {
        match self {
            Condition::Idle => "idle",
            Condition::Build => "build",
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
    let conds: &[Condition] = if with_build { &[Condition::Idle, Condition::Build] } else { &[Condition::Idle] };
    let mut out = Vec::new();
    for run in 0..runs {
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
