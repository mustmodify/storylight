//! The page's events in the event log (#818): the click, the grid drawn, the photo visible, as the page timed them.
//!
//! The page batches its events (ui/evlog.js) and sends them in one `log_events` call, a plain command: it does not go over the bus lane,
//! where a log line once waited behind a slow request (#761). Each event arrives with the moment the page saw it; here it is written
//! to the event file at that moment, named `ui.<name>`.
//!
//! What the page may NOT make the log say: a collection is named by its id (never its path), and a photo's name is left out when the
//! collection is Locked and shut (#707), as are any further fields of that event. A name that is not a plain dotted word is refused.

use std::time::Instant;

use serde::Deserialize;
use serde_json::Value;
use storylight_catalog::{pathkey, Catalog};

use crate::privacy::PrivacyState;

/// The most events one call may carry; a page gone wrong cannot flood the log.
pub const MAX_PER_CALL: usize = 200;

/// One event as the page sends it.
#[derive(Deserialize, Debug, Clone)]
pub struct PageEvent {
    pub ev: String,
    /// When the page saw it, Unix milliseconds.
    pub at: f64,
    #[serde(default)]
    pub ms: Option<f64>,
    /// The correlation id of the click this belongs to.
    #[serde(default)]
    pub id: Option<String>,
    /// The collection's folder, to find its id; never written.
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub n: Option<u64>,
    #[serde(default)]
    pub photo: Option<String>,
    #[serde(default)]
    pub extra: Option<Value>,
}

/// An event ready to write: the name made safe, the collection as an id, a shut collection's private fields removed.
#[derive(Debug, PartialEq)]
pub struct Prepared {
    pub ev: String,
    pub at_ms: f64,
    pub ms: Option<f64>,
    pub id: Option<String>,
    pub coll: Option<String>,
    pub n: Option<u64>,
    pub photo: Option<String>,
    pub extra: Option<Value>,
}

/// `open.stack` -> `ui.open.stack`; None for a name that is not 1-48 of letters, digits, dot, dash and underscore.
fn name_of(ev: &str) -> Option<String> {
    let ok = !ev.is_empty() && ev.len() <= 48 && ev.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    ok.then(|| if ev.starts_with("ui.") { ev.to_string() } else { format!("ui.{ev}") })
}

/// A correlation id is short and plain too.
fn id_ok(id: &str) -> bool {
    !id.is_empty() && id.len() <= 32 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
}

/// Make the events writable. `collections` is (id, folder) for every collection, `shut` the folders of those Locked and shut now.
pub fn prepare(events: Vec<PageEvent>, collections: &[(String, String)], shut: &[String]) -> Vec<Prepared> {
    let canon_colls: Vec<(&str, String)> = collections.iter().map(|(id, p)| (id.as_str(), pathkey::canon(p))).collect();
    let canon_shut: Vec<String> = shut.iter().map(|p| pathkey::canon(p)).collect();
    let under = |path: &str, root: &str| path == root || path.strip_prefix(root).is_some_and(|rest| rest.starts_with('/'));
    events
        .into_iter()
        .take(MAX_PER_CALL)
        .filter_map(|e| {
            let ev = name_of(&e.ev)?;
            if !e.at.is_finite() {
                return None;
            }
            let path = e.path.as_deref().map(pathkey::canon);
            // the collection: the deepest one the path is in
            let coll = path.as_deref().and_then(|p| canon_colls.iter().filter(|(_, root)| under(p, root)).max_by_key(|(_, root)| root.len()).map(|(id, _)| id.to_string()));
            let is_shut = path.as_deref().is_some_and(|p| canon_shut.iter().any(|s| under(p, s)));
            Some(Prepared {
                ev,
                at_ms: e.at,
                ms: e.ms.filter(|v| v.is_finite()),
                id: e.id.filter(|i| id_ok(i)),
                coll,
                n: e.n,
                photo: if is_shut { None } else { e.photo.map(|p| p.chars().take(200).collect()) },
                extra: if is_shut { None } else { e.extra.filter(Value::is_object) },
            })
        })
        .collect()
}

/// Write the page's events to the event log, each at the moment the page saw it.
pub fn record(cat: &Catalog, privacy: &PrivacyState, events: Vec<PageEvent>) {
    if events.is_empty() {
        return;
    }
    let collections: Vec<(String, String)> = cat.collections_with_ids().unwrap_or_default().into_iter().map(|(id, path, _)| (id, path)).collect();
    // when the shut list cannot be read, nothing private is written: treat every collection as shut
    let shut: Vec<String> = match crate::privacy::shut_collections(cat, privacy, Instant::now()) {
        Ok(v) => v.into_iter().map(|(p, _)| p).collect(),
        Err(_) => collections.iter().map(|(_, p)| p.clone()).collect(),
    };
    for p in prepare(events, &collections, &shut) {
        let mut e = crate::applog::Event::new(&p.ev);
        e.ms = p.ms;
        e.id = p.id.as_deref();
        e.coll = p.coll.as_deref();
        e.n = p.n;
        e.photo = p.photo.as_deref();
        e.extra = p.extra.clone();
        crate::applog::event_at(&e, p.at_ms);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ev(name: &str) -> PageEvent {
        PageEvent { ev: name.into(), at: 1_700_000_000_000.0, ms: None, id: None, path: None, n: None, photo: None, extra: None }
    }

    fn colls() -> Vec<(String, String)> {
        vec![("c-open".into(), "E:/Photography/Open".into()), ("c-sec".into(), "E:/Photography/Secret".into()), ("c-sec-sub".into(), "E:/Photography/Secret/Sub".into())]
    }

    /// The name gets the `ui.` prefix once; a name that is not a plain dotted word is dropped, and so is a time that is not a number.
    #[test]
    fn names_are_prefixed_and_a_bad_name_or_time_is_refused() {
        let mut bad_time = ev("open.stack");
        bad_time.at = f64::NAN;
        let out = prepare(vec![ev("open.stack"), ev("ui.photo.visible"), ev("has space"), ev(""), ev(&"x".repeat(49)), bad_time, ev("a\nb")], &[], &[]);
        assert_eq!(out.iter().map(|p| p.ev.as_str()).collect::<Vec<_>>(), ["ui.open.stack", "ui.photo.visible"]);
    }

    /// A collection is written as its id and never its folder; the deepest collection of the path is the one named.
    #[test]
    fn the_collection_is_its_id_never_its_path_and_the_deepest_wins() {
        let mut a = ev("draw.grid");
        a.path = Some("E:\\Photography\\Open".into());
        let mut b = ev("photo.visible");
        b.path = Some("E:/Photography/Secret/Sub/IMG_1.CR3".into());
        let mut c = ev("draw.grid");
        c.path = Some("E:/Photography/OpenElsewhere".into());
        let out = prepare(vec![a, b, c], &colls(), &[]);
        assert_eq!(out[0].coll.as_deref(), Some("c-open"));
        assert_eq!(out[1].coll.as_deref(), Some("c-sec-sub"));
        assert_eq!(out[2].coll, None, "a folder whose name only starts the same is not inside it");
    }

    /// Locked and shut: the photo's name and the event's further fields are left out, the id and the timing stay.
    #[test]
    fn a_shut_collections_photo_names_and_fields_are_left_out() {
        let mut e = ev("photo.visible");
        e.path = Some("E:/Photography/Secret/Sub/IMG_1.CR3".into());
        e.photo = Some("IMG_1.CR3".into());
        e.ms = Some(412.0);
        e.id = Some("c12".into());
        e.extra = Some(serde_json::json!({ "where": "full" }));
        let mut open = e.clone();
        open.path = Some("E:/Photography/Open/IMG_2.CR3".into());
        open.photo = Some("IMG_2.CR3".into());
        let out = prepare(vec![e, open], &colls(), &["E:/Photography/Secret".to_string()]);
        assert_eq!((out[0].photo.as_deref(), out[0].extra.as_ref(), out[0].ms, out[0].id.as_deref(), out[0].coll.as_deref()), (None, None, Some(412.0), Some("c12"), Some("c-sec-sub")));
        assert_eq!((out[1].photo.as_deref(), out[1].extra.is_some()), (Some("IMG_2.CR3"), true), "an open collection keeps them");
    }

    /// A call carries at most MAX_PER_CALL events; an id that is not short and plain is dropped; extras must be an object.
    #[test]
    fn a_call_is_capped_and_a_bad_id_or_extra_is_dropped() {
        let many: Vec<PageEvent> = (0..MAX_PER_CALL + 50).map(|_| ev("tick")).collect();
        assert_eq!(prepare(many, &[], &[]).len(), MAX_PER_CALL);
        let mut e = ev("tick");
        e.id = Some("has space".into());
        e.extra = Some(serde_json::json!([1, 2]));
        let out = prepare(vec![e], &[], &[]);
        assert_eq!((out[0].id.as_deref(), out[0].extra.is_some()), (None, false));
    }
}
