//! The assistant's outstanding calls (#985, docs/design/work-scheduling.md §11.2, place 4).
//!
//! A tool call from an assistant is a request that someone is waiting on. The MCP server notes each one here while it runs, so the health
//! sample can say how many there are (logged only for now: A2 is the shadow step). A call that has been outstanding for more than
//! [`DROP_AFTER`] is not counted (the client has timed out, whatever the server still does), and a connection that closes drops all of
//! its calls at once.

use std::collections::HashSet;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// A call older than this is not counted: the assistant's own client gives up on a call after about this long.
pub const DROP_AFTER: Duration = Duration::from_secs(30);

/// What a call is about (#986 A3-0, place 4): the photos its arguments name (canonical keys) and the collection folder (canonical key). Kept in memory
/// only, for as long as the call is, and never logged.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Subject {
    pub collection: Option<String>,
    pub photos: HashSet<String>,
}

impl Subject {
    pub fn none() -> Self {
        Subject::default()
    }

    fn is_none(&self) -> bool {
        self.collection.is_none() && self.photos.is_empty()
    }
}

/// The most photos one call's subject keeps (a call that names more is about its collection).
const MAX_PHOTOS: usize = 256;

/// The subject a `tools/call`'s `arguments` name: `collection_id` (resolved to its folder by `dir_of`), `filename`, `filenames` and `from_filename` (files of that
/// folder), `path` and `paths` (whole paths). Nothing named is no subject: a call with none is place 4 for no photo.
pub fn subject_of(args: &serde_json::Value, dir_of: &dyn Fn(&str) -> Option<String>) -> Subject {
    use storylight_ingest::pathkey::canon;
    let mut s = Subject::none();
    let text = |k: &str| args.get(k).and_then(|v| v.as_str()).filter(|v| !v.is_empty());
    let dir = text("collection_id").and_then(dir_of).map(|d| canon(&d));
    let mut names: Vec<&str> = Vec::new();
    for k in ["filename", "from_filename"] {
        names.extend(text(k));
    }
    if let Some(list) = args.get("filenames").and_then(|v| v.as_array()) {
        names.extend(list.iter().filter_map(|v| v.as_str()));
    }
    if let Some(d) = dir.as_ref().filter(|_| names.len() <= MAX_PHOTOS) {
        for n in &names {
            s.photos.insert(canon(&format!("{d}/{n}")));
        }
    }
    let mut whole: Vec<&str> = text("path").into_iter().collect();
    if let Some(list) = args.get("paths").and_then(|v| v.as_array()) {
        whole.extend(list.iter().filter_map(|v| v.as_str()));
    }
    if whole.len() <= MAX_PHOTOS {
        for p in whole {
            s.photos.insert(canon(p));
        }
    } // more than are tracked one by one: the call is about its collection (when it names one)
    s.collection = dir;
    s
}

struct Call {
    token: u64,
    conn: u64,
    since: Instant,
    subject: Subject,
}

/// How many outstanding calls have a subject: the pop path asks [`waits_on`] for every job, and nearly always the answer is 'none at all'.
static WITH_SUBJECT: AtomicUsize = AtomicUsize::new(0);

static CALLS: Mutex<Vec<Call>> = Mutex::new(Vec::new());
static NEXT: AtomicU64 = AtomicU64::new(1);

fn calls() -> std::sync::MutexGuard<'static, Vec<Call>> {
    CALLS.lock().unwrap_or_else(|p| p.into_inner())
}

/// A new connection's id, for [`begin`] and [`end_conn`].
pub fn new_conn() -> u64 {
    NEXT.fetch_add(1, Relaxed)
}

/// One call in flight; dropping it (the call ended, however) takes it off the list.
pub struct Guard {
    token: u64,
}

/// Note a call of connection `conn` starting now.
pub fn begin(conn: u64) -> Guard {
    begin_at(conn, Instant::now())
}

pub fn begin_at(conn: u64, now: Instant) -> Guard {
    begin_with_at(conn, Subject::none(), now)
}

/// [`begin`] for a call with a subject.
pub fn begin_with(conn: u64, subject: Subject) -> Guard {
    begin_with_at(conn, subject, Instant::now())
}

pub fn begin_with_at(conn: u64, subject: Subject, now: Instant) -> Guard {
    let token = NEXT.fetch_add(1, Relaxed);
    if !subject.is_none() {
        WITH_SUBJECT.fetch_add(1, Relaxed);
    }
    calls().push(Call { token, conn, since: now, subject });
    Guard { token }
}

/// Take calls off the list by `gone`, keeping the count of those with a subject right.
fn remove_where(gone: impl Fn(&Call) -> bool) {
    let mut list = calls();
    let before = list.iter().filter(|c| !c.subject.is_none()).count();
    list.retain(|c| !gone(c));
    let after = list.iter().filter(|c| !c.subject.is_none()).count();
    WITH_SUBJECT.fetch_sub(before - after, Relaxed);
}

impl Drop for Guard {
    fn drop(&mut self) {
        remove_where(|c| c.token == self.token);
    }
}

/// The connection closed: none of its calls is outstanding any more.
pub fn end_conn(conn: u64) {
    remove_where(|c| c.conn == conn);
}

/// Whether an outstanding call (one that began no more than [`DROP_AFTER`] before `now`) waits on the photo `photo_key` (a canonical key) of the collection
/// `collection` (any spelling): a call that names the photo, or one that names the collection and no photo. Allocation-free; takes the list's lock only
/// while some call has a subject.
pub fn waits_on_at(photo_key: &str, collection: &str, now: Instant) -> bool {
    if WITH_SUBJECT.load(Relaxed) == 0 {
        return false;
    }
    calls().iter().any(|c| {
        now.saturating_duration_since(c.since) <= DROP_AFTER
            && (c.subject.photos.contains(photo_key)
                || (c.subject.photos.is_empty() && !collection.is_empty() && c.subject.collection.as_deref().is_some_and(|d| crate::work::canon_eq(collection, d))))
    })
}

/// Whether an outstanding call (one that began no more than [`DROP_AFTER`] before `now`) names the collection `collection` (any spelling), whether or
/// not it also names photos of it (#986 A3-3: the camera-data pass reads whole collections).
pub fn names_collection_at(collection: &str, now: Instant) -> bool {
    if WITH_SUBJECT.load(Relaxed) == 0 || collection.is_empty() {
        return false;
    }
    calls().iter().any(|c| now.saturating_duration_since(c.since) <= DROP_AFTER && c.subject.collection.as_deref().is_some_and(|d| crate::work::canon_eq(collection, d)))
}

/// [`names_collection_at`] now.
pub fn names_collection(collection: &str) -> bool {
    names_collection_at(collection, Instant::now())
}

/// [`waits_on_at`] now.
pub fn waits_on(photo_key: &str, collection: &str) -> bool {
    waits_on_at(photo_key, collection, Instant::now())
}

/// How many calls are outstanding at `now`: those that began no more than [`DROP_AFTER`] ago.
pub fn outstanding_at(now: Instant) -> usize {
    calls().iter().filter(|c| now.saturating_duration_since(c.since) <= DROP_AFTER).count()
}

/// [`outstanding_at`] now.
pub fn outstanding() -> usize {
    outstanding_at(Instant::now())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests share the list: each takes its own connection ids and counts only through them.
    fn mine(conn: u64, now: Instant) -> usize {
        calls().iter().filter(|c| c.conn == conn && now.saturating_duration_since(c.since) <= DROP_AFTER).count()
    }

    fn subject_args(v: serde_json::Value) -> Subject {
        subject_of(&v, &|id| (id == "col-1").then(|| "C:\\A3Test\\Shoot".to_string()))
    }

    #[test]
    fn a_calls_subject_is_what_its_arguments_name() {
        let s = subject_args(serde_json::json!({ "collection_id": "col-1", "filenames": ["A.CR3", "b.cr3"], "long_edge": 800 }));
        assert_eq!(s.collection.as_deref(), Some("c:/a3test/shoot"));
        assert!(s.photos.contains("c:/a3test/shoot/a.cr3") && s.photos.contains("c:/a3test/shoot/b.cr3") && s.photos.len() == 2, "{:?}", s.photos);
        let one = subject_args(serde_json::json!({ "collection_id": "col-1", "filename": "x.cr3" }));
        assert!(one.photos.contains("c:/a3test/shoot/x.cr3"));
        let whole = subject_args(serde_json::json!({ "paths": ["D:\\Other\\P.CR3"] }));
        assert!(whole.photos.contains("d:/other/p.cr3") && whole.collection.is_none());
        assert_eq!(subject_args(serde_json::json!({ "limit": 5 })), Subject::none(), "nothing named is no subject");
        assert_eq!(subject_args(serde_json::json!({ "collection_id": "nope", "filename": "x.cr3" })), Subject::none(), "an unknown collection names nothing");
        let many: Vec<String> = (0..300).map(|i| format!("f{i}.cr3")).collect();
        let big = subject_args(serde_json::json!({ "collection_id": "col-1", "filenames": many }));
        assert!(big.photos.is_empty() && big.collection.is_some(), "more photos than are tracked: it is about the collection");
    }

    /// #986 A3-0: place 4. A call that names photos waits on those photos; one that names only a collection waits on all of it; it ends with the call,
    /// after thirty seconds, or with its connection; a call with no subject waits on nothing.
    #[test]
    fn an_outstanding_call_waits_on_what_it_names_and_only_while_it_is_outstanding() {
        let conn = new_conn();
        let t0 = Instant::now();
        let photo = "c:/a3test/place4/p1.cr3";
        assert!(!waits_on_at(photo, "C:/A3Test/Place4", t0), "nothing is outstanding");
        let named = begin_with_at(conn, Subject { collection: Some("c:/a3test/place4".into()), photos: [photo.to_string()].into() }, t0);
        assert!(waits_on_at(photo, "C:/A3Test/Place4", t0));
        assert!(!waits_on_at("c:/a3test/place4/p2.cr3", "C:/A3Test/Place4", t0), "a call that names a photo waits on that photo only");
        drop(named);
        assert!(!waits_on_at(photo, "C:/A3Test/Place4", t0), "it ended");
        let whole = begin_with_at(conn, Subject { collection: Some("c:/a3test/place4".into()), photos: Default::default() }, t0);
        assert!(waits_on_at("c:/a3test/place4/anything.cr3", "C:\\A3Test\\Place4\\", t0), "a call that names a collection waits on all of it");
        assert!(!waits_on_at("c:/a3test/else/x.cr3", "c:/a3test/else", t0));
        assert!(!waits_on_at(photo, "C:/A3Test/Place4", t0 + DROP_AFTER + Duration::from_secs(1)), "older than thirty seconds");
        end_conn(conn);
        assert!(!waits_on_at(photo, "C:/A3Test/Place4", t0), "its connection closed");
        drop(whole);
        let _none = begin_at(conn, t0);
        assert!(!waits_on_at(photo, "C:/A3Test/Place4", t0), "a call with no subject waits on nothing");
        end_conn(conn);
    }

    #[test]
    fn a_call_names_its_collection_whether_or_not_it_names_photos() {
        let conn = new_conn();
        let t0 = Instant::now();
        assert!(!names_collection_at("C:/A3Exif/One", t0));
        let _photos = begin_with_at(conn, Subject { collection: Some("c:/a3exif/one".into()), photos: ["c:/a3exif/one/p.cr3".to_string()].into() }, t0);
        let _whole = begin_with_at(conn, Subject { collection: Some("c:/a3exif/two".into()), photos: Default::default() }, t0);
        assert!(names_collection_at("C:\\A3Exif\\One\\", t0) && names_collection_at("c:/a3exif/two", t0));
        assert!(!names_collection_at("c:/a3exif/three", t0) && !names_collection_at("", t0));
        assert!(!names_collection_at("c:/a3exif/two", t0 + DROP_AFTER + Duration::from_secs(1)), "older than thirty seconds");
        end_conn(conn);
        assert!(!names_collection_at("c:/a3exif/two", t0));
    }

    #[test]
    fn a_call_is_outstanding_until_it_ends() {
        let conn = new_conn();
        let t0 = Instant::now();
        let a = begin_at(conn, t0);
        let b = begin_at(conn, t0);
        assert_eq!(mine(conn, t0), 2);
        assert!(outstanding_at(t0) >= 2);
        drop(a);
        assert_eq!(mine(conn, t0), 1, "one ended");
        drop(b);
        assert_eq!(mine(conn, t0), 0);
    }

    #[test]
    fn a_call_older_than_thirty_seconds_is_not_counted() {
        let conn = new_conn();
        let t0 = Instant::now();
        let _g = begin_at(conn, t0);
        let before = outstanding_at(t0);
        let later = outstanding_at(t0 + DROP_AFTER + Duration::from_secs(1));
        assert!(before > later, "the old call drops out of the count ({before} then {later})");
        assert!(outstanding_at(t0 + DROP_AFTER) >= 1, "exactly thirty seconds is not over it");
    }

    #[test]
    fn a_closed_connection_drops_only_its_own_calls() {
        let (gone, stays) = (new_conn(), new_conn());
        let t0 = Instant::now();
        let _a = begin_at(gone, t0);
        let _b = begin_at(gone, t0);
        let _c = begin_at(stays, t0);
        end_conn(gone);
        assert_eq!(mine(gone, t0), 0);
        assert_eq!(mine(stays, t0), 1);
    }
}
