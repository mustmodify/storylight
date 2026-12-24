//! `photo.flag.set` — set or clear the pick/keep/reject flag on photos.
//!
//! Request payload: `{ "paths": [..], "flag": "pick" | "keep" | "reject" | null, "actor"?: "user" |
//! "assistant", "seq"?: "<guid>" }`. The reply lists what actually changed.
//! Every flag change, whatever caused it (this request, an undo, a redo),
//! publishes [`CHANGED`] so any screen showing those photos repaints.

use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{pathkey, Actor, Catalog, Fact, Op, SeqId};

use super::history;
use crate::commands::{apply_change, Run};

pub const TOPIC: &str = "photo.flag.set";
/// The fact: `{ "changes": [{path, before, after}], "by": <message id>, "actor" }`.
pub const CHANGED: &str = "photo.flag.changed";
/// The `last_change` field flags are checked under.
pub const FIELD: &str = storylight_catalog::ops::FLAG;

/// One photo's flag change. `path` is canonical (the UI's flag-map key).
pub use storylight_catalog::FlagChange as Change;

/// The request's `flag`: `"pick"`, `"keep"`, `"reject"`, or `null` to clear (the photo is undecided again). Nothing else:
/// a missing or misspelt flag is an error, never a silent clear.
pub fn flag_of_word(v: Option<&Value>) -> Result<i8, String> {
    match v {
        Some(Value::String(s)) if s == "pick" => Ok(1),
        Some(Value::String(s)) if s == "keep" => Ok(2),
        Some(Value::String(s)) if s == "reject" => Ok(-1),
        Some(Value::Null) => Ok(0),
        _ => Err("flag is required: \"pick\", \"keep\", \"reject\" or null (clear)".into()),
    }
}

/// The word for a flag value, as a request carries it.
pub fn word_of_flag(f: i8) -> Value {
    match f {
        1 => json!("pick"),
        2 => json!("keep"),
        -1 => json!("reject"),
        _ => Value::Null,
    }
}

/// Parse the request into the change it asks for.
pub fn run(cat: &Catalog, msg: &Message) -> Result<Run, String> {
    let paths: Vec<String> = msg
        .payload
        .get("paths")
        .and_then(|v| serde_json::from_value(v.clone()).ok())
        .ok_or("paths is required (a list of photo paths)")?;
    // The sidecar drain writes an .xmp beside whatever path a flag names, so only photos are flagged.
    if let Some(p) = paths.iter().find(|p| !storylight_ingest::is_media_path(std::path::Path::new(p))) {
        return Err(format!("not a photo, so it cannot be flagged: {p}"));
    }
    let flag = flag_of_word(msg.payload.get("flag"))?;
    let actor = super::actor_of(&msg.payload);
    let seq = SeqId::or_new(msg.payload.get("seq").and_then(Value::as_str).and_then(SeqId::parse));
    // #1113: a bracket is one photo, so a flag on any picture of its unit is a flag on all of it, in this one step.
    let (paths, units) = with_units(cat, &paths)?;
    Ok(Run::Ops(change(&paths, units, flag, actor, seq)))
}

/// Which unit each photo of a unit belongs to (canonical path to the unit's key); a photo of no unit is not in it.
pub type Units = std::collections::HashMap<String, String>;

/// `paths` with every other member of the brackets' units they belong to (`brackets::BracketTag::unit`), and those units.
fn with_units(cat: &Catalog, paths: &[String]) -> Result<(Vec<String>, Units), String> {
    let mut folders = std::collections::HashMap::new();
    let mut all = Vec::new();
    let mut units = Units::new();
    for p in paths {
        let key = pathkey::canon(p);
        let dir = pathkey::parent(&key).unwrap_or_default().to_string();
        if !folders.contains_key(&dir) {
            let found = crate::library_cmds::units_of(cat, &dir).map_err(|e| e.to_string())?;
            folders.insert(dir.clone(), found);
        }
        let found = &folders[&dir];
        match found.get(&key) {
            Some(unit) => {
                for (mate, _) in found.iter().filter(|(_, u)| *u == unit) {
                    units.insert(mate.clone(), unit.clone());
                    all.push(mate.clone());
                }
            }
            None => all.push(key),
        }
    }
    Ok((all, units))
}

/// The flag a unit shows when its members differ (#1113): picked if any is, else kept if any is, rejected only if all are.
pub fn unit_flag(flags: &[i8]) -> i8 {
    if flags.contains(&1) {
        1
    } else if flags.contains(&2) {
        2
    } else if !flags.is_empty() && flags.iter().all(|&f| f == -1) {
        -1
    } else {
        0
    }
}

/// The flag changes among some facts.
pub fn changes_of(facts: &[Fact]) -> Vec<Change> {
    facts
        .iter()
        .find_map(|f| match f {
            Fact::Flags(c) => Some(c.clone()),
            _ => None,
        })
        .unwrap_or_default()
}

/// The change: `flag` on every path, one transaction (a rubber-band flag of 40
/// frames is one commit, all-or-nothing). Photos already at `flag` are left
/// alone, so pressing P on a pick records nothing to undo.
pub fn change(paths: &[String], units: Units, flag: i8, actor: Actor, seq: SeqId) -> crate::commands::Change {
    let mut ops: Vec<Op> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for p in paths {
        let key = pathkey::canon(p);
        if seen.insert(key.clone()) {
            ops.push(Op::SetFlag { path: key, flag });
        }
    }
    crate::commands::Change {
        build: Box::new(move |_| Ok(ops)),
        scope: history::LIBRARY.into(),
        actor,
        seq,
        cause: "update",
        label: Box::new(move |d| {
            // counted as the person counts: a bracket is one photo
            let photos: std::collections::HashSet<String> = changes_of(&d.facts).iter().map(|c| units.get(&c.path).unwrap_or(&c.path).clone()).collect();
            label(flag, photos.len(), actor)
        }),
        reply: Box::new(move |_, d| {
            let changes = changes_of(&d.facts);
            storylight_bus::timing::size(changes.len() as u64);
            Ok(json!({
                "changes": changes, "count": changes.len(), "flag": word_of_flag(flag),
                "actor": actor, "seq": seq.to_string()
            }))
        }),
    }
}

/// Make the change on its own (no request): the flag changes it made.
pub fn set(
    cat: &Catalog,
    msg_id: &str,
    paths: &[String],
    flag: i8,
    actor: Actor,
    seq: SeqId,
) -> anyhow::Result<Vec<Change>> {
    apply_change(cat, TOPIC, msg_id, change(paths, Units::new(), flag, actor, seq))
        .map(|d| changes_of(&d.facts))
        .map_err(anyhow::Error::msg)
}

pub fn publish_changed(changes: &[Change], by: &str, actor: Actor) {
    if !changes.is_empty() {
        crate::bus_bridge::publish(CHANGED, json!({ "changes": changes, "by": by, "actor": actor }));
    }
}

/// "Pick 3 photos", "Claude: Reject 1 photo", "Unflag 2 photos".
fn label(flag: i8, n: usize, actor: Actor) -> String {
    let frames = if n == 1 { "1 photo".to_string() } else { format!("{n} photos") };
    let what = match flag {
        1 => format!("Pick {frames}"),
        -1 => format!("Reject {frames}"),
        2 => format!("Keep {frames}"),
        _ => format!("Unflag {frames}"),
    };
    match actor {
        Actor::Assistant => format!("Claude: {what}"),
        _ => what,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// XMP-21: a flag on a path that is not a photo is refused, so the sidecar drain never
    /// writes an .xmp beside a text file or a document.
    #[test]
    fn a_path_that_is_not_a_photo_is_refused() {
        let msg = Message::backend(TOPIC, json!({ "paths": ["E:/Photos/notes.txt"], "flag": "pick" }));
        match run(&empty(), &msg) {
            Err(e) => assert!(e.contains("notes.txt"), "{e}"),
            Ok(_) => panic!("a flag on a text file must be refused"),
        }
        let mixed = Message::backend(TOPIC, json!({ "paths": ["E:/Photos/a.CR3", "E:/Photos/readme.md"], "flag": "pick" }));
        assert!(run(&empty(), &mixed).is_err(), "one bad path refuses the whole request");
        let photos = Message::backend(TOPIC, json!({ "paths": ["E:/Photos/a.CR3", "E:/Photos/b.jpg", "E:/Photos/c.dng"], "flag": "pick" }));
        assert!(run(&empty(), &photos).is_ok());
    }

    fn empty() -> Catalog {
        let d = std::env::temp_dir().join(format!("storylight-flag-test-{}-{:?}", std::process::id(), std::thread::current().id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Catalog::open_at(&d.join("catalog.slcat"), None).unwrap().0
    }

    /// A catalog with one folder of three bracket raws, the camera's JPG and a photo apart.
    fn shoot() -> (Catalog, String) {
        use storylight_catalog::ExifRow;
        let cat = empty();
        let dir = "c:/flag-test/shoot".to_string();
        let rows: Vec<ExifRow> = [("a.cr3", "1/125", 1000), ("b.cr3", "1/500", 1000), ("c.cr3", "1/30", 1001), ("d.jpg", "1/125", 1001), ("z.cr3", "1/125", 2000)]
            .iter()
            .map(|(file, shutter, at)| {
                let facts = storylight_ingest::capture::ExifFacts { shutter: Some((*shutter).into()), aperture: Some(8.0), iso: Some(100), captured_at: Some(*at), ..Default::default() };
                ExifRow { path: format!("{dir}/{file}"), model: None, exif_json: Some(serde_json::to_string(&facts).unwrap()), captured_at: Some(*at), width: None, height: None }
            })
            .collect();
        cat.set_exif_rows(&rows).unwrap();
        (cat, dir)
    }

    fn flags(cat: &Catalog, dir: &str) -> Vec<i8> {
        ["a.cr3", "b.cr3", "c.cr3", "d.jpg", "z.cr3"]
            .iter()
            .map(|f| cat.transaction(|tx| tx.flag_of(&storylight_ingest::location::File::parse(&format!("{dir}/{f}")).unwrap())).unwrap())
            .collect()
    }

    /// #1113: flagging any raw of a bracket flags the three of them, not the camera's JPG, as one step named for one photo.
    #[test]
    fn a_flag_on_one_raw_flags_its_bracket_as_one_step() {
        let (cat, dir) = shoot();
        let msg = Message::backend(TOPIC, json!({ "paths": [format!("{dir}/c.cr3")], "flag": "reject" }));
        let Ok(Run::Ops(change)) = run(&cat, &msg) else { panic!("a change") };
        apply_change(&cat, TOPIC, "m-unit", change).unwrap();
        assert_eq!(flags(&cat, &dir), [-1, -1, -1, 0, 0]);
        let history = cat.history_list("library", 10).unwrap();
        assert_eq!(history.len(), 1, "{history:?}");
        assert_eq!(history[0].label, "Reject 1 photo");
        crate::commands::history::step(&cat, "library", false, Actor::User).unwrap();
        assert_eq!(flags(&cat, &dir), [0, 0, 0, 0, 0], "one undo");
    }

    /// #1157: flagging a whole stack or bracket flags the members that are shown (the page sends those), never one whose file has gone from the folder.
    #[test]
    fn a_flag_leaves_out_a_bracket_member_whose_file_has_gone() {
        let (cat, dir) = shoot();
        let present: Vec<String> = cat.images_of(&dir).unwrap().into_iter().map(|i| i.filename).filter(|f| !f.eq_ignore_ascii_case("a.cr3")).collect();
        cat.note_listing(&dir, present.iter().map(String::as_str)).unwrap();
        let msg = Message::backend(TOPIC, json!({ "paths": [format!("{dir}/b.cr3"), format!("{dir}/c.cr3")], "flag": "reject" }));
        let Ok(Run::Ops(change)) = run(&cat, &msg) else { panic!("a change") };
        apply_change(&cat, TOPIC, "m-gone", change).unwrap();
        assert_eq!(flags(&cat, &dir), [0, -1, -1, 0, 0], "a.cr3 is not there, so it is not flagged");
    }

    /// #1113: what a flag costs in a large folder, now that it reads the folder's brackets. `--ignored --nocapture`.
    #[test]
    #[ignore]
    fn time_a_flag_in_a_large_folder() {
        use storylight_catalog::ExifRow;
        let cat = empty();
        let dir = "c:/flag-test/large";
        let rows: Vec<ExifRow> = (0..5000)
            .map(|i| {
                let facts = storylight_ingest::capture::ExifFacts { shutter: Some(["1/125", "1/500", "1/30"][i % 3].into()), aperture: Some(8.0), iso: Some(100), captured_at: Some(1000 + (i / 3) as i64 * 10), ..Default::default() };
                ExifRow { path: format!("{dir}/f{i:05}.cr3"), model: Some("Canon EOS R5".into()), exif_json: Some(serde_json::to_string(&facts).unwrap()), captured_at: facts.captured_at, width: Some(8192), height: Some(5464) }
            })
            .collect();
        cat.set_exif_rows(&rows).unwrap();
        for _ in 0..3 {
            let t = std::time::Instant::now();
            let (paths, _) = with_units(&cat, &[format!("{dir}/f00001.cr3")]).unwrap();
            println!("flag expansion over 5000 photos: {:?}, {} paths", t.elapsed(), paths.len());
        }
    }

    #[test]
    fn a_unit_shows_its_strongest_flag_and_rejected_only_when_all_are() {
        for (of, shows) in [(&[0, 1, -1][..], 1), (&[0, 2, -1][..], 2), (&[1, 2][..], 1), (&[-1, -1][..], -1), (&[-1, 0, 0][..], 0), (&[][..], 0)] {
            assert_eq!(unit_flag(of), shows, "{of:?}");
        }
    }

    /// The request names the flag in words, with null for none; a number or a
    /// missing flag is refused rather than read as a clear.
    #[test]
    fn the_flag_is_pick_reject_or_null_and_nothing_else() {
        assert_eq!(flag_of_word(Some(&json!("pick"))), Ok(1));
        assert_eq!(flag_of_word(Some(&json!("keep"))), Ok(2), "JW's middle flag, in his word");
        assert_eq!(word_of_flag(2), json!("keep"));
        assert_eq!(word_of_flag(0), Value::Null, "undecided is no flag");
        assert_eq!(flag_of_word(Some(&json!("reject"))), Ok(-1));
        assert_eq!(flag_of_word(Some(&Value::Null)), Ok(0));
        for bad in [json!(1), json!(-1), json!(0), json!("clear"), json!("Pick"), json!("")] {
            assert!(flag_of_word(Some(&bad)).is_err(), "{bad} must be refused");
        }
        assert!(flag_of_word(None).is_err(), "a missing flag must not clear");
        for f in [1, -1, 0] {
            assert_eq!(flag_of_word(Some(&word_of_flag(f))), Ok(f));
        }
    }
}
