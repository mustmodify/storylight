//! What the harness writes: every measurement as a CSV row, and from them the class of each kind (#980). Results go to the folder it is
//! given (E:\research\980\<date>), never into the repo.

use crate::class::{classify, delta_p99, Class, Thresholds};
use crate::plan::{Condition, BASELINE};

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub kind: String,
    pub cond: Condition,
    pub run: usize,
    pub metric: String,
    pub value: f64,
}

/// `kind,condition,run,metric,value` with a header, one row per line.
pub fn csv(rows: &[Row]) -> String {
    let mut s = String::from("kind,condition,run,metric,value\n");
    for r in rows {
        s.push_str(&format!("{},{},{},{},{}\n", r.kind, r.cond.name(), r.run, r.metric, r.value));
    }
    s
}

#[derive(Clone, Debug, PartialEq)]
pub struct ClassRow {
    pub kind: String,
    pub cond: Condition,
    pub resource: String,
    /// How far the probe's p99 moved, in ms.
    pub delta_ms: f64,
    pub class: Class,
}

/// A class per kind and condition for one resource, read from the per-run `metric` (a probe's p99 in ms) of that kind against the
/// baseline's in the same condition. A kind with no baseline or no run of its own is left out.
pub fn classes(rows: &[Row], resource: &str, metric: &str, t: Thresholds) -> Vec<ClassRow> {
    // each run's single value, as a one-sample run for delta_p99
    let runs_of = |kind: &str, cond: Condition| -> Vec<Vec<f64>> {
        rows.iter().filter(|r| r.kind == kind && r.cond == cond && r.metric == metric).map(|r| vec![r.value]).collect()
    };
    let mut seen: Vec<(String, Condition)> = Vec::new();
    for r in rows.iter().filter(|r| r.kind != BASELINE && r.metric == metric) {
        if !seen.iter().any(|(k, c)| *k == r.kind && *c == r.cond) {
            seen.push((r.kind.clone(), r.cond));
        }
    }
    seen.into_iter()
        .filter_map(|(kind, cond)| {
            let delta_ms = delta_p99(&runs_of(BASELINE, cond), &runs_of(&kind, cond))?;
            Some(ClassRow { kind, cond, resource: resource.to_string(), delta_ms, class: classify(delta_ms, t) })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::class::THRESHOLDS;

    fn row(kind: &str, cond: Condition, run: usize, metric: &str, value: f64) -> Row {
        Row { kind: kind.into(), cond, run, metric: metric.into(), value }
    }

    #[test]
    fn the_csv_has_a_header_and_one_line_per_row() {
        let s = csv(&[row("thumb", Condition::Idle, 0, "item_p50_ms", 12.5), row("thumb", Condition::Build, 1, "frame_p99_ms", 4.0)]);
        let lines: Vec<&str> = s.lines().collect();
        assert_eq!(lines[0], "kind,condition,run,metric,value");
        assert_eq!(lines[1], "thumb,idle,0,item_p50_ms,12.5");
        assert_eq!(lines[2], "thumb,build,1,frame_p99_ms,4");
        assert_eq!(lines.len(), 3);
    }

    #[test]
    fn a_kind_is_classed_against_the_baseline_of_the_same_condition() {
        let mut rows = Vec::new();
        for run in 0..3 {
            // idle baseline p99 is 2 ms; build baseline 6 ms
            rows.push(row(BASELINE, Condition::Idle, run, "frame_p99_ms", 2.0));
            rows.push(row(BASELINE, Condition::Build, run, "frame_p99_ms", 6.0));
            // "light" moves the probe 5 ms idle, "free" 0.5 ms, "heavy" 30 ms; during a build "free" is 1 ms over its baseline
            rows.push(row("light", Condition::Idle, run, "frame_p99_ms", 7.0));
            rows.push(row("free", Condition::Idle, run, "frame_p99_ms", 2.5));
            rows.push(row("heavy", Condition::Idle, run, "frame_p99_ms", 32.0));
            rows.push(row("free", Condition::Build, run, "frame_p99_ms", 7.0));
            rows.push(row("free", Condition::Idle, run, "item_p50_ms", 99.0)); // another metric is not read
        }
        let c = classes(&rows, "cpu", "frame_p99_ms", THRESHOLDS);
        let get = |k: &str, cond: Condition| c.iter().find(|r| r.kind == k && r.cond == cond).unwrap();
        assert_eq!(get("light", Condition::Idle).class, Class::Light);
        assert_eq!(get("free", Condition::Idle).class, Class::Free);
        assert_eq!(get("heavy", Condition::Idle).class, Class::Heavy);
        assert!((get("free", Condition::Build).delta_ms - 1.0).abs() < 1e-9);
        assert_eq!(get("free", Condition::Build).class, Class::Free);
        assert_eq!(get("free", Condition::Idle).resource, "cpu");
        assert!(c.iter().all(|r| r.kind != BASELINE), "the baseline is not classed");
        assert_eq!(c.len(), 4);
    }

    #[test]
    fn a_kind_with_no_baseline_in_its_condition_is_left_out() {
        let rows = vec![row("k", Condition::Build, 0, "frame_p99_ms", 9.0), row(BASELINE, Condition::Idle, 0, "frame_p99_ms", 1.0)];
        assert!(classes(&rows, "cpu", "frame_p99_ms", THRESHOLDS).is_empty());
    }
}
