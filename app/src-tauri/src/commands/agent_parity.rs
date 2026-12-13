//! Parity between the person and the agent (#1048 step 7, JW 248: "agents should be able to 'press' all the buttons I can press and vice-versa").
//!
//! Two tests, both over the rows of `COMMANDS` that CHANGE THE LIBRARY (their `Effects` write the catalog or the photo files; a read, a toggle of the view and a lookup are
//! outside the rule):
//!  1. Agent -> person: every such row has a way for the person to press it: the page sends its topic (`Bus.request("<id>"...)`, any use of the id in `ui/`), or one of its
//!     bindings has a key. A row that has none is on `NO_BUTTON` with its reason (an agent-specific row, ruled).
//!  2. Person -> agent: every such row is offered to agents (`mcp` is `Some`, so `command_list` shows it and `command_run` runs it), or is on `PERSON_ONLY` (a Tech Lead
//!     ruling each: the lock rows, whose password never goes over the bus; a developer tool) or `NOT_OFFERED_YET` (a gap that has no ruling yet: 'not offered' is not a
//!     decision, it is a to-do, and the list is pinned so that a new row cannot join it unseen).
//! A stale entry (the row is not in that state any more) fails, so the lists cannot rot. This is the same shape as `parity.rs` (step 6), which keeps the writes that are
//! not rows out of the code.
//!
//! "The page sends it" means the id appears in a file under `ui/`: it does not prove a visible control reaches it; the ui-smoke checks that press the controls do.

use std::path::Path;

use super::list::COMMANDS;
use super::{CommandSpec, Store};

/// (row, reason): rows that change the library and have no button on purpose (agent-specific; Tech Lead).
const NO_BUTTON: &[(&str, &str)] = &[];

/// (row, reason): rows the person can press and agents cannot, BY RULING.
const PERSON_ONLY: &[(&str, &str)] = &[
    ("collection.lock.set", "password-bearing (Tech Lead 4082): the password never goes over the bus, the person's page holds the token"),
    ("collection.lock.remove", "password-bearing (Tech Lead 4082): the password never goes over the bus, the person's page holds the token"),
    ("ingest.card.delete.run", "deletes photo files: never offered (hard rule 1, Tech Lead 4349)"),
];

/// (row, why it is here): rows the person can press and agents cannot, with NO ruling yet. Each is a to-do for the Tech Lead: offer it (an agent face, `mcp: Some`), or rule
/// it person-only with a reason. Pinned, so a new row cannot join it unseen.
const NOT_OFFERED_YET: &[&str] = &[
    "label.name.set",
    "photo.remove.run",
    "photo.restore.run",
    "photo.delete.run",
    "collection.privacy.set",
    "collection.statuses.set",
    "auto.runs.remove",
    "develop.auto.strength.set",
    "develop.mask.sky.set",
    "develop.mask.flatten.run",
    "catalog.damage.close",
    "library.verify.remove",
    "dev.settings.set",
    "describe.words.set",
    "library.overflow.run",
    "hdr.output.render",
    "hdr.region.set",
    "ingest.event.merge.run",
    "ingest.event.split.run",
    "ingest.event.edits.reset",
    "ingest.event.folder.set",
    "keymap.set",
    "ingest.settings.set",
    "ingest.name.set",
];

fn changes_the_library(c: &CommandSpec) -> bool {
    c.effects.writes.contains(&Store::Catalog) || c.effects.writes.contains(&Store::PhotoFiles)
}

/// Everything under `ui/` (the page's scripts), as one text.
fn page_source() -> String {
    fn walk(dir: &Path, out: &mut String) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            let p = e.path();
            if p.is_dir() {
                walk(&p, out);
            } else if p.extension().is_some_and(|x| x == "js") {
                out.push_str(&std::fs::read_to_string(&p).unwrap());
                out.push('\n');
            }
        }
    }
    let mut s = String::new();
    walk(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../ui"), &mut s);
    s
}

fn has_a_button(c: &CommandSpec, page: &str) -> bool {
    page.contains(&format!("\"{}\"", c.id)) || page.contains(&format!("'{}'", c.id)) || c.bindings.iter().any(|b| !b.keys.is_empty())
}

/// #1074 (JW 327: "The sliders and the MCP tools to do the same thing should use the same command"): one command per action. Each pair here WAS two rows, a page-only
/// one and the row an agent has; the first is gone and the page sends the survivor. (`page_only_id`, `surviving_id`). A new pair is added with its removal, never a
/// duplicate kept: the old id may not be a row, may not be sent by the page, and the survivor is offered to agents.
const ONE_COMMAND_PER_ACTION: &[(&str, &str)] = &[("develop.edit.set", "develop.set")];

#[test]
fn a_removed_duplicate_is_not_a_row_and_the_page_does_not_send_it_and_its_survivor_is_offered_to_agents() {
    let page = page_source();
    for (gone, survivor) in ONE_COMMAND_PER_ACTION {
        assert!(COMMANDS.iter().all(|c| c.id != *gone), "{gone} is a row again: the action is {survivor}\x27s");
        assert!(!page.contains(&format!("\"{gone}\"")) && !page.contains(&format!("'{gone}'")), "the page sends {gone}: send {survivor}");
        let c = COMMANDS.iter().find(|c| c.id == *survivor).unwrap_or_else(|| panic!("{survivor} is not a row"));
        assert!(c.mcp.is_some(), "{survivor} is the agents\x27 command for the action");
    }
}

#[test]
fn every_row_that_changes_the_library_has_a_button_or_is_named_agent_specific() {
    let page = page_source();
    let writers: Vec<&CommandSpec> = COMMANDS.iter().filter(|c| changes_the_library(c)).collect();
    assert!(writers.len() > 20, "the scan of COMMANDS found only {} rows that change the library", writers.len());
    let none: Vec<&str> = writers.iter().filter(|c| !has_a_button(c, &page)).map(|c| c.id).filter(|id| !NO_BUTTON.iter().any(|(n, _)| n == id)).collect();
    assert!(none.is_empty(), "rows that change the library and have no button, key or page sender: {none:?}. The person must be able to press what an agent can (JW 248): give it a button, \
        or name it in NO_BUTTON with the Tech Lead's ruling that it is agent-specific.");
    for (id, why) in NO_BUTTON {
        let c = COMMANDS.iter().find(|c| c.id == *id).unwrap_or_else(|| panic!("NO_BUTTON names {id}, which is not a row"));
        assert!(!has_a_button(c, &page) && changes_the_library(c) && !why.is_empty(), "{id} is on NO_BUTTON but has a button or no longer changes the library");
    }
}

#[test]
fn every_row_that_changes_the_library_is_offered_to_agents_or_is_named() {
    let writers: Vec<&CommandSpec> = COMMANDS.iter().filter(|c| changes_the_library(c)).collect();
    let hidden: Vec<&str> = writers.iter().filter(|c| c.mcp.is_none()).map(|c| c.id).collect();
    let named = |id: &str| PERSON_ONLY.iter().any(|(n, _)| *n == id) || NOT_OFFERED_YET.contains(&id);
    let new: Vec<&&str> = hidden.iter().filter(|id| !named(id)).collect();
    assert!(new.is_empty(), "rows that change the library and are not offered to agents (mcp: None) and not named: {new:?}. An agent must be able to press what the person can \
        (JW 248): give the row an agent face, or name it in PERSON_ONLY with a ruling.");
    // a stale entry: the row is gone, is offered now, or no longer changes the library
    let stale: Vec<&str> = PERSON_ONLY.iter().map(|(n, _)| *n).chain(NOT_OFFERED_YET.iter().copied()).filter(|id| !hidden.contains(id)).collect();
    assert!(stale.is_empty(), "named as not offered to agents, but offered, not a row, or no longer changing the library: {stale:?}");
    for (id, why) in PERSON_ONLY {
        assert!(!why.is_empty() && !NOT_OFFERED_YET.contains(id), "{id}");
    }
    assert_eq!(NOT_OFFERED_YET.len(), 24, "the list of rows with no ruling changed: a row joined it (a new one needs a ruling), or one was offered or ruled: update the count");
}

#[test]
fn every_row_offered_to_agents_is_listed_to_them_and_one_that_is_not_is_refused() {
    // `command_list` and `command_run` both filter on `mcp.is_some()` (mcp.rs); the rows that write and are offered are exactly the complement of the two lists above.
    let offered = COMMANDS.iter().filter(|c| changes_the_library(c) && c.mcp.is_some()).count();
    let hidden = COMMANDS.iter().filter(|c| changes_the_library(c) && c.mcp.is_none()).count();
    assert_eq!(hidden, PERSON_ONLY.len() + NOT_OFFERED_YET.len());
    assert!(offered > 20, "{offered} rows that change the library are offered to agents");
}
