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

/// The rows of a results.csv as [`csv`] wrote them (a line it cannot read is left out): so several chunks of one measurement can be merged.
pub fn read_csv(text: &str) -> Vec<Row> {
    let mut out = Vec::new();
    for line in text.lines().skip(1) {
        let f: Vec<&str> = line.splitn(5, ',').collect();
        if f.len() != 5 {
            continue;
        }
        let cond = match f[1] {
            "idle" => Condition::Idle,
            "build" => Condition::Build,
            "red" => Condition::Red,
            "notred" => Condition::NotRed,
            _ => continue,
        };
        let (Ok(run), Ok(value)) = (f[2].parse::<usize>(), f[4].parse::<f64>()) else { continue };
        out.push(Row { kind: f[0].to_string(), cond, run, metric: f[3].to_string(), value });
    }
    out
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

/// The results as markdown, one section per kind: each condition's median over its runs of the item time and speed, the probe's p99, its
/// move from the baseline's and the class it earns. The numbers and the classes are the harness's; the Tech Lead decides what they mean.
pub fn tables_md(rows: &[Row], classes: &[ClassRow]) -> String {
    use crate::stats::median;
    let mut kinds: Vec<&str> = Vec::new();
    for r in rows.iter().filter(|r| r.kind != BASELINE) {
        if !kinds.contains(&r.kind.as_str()) {
            kinds.push(&r.kind);
        }
    }
    let med = |kind: &str, cond: Condition, metric: &str| -> Option<f64> {
        let v: Vec<f64> = rows.iter().filter(|r| r.kind == kind && r.cond == cond && r.metric == metric).map(|r| r.value).collect();
        median(&v)
    };
    let cell = |v: Option<f64>| v.map_or("-".to_string(), |v| format!("{v:.1}"));
    let mut s = String::from("# Cost harness results\n\nMedians over each kind's runs. \"machine busy %\" and \"own %\" are the processor's mean busy share and this process's own share while the kind ran (own is the kind's share of the machine). Conditions: red = the load made the baseline read red on the processor; notred = a red load whose baseline did not (never to be read as red). \"move\" is the probe's p99 with the kind running less the probe-only baseline's, in the same condition.\n");
    for kind in kinds {
        s.push_str(&format!("\n## {kind}\n\n| condition | runs | item p50 ms | item p99 ms | items/s | probe p99 ms | move ms | class | machine busy % | own % |\n|---|---|---|---|---|---|---|---|---|---|\n"));
        for cond in [Condition::Idle, Condition::Build, Condition::Red, Condition::NotRed] {
            let runs = rows.iter().filter(|r| r.kind == kind && r.cond == cond && r.metric == "frame_p99_ms").count();
            if runs == 0 {
                continue;
            }
            let class = classes.iter().find(|c| c.kind == kind && c.cond == cond);
            s.push_str(&format!(
                "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
                cond.name(),
                runs,
                cell(med(kind, cond, "item_p50_ms")),
                cell(med(kind, cond, "item_p99_ms")),
                cell(med(kind, cond, "items_per_s")),
                cell(med(kind, cond, "frame_p99_ms")),
                cell(class.map(|c| c.delta_ms)),
                class.map_or("-", |c| c.class.name()),
                cell(med(kind, cond, "cpu_busy_mean_pct")),
                cell(med(kind, cond, "own_cpu_mean_pct")),
            ));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn what_csv_writes_read_csv_reads_back() {
        let rows = vec![
            Row { kind: "thumb".into(), cond: Condition::Idle, run: 0, metric: "frame_p99_ms".into(), value: 3.5 },
            Row { kind: "(baseline)".into(), cond: Condition::Build, run: 4, metric: "disk_read_p50_ms[C:]".into(), value: 0.25 },
        ];
        assert_eq!(read_csv(&csv(&rows)), rows);
        assert_eq!(read_csv(&format!("{}garbage\nthumb,sideways,0,x,1\n", csv(&rows))), rows, "lines it cannot read are left out");
        assert!(read_csv("").is_empty());
    }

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
    fn the_markdown_has_a_section_per_kind_and_a_line_per_condition_with_its_class() {
        let mut rows = Vec::new();
        for run in 0..3 {
            for (cond, base) in [(Condition::Idle, 2.0), (Condition::Build, 6.0)] {
                rows.push(row(BASELINE, cond, run, "frame_p99_ms", base));
                rows.push(row("thumb", cond, run, "frame_p99_ms", base + 5.0));
                rows.push(row("thumb", cond, run, "item_p50_ms", 12.0));
                rows.push(row("thumb", cond, run, "item_p99_ms", 30.0));
                rows.push(row("thumb", cond, run, "items_per_s", 80.0));
            }
        }
        let c = classes(&rows, "cpu", "frame_p99_ms", THRESHOLDS);
        let md = tables_md(&rows, &c);
        assert!(md.contains("## thumb"), "{md}");
        assert!(md.contains("| idle |") && md.contains("| build |"), "{md}");
        assert!(md.contains("LIGHT"), "{md}");
        assert!(md.contains("12.0") && md.contains("80.0"), "{md}");
        assert!(!md.contains("## (baseline)"));
    }

    #[test]
    fn a_kind_with_no_baseline_in_its_condition_is_left_out() {
        let rows = vec![row("k", Condition::Build, 0, "frame_p99_ms", 9.0), row(BASELINE, Condition::Idle, 0, "frame_p99_ms", 1.0)];
        assert!(classes(&rows, "cpu", "frame_p99_ms", THRESHOLDS).is_empty());
    }
}
