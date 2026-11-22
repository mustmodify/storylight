//! FREE, LIGHT or HEAVY: how much a kind of work moves what JW feels (#980).
//!
//! The Tech Lead owns these numbers (work-scheduling.md section 11); they are one table so changing them is one edit. A class is the
//! kind's effect on a probe, never the kind's own speed: the probe's p99 with the kind running, less the probe-only baseline's, each the
//! MEDIAN over the repeated runs (one noisy run moves neither).

use crate::stats::{median, summarize};

/// The thresholds, in ms of the probe's p99 moving: under `free_ms` is FREE, under `light_ms` is LIGHT, anything more is HEAVY.
#[derive(Clone, Copy, Debug)]
pub struct Thresholds {
    pub free_ms: f64,
    pub light_ms: f64,
}

/// The todo's numbers (#980): FREE under 2 ms, LIGHT under 10 ms.
pub const THRESHOLDS: Thresholds = Thresholds { free_ms: 2.0, light_ms: 10.0 };

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Class {
    Free,
    Light,
    Heavy,
}

impl Class {
    pub fn name(self) -> &'static str {
        match self {
            Class::Free => "FREE",
            Class::Light => "LIGHT",
            Class::Heavy => "HEAVY",
        }
    }
}

/// The class of a probe moving by `delta_ms` at its p99.
pub fn classify(delta_ms: f64, t: Thresholds) -> Class {
    if delta_ms < t.free_ms {
        Class::Free
    } else if delta_ms < t.light_ms {
        Class::Light
    } else {
        Class::Heavy
    }
}

/// How far the probe's p99 moved: the median of the loaded runs' p99s less the median of the baseline runs' p99s. A run is its samples
/// in ms. None when either has no run with a sample.
pub fn delta_p99(baseline_runs: &[Vec<f64>], loaded_runs: &[Vec<f64>]) -> Option<f64> {
    let p99s = |runs: &[Vec<f64>]| -> Vec<f64> { runs.iter().filter_map(|r| summarize(r)).map(|s| s.p99).collect() };
    Some(median(&p99s(loaded_runs))? - median(&p99s(baseline_runs))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thresholds_split_free_light_and_heavy() {
        let t = THRESHOLDS;
        assert_eq!(classify(0.0, t), Class::Free);
        assert_eq!(classify(1.99, t), Class::Free);
        assert_eq!(classify(2.0, t), Class::Light);
        assert_eq!(classify(9.99, t), Class::Light);
        assert_eq!(classify(10.0, t), Class::Heavy);
        assert_eq!(classify(400.0, t), Class::Heavy);
    }

    #[test]
    fn a_probe_that_got_faster_is_free() {
        assert_eq!(classify(-3.0, THRESHOLDS), Class::Free);
    }

    #[test]
    fn the_delta_is_the_median_of_loaded_p99s_less_the_median_of_baseline_p99s() {
        // one noisy loaded run (40) moves neither median
        let p = |w: f64| vec![w; 100];
        let d = delta_p99(&[p(2.0), p(2.0), p(3.0)], &[p(9.0), p(40.0), p(9.0)]).unwrap();
        assert!((d - 7.0).abs() < 1e-9, "median 9 less median 2, got {d}");
    }

    #[test]
    fn no_runs_no_delta() {
        assert!(delta_p99(&[], &[vec![1.0]]).is_none());
        assert!(delta_p99(&[vec![1.0]], &[vec![]]).is_none());
        let _ = (median(&[1.0]), summarize(&[1.0]));
    }
}
