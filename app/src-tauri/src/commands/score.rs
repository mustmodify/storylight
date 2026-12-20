//! `photo.score.set` — score photos by hand (#710).
//!
//! Request payload: `{ "paths": [..], "score": 0..4.3 | null, "dry_run"?: bool, "actor"?: "user" | "assistant" }`. A hand
//! score replaces both of a photo's measured scores (the badge's quality and the best-of-stack rank), so it ranks the
//! photo and can win the trophy by it; `null` clears it, back to the measured score. It is a decimal from 0 to 4.3,
//! kept in hundredths in the catalog (`score_edits`), never overwritten by re-measuring and never written to the
//! sidecar. One undo step for the whole request; `dry_run` answers with what would change and writes nothing. Every change,
//! whatever caused it (this request, an undo, a redo), publishes [`CHANGED`].

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Fact, Op, SeqId, MAX_HAND_SCORE};

use super::history;
use crate::commands::{Change, Ctx, Run};

pub const TOPIC: &str = "photo.score.set";
/// The fact: `{ "path", "score" }`, `score` the number, null when cleared.
pub const CHANGED: &str = "photo.score.changed";

/// The request's `score`, in hundredths: a number from 0 to the top of the scale, or `null` to clear. Nothing else: a
/// missing, misspelt or out-of-range score is an error, never a silent clear.
pub fn hundredths_of(v: Option<&Value>) -> Result<Option<u16>, String> {
    let range = format!("0 to {}.{:02}", MAX_HAND_SCORE / 100, MAX_HAND_SCORE % 100);
    match v {
        Some(Value::Null) => Ok(None),
        Some(Value::Number(n)) => {
            let x = n.as_f64().filter(|x| x.is_finite()).ok_or_else(|| format!("score is a number from {range}"))?;
            let h = (x * 100.0).round();
            if !(0.0..=f64::from(MAX_HAND_SCORE)).contains(&h) {
                return Err(format!("a score is from {range}, not {x}"));
            }
            Ok(Some(h as u16))
        }
        _ => Err(format!("score is required: a number from {range}, or null (clear)")),
    }
}

/// The score as a request and a fact carry it: the number, or null.
pub fn score_value(hundredths: Option<u16>) -> Value {
    hundredths.map_or(Value::Null, |h| json!(f64::from(h) / 100.0))
}

/// Parse the request into the change it asks for.
pub fn run(c: &Ctx) -> Result<Run, String> {
    let msg: &Message = c.msg;
    let paths: Vec<String> = msg
        .payload
        .get("paths")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .ok_or("paths is required (a list of photo paths)")?;
    if paths.is_empty() {
        return Err("paths is empty: name at least one photo".into());
    }
    if let Some(p) = paths.iter().find(|p| !storylight_ingest::is_media_path(std::path::Path::new(p))) {
        return Err(format!("not a photo, so it cannot be scored: {p}"));
    }
    let score = hundredths_of(msg.payload.get("score"))?;
    let actor = super::actor_of(&msg.payload);
    let mut keys: Vec<String> = Vec::new();
    for p in &paths {
        let k = pathkey::canon(p);
        if !keys.contains(&k) {
            keys.push(k);
        }
    }
    if msg.payload.get("dry_run").and_then(Value::as_bool).unwrap_or(false) {
        let have = c.cat.scores_under("").unwrap_or_default();
        let planned: Vec<Value> = keys
            .iter()
            .filter_map(|k| {
                let now = have.get(k).copied();
                (now != score).then(|| json!({ "path": k, "from": score_value(now), "score": score_value(score) }))
            })
            .collect();
        return Ok(Run::Done(json!({ "dry_run": true, "count": planned.len(), "changes": planned })));
    }
    Ok(Run::Ops(change(&keys, score, actor)))
}

/// The scores among some facts, as `(path, hundredths)`.
fn changed_in(facts: &[Fact]) -> Vec<(String, Option<u16>)> {
    facts
        .iter()
        .filter_map(|f| match f {
            Fact::Score { path, score } => Some((path.clone(), *score)),
            _ => None,
        })
        .collect()
}

/// `score` on every path, one transaction and one undo step. Photos already carrying it are left out of the step, so
/// setting the same score twice records nothing.
pub fn change(paths: &[String], score: Option<u16>, actor: Actor) -> Change {
    let ops: Vec<Op> = paths.iter().map(|p| Op::SetScore { path: p.clone(), score }).collect();
    Change {
        build: Box::new(move |_| Ok(ops)),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |d| {
            let n = changed_in(&d.facts).len();
            let what = match score {
                Some(h) => format!("Score {}", f64::from(h) / 100.0),
                None => "Clear score".to_string(),
            };
            let what = if n > 1 { format!("{what} on {n} photos") } else { what };
            match actor {
                Actor::Assistant => format!("Claude: {what}"),
                _ => what,
            }
        }),
        reply: Box::new(move |_, d| {
            let changed = changed_in(&d.facts);
            Ok(json!({
                "count": changed.len(),
                "score": score_value(score),
                "paths": changed.iter().map(|(p, _)| p).collect::<Vec<_>>(),
                "actor": actor,
            }))
        }),
    }
}

/// Publish a score change, what the badge, the trophy and the cover repaint from.
pub fn publish_changed(path: &str, score: Option<u16>) {
    crate::bus_bridge::publish(CHANGED, json!({ "path": path, "score": score_value(score) }));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_score_is_a_number_in_range_or_null_and_nothing_else() {
        assert_eq!(hundredths_of(Some(&json!(1.24))), Ok(Some(124)));
        assert_eq!(hundredths_of(Some(&json!(0))), Ok(Some(0)), "0 is a score");
        assert_eq!(hundredths_of(Some(&json!(0.5))), Ok(Some(50)));
        assert_eq!(hundredths_of(Some(&json!(4.3))), Ok(Some(430)));
        assert_eq!(hundredths_of(Some(&json!(3))), Ok(Some(300)));
        assert_eq!(hundredths_of(Some(&Value::Null)), Ok(None));
        for bad in [json!(4.31), json!(5), json!(-0.1), json!("2"), json!(true), json!([1])] {
            let e = hundredths_of(Some(&bad)).unwrap_err();
            assert!(e.contains("0 to 4.30"), "{bad}: the refusal names the range: {e}");
        }
        assert!(hundredths_of(None).is_err(), "a missing score must not clear");
    }

    #[test]
    fn the_score_goes_back_out_as_the_number_it_came_in() {
        assert_eq!(score_value(Some(124)), json!(1.24));
        assert_eq!(score_value(None), Value::Null);
    }

    /// What a dry run would write, and that it writes nothing.
    #[test]
    fn a_dry_run_reports_the_changes_and_writes_nothing() {
        let d = std::env::temp_dir().join(format!("sl-score-dry-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let a = "c:/shoot/a.cr3";
        cat.set_flag(&storylight_ingest::location::File::parse(a).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        let steps = |c: &storylight_catalog::Catalog| c.history_list("library", 20).unwrap().len();
        let before = steps(&cat);
        let m = Message::backend(TOPIC, json!({ "paths": [a], "score": 1.24, "dry_run": true }));
        let spec = crate::commands::find(TOPIC).unwrap();
        let r = crate::commands::execute(spec, &cat, storylight_bus::bus(), &m).unwrap();
        assert_eq!((r["dry_run"].clone(), r["count"].clone()), (json!(true), json!(1)));
        assert_eq!(r["changes"][0]["score"], json!(1.24));
        assert!(cat.scores_under("").unwrap().is_empty() && steps(&cat) == before, "a dry run writes nothing and records no step");
        let _ = std::fs::remove_dir_all(&d);
    }

    /// A hand score is one undo step over every photo it hit, and undo gives the measured score back.
    #[test]
    fn scoring_three_photos_is_one_undo_step() {
        let d = std::env::temp_dir().join(format!("sl-score-undo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let cat = storylight_catalog::Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        let paths = ["c:/shoot/a.cr3", "c:/shoot/b.cr3", "c:/shoot/c.cr3"];
        for p in paths {
            cat.set_flag(&storylight_ingest::location::File::parse(p).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
        }
        let steps = |c: &storylight_catalog::Catalog| c.history_list("library", 20).unwrap().len();
        let before = steps(&cat);
        let m = Message::backend(TOPIC, json!({ "paths": paths, "score": 2 }));
        let r = crate::commands::execute(crate::commands::find(TOPIC).unwrap(), &cat, storylight_bus::bus(), &m).unwrap();
        assert_eq!(r["count"], 3);
        assert_eq!(cat.scores_under("").unwrap().len(), 3);
        assert_eq!(steps(&cat), before + 1, "three photos, one step");
        let again = crate::commands::execute(crate::commands::find(TOPIC).unwrap(), &cat, storylight_bus::bus(), &m).unwrap();
        assert_eq!(again["count"], 0, "the same score again changes nothing");
        let undo = Message::backend("history.undo", json!({ "scope": "library" }));
        crate::commands::execute(crate::commands::find("history.undo").unwrap(), &cat, storylight_bus::bus(), &undo).unwrap();
        assert!(cat.scores_under("").unwrap().is_empty(), "one undo takes all three back");
        let bad = Message::backend(TOPIC, json!({ "paths": paths, "score": 5 }));
        assert!(crate::commands::execute(crate::commands::find(TOPIC).unwrap(), &cat, storylight_bus::bus(), &bad).is_err());
        assert!(cat.scores_under("").unwrap().is_empty(), "a refused score changes nothing");
        let _ = std::fs::remove_dir_all(&d);
    }
}
