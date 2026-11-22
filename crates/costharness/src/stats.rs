//! Percentiles of a run's samples: nearest rank, so a p99 of a thousand items is the tenth-worst, never an invented number.

use serde::Serialize;

#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct Summary {
    pub n: usize,
    pub mean: f64,
    pub p50: f64,
    pub p90: f64,
    pub p99: f64,
    pub max: f64,
}

/// The `q` quantile (0..1) of an ascending slice, nearest rank. 0 for an empty one.
pub fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (q.clamp(0.0, 1.0) * sorted.len() as f64).ceil() as usize;
    sorted[rank.clamp(1, sorted.len()) - 1]
}

pub fn summarize(v: &[f64]) -> Option<Summary> {
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() {
        return None;
    }
    s.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
    let n = s.len();
    Some(Summary { n, mean: s.iter().sum::<f64>() / n as f64, p50: percentile(&s, 0.5), p90: percentile(&s, 0.9), p99: percentile(&s, 0.99), max: s[n - 1] })
}

/// The middle of the samples (the mean of the two middle ones for an even count).
pub fn median(v: &[f64]) -> Option<f64> {
    let mut s: Vec<f64> = v.iter().copied().filter(|x| x.is_finite()).collect();
    if s.is_empty() {
        return None;
    }
    s.sort_by(|a, b| a.partial_cmp(b).expect("finite"));
    let n = s.len();
    Some(if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2.0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_are_nearest_rank() {
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        let s = summarize(&v).unwrap();
        assert_eq!((s.n, s.p50, s.p90, s.p99, s.max), (100, 50.0, 90.0, 99.0, 100.0));
        assert!((s.mean - 50.5).abs() < 1e-9);
    }

    #[test]
    fn the_order_the_samples_come_in_does_not_matter() {
        let s = summarize(&[9.0, 1.0, 5.0, 3.0, 7.0]).unwrap();
        assert_eq!((s.p50, s.max), (5.0, 9.0));
    }

    #[test]
    fn one_sample_is_every_percentile_and_none_is_none() {
        let s = summarize(&[4.0]).unwrap();
        assert_eq!((s.p50, s.p90, s.p99, s.max), (4.0, 4.0, 4.0, 4.0));
        assert!(summarize(&[]).is_none());
        assert_eq!(percentile(&[], 0.5), 0.0);
    }

    #[test]
    fn a_nan_is_left_out_not_sorted_in() {
        let s = summarize(&[1.0, f64::NAN, 3.0]).unwrap();
        assert_eq!((s.n, s.max), (2, 3.0));
    }

    #[test]
    fn the_median_of_an_even_count_is_the_mean_of_the_middle_two() {
        assert_eq!(median(&[4.0, 1.0, 3.0, 2.0]), Some(2.5));
        assert_eq!(median(&[3.0, 1.0, 2.0]), Some(2.0));
        assert_eq!(median(&[]), None);
    }
}
