//! The update notice (#1090): at most once a day, in the background, the app asks the repository's public release list whether a newer version is out,
//! and says so in the notice bar. No auto-install. The repository is [`crate::repo::REPO`]; nothing is asked when the setting "Check for new
//! versions" is off.
//!
//! The request is one GET of the public API with ONLY a fixed `User-Agent` (GitHub requires one; it carries no version, machine or id) and an `Accept`:
//! no cookie, no token, no query string. The address of the page that opens is the release's own `html_url`, believed only when it begins with the
//! repository's releases address. Offline or any error: one log line, silent to the person, and the attempt is still counted for the day.
//!
//! Rows: `update.notice.get` (the notice now, or null) and `update.notice.close` (`{ version }`: "Not now" hides this version; a NEWER one shows again).
//! The check itself is not a row: nobody presses it. Its writes (the last attempt, the dismissed version) are two catalog meta rows, written from the
//! runner's own thread, never the command lane.

use std::sync::Mutex;
use std::time::Duration;

use serde_json::{json, Value};
use storylight_catalog::Catalog;

use crate::commands::{Ctx, Run};

pub const GET: &str = "update.notice.get";
pub const CLOSE: &str = "update.notice.close";
/// The fact the page hears when a newer version is found: `{ version, url }`.
pub const AVAILABLE: &str = "update.available";
pub const META_AT: &str = "update_check_at";
pub const META_DISMISSED: &str = "update_dismissed_version";
/// The only identifying thing the request carries, and it identifies nothing: no version, no machine.
pub const USER_AGENT: &str = "storylight-update-check";
pub const ACCEPT: &str = "application/vnd.github+json";
/// The first check, after the launch has settled; then at most once a [`EVERY_SECS`], looked at every [`POLL`].
pub const FIRST_DELAY: Duration = Duration::from_secs(90);
pub const POLL: Duration = Duration::from_secs(3600);
pub const EVERY_SECS: i64 = 24 * 3600;

/// A release the check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Release {
    pub version: String,
    pub url: String,
}

static NOTICE: Mutex<Option<Release>> = Mutex::new(None);

fn notice() -> Option<Release> {
    NOTICE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

// ---------------------------------------------------------------- versions

/// `v1.2.3`, `1.2.3-beta.1`, `1.2.3+build`, `1.2`: the numbers, a pre-release or build part ignored. `None` for anything that is not numbers.
pub fn parse_version(s: &str) -> Option<(u64, u64, u64)> {
    let t = s.trim().trim_start_matches(['v', 'V']);
    let core = t.split(['-', '+']).next().unwrap_or("");
    let mut it = core.split('.');
    let n = |p: Option<&str>| p.map_or(Some(0), |x| (!x.is_empty() && x.chars().all(|c| c.is_ascii_digit())).then(|| x.parse().ok()).flatten());
    let (a, b, c) = (n(it.next()).filter(|_| !core.is_empty())?, n(it.next())?, n(it.next())?);
    // a fourth part (1.2.3.4) is not a version of ours
    it.next().is_none().then_some((a, b, c))
}

/// Is `latest` a higher version than `running`? A pre-release counts as its release (1.3.0-rc1 is 1.3.0). Unreadable on either side: no.
pub fn is_newer(latest: &str, running: &str) -> bool {
    matches!((parse_version(latest), parse_version(running)), (Some(l), Some(r)) if l > r)
}

/// The release in the API's answer: its tag as the version and its page. A draft or pre-release, a body that is not the answer, or a page that is not one of
/// the repository's release pages gives `None`.
pub fn latest_from_json(body: &str, releases_prefix: &str) -> Option<Release> {
    let v: Value = serde_json::from_str(body).ok()?;
    if v.get("draft").and_then(Value::as_bool) == Some(true) || v.get("prerelease").and_then(Value::as_bool) == Some(true) {
        return None;
    }
    let tag = v.get("tag_name")?.as_str()?.trim();
    parse_version(tag)?;
    let url = v.get("html_url")?.as_str()?.trim();
    (url.starts_with(releases_prefix) && !url[releases_prefix.len()..].is_empty()).then(|| Release { version: tag.trim_start_matches(['v', 'V']).to_string(), url: url.to_string() })
}

/// Is a request due? The setting is on, the repository is named, and a day has passed since the last ATTEMPT (success or not).
pub fn should_check(setting_on: bool, repo_named: bool, last_attempt: Option<i64>, now: i64) -> bool {
    setting_on && repo_named && last_attempt.is_none_or(|t| now - t >= EVERY_SECS || now < t)
}

// ---------------------------------------------------------------- the check

/// What one pass did.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// No request: the setting is off, the repository is not named, or the day is not up.
    Skipped,
    /// A request was made and failed, or its answer was not a usable release.
    Failed,
    UpToDate,
    /// A newer version, but the person said "Not now" to it (or to a newer one).
    Dismissed,
    Notice(Release),
}

pub type Fetch<'a> = &'a dyn Fn(&str, &[(&str, &str)]) -> Result<String, String>;

/// One pass against `repo` with `fetch` for the transport: all the rules, nothing real. `running` is this program's version.
pub fn check_once(cat: &Catalog, repo: &str, running: &str, now: i64, fetch: Fetch) -> Outcome {
    let (Some(api), Some(prefix)) = (crate::repo::latest_release_api_for(repo), crate::repo::releases_prefix_for(repo)) else { return Outcome::Skipped };
    let last = cat.meta_get(META_AT).ok().flatten().and_then(|s| s.trim().parse::<i64>().ok());
    if !should_check(cat.settings().check_for_updates, true, last, now) {
        return Outcome::Skipped;
    }
    // the attempt is counted before the request: an offline machine is not asked again at every start
    if let Err(e) = cat.meta_set(META_AT, &now.to_string()) {
        crate::applog::sys(&format!("update check: could not record the attempt ({e}); not asking"));
        return Outcome::Skipped;
    }
    let body = match fetch(&api, &[("User-Agent", USER_AGENT), ("Accept", ACCEPT)]) {
        Ok(b) => b,
        Err(e) => {
            crate::applog::sys(&format!("update check: no answer ({e})"));
            return Outcome::Failed;
        }
    };
    let Some(rel) = latest_from_json(&body, &prefix) else {
        crate::applog::sys("update check: the answer was not a release");
        return Outcome::Failed;
    };
    if !is_newer(&rel.version, running) {
        return Outcome::UpToDate;
    }
    let dismissed = cat.meta_get(META_DISMISSED).ok().flatten().unwrap_or_default();
    if !dismissed.is_empty() && !is_newer(&rel.version, &dismissed) {
        return Outcome::Dismissed;
    }
    *NOTICE.lock().unwrap_or_else(|e| e.into_inner()) = Some(rel.clone());
    Outcome::Notice(rel)
}

/// The pass the runner makes: the shipped repository, this version, the real clock and transport. The fact is published when there is a notice.
pub fn run_check(cat: &Catalog, now: i64, fetch: Fetch) -> Outcome {
    let out = check_once(cat, crate::repo::REPO, env!("CARGO_PKG_VERSION"), now, fetch);
    if let Outcome::Notice(r) = &out {
        crate::bus_bridge::publish(AVAILABLE, json!({ "version": r.version, "url": r.url }));
    }
    out
}

fn real_fetch(url: &str, headers: &[(&str, &str)]) -> Result<String, String> {
    storylight_vision::http::get_text(url, headers, 256 * 1024, Duration::from_secs(15)).map_err(|e| e.to_string())
}

fn unix_now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// Start the runner: after the splash is gone and [`FIRST_DELAY`], then every [`POLL`] (a pass asks only when a day is up).
pub fn spawn(cat: std::sync::Arc<Catalog>) {
    let _ = crate::spawn::spawn_named("update-check", crate::spawn::Kind::Place(storylight_metrics::place::Place::Upkeep), crate::spawn::Prio::Lower, move || {
        crate::splash::wait();
        std::thread::sleep(FIRST_DELAY);
        loop {
            run_check(&cat, unix_now(), &real_fetch);
            std::thread::sleep(POLL);
        }
    });
}

// ---------------------------------------------------------------- the rows

/// `update.notice.get`: `{ version, url }` while a newer version is waiting to be shown, else null.
pub fn get(_c: &Ctx) -> Result<Run, String> {
    Ok(Run::Done(notice().map_or(Value::Null, |r| json!({ "version": r.version, "url": r.url }))))
}

/// `update.notice.close { version }`: "Not now". That version, and any not newer, stay hidden; a newer one shows again.
pub fn not_now(c: &Ctx) -> Result<Run, String> {
    let v = c.msg.payload.get("version").and_then(Value::as_str).filter(|v| parse_version(v).is_some()).ok_or("version is required: the version the notice names")?;
    let was = c.cat.meta_get(META_DISMISSED).map_err(|e| e.to_string())?.unwrap_or_default();
    if was.is_empty() || is_newer(v, &was) {
        c.cat.meta_set(META_DISMISSED, v.trim_start_matches(['v', 'V'])).map_err(|e| e.to_string())?;
    }
    let mut n = NOTICE.lock().unwrap_or_else(|e| e.into_inner());
    if n.as_ref().is_some_and(|r| !is_newer(&r.version, v)) {
        *n = None;
    }
    Ok(Run::Done(json!({ "closed": true, "version": v })))
}

/// Whether `url` is the page of the release the check found: the one address `app.link.open` opens besides its list.
pub fn is_notice_url(url: &str) -> bool {
    notice().is_some_and(|r| r.url == url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const REPO: &str = "o/n";
    const PREFIX: &str = "https://github.com/o/n/releases/";

    /// The remembered notice is one static, so the tests that use it take turns.
    static TURN: Mutex<()> = Mutex::new(());

    fn cat(tag: &str) -> (std::sync::MutexGuard<'static, ()>, std::path::PathBuf, Catalog) {
        let turn = TURN.lock().unwrap_or_else(|e| e.into_inner());
        let d = std::env::temp_dir().join(format!("sl-update-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let c = Catalog::open_at(&d.join("c.slcat"), None).unwrap().0;
        *NOTICE.lock().unwrap() = None;
        (turn, d, c)
    }

    fn body(tag: &str) -> String {
        json!({ "tag_name": tag, "html_url": format!("{PREFIX}tag/{tag}"), "draft": false, "prerelease": false }).to_string()
    }

    #[test]
    fn versions_parse_ignore_pre_releases_and_compare() {
        assert_eq!(parse_version("v1.2.3"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2.3-beta.1"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2.3+build.7"), Some((1, 2, 3)));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("2"), Some((2, 0, 0)));
        for bad in ["", "v", "x.y.z", "1.2.3.4", "1..3", "latest", "1.a"] {
            assert_eq!(parse_version(bad), None, "{bad:?}");
        }
        assert!(is_newer("0.2.0", "0.1.0") && is_newer("v1.0.0", "0.9.9") && is_newer("0.1.10", "0.1.9"), "numbers, not text");
        assert!(!is_newer("0.1.0", "0.1.0") && !is_newer("0.0.9", "0.1.0"));
        assert!(!is_newer("0.1.0-rc1", "0.1.0") && !is_newer("0.1.0", "0.1.0-rc1"), "a pre-release is its release");
        assert!(!is_newer("junk", "0.1.0") && !is_newer("0.2.0", "junk"));
    }

    /// #1148: the release tags are `v1.0`, then `v1.0.1`. The first release's program called itself 0.1.0.
    #[test]
    fn this_version_is_newer_than_the_first_release_and_101_is_its_own_tag() {
        assert!(is_newer(env!("CARGO_PKG_VERSION"), "v1.0"), "{}", env!("CARGO_PKG_VERSION"));
        assert!(is_newer("v1.0.1", "1.0") && is_newer("v1.0.1", "0.1.0"), "both a v1.0 install and its 0.1.0 program are told of it");
        assert!(!is_newer("v1.0.1", "1.0.1") && !is_newer("1.0.1", "v1.0.1"), "a 1.0.1 is not told of itself");
        assert!(!is_newer("v1.0", "1.0.1"));
        assert!(is_newer("v1.0.2", "1.0.1") && is_newer(env!("CARGO_PKG_VERSION"), "v1.0.1"), "1.0.1 is told of this one: {}", env!("CARGO_PKG_VERSION"));
        assert!(!is_newer("v1.0.2", env!("CARGO_PKG_VERSION")), "and this one is not told of itself");
        assert!(is_newer("v1.1.0", "1.0.2") && is_newer(env!("CARGO_PKG_VERSION"), "v1.0.2"), "1.0.2 is told of this one: {}", env!("CARGO_PKG_VERSION"));
        assert!(!is_newer("v1.1.0", env!("CARGO_PKG_VERSION")), "and 1.1.0 is not told of itself");
        assert!(is_newer("v1.1.1", "1.1.0") && is_newer(env!("CARGO_PKG_VERSION"), "v1.1.0"), "1.1.0 is told of this one: {}", env!("CARGO_PKG_VERSION"));
        assert!(!is_newer("v1.1.1", env!("CARGO_PKG_VERSION")), "and 1.1.1 is not told of itself");
        assert!(is_newer("v1.1.2", "1.1.1") && is_newer(env!("CARGO_PKG_VERSION"), "v1.1.1"), "1.1.1 is told of this one: {}", env!("CARGO_PKG_VERSION"));
        assert!(!is_newer("v1.1.2", env!("CARGO_PKG_VERSION")), "and 1.1.2 is not told of itself");
        assert!(is_newer("v1.1.3", "1.1.2") && is_newer(env!("CARGO_PKG_VERSION"), "v1.1.2"), "1.1.2 is told of this one: {}", env!("CARGO_PKG_VERSION"));
        assert!(!is_newer("v1.1.3", env!("CARGO_PKG_VERSION")), "and 1.1.3 is not told of itself");
    }

    #[test]
    fn the_release_is_read_only_when_it_is_a_release_of_this_repository() {
        assert_eq!(latest_from_json(&body("v0.2.0"), PREFIX), Some(Release { version: "0.2.0".into(), url: format!("{PREFIX}tag/v0.2.0") }));
        let foreign = json!({ "tag_name": "v9.9.9", "html_url": "https://evil.example/releases/tag/v9.9.9" }).to_string();
        assert!(latest_from_json(&foreign, PREFIX).is_none(), "a page that is not the repository's is not believed");
        assert!(latest_from_json(&json!({ "tag_name": "v1.0.0", "html_url": PREFIX }).to_string(), PREFIX).is_none(), "nor the bare prefix");
        assert!(latest_from_json(&json!({ "tag_name": "v1.0.0", "html_url": format!("{PREFIX}tag/v1.0.0"), "prerelease": true }).to_string(), PREFIX).is_none());
        assert!(latest_from_json(&json!({ "tag_name": "v1.0.0", "html_url": format!("{PREFIX}tag/v1.0.0"), "draft": true }).to_string(), PREFIX).is_none());
        assert!(latest_from_json(&json!({ "tag_name": "nightly", "html_url": format!("{PREFIX}tag/nightly") }).to_string(), PREFIX).is_none());
        for junk in ["", "{}", "[]", "not json", "<html>rate limited</html>"] {
            assert!(latest_from_json(junk, PREFIX).is_none(), "{junk:?}");
        }
    }

    #[test]
    fn a_request_is_due_only_with_the_setting_on_a_named_repository_and_a_day_gone() {
        let now = 10_000_000;
        assert!(should_check(true, true, None, now) && should_check(true, true, Some(now - EVERY_SECS), now) && should_check(true, true, Some(now + 5), now), "a clock set back is not a reason to wait");
        assert!(!should_check(true, true, Some(now - EVERY_SECS + 1), now));
        assert!(!should_check(false, true, None, now) && !should_check(true, false, None, now));
    }

    #[test]
    fn a_newer_release_gives_one_notice_and_the_same_day_makes_no_second_request() {
        let (_turn, d, c) = cat("newer");
        let calls = RefCell::new(Vec::<(String, Vec<(String, String)>)>::new());
        let fetch = |u: &str, h: &[(&str, &str)]| {
            calls.borrow_mut().push((u.to_string(), h.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()));
            Ok(body("v0.2.0"))
        };
        let now = 5_000_000;
        let out = check_once(&c, REPO, "0.1.0", now, &fetch);
        assert_eq!(out, Outcome::Notice(Release { version: "0.2.0".into(), url: format!("{PREFIX}tag/v0.2.0") }));
        assert_eq!(notice().map(|r| r.version), Some("0.2.0".into()), "the row has it to give");
        assert_eq!(check_once(&c, REPO, "0.1.0", now + 3600, &fetch), Outcome::Skipped, "an hour later: the day is not up");
        assert_eq!(calls.borrow().len(), 1);
        assert_eq!(check_once(&c, REPO, "0.1.0", now + EVERY_SECS, &fetch), Outcome::Notice(notice().unwrap()), "a day later it asks again");
        assert_eq!(calls.borrow().len(), 2);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_request_is_one_get_of_the_api_with_only_the_two_headers() {
        let (_turn, d, c) = cat("headers");
        let seen = RefCell::new(None);
        let fetch = |u: &str, h: &[(&str, &str)]| {
            *seen.borrow_mut() = Some((u.to_string(), h.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect::<Vec<_>>()));
            Ok(body("v0.1.0"))
        };
        assert_eq!(check_once(&c, REPO, "0.1.0", 1, &fetch), Outcome::UpToDate);
        let (url, headers) = seen.into_inner().unwrap();
        assert_eq!(url, "https://api.github.com/repos/o/n/releases/latest", "no query string, no identifying path");
        assert_eq!(headers, vec![("User-Agent".to_string(), "storylight-update-check".to_string()), ("Accept".to_string(), "application/vnd.github+json".to_string())]);
        assert!(!USER_AGENT.chars().any(|c| c.is_ascii_digit()), "no version in it");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn older_equal_pre_release_and_foreign_answers_give_no_notice() {
        let (_turn, d, c) = cat("none");
        let mut t = 1_000_000;
        for (answer, want) in [(body("v0.0.9"), Outcome::UpToDate), (body("v0.1.0"), Outcome::UpToDate), (body("v0.1.0-rc2"), Outcome::UpToDate), ("garbage".to_string(), Outcome::Failed)] {
            let f = |_: &str, _: &[(&str, &str)]| Ok(answer.clone());
            assert_eq!(check_once(&c, REPO, "0.1.0", t, &f), want, "{answer}");
            t += EVERY_SECS;
        }
        assert!(notice().is_none());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn an_error_is_silent_and_the_attempt_still_counts_for_the_day() {
        let (_turn, d, c) = cat("offline");
        let n = RefCell::new(0);
        let fail = |_: &str, _: &[(&str, &str)]| {
            *n.borrow_mut() += 1;
            Err::<String, String>("offline".into())
        };
        assert_eq!(check_once(&c, REPO, "0.1.0", 100, &fail), Outcome::Failed);
        assert_eq!(check_once(&c, REPO, "0.1.0", 200, &fail), Outcome::Skipped, "not asked again at once");
        assert_eq!(*n.borrow(), 1);
        assert_eq!(c.meta_get(META_AT).unwrap().as_deref(), Some("100"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_setting_off_and_an_empty_repository_make_no_request_at_all() {
        let (_turn, d, c) = cat("off");
        let n = RefCell::new(0);
        let fetch = |_: &str, _: &[(&str, &str)]| {
            *n.borrow_mut() += 1;
            Ok(body("v9.0.0"))
        };
        c.save_settings(&storylight_ingest::Settings { check_for_updates: false, ..c.settings() }).unwrap();
        assert_eq!(check_once(&c, REPO, "0.1.0", 1, &fetch), Outcome::Skipped, "the setting is off");
        assert_eq!(run_check(&c, 1, &fetch), Outcome::Skipped, "off also stops the shipped repository's check");
        c.save_settings(&storylight_ingest::Settings { check_for_updates: true, ..c.settings() }).unwrap();
        assert_eq!(check_once(&c, "", "0.1.0", 1, &fetch), Outcome::Skipped, "no repository named");
        assert_eq!(*n.borrow(), 0, "not one request");
        assert_eq!(c.meta_get(META_AT).unwrap(), None, "and no attempt recorded");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn not_now_hides_that_version_and_a_newer_one_shows_again() {
        use crate::commands::{execute, find};
        use storylight_bus::Message;
        let (_turn, d, c) = cat("dismiss");
        let fetch = |_: &str, _: &[(&str, &str)]| Ok(body("v0.4.0"));
        assert!(matches!(check_once(&c, REPO, "0.1.0", 1, &fetch), Outcome::Notice(_)));
        let send = |t: &str, p: Value| execute(find(t).unwrap(), &c, storylight_bus::bus(), &Message::backend(t, p));
        assert_eq!(send(GET, json!({})).unwrap()["version"], "0.4.0");
        assert!(send(CLOSE, json!({})).is_err() && send(CLOSE, json!({ "version": "soon" })).is_err());
        assert_eq!(send(CLOSE, json!({ "version": "0.4.0" })).unwrap()["closed"], true);
        assert!(send(GET, json!({})).unwrap().is_null(), "the notice is gone");
        assert_eq!(check_once(&c, REPO, "0.1.0", 1 + EVERY_SECS, &fetch), Outcome::Dismissed, "the same version stays hidden");
        let newer = |_: &str, _: &[(&str, &str)]| Ok(body("v0.5.0"));
        assert!(matches!(check_once(&c, REPO, "0.1.0", 1 + 2 * EVERY_SECS, &newer), Outcome::Notice(r) if r.version == "0.5.0"), "a newer one shows again");
        assert!(is_notice_url(&format!("{PREFIX}tag/v0.5.0")) && !is_notice_url("https://elsewhere.example/"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn the_setting_is_on_by_default_and_a_blob_from_before_reads_as_on() {
        assert!(storylight_ingest::Settings::default().check_for_updates);
        assert!(serde_json::from_str::<storylight_ingest::Settings>("{}").unwrap().check_for_updates);
        let off = storylight_ingest::Settings { check_for_updates: false, ..Default::default() };
        assert!(!serde_json::from_str::<storylight_ingest::Settings>(&serde_json::to_string(&off).unwrap()).unwrap().check_for_updates, "off is kept");
    }
}
