//! The "processing" cover (#939): while an agent works on a photo, the page puts a blurred cover with a label over it, and the person can
//! close it.
//!
//! The backend keeps ONE cover (the agent's `processing_start` raises it, `processing_end` lowers it) and says every change as a
//! `processing.changed` fact, `{path, label, gen, ttl_ms}` (`path` null = no cover). The page draws the cover from the fact, and closes it
//! with the `processing.close` command. The cover can never stick:
//!
//! * a watchdog thread clears it [`TTL`] after the agent's LAST call (it runs only while a cover is up, then ends);
//! * the page clears it by itself a few seconds after the TTL as well (`ui/processing.js`), so a missed fact cannot leave it up;
//! * the person closes it with the x or Esc, and the agent's NEXT call is told so (the call that is told does not raise it again).
//!
//! The state machine is pure: every function takes the time it happens at, so the tests need no clock.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// The fact's topic.
pub const TOPIC: &str = "processing.changed";

/// A cover with no call from the agent for this long goes away by itself (JW 2026-11-15: "within 2 minutes of the last call").
pub const TTL: Duration = Duration::from_secs(120);

/// The longest label an agent can put on the cover.
pub const LABEL_MAX: usize = 120;

/// What a call to the agent tools came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Done as asked: the cover is up / is down.
    Done,
    /// The person closed the cover since the agent's last call: nothing was raised, and the flag is now reset.
    ClosedByUser,
}

struct Cover {
    path: String,
    label: Option<String>,
    last: Instant,
}

#[derive(Default)]
struct State {
    cover: Option<Cover>,
    /// The person closed the cover and the agent has not been told yet.
    closed: bool,
    /// A watchdog thread is running (kept under the state's own lock, so it cannot be started twice or end unseen).
    watching: bool,
}

static STATE: Mutex<State> = Mutex::new(State { cover: None, closed: false, watching: false });
static GEN: AtomicU64 = AtomicU64::new(0);

fn with<R>(f: impl FnOnce(&mut State) -> R) -> R {
    let mut g = STATE.lock().unwrap_or_else(|e| e.into_inner());
    f(&mut g)
}

/// An agent's label made safe to show: control characters out, trimmed, cut at [`LABEL_MAX`] characters. `None` for nothing left.
pub fn clean_label(raw: Option<&str>) -> Option<String> {
    let s: String = raw?.chars().filter(|c| !c.is_control()).collect();
    let s = s.trim();
    (!s.is_empty()).then(|| s.chars().take(LABEL_MAX).collect())
}

/// The fact for the cover's state now. Pure.
fn fact(cover: Option<&Cover>) -> Value {
    json!({
        "path": cover.map(|c| c.path.as_str()),
        "label": cover.and_then(|c| c.label.as_deref()),
        "gen": GEN.fetch_add(1, Ordering::Relaxed) + 1,
        "ttl_ms": TTL.as_millis() as u64,
    })
}

/// The agent raises the cover on `path` (or moves it, or renews it: a call within the TTL starts the TTL again). The outcome, and the fact to
/// publish when something changed.
pub fn start(now: Instant, path: &str, label: Option<&str>) -> (Outcome, Option<Value>) {
    with(|s| {
        if std::mem::take(&mut s.closed) {
            return (Outcome::ClosedByUser, None);
        }
        // every call is announced, a renewal included: the page's own fallback clock starts again with each fact
        let cover = Cover { path: path.to_string(), label: clean_label(label), last: now };
        let said = fact(Some(&cover));
        s.cover = Some(cover);
        (Outcome::Done, Some(said))
    })
}

/// The agent is done: the cover comes down.
pub fn end(_now: Instant) -> (Outcome, Option<Value>) {
    with(|s| {
        if std::mem::take(&mut s.closed) {
            return (Outcome::ClosedByUser, None);
        }
        (Outcome::Done, s.cover.take().map(|_| fact(None)))
    })
}

/// The person closed the cover (the x, or Esc): it comes down, and the agent's next call is told.
pub fn close(_now: Instant) -> Option<Value> {
    with(|s| {
        s.cover.take().map(|_| {
            s.closed = true;
            fact(None)
        })
    })
}

/// The watchdog's look: the cover goes when the agent has not called for [`TTL`]. A closed-by-the-person flag stays, for the agent's next call.
pub fn expire(now: Instant) -> Option<Value> {
    with(|s| {
        let stale = s.cover.as_ref().is_some_and(|c| now.saturating_duration_since(c.last) >= TTL);
        stale.then(|| {
            s.cover = None;
            fact(None)
        })
    })
}

/// The cover as it stands, for a page that was not there for the start (it was reloaded). Null path = none.
pub fn current() -> Value {
    with(|s| fact(s.cover.as_ref()))
}

/// The cover as it stands now, for a page that was reloaded while one was up (`path` null = none).
#[tauri::command(async)]
pub fn processing_current() -> Value {
    current()
}

/// Whether a cover is up now.
pub fn is_up() -> bool {
    with(|s| s.cover.is_some())
}

/// Publish a fact, if there is one.
pub fn announce(f: Option<Value>) {
    if let Some(f) = f {
        crate::bus_bridge::publish(TOPIC, f);
    }
}

/// Make sure the watchdog is running while a cover is up. It looks every couple of seconds and ends itself when no cover is up, so it costs
/// nothing when the feature is not used.
pub fn ensure_watchdog() {
    let spawn = with(|s| !std::mem::replace(&mut s.watching, true));
    if !spawn {
        return;
    }
    let made = crate::spawn::spawn_named("storylight-processing-watchdog", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Lower, || loop {
        std::thread::sleep(Duration::from_secs(2));
        announce(expire(Instant::now()));
        let stop = with(|s| {
            let stop = s.cover.is_none();
            if stop {
                s.watching = false; // under the lock: a start after this sees `watching` false and spawns a new one
            }
            stop
        });
        if stop {
            return;
        }
    });
    if made.is_err() {
        with(|s| s.watching = false);
    }
}

/// The person closed the cover (the x or Esc on the page): it comes down, the agent's next call is told, and the page hears it as a fact too.
#[tauri::command(async)]
pub fn processing_close() {
    announce(close(Instant::now()));
}

/// What `processing_start` does for an agent: raise the cover on `path` unless the setting is off or the person closed it since the agent's last
/// call. The words of the reply (for agents, not for the person).
pub fn tool_start(setting_on: bool, path: &str, label: Option<&str>) -> String {
    if !setting_on {
        return TOLD_OFF.into();
    }
    let (outcome, fact) = start(Instant::now(), path, label);
    if outcome == Outcome::Done {
        ensure_watchdog();
    }
    announce(fact);
    match outcome {
        Outcome::Done => "The cover is up on the photo. It comes down with processing_end, or by itself two minutes after your last processing call (renew it with another processing_start on a long job); the person can also close it.".into(),
        Outcome::ClosedByUser => TOLD_CLOSED.into(),
    }
}

/// What `processing_end` does for an agent: take the cover down.
pub fn tool_end(setting_on: bool) -> String {
    if !setting_on {
        return TOLD_OFF.into();
    }
    let (outcome, fact) = end(Instant::now());
    announce(fact);
    match outcome {
        Outcome::Done => "The cover is down.".into(),
        Outcome::ClosedByUser => TOLD_CLOSED.into(),
    }
}

// ---- the agent's steps on the covered photo (#1029 S4) ----

/// The fact for one agent call on the covered photo: `{path, id, tool, state: "running" | "done" | "failed", at_ms}`. The page draws one row per
/// `id` on the cover's card, ticked when the call returns (its time is the page's own clock: start to end).
pub const STEP_TOPIC: &str = "processing.step";
static STEP_ID: AtomicU64 = AtomicU64::new(0);

/// One agent call on the covered photo, from the moment it starts until its guard ends it. A guard dropped without `finish` (the call returned
/// early, or panicked) ends as failed, so a row is never left running for ever.
pub struct StepGuard {
    id: u64,
    path: String,
    tool: String,
    ended: bool,
}

fn step_fact(id: u64, path: &str, tool: &str, state: &str) -> Value {
    let at_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    json!({ "path": path, "id": id, "tool": tool, "state": state, "at_ms": at_ms })
}

/// An agent tool call named these photos: if the cover is up on one of them (and the tool is not the cover's own), the call is a step. The state's
/// lock is held only to read the cover's path; the caller runs the call after this returns, and announces the start. Paths are compared as the
/// app keys them (case and separators do not matter).
pub fn step_begin(tool: &str, paths: &[String]) -> Option<StepGuard> {
    if tool.starts_with("processing_") {
        return None;
    }
    let cover = with(|s| s.cover.as_ref().map(|c| c.path.clone()))?;
    let key = storylight_ingest::pathkey::canon(&cover);
    paths.iter().any(|p| storylight_ingest::pathkey::canon(p) == key).then(|| {
        let g = StepGuard { id: STEP_ID.fetch_add(1, Ordering::Relaxed) + 1, path: cover, tool: tool.to_string(), ended: false };
        crate::bus_bridge::publish(STEP_TOPIC, step_fact(g.id, &g.path, &g.tool, "running"));
        g
    })
}

impl StepGuard {
    /// The call returned: done, or failed when it did not succeed.
    pub fn finish(mut self, ok: bool) {
        self.ended = true;
        crate::bus_bridge::publish(STEP_TOPIC, step_fact(self.id, &self.path, &self.tool, if ok { "done" } else { "failed" }));
    }
    /// The fact this guard would announce for a state (tests).
    #[cfg(test)]
    pub fn fact(&self, state: &str) -> Value {
        step_fact(self.id, &self.path, &self.tool, state)
    }
}

impl Drop for StepGuard {
    fn drop(&mut self) {
        if !self.ended {
            crate::bus_bridge::publish(STEP_TOPIC, step_fact(self.id, &self.path, &self.tool, "failed"));
        }
    }
}

const TOLD_OFF: &str = "The cover is turned off in Settings (Advanced): nothing is shown, and nothing is needed from you.";
const TOLD_CLOSED: &str = "The cover was closed by the user: they do not want it over this photo. Carry on without it; a later processing_start raises it again.";

/// Forget everything (tests).
#[cfg(test)]
pub fn reset() {
    with(|s| *s = State::default());
}

/// The state is process-wide, so the tests that use it take this lock.
#[cfg(test)]
pub fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static L: Mutex<()> = Mutex::new(());
    let g = L.lock().unwrap_or_else(|e| e.into_inner());
    reset();
    g
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t0() -> Instant {
        Instant::now()
    }

    #[test]
    fn a_start_raises_the_cover_with_its_path_and_label_and_an_end_lowers_it() {
        let _l = test_lock();
        let now = t0();
        let (o, f) = start(now, "e:/a/one.cr3", Some("Cleaning the sky"));
        assert_eq!(o, Outcome::Done);
        let f = f.expect("a fact");
        assert_eq!(f["path"], "e:/a/one.cr3");
        assert_eq!(f["label"], "Cleaning the sky");
        assert_eq!(f["ttl_ms"], 120_000);
        assert!(is_up());
        let (o, f) = end(now);
        assert_eq!(o, Outcome::Done);
        assert!(f.expect("a fact")["path"].is_null());
        assert!(!is_up());
        assert!(end(now).1.is_none(), "an end with nothing up says nothing");
    }

    #[test]
    fn a_repeat_of_the_same_start_renews_the_clock_and_is_announced_so_the_page_renews_its_own() {
        let _l = test_lock();
        let now = t0();
        let first = start(now, "e:/a/one.cr3", None).1.expect("fact");
        let later = now + Duration::from_secs(100);
        let again = start(later, "e:/a/one.cr3", None).1.expect("a renewal is announced too");
        assert!(again["gen"].as_u64() > first["gen"].as_u64(), "as a new fact");
        assert!(expire(later + Duration::from_secs(100)).is_none(), "200 s after the first call, but only 100 s after the last: still up");
        assert!(expire(later + TTL).is_some(), "and gone TTL after the last call");
    }

    #[test]
    fn a_start_on_another_photo_or_with_another_label_moves_the_cover() {
        let _l = test_lock();
        let now = t0();
        start(now, "e:/a/one.cr3", None);
        assert_eq!(start(now, "e:/a/two.cr3", None).1.expect("moved")["path"], "e:/a/two.cr3");
        assert_eq!(start(now, "e:/a/two.cr3", Some("Sharpening")).1.expect("relabelled")["label"], "Sharpening");
    }

    #[test]
    fn the_cover_goes_by_itself_two_minutes_after_the_last_call_and_not_before() {
        let _l = test_lock();
        let now = t0();
        start(now, "e:/a/one.cr3", None);
        assert!(expire(now + TTL - Duration::from_millis(1)).is_none());
        let f = expire(now + TTL).expect("gone at the TTL");
        assert!(f["path"].is_null());
        assert!(!is_up());
        assert!(expire(now + TTL * 2).is_none(), "once");
    }

    #[test]
    fn a_closing_by_the_person_is_told_to_the_next_call_once_and_that_call_raises_nothing() {
        let _l = test_lock();
        let now = t0();
        start(now, "e:/a/one.cr3", None);
        assert!(close(now).expect("fact")["path"].is_null());
        assert!(!is_up());
        let (o, f) = start(now, "e:/a/one.cr3", None);
        assert_eq!(o, Outcome::ClosedByUser, "told");
        assert!(f.is_none() && !is_up(), "and not raised again");
        assert_eq!(start(now, "e:/a/one.cr3", None).0, Outcome::Done, "the call after that is an ordinary start");
        // an end is told too
        close(now);
        assert_eq!(end(now).0, Outcome::ClosedByUser);
        assert_eq!(end(now).0, Outcome::Done);
    }

    #[test]
    fn a_close_with_no_cover_up_does_nothing_and_tells_nobody() {
        let _l = test_lock();
        assert!(close(t0()).is_none());
        assert_eq!(end(t0()).0, Outcome::Done, "no flag was set");
    }

    #[test]
    fn the_watchdog_expiry_keeps_a_closing_the_agent_has_not_heard_of() {
        let _l = test_lock();
        let now = t0();
        start(now, "e:/a/one.cr3", None);
        close(now);
        assert!(expire(now + TTL * 2).is_none(), "nothing up to expire");
        assert_eq!(start(now + TTL * 2, "e:/a/one.cr3", None).0, Outcome::ClosedByUser, "the agent still hears it");
    }

    #[test]
    fn the_current_state_is_what_a_reloaded_page_asks_for() {
        let _l = test_lock();
        assert!(current()["path"].is_null());
        start(t0(), "e:/a/one.cr3", Some("x"));
        let c = current();
        assert_eq!((c["path"].as_str(), c["label"].as_str()), (Some("e:/a/one.cr3"), Some("x")));
    }

    #[test]
    fn a_call_on_the_covered_photo_is_a_step_and_other_calls_are_not() {
        let _l = test_lock();
        let on = |p: &str| vec![p.to_string()];
        assert!(step_begin("frame_render", &on("e:/a/one.cr3")).is_none(), "no cover up: no step");
        start(t0(), "E:\\A\\One.CR3", None);
        let g = step_begin("frame_render", &on("e:/a/one.cr3")).expect("the same photo, spelled another way");
        assert_eq!((g.fact("running")["tool"].as_str(), g.fact("running")["state"].as_str()), (Some("frame_render"), Some("running")));
        assert!(step_begin("frame_render", &on("e:/a/two.cr3")).is_none(), "another photo: not a step");
        assert!(step_begin("frame_render", &[]).is_none(), "a call naming no photo: not a step");
        assert!(step_begin("processing_start", &on("e:/a/one.cr3")).is_none(), "the cover's own tools are not steps");
        let g2 = step_begin("develop_set", &["e:/a/two.cr3".into(), "e:/a/one.cr3".into()]).expect("one of several named photos");
        assert!(g2.fact("done")["id"].as_u64() > g.fact("done")["id"].as_u64(), "each step has its own id");
        g.finish(true);
        g2.finish(false);
    }

    #[test]
    fn a_step_holds_no_lock_while_its_call_runs() {
        let _l = test_lock();
        start(t0(), "e:/a/one.cr3", None);
        let g = step_begin("frame_render", &["e:/a/one.cr3".into()]).unwrap();
        // the call runs now: the cover's own state is free to change (a person closes it, the agent renews it)
        assert!(close(t0()).is_some() && !is_up());
        assert_eq!(start(t0(), "e:/a/one.cr3", None).0, Outcome::ClosedByUser);
        g.finish(true);
    }

    #[test]
    fn a_label_is_cleaned_cut_and_empty_means_the_default() {
        assert_eq!(clean_label(Some("  Fixing\u{0}\n the sky ")).as_deref(), Some("Fixing the sky"));
        assert_eq!(clean_label(Some("   ")), None);
        assert_eq!(clean_label(None), None);
        assert_eq!(clean_label(Some(&"x".repeat(500))).map(|s| s.chars().count()), Some(LABEL_MAX));
    }
}
