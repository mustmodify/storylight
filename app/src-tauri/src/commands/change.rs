//! The one place a change is recorded in the history (#1048). A command that changes the catalog does it through one of two doors, and both end
//! the same way: record the history entry only if something changed, publish the facts after the commit, take the timing and write the 20 ms line.
//!
//! - [`apply_change`]: the change is a list of Ops, built and then applied (most rows, via `Run::Ops`).
//! - [`record_change`]: a writer whose write is not an Op list but that can state the forward and the inverse Op: `develop.set` (it writes the whole
//!   edit and records the keys it changed), `stack.set` and the reset's finish (they snapshot before and after), `hdr.merge`, an export.
//!
//! [`record`] and [`Entry`] are private to this file, so no other file can record a step: a catalog write that skips the history would skip the
//! undo step, the facts and the rules that apply to Claude and to the screen alike (a source-scan test in this file keeps it so).

use storylight_bus::timing;
use storylight_catalog::{ops::By, Actor, Catalog, CatalogTx, NewHistory, Op, PrevMsg};

use super::{publish_facts, Change, Done};

/// What a command tells the history about the change it just made.
struct Entry<'a> {
    scope: &'a str,
    msg_id: &'a str,
    /// The command (`photo.flag.set`); for filtering and display.
    topic: &'a str,
    actor: Actor,
    label: String,
}

/// Record a change in the history: its Op and the Op that reverses it. Each target takes the message id as its last change, and the id it had
/// before is kept in the entry so an undo can put it back. Runs inside the transaction that made the change.
fn record(tx: &CatalogTx, e: &Entry, forward: &Op, inverse: &Op) -> anyhow::Result<()> {
    let mut targets = forward.targets();
    for t in inverse.targets() {
        if !targets.contains(&t) {
            targets.push(t);
        }
    }
    let mut prev = Vec::with_capacity(targets.len());
    for (key, field) in targets {
        prev.push(PrevMsg { key: key.clone(), field: field.to_string(), msg: tx.last_change(&key, field)? });
        tx.set_last_change(&key, field, e.msg_id)?;
    }
    // #1141: a library change to a photo's edit is that photo's newest change too, so it ends the photo's redo (history_push ends the scope's own)
    if e.scope == "library" {
        for (key, field) in forward.targets() {
            if field == storylight_catalog::ops::DEVELOP {
                tx.history_end_redo(&format!("{}{}", storylight_catalog::PHOTO_SCOPE, key.as_str()))?;
            }
        }
    }
    tx.history_push(&NewHistory {
        scope: e.scope.into(),
        msg_id: e.msg_id.into(),
        topic: e.topic.into(),
        actor: super::actor_name(e.actor),
        label: e.label.clone(),
        op: serde_json::to_string(forward)?,
        inverse: serde_json::to_string(inverse)?,
        prev: serde_json::to_string(&prev)?,
    })?;
    Ok(())
}

/// Add a later pass to the step it belongs to: false (and nothing written) when something else came between. The targets go on naming the step's
/// own message, so its undo still finds them as it left them.
fn fold(tx: &CatalogTx, scope: &str, into: &str, forward: &Op, inverse: &Op) -> anyhow::Result<bool> {
    let Some(top) = tx.history_undo_next(scope)?.filter(|e| e.msg_id == into) else { return Ok(false) };
    for (key, field) in forward.targets() {
        if tx.last_change(&key, field)?.as_deref() != Some(into) {
            return Ok(false);
        }
    }
    let both = Op::batch(vec![top.op, forward.clone()]);
    let back = Op::batch(vec![inverse.clone(), top.inverse]);
    tx.history_rewrite(top.id, &both, &back, &top.prev)?;
    tx.history_end_redo(scope)?;
    Ok(true)
}

/// The tail both doors share, after the commit: the timing event, and the log line when a keystroke-rate command took more than 20 ms.
fn after_commit(topic: &str, t0: std::time::Instant) {
    // The change is committed; reading the result back is the next piece (command timing, docs/design/command-timing.md section 3.2).
    timing::log_event("applied");
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    if ms > 20.0 {
        crate::applog::perf(topic, ms, 20.0);
    }
}

/// Make a change: apply its Ops in one transaction, record only what changed (nothing, if nothing did: pressing P on a pick records no step),
/// publish the facts after the commit, and build the reply. `topic` and `msg_id` are the command's id and the request's id.
pub fn apply_change(cat: &Catalog, topic: &str, msg_id: &str, change: Change) -> Result<Done, String> {
    apply_change_into(cat, topic, msg_id, change, None)
}

/// [`apply_change`], folding what it did into the step `into` (that step's request id) when that step is still the newest of its history and the
/// last change of every target; else it is a step of its own (#1141: the Auto Texture pass that follows a model download is part of its Auto).
pub fn apply_change_into(cat: &Catalog, topic: &str, msg_id: &str, change: Change, into: Option<&str>) -> Result<Done, String> {
    let t0 = std::time::Instant::now();
    let Change { build, scope, actor, seq, cause, label, reply } = change;
    let facts = cat
        .transaction(|tx| {
            let op = Op::batch(build(tx)?);
            let (forward, inverse) = op.apply_recorded(tx, &By { actor, seq })?;
            if inverse.is_empty() {
                return Ok(Vec::new());
            }
            let facts = forward.facts(&inverse, tx)?;
            let label = label(&Done { facts: facts.clone(), reply: serde_json::Value::Null });
            if !into.map_or(Ok(false), |into| fold(tx, &scope, into, &forward, &inverse))? {
                record(tx, &Entry { scope: &scope, msg_id, topic, actor, label }, &forward, &inverse)?;
            }
            Ok(facts)
        })
        .map_err(|e| e.to_string())?;
    timing::log_event("applied");
    publish_facts(&facts, msg_id, actor, cause);
    let mut done = Done { facts, reply: serde_json::Value::Null };
    timing::log_event("readback_started");
    let replied = reply(cat, &done);
    timing::log_event("readback_done");
    done.reply = replied?;
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    if ms > 20.0 {
        crate::applog::perf(topic, ms, 20.0);
    }
    Ok(done)
}

/// The step a [`record_change`] body made: the Op that did it, the Op that reverses it, and the history label.
pub struct Recorded {
    pub forward: Op,
    pub inverse: Op,
    pub label: String,
}

/// Make a change whose writer states its own Ops. `body` runs inside the transaction: it makes the writes, and answers what the caller wants back
/// (`T`) with `Some(Recorded)` when something changed and a step is to be recorded, or `None` when nothing did. The step is recorded in the same
/// transaction, so a failure anywhere leaves neither. The caller publishes its facts after this returns (the commit is done by then).
#[track_caller]
pub fn record_change<T>(
    cat: &Catalog,
    topic: &str,
    msg_id: &str,
    scope: &str,
    actor: Actor,
    body: impl FnOnce(&CatalogTx) -> anyhow::Result<(T, Option<Recorded>)>,
) -> anyhow::Result<T> {
    let t0 = std::time::Instant::now();
    let out = cat.transaction(|tx| {
        let (out, step) = body(tx)?;
        if let Some(Recorded { forward, inverse, label }) = step {
            record(tx, &Entry { scope, msg_id, topic, actor, label }, &forward, &inverse)?;
        }
        Ok(out)
    })?;
    after_commit(topic, t0);
    Ok(out)
}
