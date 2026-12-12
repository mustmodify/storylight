//! The photos whose Auto color is still coming (#995): the ones the running Auto-on-import task will still consider.
//!
//! After an import, Auto color is read for every photo and put on all of them as ONE change at the end of the pass (`commands::auto::
//! apply_to_import`), so a photo opened before then has no Auto yet. This keeps, in memory only, which photos those are, so the page can say
//! so on the open photo ("Auto color still coming") and take it away when the change lands, or when the pass skips the photo (it has an edit,
//! or Auto cannot read it), or when the task ends in any way.
//!
//! The set holds canonical path keys. Every change to it is one `auto.pending` fact, `{add: [paths], remove: [paths]}`, and
//! `auto_pending_list` answers with the whole set for a page that was not there for the start (it was reloaded).

use std::collections::HashSet;
use std::sync::Mutex;

use serde_json::{json, Value};

/// The fact's topic.
pub const TOPIC: &str = "auto.pending";

static PENDING: Mutex<Option<HashSet<String>>> = Mutex::new(None);

fn with<R>(f: impl FnOnce(&mut HashSet<String>) -> R) -> R {
    let mut g = PENDING.lock().unwrap_or_else(|e| e.into_inner());
    f(g.get_or_insert_with(HashSet::new))
}

fn key(path: &str) -> String {
    storylight_ingest::pathkey::canon(path)
}

/// Add `paths` to the set; the paths that were not in it already, as given.
pub fn enter(paths: &[String]) -> Vec<String> {
    with(|s| paths.iter().filter(|p| s.insert(key(p))).cloned().collect())
}

/// Take `paths` out of the set; the ones that were in it, as given.
pub fn leave(paths: &[String]) -> Vec<String> {
    with(|s| paths.iter().filter(|p| s.remove(&key(p))).cloned().collect())
}

/// Whether `path` is waiting for its Auto color.
pub fn is_pending(path: &str) -> bool {
    with(|s| s.contains(&key(path)))
}

/// The fact for a change: what joined and what left. Pure.
pub fn fact(add: &[String], remove: &[String]) -> Value {
    json!({ "add": add, "remove": remove })
}

fn announce(add: &[String], remove: &[String]) {
    if !add.is_empty() || !remove.is_empty() {
        crate::bus_bridge::publish(TOPIC, fact(add, remove));
    }
}

/// Holds the photos an Auto-on-import task will consider. Letting it go, however the task ends (done, failed, cancelled, a panic), takes the
/// ones still in the set out, so a line can never stay up for a task that is over.
pub struct Pending {
    paths: Vec<String>,
}

impl Pending {
    /// The task starts: all of `paths` are waiting. Announced at once, so a photo already open shows it.
    pub fn begin(paths: &[String]) -> Pending {
        let added = enter(paths);
        announce(&added, &[]);
        Pending { paths: paths.to_vec() }
    }

    /// The pass reached `path` and it gets no Auto (an edit of its own, or unreadable): nothing is coming for it.
    pub fn skip(&self, path: &str) {
        skip_path(path);
    }
}

/// [`Pending::skip`] for code that has no handle (the pass in `commands::auto::apply_to_import`).
pub fn skip_path(path: &str) {
    let gone = leave(&[path.to_string()]);
    announce(&[], &gone);
}

impl Drop for Pending {
    fn drop(&mut self) {
        let gone = leave(&self.paths);
        announce(&[], &gone);
    }
}

/// The photos waiting for Auto color now, for a page that missed the start.
#[tauri::command(async)]
pub fn auto_pending_list() -> Vec<String> {
    with(|s| s.iter().cloned().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    /// The set is the process's, and the tests share it: each uses paths of its own.
    #[test]
    fn photos_enter_and_leave_by_their_canonical_key() {
        let p = paths(&["E:\\Pending-A\\IMG_1.CR3", "e:/pending-a/img_2.cr3"]);
        assert_eq!(enter(&p).len(), 2);
        assert!(is_pending("e:/pending-a/IMG_1.cr3"), "the same photo spelled another way");
        assert!(is_pending("E:\\PENDING-A\\img_2.CR3"));
        assert_eq!(enter(&p).len(), 0, "already in: nothing new joined");
        assert_eq!(leave(&paths(&["e:/pending-a/img_1.cr3"])), paths(&["e:/pending-a/img_1.cr3"]));
        assert!(!is_pending("E:\\Pending-A\\IMG_1.CR3") && is_pending("E:\\Pending-A\\IMG_2.CR3"));
        assert_eq!(leave(&paths(&["E:\\Pending-A\\IMG_1.CR3"])).len(), 0, "already gone");
        leave(&p);
    }

    #[test]
    fn a_task_that_ends_in_any_way_empties_what_it_added() {
        let p = paths(&["e:/pending-b/1.cr3", "e:/pending-b/2.cr3", "e:/pending-b/3.cr3"]);
        {
            let held = Pending::begin(&p);
            assert!(p.iter().all(|x| is_pending(x)));
            held.skip("e:/pending-b/2.cr3");
            assert!(!is_pending("e:/pending-b/2.cr3") && is_pending("e:/pending-b/1.cr3"), "a skipped photo leaves at once");
        } // dropped: done, failed, cancelled and a panic all end here
        assert!(p.iter().all(|x| !is_pending(x)), "nothing is left");
    }

    #[test]
    fn a_panic_in_the_task_still_empties_the_set() {
        let p = paths(&["e:/pending-c/1.cr3"]);
        let q = p.clone();
        let was_pending = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen = was_pending.clone();
        let r = std::panic::catch_unwind(move || {
            let _held = Pending::begin(&q);
            seen.store(is_pending(&q[0]), std::sync::atomic::Ordering::SeqCst);
            panic!("the pass failed");
        });
        assert!(r.is_err() && was_pending.load(std::sync::atomic::Ordering::SeqCst), "it was pending, then the pass panicked");
        assert!(!is_pending(&p[0]), "and the unwind emptied it");
    }

    #[test]
    fn the_fact_says_what_joined_and_what_left() {
        let f = fact(&paths(&["a"]), &paths(&["b", "c"]));
        assert_eq!(f, json!({ "add": ["a"], "remove": ["b", "c"] }));
    }

    #[test]
    fn the_list_answers_with_the_whole_set() {
        let p = paths(&["e:/pending-d/1.cr3", "e:/pending-d/2.cr3"]);
        let _held = Pending::begin(&p);
        let listed = auto_pending_list();
        assert!(p.iter().all(|x| listed.iter().any(|l| l == &key(x))), "{listed:?}");
    }
}
