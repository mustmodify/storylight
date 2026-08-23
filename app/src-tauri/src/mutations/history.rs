//! `history/undo` and `history/redo` — step a history scope back or forward.
//!
//! JW's decisions (2026-08-23): one history for the library and one per image
//! (Develop; not moved here yet); kept across restarts; Ctrl+Z undoes the last
//! entry whoever made it; no history panel yet, but reachable over MCP.
//!
//! The conflict check is JW's: each photo remembers the id of the last message
//! that changed it (`last_change`), and an entry only applies if every photo it
//! touches still names the entry's message. If something else changed one of
//! them since, the entry can never apply again, so it is dropped and reported
//! rather than overwriting the newer change.
//!
//! Request payload: `{ "scope"?: "library", "actor"?: "user" | "assistant" }`.
//! Reply: `{ "status": "applied" | "nothing" | "conflict", "label", … }`.

use anyhow::bail;
use serde_json::{json, Value};
use storylight_bus::Message;
use storylight_catalog::{Actor, Catalog, SeqId};

use super::flag::{self, Change, Recorded};

pub const UNDO: &str = "history/undo";
pub const REDO: &str = "history/redo";
/// The library's history scope (flags now; pile edits as they convert).
pub const LIBRARY: &str = "library";

#[derive(Debug, PartialEq)]
pub enum Outcome {
    /// Nothing to undo (or redo) in this scope.
    Nothing,
    /// Stepped: `changes` are what this step just did (before → after).
    Applied { label: String, changes: Vec<Change> },
    /// These photos changed since the entry was recorded; the entry was dropped.
    Conflict { label: String, paths: Vec<String> },
}

pub fn handle(cat: &Catalog, msg: &Message, redo: bool) -> Result<Value, String> {
    let scope = msg.payload.get("scope").and_then(Value::as_str).unwrap_or(LIBRARY);
    let actor = flag::actor_of(&msg.payload);
    match step(cat, scope, redo, actor).map_err(|e| e.to_string())? {
        Outcome::Nothing => Ok(json!({ "status": "nothing", "scope": scope })),
        Outcome::Applied { label, changes } => {
            flag::publish_changed(&changes, &msg.id, actor);
            Ok(json!({ "status": "applied", "scope": scope, "label": label, "redo": redo, "changes": changes }))
        }
        Outcome::Conflict { label, paths } => Ok(json!({
            "status": "conflict", "scope": scope, "label": label, "paths": paths,
            "why": "these photos were changed since, so undoing would overwrite the newer change; the step was dropped"
        })),
    }
}

/// Undo (or redo) the next entry in `scope`. Photos go back to naming the
/// message whose state they now show — the one below on undo, the entry's own
/// on redo — so a stack of changes to one photo unwinds step by step.
pub fn step(cat: &Catalog, scope: &str, redo: bool, actor: Actor) -> anyhow::Result<Outcome> {
    cat.transaction(|tx| {
        let entry = if redo { tx.history_redo_next(scope)? } else { tx.history_undo_next(scope)? };
        let Some(e) = entry else { return Ok(Outcome::Nothing) };
        match e.topic.as_str() {
            flag::TOPIC => {
                let recorded: Vec<Recorded> = serde_json::from_str(&e.changes)?;
                // JW's check. Undo: each photo must still name this entry's
                // message. Redo: each must still name the message from before it.
                let mut stale = Vec::new();
                for r in &recorded {
                    let now = tx.last_change(&r.change.path, flag::FIELD)?;
                    let expect = if redo { r.prev_msg.as_deref() } else { Some(e.msg_id.as_str()) };
                    if now.as_deref() != expect {
                        stale.push(r.change.path.clone());
                    }
                }
                if !stale.is_empty() {
                    tx.history_remove(e.id)?;
                    return Ok(Outcome::Conflict { label: e.label, paths: stale });
                }
                let seq = SeqId::next();
                let mut applied = Vec::with_capacity(recorded.len());
                for r in &recorded {
                    let c = &r.change;
                    let (from, to) = if redo { (c.before, c.after) } else { (c.after, c.before) };
                    tx.set_flag(&c.path, to, actor, seq)?;
                    // The photo now names whichever message's state it shows.
                    match (redo, &r.prev_msg) {
                        (true, _) => tx.set_last_change(&c.path, flag::FIELD, &e.msg_id)?,
                        (false, Some(prev)) => tx.set_last_change(&c.path, flag::FIELD, prev)?,
                        (false, None) => tx.clear_last_change(&c.path, flag::FIELD)?,
                    }
                    applied.push(Change { path: c.path.clone(), before: from, after: to });
                }
                tx.history_set_state(e.id, !redo)?;
                Ok(Outcome::Applied { label: e.label, changes: applied })
            }
            other => bail!("history entry {} is a '{other}', which has no undo", e.id),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use storylight_catalog::Catalog;

    fn cat(name: &str) -> Catalog {
        let d = std::env::temp_dir().join(format!("storylight-history-test-{name}"));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        Catalog::open_at(&d.join("catalog.slcat"), None, None).unwrap().0
    }

    fn set(c: &Catalog, id: &str, paths: &[&str], f: i8) -> Vec<Change> {
        let paths: Vec<String> = paths.iter().map(|s| s.to_string()).collect();
        flag::set(c, id, &paths, f, Actor::User, SeqId::next()).unwrap()
    }

    fn flag_of(c: &Catalog, p: &str) -> i8 {
        c.transaction(|tx| tx.flag_of(p)).unwrap()
    }

    const A: &str = "C:/shoot/a.cr3";
    const B: &str = "C:/shoot/b.cr3";

    #[test]
    fn undo_then_redo_round_trips() {
        let c = cat("roundtrip");
        set(&c, "m1", &[A, B], 1);
        set(&c, "m2", &[A], -1);
        assert_eq!(flag_of(&c, A), -1);

        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!(flag_of(&c, A), 1);
        assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
        assert_eq!((flag_of(&c, A), flag_of(&c, B)), (0, 0));
        assert_eq!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Nothing);

        // Redo replays oldest-undone first.
        step(&c, LIBRARY, true, Actor::User).unwrap();
        assert_eq!((flag_of(&c, A), flag_of(&c, B)), (1, 1));
        step(&c, LIBRARY, true, Actor::User).unwrap();
        assert_eq!(flag_of(&c, A), -1);
        assert_eq!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Nothing);
    }

    #[test]
    fn a_long_stack_on_one_photo_unwinds_fully_and_rewinds() {
        let c = cat("stack");
        for (i, f) in [1, -1, 0, 1, -1].iter().enumerate() {
            set(&c, &format!("m{i}"), &[A], *f);
        }
        for want in [1, 0, -1, 1, 0] {
            assert!(matches!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Applied { .. }));
            assert_eq!(flag_of(&c, A), want);
        }
        for want in [1, -1, 0, 1, -1] {
            assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Applied { .. }));
            assert_eq!(flag_of(&c, A), want);
        }
    }

    #[test]
    fn a_change_behind_the_historys_back_blocks_a_redo_too() {
        let c = cat("redoconflict");
        set(&c, "m1", &[A], 1);
        step(&c, LIBRARY, false, Actor::User).unwrap();
        c.transaction(|tx| {
            tx.set_flag(A, -1, Actor::Import, SeqId::next())?;
            tx.set_last_change(A, flag::FIELD, "sidecar")
        })
        .unwrap();
        assert!(matches!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Conflict { .. }));
        assert_eq!(flag_of(&c, A), -1);
    }

    #[test]
    fn a_new_change_ends_redo() {
        let c = cat("endsredo");
        set(&c, "m1", &[A], 1);
        step(&c, LIBRARY, false, Actor::User).unwrap();
        set(&c, "m2", &[B], -1);
        assert_eq!(step(&c, LIBRARY, true, Actor::User).unwrap(), Outcome::Nothing);
    }

    #[test]
    fn unchanged_photos_record_nothing() {
        let c = cat("noop");
        set(&c, "m1", &[A], 1);
        assert!(set(&c, "m2", &[A], 1).is_empty());
        // One undo reaches the original pick, not an empty no-op step.
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(flag_of(&c, A), 0);
    }

    #[test]
    fn a_change_made_behind_the_historys_back_blocks_the_undo() {
        let c = cat("conflict");
        set(&c, "m1", &[A, B], 1);
        // Something outside the history (a sidecar seed) changes A.
        c.transaction(|tx| {
            tx.set_flag(A, -1, Actor::Import, SeqId::next())?;
            tx.set_last_change(A, flag::FIELD, "sidecar")
        })
        .unwrap();
        match step(&c, LIBRARY, false, Actor::User).unwrap() {
            Outcome::Conflict { paths, .. } => assert_eq!(paths, vec![storylight_catalog::canon(A)]),
            other => panic!("expected a conflict, got {other:?}"),
        }
        // Nothing was overwritten, and the dead entry is gone.
        assert_eq!((flag_of(&c, A), flag_of(&c, B)), (-1, 1));
        assert_eq!(step(&c, LIBRARY, false, Actor::User).unwrap(), Outcome::Nothing);
    }

    #[test]
    fn history_survives_reopening_the_catalog() {
        let d = std::env::temp_dir().join("storylight-history-test-reopen");
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let path = d.join("catalog.slcat");
        {
            let c = Catalog::open_at(&path, None, None).unwrap().0;
            set(&c, "m1", &[A], -1);
        }
        let c = Catalog::open_at(&path, None, None).unwrap().0;
        assert_eq!(c.history_list(LIBRARY, 10).unwrap().len(), 1);
        step(&c, LIBRARY, false, Actor::User).unwrap();
        assert_eq!(flag_of(&c, A), 0);
    }
}
