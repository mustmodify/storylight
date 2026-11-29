//! A pause of a collection's background work is a lease (#255).
//!
//! The moment the user starts stacking, the screen asks the collection's scan to stand aside (`control/pause`) and,
//! when its request is answered, to carry on. If the screen never says the second thing (the webview reloaded
//! mid-request, the answer went to a screen that had moved on) the scan stayed parked, and every later scan and chore
//! waited behind it until the next stack edit in that collection or a restart. A pause now lasts [`LEASE`] unless the
//! screen renews it (it does, while its request is out); when it lapses the resume is sent for it and logged.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use storylight_catalog::pathkey;

/// How long a pause holds without being renewed.
pub const LEASE: Duration = Duration::from_secs(10);

/// The collections paused now and when each pause lapses (by canonical path).
#[derive(Default)]
pub struct Leases {
    until: HashMap<String, Instant>,
}

impl Leases {
    /// A pause (or its renewal) at `now`.
    pub fn renew(&mut self, path: &str, now: Instant) {
        self.until.insert(pathkey::canon(path), now + LEASE);
    }

    /// The resume.
    pub fn release(&mut self, path: &str) {
        self.until.remove(&pathkey::canon(path));
    }

    /// The collections whose pause has lapsed by `now` (and forgets them).
    pub fn lapsed(&mut self, now: Instant) -> Vec<String> {
        let gone: Vec<String> = self.until.iter().filter(|(_, t)| **t <= now).map(|(p, _)| p.clone()).collect();
        for p in &gone {
            self.until.remove(p);
        }
        gone
    }

    pub fn is_paused(&self, path: &str) -> bool {
        self.until.contains_key(&pathkey::canon(path))
    }
}

static LEASES: OnceLock<Mutex<Leases>> = OnceLock::new();

fn leases() -> &'static Mutex<Leases> {
    LEASES.get_or_init(|| Mutex::new(Leases::default()))
}

/// The screen's `library_pause_background`: pause (renewing a pause already held) or resume.
pub fn note(path: &str, paused: bool) {
    let mut l = leases().lock().unwrap_or_else(|e| e.into_inner());
    if paused {
        l.renew(path, Instant::now());
    } else {
        l.release(path);
    }
}

/// A thread that sends the resume for a pause that lapsed. Started once, at startup.
pub fn spawn_watchdog(resume: fn(&str)) {
    let _ = crate::spawn::spawn_named("pause-lease", crate::spawn::Kind::Infrastructure, crate::spawn::Prio::Normal, move || loop {
        std::thread::sleep(Duration::from_secs(1));
        let lapsed = leases().lock().unwrap_or_else(|e| e.into_inner()).lapsed(Instant::now());
        for path in lapsed {
            crate::applog::warn("proc", &format!("the pause of {} was not renewed or released: resuming its background work", pathkey::display(&path)));
            resume(&path);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_lapses_unless_it_is_renewed_and_a_resume_ends_it() {
        let t0 = Instant::now();
        let mut l = Leases::default();
        l.renew("C:/Shoot", t0);
        assert!(l.is_paused("c:/shoot/"), "the path is compared as the scan does, whatever the case and the slash");
        assert!(l.lapsed(t0 + LEASE - Duration::from_secs(1)).is_empty(), "not yet");
        l.renew("c:/shoot", t0 + LEASE - Duration::from_secs(1)); // a renewal
        assert!(l.lapsed(t0 + LEASE + Duration::from_secs(1)).is_empty(), "renewed: it holds");
        assert_eq!(l.lapsed(t0 + LEASE * 2), vec![pathkey::canon("c:/shoot")], "left alone, it lapses");
        assert!(!l.is_paused("c:/shoot"), "and is forgotten");
        // a resume ends it at once
        l.renew("c:/a", t0);
        l.release("C:/A");
        assert!(l.lapsed(t0 + LEASE * 10).is_empty());
    }

    #[test]
    fn two_collections_are_paused_and_lapse_on_their_own() {
        let t0 = Instant::now();
        let mut l = Leases::default();
        l.renew("c:/a", t0);
        l.renew("c:/b", t0 + Duration::from_secs(8));
        assert_eq!(l.lapsed(t0 + LEASE + Duration::from_secs(1)), vec![pathkey::canon("c:/a")]);
        assert!(l.is_paused("c:/b"));
    }
}
