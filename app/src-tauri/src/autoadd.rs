//! New folders are added by themselves (#1138, docs/design/media-resource-plan.md M5). One background thread of its own, below normal work: it looks
//! at each listed folder whose "Add new folders automatically" box is ticked, once the splash has gone, when the window comes to the front (at most
//! every 15 minutes a folder) and when a folder that was not there comes back. A look adds the folders that are not collections yet and nothing else
//! ([`Catalog::add_new_folders`]). Nothing here runs on the window's thread or the page's: they only send a message.
//!
//! Whether a folder is there is asked on a thread per folder ([`Prober`]), because a drive that is not plugged in can take seconds to say so: one that
//! hangs holds no other folder's look, and is not asked again until it has answered.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::spawn::{spawn_named, Kind, Prio};
use storylight_catalog::Catalog;
use storylight_ingest::pathkey::canon;
use storylight_ingest::{MediaResource, Settings};

/// How often a folder is looked at again when the window comes to the front.
const EVERY: Duration = Duration::from_secs(15 * 60);
/// How often the folders are asked whether they are there (a drive that came back is looked at).
const TICK: Duration = Duration::from_secs(60);
/// Finds are said together once nothing more has happened for this long.
const QUIET: Duration = Duration::from_secs(3);

enum Msg {
    Front,
    Probed(String, bool),
}

static SENDER: OnceLock<Mutex<Sender<Msg>>> = OnceLock::new();

/// The window came to the front. Only sends a message.
pub fn front() {
    if let Some(tx) = SENDER.get() {
        let _ = tx.lock().unwrap_or_else(|e| e.into_inner()).send(Msg::Front);
    }
}

/// Which folders are wanted, which were not there, and when each was last looked at. Pure: the clock is passed in.
#[derive(Default)]
pub struct Looker {
    last: HashMap<String, Instant>,
    was_away: HashSet<String>,
    wanted: HashSet<String>,
}

impl Looker {
    /// A trigger (the start, or the window coming to the front): want every folder not looked at within [`EVERY`].
    pub fn trigger(&mut self, roots: &[String], now: Instant) {
        for r in roots {
            let k = canon(r);
            if self.last.get(&k).is_none_or(|at| now.duration_since(*at) >= EVERY) {
                self.wanted.insert(k);
            }
        }
    }

    /// The folder answered. True when it is to be looked at now: it is wanted, or it has come back.
    pub fn probed(&mut self, root: &str, there: bool) -> bool {
        let k = canon(root);
        if !there {
            self.was_away.insert(k);
            return false;
        }
        if self.was_away.remove(&k) {
            self.wanted.insert(k.clone());
        }
        self.wanted.contains(&k)
    }

    /// A look was made. One that could not be made (busy) is not told here, so the folder stays wanted.
    pub fn looked(&mut self, root: &str, now: Instant) {
        let k = canon(root);
        self.wanted.remove(&k);
        self.last.insert(k, now);
    }
}

type Check = Arc<dyn Fn(&str) -> bool + Send + Sync>;

/// Asks whether folders are there, each on a thread of its own, one question per folder at a time.
struct Prober {
    check: Check,
    tx: Sender<Msg>,
    asking: HashSet<String>,
}

impl Prober {
    fn ask(&mut self, root: &str) {
        if !self.asking.insert(canon(root)) {
            return;
        }
        let (check, tx, root) = (self.check.clone(), self.tx.clone(), root.to_string());
        // waits on a drive and nothing else: never held by the splash or the health band
        let _ = spawn_named("folder-probe", Kind::Infrastructure, Prio::Lower, move || {
            let there = check(&root);
            let _ = tx.send(Msg::Probed(root, there));
        });
    }

    fn answered(&mut self, root: &str) {
        self.asking.remove(&canon(root));
    }
}

/// The listed folders whose box is ticked, by path.
fn ticked(s: &Settings) -> Vec<String> {
    s.list().iter().filter(|f| f.add_new && !f.path.trim().is_empty()).map(|f| f.path.trim().to_string()).collect()
}

/// What one look did.
#[derive(Debug, Default, PartialEq)]
pub struct Look {
    pub checked: usize,
    pub added: usize,
}

/// Look at one listed folder. `None` when it cannot be looked at now: it is no longer listed or ticked, or it is not the folder imports go into and
/// that one is not there (the years it already has could not be told, so they would be added twice).
pub fn look(cat: &Catalog, settings: &Settings, root: &str) -> Option<Look> {
    if !ticked(settings).iter().any(|r| canon(r) == canon(root)) {
        return None;
    }
    let default = settings.default_import_path();
    if !default.is_empty() && canon(default) != canon(root) && !Path::new(default).is_dir() {
        return None;
    }
    let (checked, added) = match crate::commands::sync::add_new(cat, settings, root) {
        Ok(r) => r,
        Err(e) => {
            crate::applog::proc(&format!("auto-add: a look failed: {e}"));
            return None;
        }
    };
    Some(Look { checked, added })
}

/// "3 new folders in Pictures, 1 in media". A locked listed folder is never named: its folders are counted without an "in".
pub fn said(finds: &[(Option<String>, usize)]) -> String {
    let total: usize = finds.iter().map(|f| f.1).sum();
    let folders = |n: usize| if n == 1 { "1 new folder".to_string() } else { format!("{n} new folders") };
    if finds.iter().all(|f| f.0.is_none()) {
        return folders(total);
    }
    let mut named = finds.iter().filter_map(|(name, n)| name.as_ref().map(|name| (name, *n)));
    let mut text = named.next().map(|(name, n)| format!("{} in {name}", folders(n))).unwrap_or_default();
    for (name, n) in named {
        text.push_str(&format!(", {n} in {name}"));
    }
    let unnamed: usize = finds.iter().filter(|f| f.0.is_none()).map(|f| f.1).sum();
    if unnamed > 0 {
        text.push_str(&format!(", {unnamed} more"));
    }
    text
}

/// The name a find is said with: the folder's card name, none when the listed folder is locked.
fn name_to_say(cat: &Catalog, f: &MediaResource) -> Option<String> {
    let locked = cat.collection_privacy(&f.path).map(|p| p.locked).unwrap_or(true);
    let name = if f.name.trim().is_empty() { storylight_ingest::pathkey::display_name(f.path.trim()) } else { f.name.trim().to_string() };
    (!locked).then(|| crate::library_cmds::listed_folder_card_name(&name))
}

/// Why a look waits: an import, a move or a Synchronize is running (a half-copied folder is not picked up), or the disk is full or red.
fn busy() -> bool {
    crate::ingest_cmds::any_import()
        || crate::library_cmds::moves_in_progress() > 0
        || crate::commands::sync::running()
        || crate::tasks::disk_full()
        || crate::tasks::band_for(crate::tasks::Resource::Io) == storylight_metrics::Band::Red
}

struct Runner {
    cat: Arc<Catalog>,
    looker: Looker,
    prober: Prober,
    finds: Vec<(Option<String>, usize)>,
    busy: fn() -> bool,
    say: Box<dyn Fn(String, usize) + Send>,
}

impl Runner {
    fn ask_all(&mut self) {
        for r in ticked(&self.cat.settings()) {
            self.prober.ask(&r);
        }
    }

    fn trigger(&mut self) {
        self.looker.trigger(&ticked(&self.cat.settings()), Instant::now());
        self.ask_all();
    }

    fn probed(&mut self, root: &str, there: bool) {
        self.prober.answered(root);
        if !self.looker.probed(root, there) || (self.busy)() {
            return;
        }
        let settings = self.cat.settings();
        let began = Instant::now();
        let Some(done) = look(&self.cat, &settings, root) else { return };
        self.looker.looked(root, Instant::now());
        // counts only: a log line never carries a folder's name
        crate::applog::proc(&format!("auto-add: {} folders checked, {} new, {} ms", done.checked, done.added, began.elapsed().as_millis()));
        if done.added > 0 {
            if let Some(f) = settings.list().iter().find(|f| canon(&f.path) == canon(root)) {
                self.finds.push((name_to_say(&self.cat, f), done.added));
            }
        }
    }

    fn flush(&mut self) {
        if !self.finds.is_empty() {
            let total = self.finds.iter().map(|f| f.1).sum();
            (self.say)(said(&self.finds), total);
            self.finds.clear();
        }
    }

    fn run(mut self, rx: Receiver<Msg>) {
        self.trigger();
        let mut next_tick = Instant::now() + TICK;
        loop {
            let wait = if self.finds.is_empty() { next_tick.saturating_duration_since(Instant::now()) } else { QUIET };
            match rx.recv_timeout(wait) {
                Ok(Msg::Front) => self.trigger(),
                Ok(Msg::Probed(root, there)) => self.probed(&root, there),
                Err(RecvTimeoutError::Timeout) => self.flush(),
                Err(RecvTimeoutError::Disconnected) => return,
            }
            if Instant::now() >= next_tick {
                next_tick = Instant::now() + TICK;
                self.ask_all();
            }
        }
    }
}

/// Start the thread. It waits for the splash to go (and for the processor not to be red), then looks.
pub fn start(cat: Arc<Catalog>) {
    let (tx, rx) = std::sync::mpsc::channel();
    if SENDER.set(Mutex::new(tx.clone())).is_err() {
        return;
    }
    let spawned = spawn_named("auto-add", Kind::Place(storylight_metrics::place::Place::Upkeep), Prio::Lower, move || {
        crate::tasks::wait_after_splash_unless_red();
        let check: Check = Arc::new(|root: &str| Path::new(root).is_dir());
        let say: Box<dyn Fn(String, usize) + Send> = Box::new(|text, count| crate::bus_bridge::publish("library/folders.added", serde_json::json!({ "text": text, "count": count })));
        Runner { cat, looker: Looker::default(), prober: Prober { check, tx, asking: HashSet::new() }, finds: Vec::new(), busy, say }.run(rx)
    });
    if let Err(e) = spawned {
        crate::applog::sys(&format!("auto-add: no thread: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), b"raw").unwrap();
    }

    fn setup(name: &str) -> (std::path::PathBuf, Arc<Catalog>, std::path::PathBuf) {
        let base = std::env::temp_dir().join(format!("sl-autoadd-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let lib = base.join("E");
        std::fs::create_dir_all(&lib).unwrap();
        let (cat, _) = Catalog::open_at(&base.join("c.slcat"), None).unwrap();
        (base, Arc::new(cat), lib)
    }

    fn listing(cat: &Catalog, list: Vec<MediaResource>) -> Settings {
        cat.save_settings(&Settings { folders: Some(list), ..Settings::default() }).unwrap();
        cat.settings()
    }

    fn names(cat: &Catalog) -> Vec<String> {
        let mut v: Vec<String> = cat.collections().unwrap().iter().map(|c| c.0.rsplit('/').next().unwrap().to_string()).collect();
        v.sort();
        v
    }

    fn text(p: &Path) -> String {
        p.to_string_lossy().into_owned()
    }

    #[test]
    fn a_new_folder_is_added_with_its_photos_and_a_removed_one_stays_removed() {
        let (base, cat, lib) = setup("new");
        put(&lib.join("one"), "a.cr3");
        let s = listing(&cat, vec![MediaResource::at(text(&lib))]);
        assert_eq!(look(&cat, &s, &text(&lib)), Some(Look { checked: 1, added: 1 }));
        assert_eq!(cat.photo_summary_in(&storylight_ingest::pathkey::canon_keep_case(&text(&lib.join("one")))).unwrap().photos, 1);
        assert_eq!(look(&cat, &s, &text(&lib)), Some(Look { checked: 1, added: 0 }), "nothing new");
        let path = cat.collections().unwrap()[0].0.clone();
        cat.transaction(|tx| tx.collection_set_removed(&path, true)).unwrap();
        put(&lib.join("two"), "b.cr3");
        assert_eq!(look(&cat, &s, &text(&lib)).unwrap().added, 1);
        assert_eq!(names(&cat), ["two"], "the removed one did not come back");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn excluded_folders_are_not_added_sensitive_ones_are_born_sensitive_and_an_unticked_folder_is_not_read() {
        let (base, cat, lib) = setup("rules");
        put(&lib.join("Skip"), "a.cr3");
        put(&lib.join("Private").join("in"), "b.cr3");
        let rules = MediaResource { exclude: vec![text(&lib.join("Skip"))], sensitive: vec![text(&lib.join("Private"))], ..MediaResource::at(text(&lib)) };
        let s = listing(&cat, vec![rules.clone()]);
        assert_eq!(look(&cat, &s, &text(&lib)).unwrap().added, 1);
        assert_eq!(names(&cat), ["in"]);
        let p = cat.collections().unwrap()[0].0.clone();
        assert!(cat.collection_privacy(&p).unwrap().sensitive);
        put(&lib.join("later"), "c.cr3");
        let off = listing(&cat, vec![MediaResource { add_new: false, ..rules }]);
        assert_eq!(look(&cat, &off, &text(&lib)), None);
        assert!(ticked(&off).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_folder_is_looked_at_once_for_two_triggers_and_again_after_15_minutes_or_when_it_comes_back() {
        let (mut l, t) = (Looker::default(), Instant::now());
        let roots = vec!["E:/a".to_string()];
        l.trigger(&roots, t);
        assert!(l.probed("E:/a", true));
        l.looked("E:/a", t);
        l.trigger(&roots, t + Duration::from_secs(60));
        assert!(!l.probed("E:/a", true), "the second trigger in a row");
        l.trigger(&roots, t + EVERY);
        assert!(l.probed("E:/a", true), "15 minutes on");
        l.looked("E:/a", t + EVERY);
        assert!(!l.probed("E:/a", false), "away: not read");
        assert!(l.probed("E:/a", true), "back: looked at without waiting");
        assert!(l.probed("E:/a", true), "a look that was not made stays wanted");
    }

    /// A check that hangs (an unplugged network drive) holds neither the thread that asks nor another folder's answer, and is not asked twice.
    #[test]
    fn a_folder_whose_drive_is_slow_to_answer_holds_no_other() {
        let (tx, rx) = std::sync::mpsc::channel();
        let (release, hold) = std::sync::mpsc::channel::<()>();
        let hold = Mutex::new(hold);
        let asked = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let n = asked.clone();
        let check: Check = Arc::new(move |root: &str| {
            n.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            if root == "Z:/slow" {
                let _ = hold.lock().unwrap().recv();
            }
            true
        });
        let mut p = Prober { check, tx, asking: HashSet::new() };
        p.ask("Z:/slow");
        p.ask("E:/fast");
        let Ok(Msg::Probed(root, _)) = rx.recv_timeout(Duration::from_secs(10)) else { panic!("no answer") };
        assert_eq!(root, "E:/fast");
        p.ask("Z:/slow");
        release.send(()).unwrap();
        let Ok(Msg::Probed(root, _)) = rx.recv_timeout(Duration::from_secs(10)) else { panic!("no answer") };
        assert_eq!((root.as_str(), asked.load(std::sync::atomic::Ordering::SeqCst)), ("Z:/slow", 2));
    }

    #[test]
    fn a_busy_app_looks_at_nothing_and_looks_when_it_is_free_and_says_what_it_found() {
        let (base, cat, lib) = setup("busy");
        put(&lib.join("one"), "a.cr3");
        listing(&cat, vec![MediaResource::at(text(&lib))]);
        let (tx, _rx) = std::sync::mpsc::channel();
        let (said_tx, said_rx) = std::sync::mpsc::channel();
        let mut r = Runner {
            cat: cat.clone(),
            looker: Looker::default(),
            prober: Prober { check: Arc::new(|_: &str| true), tx, asking: HashSet::new() },
            finds: Vec::new(),
            busy: || true,
            say: Box::new(move |t, n| said_tx.send((t, n)).unwrap()),
        };
        r.trigger();
        r.probed(&text(&lib), true);
        assert!(names(&cat).is_empty());
        r.busy = || false;
        r.probed(&text(&lib), true);
        r.flush();
        assert_eq!(names(&cat), ["one"]);
        assert_eq!(said_rx.try_recv().unwrap(), ("1 new folder in E".to_string(), 1));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The measurement for the plan: a look that finds nothing over 60,000 files in 600 folders. Run by name with `--ignored --nocapture`.
    #[test]
    #[ignore = "a measurement, not a check"]
    fn measure_a_look_with_nothing_new() {
        let (base, cat, lib) = setup("measure");
        for d in 0..600 {
            let dir = lib.join(format!("{}", 2000 + d / 50)).join(format!("shoot{d}"));
            std::fs::create_dir_all(&dir).unwrap();
            for f in 0..100 {
                std::fs::write(dir.join(format!("p{f}.cr3")), []).unwrap();
            }
        }
        let s = listing(&cat, vec![MediaResource::at(text(&lib))]);
        for run in ["first (adds all)", "nothing new", "nothing new again"] {
            let began = Instant::now();
            let done = look(&cat, &s, &text(&lib)).unwrap();
            println!("{run}: {} folders, {} added, {} ms", done.checked, done.added, began.elapsed().as_millis());
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn what_is_said_names_folders_but_never_a_locked_one() {
        let n = |s: &str| Some(s.to_string());
        assert_eq!(said(&[(n("Pictures"), 3)]), "3 new folders in Pictures");
        assert_eq!(said(&[(n("Pictures"), 3), (n("media"), 1)]), "3 new folders in Pictures, 1 in media");
        assert_eq!(said(&[(None, 3)]), "3 new folders");
        assert_eq!(said(&[(None, 2), (n("media"), 1)]), "1 new folder in media, 2 more");
    }
}
