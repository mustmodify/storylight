//! `hdr.region.set` - an edit of an HDR merge's mosaic: what the user chose for an exposure in a region,
//! splitting a region (Refine) or putting the parts back (Recombine). #626 4c-2; the engine is
//! `storylight_pipeline::hdr_regions`.
//!
//! Request payload: `{ "merge": <the merge's id>, "region": <region id>, ... , "actor"?: "user" }` and
//! exactly one of
//!
//! - `"source": <exposure index>, "choice": "auto" | "include" | "exclude"`,
//! - `"source": <exposure index>, "bias": <factor>` (Contribution, 4d: scales that exposure's computed weight
//!   in the region; 1 is as computed; kept between 1/8 and 8),
//! - `"reset": true` (the region's biases back to 1; without `region`, every region's),
//! - `"refine": true`,
//! - `"recombine": true`.
//!
//! One command with one verb, as the naming rule has it (docs/design/commands-and-ops.md 3.3a): the
//! screen's three gestures are one change of the mosaic's regions. Every edit is a library history
//! entry (undo and redo are the generic steps) and publishes [`CHANGED`] `{ merge }`, an undo or redo
//! included, so the Eligibility tab repaints from the mosaic. A refused edit (the last usable exposure
//! excluded, a region of one tile refined) is an error that says why and records nothing; an Include on
//! an exposure that is not usable there changes nothing and the reply says so (`warning`).

use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{Actor, Op, SeqId};
use storylight_pipeline::hdr_regions::{Choice, ChoiceOutcome, Mosaic};

use super::history;
use crate::commands::{Change, Run};

pub const TOPIC: &str = "hdr.region.set";
/// The fact: `{ "merge": <id> }`.
pub const CHANGED: &str = "hdr.regions.changed";

#[derive(Debug, Clone, PartialEq)]
pub enum Edit {
    Choice { region: u32, source: usize, choice: Choice },
    Bias { region: u32, source: usize, bias: f32 },
    ResetBias { region: Option<u32> },
    /// The same edit in several regions (the marquee and select-by-condition), made as one step.
    Many(Vec<Edit>),
    Refine { region: u32 },
    Recombine { region: u32 },
}

fn choice_of_word(v: &str) -> Option<Choice> {
    match v {
        "auto" => Some(Choice::Auto),
        "include" => Some(Choice::Include),
        "exclude" => Some(Choice::Exclude),
        _ => None,
    }
}

/// The merge and the edit a request asks for.
pub fn parse(payload: &Value) -> Result<(String, Edit, Actor), String> {
    let merge = payload.get("merge").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("merge is required (the merge's id)")?;
    let flag = |k: &str| payload.get(k).and_then(Value::as_bool).unwrap_or(false);
    let has_bias = payload.get("bias").is_some();
    let has_choice = payload.get("choice").is_some() || (payload.get("source").is_some() && !has_bias);
    let kinds = [has_choice, has_bias, flag("reset"), flag("refine"), flag("recombine")].iter().filter(|b| **b).count();
    if kinds != 1 {
        return Err("say one thing: a choice (source and choice), a bias (source and bias), reset, refine, or recombine".into());
    }
    // `region` is one id, or a list of them for a choice, a bias or a reset (one step in the history)
    let (region_id, listed) = match payload.get("region") {
        Some(Value::Array(a)) => {
            let ids: Option<Vec<u32>> = a.iter().map(|v| v.as_u64().map(|r| r as u32)).collect();
            let ids = ids.ok_or("region is an id or a list of ids")?;
            if ids.is_empty() {
                return Err("region is an id or a list of ids: the list is empty".into());
            }
            (ids.first().copied(), Some(ids))
        }
        other => (other.and_then(Value::as_u64).map(|r| r as u32), None),
    };
    if let Some(ids) = listed.filter(|ids| ids.len() > 1) {
        if flag("refine") || flag("recombine") {
            return Err("refine and recombine take one region".into());
        }
        let one = |region: u32| -> Result<Edit, String> {
            let mut single = payload.clone();
            single["region"] = json!(region);
            parse(&single).map(|(_, e, _)| e)
        };
        let edits: Result<Vec<Edit>, String> = ids.into_iter().map(one).collect();
        return Ok((merge.to_string(), Edit::Many(edits?), super::actor_of(payload)));
    }
    if flag("reset") {
        return Ok((merge.to_string(), Edit::ResetBias { region: region_id }, super::actor_of(payload)));
    }
    let region = region_id.ok_or("region is required (a region id)")?;
    let edit = if flag("refine") {
        Edit::Refine { region }
    } else if flag("recombine") {
        Edit::Recombine { region }
    } else if has_bias {
        let source = payload.get("source").and_then(Value::as_u64).ok_or("source is required (the exposure's index)")? as usize;
        let bias = payload.get("bias").and_then(Value::as_f64).ok_or("bias is a number: the factor the exposure's weight is scaled by")? as f32;
        Edit::Bias { region, source, bias }
    } else {
        let source = payload.get("source").and_then(Value::as_u64).ok_or("source is required (the exposure's index)")? as usize;
        let word = payload.get("choice").and_then(Value::as_str).ok_or("choice is required: \"auto\", \"include\" or \"exclude\"")?;
        let choice = choice_of_word(word).ok_or_else(|| format!("choice is \"auto\", \"include\" or \"exclude\", not {word:?}"))?;
        Edit::Choice { region, source, choice }
    };
    Ok((merge.to_string(), edit, super::actor_of(payload)))
}

pub fn run(msg: &Message) -> Result<Run, String> {
    let (merge, edit, actor) = parse(&msg.payload)?;
    Ok(Run::Ops(change(merge, edit, actor)))
}

/// What the edit said back: a warning (the edit changed nothing) and the parts a Refine made.
#[derive(Default)]
struct Said {
    warning: Option<String>,
    children: Vec<u32>,
}

/// The change: read the mosaic inside the transaction, make the edit on it (the engine's guards
/// decide), and replace the regions text. An edit that changes nothing records nothing.
pub fn change(merge: String, edit: Edit, actor: Actor) -> Change {
    let said = Rc::new(RefCell::new(Said::default()));
    let (said_in, said_label, said_reply) = (said.clone(), said.clone(), said);
    let (merge_in, merge_reply, edit_label) = (merge.clone(), merge.clone(), edit.clone());
    Change {
        build: Box::new(move |tx| {
            let row = tx.hdr_mosaic(&merge_in)?.ok_or_else(|| anyhow::anyhow!("this merge has no mosaic (it was made before regions existed, or undone)"))?;
            let mut mosaic = Mosaic::from_parts(&row.meta, &row.regions, &row.label).map_err(anyhow::Error::msg)?;
            match &edit {
                Edit::Many(edits) => {
                    for one in edits {
                        // the first refusal stops the lot, and says which region it was
                        let at = match one {
                            Edit::Choice { region, .. } | Edit::Bias { region, .. } | Edit::Refine { region } | Edit::Recombine { region } => Some(*region),
                            Edit::ResetBias { region } => *region,
                            Edit::Many(_) => None,
                        };
                        make(&mut mosaic, one, &said_in).map_err(|e| anyhow::anyhow!("{}{e}", at.map_or(String::new(), |r| format!("region {r}: "))))?;
                    }
                }
                one => make(&mut mosaic, one, &said_in).map_err(|e| anyhow::anyhow!("{e}"))?,
            }
            Ok(vec![Op::SetHdrRegions { merge: merge_in, regions: mosaic.regions_json() }])
        }),
        scope: history::LIBRARY.into(),
        actor,
        seq: SeqId::next(),
        cause: "update",
        label: Box::new(move |_| {
            let _ = &said_label;
            label(&edit_label, actor)
        }),
        reply: Box::new(move |_, d| {
            let s = said_reply.borrow();
            Ok(json!({ "merge": merge_reply, "changed": !d.facts.is_empty(), "warning": s.warning, "children": s.children }))
        }),
    }
}

/// One edit made on the mosaic; what it has to say goes to `said`.
fn make(mosaic: &mut Mosaic, edit: &Edit, said: &Rc<RefCell<Said>>) -> Result<(), String> {
    match edit {
        Edit::Choice { region, source, choice } => match mosaic.set_choice(*region, *source, *choice).map_err(|e| e.to_string())? {
            ChoiceOutcome::Applied => {}
            ChoiceOutcome::Warned(why) => said.borrow_mut().warning = Some(why),
        },
        Edit::Bias { region, source, bias } => mosaic.set_bias(*region, *source, *bias).map_err(|e| e.to_string())?,
        Edit::ResetBias { region } => mosaic.reset_bias(*region),
        Edit::Refine { region } => said.borrow_mut().children = mosaic.refine(*region).map_err(|e| e.to_string())?,
        Edit::Recombine { region } => mosaic.recombine(*region).map_err(|e| e.to_string())?,
        Edit::Many(_) => return Err("an edit of several regions is not nested".into()),
    }
    Ok(())
}

/// "Exclude exposure 2 in region 4", "Refine region 4", "Claude: Recombine region 4".
fn label(edit: &Edit, actor: Actor) -> String {
    let what = match edit {
        Edit::Choice { region, source, choice } => {
            let verb = match choice {
                Choice::Auto => "Automatic for",
                Choice::Include => "Include",
                Choice::Exclude => "Exclude",
            };
            format!("{verb} exposure {} in region {region}", source + 1)
        }
        Edit::Bias { region, source, bias } => format!("Weight exposure {} x{} in region {region}", source + 1, bias_word(*bias)),
        Edit::ResetBias { region: Some(region) } => format!("Reset weights in region {region}"),
        Edit::ResetBias { region: None } => "Reset all weights".to_string(),
        Edit::Many(edits) => {
            let k = edits.len();
            match edits.first() {
                Some(Edit::Choice { source, choice, .. }) => {
                    let verb = match choice {
                        Choice::Auto => "Automatic for",
                        Choice::Include => "Include",
                        Choice::Exclude => "Exclude",
                    };
                    format!("{verb} exposure {} in {k} regions", source + 1)
                }
                Some(Edit::Bias { source, bias, .. }) => format!("Weight exposure {} x{} in {k} regions", source + 1, bias_word(*bias)),
                Some(Edit::ResetBias { .. }) => format!("Reset weights in {k} regions"),
                _ => format!("Edit {k} regions"),
            }
        }
        Edit::Refine { region } => format!("Refine region {region}"),
        Edit::Recombine { region } => format!("Recombine region {region}"),
    };
    match actor {
        Actor::Assistant => format!("Claude: {what}"),
        _ => what,
    }
}

/// A factor as a short number: 4, 0.5, 1.41.
fn bias_word(b: f32) -> String {
    let t = format!("{:.2}", b.clamp(storylight_pipeline::hdr_regions::BIAS_MIN, storylight_pipeline::hdr_regions::BIAS_MAX));
    t.trim_end_matches('0').trim_end_matches('.').to_string()
}

pub fn publish_changed(merge: &str) {
    crate::bus_bridge::publish(CHANGED, json!({ "merge": merge }));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::apply_change;
    use storylight_catalog::Catalog;
    use storylight_pipeline::hdr_regions::{TileStat, Mosaic as M};

    fn cat(tag: &str) -> Catalog {
        let d = std::env::temp_dir().join(format!("storylight-hdr-region-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Catalog::open_at(&d.join("catalog.slcat"), None).unwrap().0
    }

    const MERGE: &str = "m-hdr-region";

    /// 96x96, a 6x6 grid of tiles (one region), two exposures, both usable everywhere but the second
    /// crushed in the left half: so the left half and the right half are two regions.
    fn put_mosaic(c: &Catalog) -> M {
        let (w, h, cols, rows) = (96usize, 96usize, 6usize, 6usize);
        let label: Vec<u32> = (0..w * h).map(|p| ((p / w) * rows / h * cols + (p % w) * cols / w) as u32).collect();
        let usable = TileStat::default();
        let crushed = TileStat { clipped: 0, crushed: 90, moved: 0 };
        let stat: Vec<Vec<TileStat>> = (0..36).map(|t| vec![usable, if t % 6 < 3 { crushed } else { usable }]).collect();
        let feat: Vec<[f32; 5]> = (0..36).map(|t| [-3.0, 0.0, 0.0, ((t % 6) as f32 + 0.5) * 16.0, ((t / 6) as f32 + 0.5) * 16.0]).collect();
        let m = M::build(&label, 36, w, h, stat, feat);
        c.hdr_mosaic_put(MERGE, &m.meta_json(), &m.regions_json(), &m.label_bytes()).unwrap();
        m
    }

    fn stored(c: &Catalog) -> M {
        let row = c.hdr_mosaic_get(MERGE).unwrap().unwrap();
        M::from_parts(&row.meta, &row.regions, &row.label).unwrap()
    }

    fn edit(c: &Catalog, id: &str, edit: Edit) -> Result<Value, String> {
        apply_change(c, TOPIC, id, change(MERGE.into(), edit, Actor::User)).map(|d| d.reply)
    }

    #[test]
    fn the_request_names_one_thing() {
        let ok = |v: Value| parse(&v).map(|(m, e, _)| (m, e));
        assert_eq!(
            ok(json!({ "merge": "m", "region": 2, "source": 1, "choice": "exclude" })),
            Ok(("m".into(), Edit::Choice { region: 2, source: 1, choice: Choice::Exclude }))
        );
        assert_eq!(ok(json!({ "merge": "m", "region": 2, "refine": true })), Ok(("m".into(), Edit::Refine { region: 2 })));
        assert_eq!(ok(json!({ "merge": "m", "region": 2, "recombine": true })), Ok(("m".into(), Edit::Recombine { region: 2 })));
        for bad in [
            json!({ "region": 2, "refine": true }),
            json!({ "merge": "m", "refine": true }),
            json!({ "merge": "m", "region": 2 }),
            json!({ "merge": "m", "region": 2, "refine": true, "recombine": true }),
            json!({ "merge": "m", "region": 2, "source": 1 }),
            json!({ "merge": "m", "region": 2, "source": 1, "choice": "maybe" }),
            json!({ "merge": "m", "region": 2, "source": 1, "choice": "include", "refine": true }),
        ] {
            assert!(parse(&bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn the_request_can_name_a_bias_or_a_reset() {
        let ok = |v: Value| parse(&v).map(|(m, e, _)| (m, e));
        assert_eq!(ok(json!({ "merge": "m", "region": 2, "source": 1, "bias": 2.0 })), Ok(("m".into(), Edit::Bias { region: 2, source: 1, bias: 2.0 })));
        assert_eq!(ok(json!({ "merge": "m", "region": 2, "reset": true })), Ok(("m".into(), Edit::ResetBias { region: Some(2) })));
        assert_eq!(ok(json!({ "merge": "m", "reset": true })), Ok(("m".into(), Edit::ResetBias { region: None })));
        for bad in [
            json!({ "merge": "m", "region": 2, "bias": 2.0 }),
            json!({ "merge": "m", "region": 2, "source": 1, "bias": "much" }),
            json!({ "merge": "m", "region": 2, "source": 1, "bias": 2.0, "choice": "auto" }),
            json!({ "merge": "m", "region": 2, "reset": true, "refine": true }),
        ] {
            assert!(parse(&bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn a_request_can_name_several_regions_and_a_single_one_stays_single() {
        let ok = |v: Value| parse(&v).map(|(m, e, _)| (m, e));
        let (_, many) = ok(json!({ "merge": "m", "region": [2, 5, 7], "source": 1, "choice": "exclude" })).unwrap();
        assert_eq!(
            many,
            Edit::Many(vec![
                Edit::Choice { region: 2, source: 1, choice: Choice::Exclude },
                Edit::Choice { region: 5, source: 1, choice: Choice::Exclude },
                Edit::Choice { region: 7, source: 1, choice: Choice::Exclude },
            ])
        );
        assert_eq!(
            ok(json!({ "merge": "m", "region": [4], "source": 0, "bias": 2.0 })),
            Ok(("m".into(), Edit::Bias { region: 4, source: 0, bias: 2.0 })),
            "a list of one is the one"
        );
        assert!(matches!(ok(json!({ "merge": "m", "region": [1, 2], "source": 0, "bias": 2.0 })), Ok((_, Edit::Many(_)))));
        assert!(matches!(ok(json!({ "merge": "m", "region": [1, 2], "reset": true })), Ok((_, Edit::Many(_)))));
        for bad in [
            json!({ "merge": "m", "region": [1, 2], "refine": true }),
            json!({ "merge": "m", "region": [1, 2], "recombine": true }),
            json!({ "merge": "m", "region": [], "source": 0, "choice": "auto" }),
            json!({ "merge": "m", "region": [1, "x"], "source": 0, "choice": "auto" }),
        ] {
            assert!(parse(&bad).is_err(), "{bad} must be refused");
        }
    }

    #[test]
    fn several_regions_are_one_step_and_one_refusal_stops_them_all() {
        let c = cat("many");
        let m = put_mosaic(&c);
        let right = m.regions.iter().find(|r| m.region_usable(r, 1)).unwrap().id;
        let left = m.regions.iter().find(|r| !m.region_usable(r, 1)).unwrap().id;
        // Auto for exposure 2 in both regions is allowed everywhere; Include in the left is only a warning
        let reply = edit(&c, "m-many-1", Edit::Many(vec![Edit::Bias { region: right, source: 1, bias: 2.0 }, Edit::Bias { region: left, source: 0, bias: 4.0 }])).unwrap();
        assert_eq!(reply["changed"], json!(true));
        let s = stored(&c);
        assert_eq!((s.region(right).unwrap().bias_of(1), s.region(left).unwrap().bias_of(0)), (2.0, 4.0));
        let h = c.transaction(|tx| tx.history_undo_next(history::LIBRARY)).unwrap().expect("one entry");
        assert_eq!(h.label, "Weight exposure 2 x2 in 2 regions", "{}", h.label);
        // one step undoes both
        let undone = history::step(&c, history::LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(undone, history::Outcome::Applied { .. }), "{undone:?}");
        assert_eq!(stored(&c).regions, m.regions, "both regions are back with one undo");
        assert!(c.transaction(|tx| tx.history_undo_next(history::LIBRARY)).unwrap().is_none(), "nothing else was recorded");
        // the left region may not lose its only usable exposure: the whole edit is refused, the right one too
        let err = edit(&c, "m-many-2", Edit::Many(vec![Edit::Choice { region: right, source: 1, choice: Choice::Exclude }, Edit::Choice { region: left, source: 0, choice: Choice::Exclude }])).unwrap_err();
        assert!(err.contains(&format!("region {left}")) && err.contains("last usable"), "{err}");
        assert_eq!(stored(&c).regions, m.regions, "nothing of it was made");
        assert!(c.transaction(|tx| tx.history_undo_next(history::LIBRARY)).unwrap().is_none());
    }

    #[test]
    fn a_bias_is_stored_recorded_reset_and_stepped_by_undo_and_redo() {
        let c = cat("bias");
        let m = put_mosaic(&c);
        let right = m.regions.iter().find(|r| m.region_usable(r, 1)).unwrap().id;
        let reply = edit(&c, "m-bias-1", Edit::Bias { region: right, source: 1, bias: 4.0 }).unwrap();
        assert_eq!(reply["changed"], json!(true));
        assert_eq!(stored(&c).region(right).unwrap().bias_of(1), 4.0);
        let h = c.transaction(|tx| tx.history_undo_next(history::LIBRARY)).unwrap().expect("a history entry");
        assert_eq!(h.label, format!("Weight exposure 2 x4 in region {right}"));
        // the same bias again changes nothing and records nothing
        let same = edit(&c, "m-bias-2", Edit::Bias { region: right, source: 1, bias: 4.0 }).unwrap();
        assert_eq!(same["changed"], json!(false));
        // a reset of the region is a step, and so is a reset of all
        edit(&c, "m-bias-3", Edit::ResetBias { region: Some(right) }).unwrap();
        assert_eq!(stored(&c).region(right).unwrap().bias_of(1), 1.0);
        let none = edit(&c, "m-bias-4", Edit::ResetBias { region: None }).unwrap();
        assert_eq!(none["changed"], json!(false), "nothing to reset");
        let undone = history::step(&c, history::LIBRARY, false, Actor::User).unwrap();
        assert!(matches!(undone, history::Outcome::Applied { .. }), "{undone:?}");
        assert_eq!(stored(&c).region(right).unwrap().bias_of(1), 4.0, "undo of the reset brings the bias back");
        let redone = history::step(&c, history::LIBRARY, true, Actor::User).unwrap();
        assert!(matches!(redone, history::Outcome::Applied { .. }));
        assert_eq!(stored(&c).region(right).unwrap().bias_of(1), 1.0);
        assert!(edit(&c, "m-bias-5", Edit::Bias { region: 99, source: 0, bias: 2.0 }).unwrap_err().contains("no such region"));
        assert!(edit(&c, "m-bias-6", Edit::Bias { region: right, source: 7, bias: 2.0 }).unwrap_err().contains("exposure"));
    }

    #[test]
    fn a_choice_is_stored_recorded_and_stepped_by_undo_and_redo() {
        let c = cat("choice");
        let m = put_mosaic(&c);
        let right = m.regions.iter().find(|r| m.region_usable(r, 1)).unwrap().id;
        let reply = edit(&c, "m-edit-1", Edit::Choice { region: right, source: 1, choice: Choice::Exclude }).unwrap();
        assert_eq!(reply["changed"], json!(true));
        assert_eq!(stored(&c).region(right).unwrap().choice[1], Choice::Exclude);
        let h = c.transaction(|tx| tx.history_undo_next(history::LIBRARY)).unwrap().expect("a history entry");
        assert_eq!(h.topic, TOPIC);
        assert_eq!(h.label, format!("Exclude exposure 2 in region {right}"));
        // #1075: the reply of an undo says the saved file is not back with it
        let undone = history::handle(&c, &Message::backend(history::UNDO, json!({ "scope": history::LIBRARY })), false).unwrap();
        assert_eq!((undone["status"].as_str(), undone["note"].as_str()), (Some("applied"), Some(history::HDR_BEHIND_NOTE)), "{undone}");
        assert_eq!(stored(&c).region(right).unwrap().choice[1], Choice::Auto, "undone");
        let redone = history::step(&c, history::LIBRARY, true, Actor::User).unwrap();
        assert!(matches!(redone, history::Outcome::Applied { .. }));
        assert_eq!(stored(&c).region(right).unwrap().choice[1], Choice::Exclude, "redone");
    }

    #[test]
    fn a_refused_edit_says_why_and_records_nothing() {
        let c = cat("refused");
        let m = put_mosaic(&c);
        let left = m.regions.iter().find(|r| !m.region_usable(r, 1)).unwrap().id;
        // left: only exposure 0 is usable, so excluding it would leave the region nothing
        let err = edit(&c, "m-edit-2", Edit::Choice { region: left, source: 0, choice: Choice::Exclude }).unwrap_err();
        assert!(err.contains("last usable"), "{err}");
        assert!(c.transaction(|tx| tx.history_undo_next(history::LIBRARY)).unwrap().is_none(), "nothing was recorded");
        assert_eq!(stored(&c), m, "the mosaic is as it was");
        assert!(edit(&c, "m-edit-3", Edit::Choice { region: 99, source: 0, choice: Choice::Auto }).unwrap_err().contains("no such region"));
        assert!(edit(&c, "m-edit-4", Edit::Recombine { region: left }).unwrap_err().contains("not refined"));
    }

    #[test]
    fn including_an_unusable_exposure_changes_nothing_and_the_reply_says_so() {
        let c = cat("warn");
        let m = put_mosaic(&c);
        let left = m.regions.iter().find(|r| !m.region_usable(r, 1)).unwrap().id;
        let reply = edit(&c, "m-edit-5", Edit::Choice { region: left, source: 1, choice: Choice::Include }).unwrap();
        assert_eq!(reply["changed"], json!(false));
        assert!(reply["warning"].as_str().unwrap().contains("not usable"), "{reply}");
        assert!(c.transaction(|tx| tx.history_undo_next(history::LIBRARY)).unwrap().is_none());
    }

    #[test]
    fn refine_and_recombine_are_steps_too() {
        let c = cat("refine");
        let m = put_mosaic(&c);
        let region = m.regions.iter().find(|r| r.tiles.len() > 1).unwrap().id;
        let reply = edit(&c, "m-edit-6", Edit::Refine { region }).unwrap();
        let kids: Vec<u32> = serde_json::from_value(reply["children"].clone()).unwrap();
        assert!((2..=5).contains(&kids.len()), "{reply}");
        let after = stored(&c);
        assert!(!after.region(region).unwrap().active && kids.iter().all(|k| after.region(*k).unwrap().active));
        let again = edit(&c, "m-edit-7", Edit::Recombine { region }).unwrap();
        assert_eq!(again["changed"], json!(true));
        assert!(stored(&c).region(region).unwrap().active);
        // undo the recombine, then the refine: back to the mosaic as it was made
        for _ in 0..2 {
            let out = history::step(&c, history::LIBRARY, false, Actor::User).unwrap();
            assert!(matches!(out, history::Outcome::Applied { .. }), "{out:?}");
        }
        assert_eq!(stored(&c).regions, m.regions, "both steps undone");
    }

    #[test]
    fn an_edit_of_a_merge_with_no_mosaic_is_an_error() {
        let c = cat("none");
        let err = edit(&c, "m-edit-8", Edit::Refine { region: 0 }).unwrap_err();
        assert!(err.contains("no mosaic"), "{err}");
    }
}
