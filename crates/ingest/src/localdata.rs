//! Where Storylight keeps its per-user, rebuildable state (the thumbnail,
//! analysis and signature caches, the logs): `%LOCALAPPDATA%\Storylight`.
//!
//! The thumbnail, analysis and signature caches and the logs ask
//! [`local_data_dir`]. The profile index (`dcp-index.tsv`, in
//! `crates/pipeline/src/dcp.rs`) reads the variables itself, so a test that
//! reaches it still writes the real folder. A test whose code writes a cache
//! that asks calls [`redirect_local_data`] first, so what it caches lands in
//! its own temp folder and never in the real caches.

use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};

/// The folder a test sent [`local_data_dir`] to, while one holds a redirect.
/// Process-wide, not thread-local: what a test starts runs on rayon pools,
/// `spawn_blocking` threads and the async runtime, and each of them must see
/// the folder the test's own thread sees.
static REDIRECT: Mutex<Option<PathBuf>> = Mutex::new(None);

/// Signalled when a redirect ends, for the tests waiting for their turn.
static ENDED: Condvar = Condvar::new();

fn redirect() -> MutexGuard<'static, Option<PathBuf>> {
    REDIRECT.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Storylight's folder under `%LOCALAPPDATA%` (else `%APPDATA%`, else the
/// current folder), or the folder a test redirected it to.
pub fn local_data_dir() -> PathBuf {
    // Copy out and let the lock go before the fallback reads the environment,
    // so threads with no redirect do not queue on it.
    let redirected = redirect().clone();
    redirected.unwrap_or_else(real_local_data_dir)
}

/// Whether this code is running under a test: the crate's own tests (`cfg(test)`), or an exe that cargo put in a `deps\` or `examples\` folder, which is where every
/// crate's test binaries, integration tests and examples run from. The app exe (`target\release\storylight.exe`) is in neither. A test of another crate does not see
/// `cfg(test)` here, so the exe's place is the check that covers it with no per-crate work (incident 4152, Tech Lead 4157).
pub fn running_under_test() -> bool {
    cfg!(test) || exe_in_deps_or_examples()
}

fn exe_in_deps_or_examples() -> bool {
    std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().and_then(|p| p.file_name()).map(|n| n == "deps" || n == "examples"))
        .unwrap_or(false)
}

/// [`local_data_dir`] as it is with no redirect. Under a test it is NOT the person's folder: a test that forgot [`redirect_local_data`] writes a folder of its own under
/// the temp folder (one per process), never `%LOCALAPPDATA%\Storylight`. The app exe's answer is unchanged.
pub fn real_local_data_dir() -> PathBuf {
    if running_under_test() {
        return std::env::temp_dir().join(format!("sl-test-local-data-{}", std::process::id())).join("Storylight");
    }
    env_local_data_dir()
}

/// The per-process folder a test gets in place of one of the person's own folders (`kind` names which).
fn test_folder(kind: &str) -> PathBuf {
    std::env::temp_dir().join(format!("sl-test-{kind}-{}", std::process::id()))
}

/// `%APPDATA%` (the roaming folder: the catalog, the models, the Adobe profiles) or `.`. Under a test it is a folder of the test's own under the temp folder,
/// never the person's (#1053 part 2): every read of `%APPDATA%` in the code goes through here, and a source scan keeps it so.
pub fn roaming_dir() -> PathBuf {
    if running_under_test() {
        return test_folder("roaming");
    }
    env_roaming_dir()
}

/// `%APPDATA%` as it is, even under a test: only for the two catalog examples that act on the person's own catalog on purpose (through the catalog's real-catalog opener).
pub fn roaming_dir_for_real_catalog() -> PathBuf {
    env_roaming_dir()
}

fn env_roaming_dir() -> PathBuf {
    PathBuf::from(std::env::var("APPDATA").unwrap_or_else(|_| ".".into()))
}

/// `%USERPROFILE%` (Claude Code's config and skills, the default export folder), if it is set. Under a test: a folder of the test's own under the temp folder.
pub fn profile_dir() -> Option<PathBuf> {
    if running_under_test() {
        return Some(test_folder("profile"));
    }
    std::env::var_os("USERPROFILE").map(PathBuf::from)
}

/// The person's real folder, even under a test: for the leak check ([`LocalDataRedirect::assert_cached_only_here`]) alone, which looks in it to see that a test
/// wrote nothing there. A test that needs the real folder for anything else is wrong; a source scan pins that nothing else calls this.
pub fn real_local_data_dir_for_leak_check() -> PathBuf {
    env_local_data_dir()
}

fn env_local_data_dir() -> PathBuf {
    let base = std::env::var("LOCALAPPDATA")
        .or_else(|_| std::env::var("APPDATA"))
        .unwrap_or_else(|_| ".".into());
    PathBuf::from(base).join("Storylight")
}

/// A test's hold on [`local_data_dir`]: it names `<root>\Storylight` until this
/// is dropped. Bind it as `_cache`, never `_`: that drops it at once.
#[must_use = "the redirect ends when this is dropped; bind it with `let _cache = ...`, not `let _ =`"]
pub struct LocalDataRedirect {
    dir: PathBuf,
}

/// Send [`local_data_dir`] to `<root>\Storylight` for every thread in the
/// process until the returned value is dropped. Redirects take turns: a second
/// call waits for the first to be dropped, so two tests with different roots
/// never see each other's folder. Take one per test, first thing, and keep it
/// to the end; taking a second while holding one waits forever.
pub fn redirect_local_data(root: impl AsRef<Path>) -> LocalDataRedirect {
    let dir = root.as_ref().join("Storylight");
    let mut slot = redirect();
    while slot.is_some() {
        slot = ENDED.wait(slot).unwrap_or_else(PoisonError::into_inner);
    }
    *slot = Some(dir.clone());
    LocalDataRedirect { dir }
}

impl Drop for LocalDataRedirect {
    fn drop(&mut self) {
        *redirect() = None;
        ENDED.notify_one();
    }
}

impl LocalDataRedirect {
    /// Every file now under the redirected folder, relative to it.
    pub fn files(&self) -> Vec<PathBuf> {
        files_under(&self.dir)
    }

    /// For the end of a test: panics unless the test cached something under the
    /// redirected folder and none of it is in the real one. Cache files are
    /// named by a hash of the path they are for, which here is the test's own
    /// temp folder, so the same name in the real folder means a write went
    /// there.
    pub fn assert_cached_only_here(&self) {
        if let Err(why) = only_here(&self.files(), &real_local_data_dir_for_leak_check()) {
            panic!("{why}");
        }
    }
}

/// Every file under `dir`, relative to it, sorted.
fn files_under(dir: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, rel: &Path, out: &mut Vec<PathBuf>) {
        let Ok(rd) = std::fs::read_dir(dir) else { return };
        for e in rd.flatten() {
            let rel = rel.join(e.file_name());
            match e.file_type() {
                Ok(t) if t.is_dir() => walk(&e.path(), &rel, out),
                Ok(t) if t.is_file() => out.push(rel),
                _ => {}
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, Path::new(""), &mut out);
    out.sort();
    out
}

/// `Ok` when `cached` (files relative to the redirected folder) is not empty
/// and `real` has none of them under the same relative name.
fn only_here(cached: &[PathBuf], real: &Path) -> Result<(), String> {
    if cached.is_empty() {
        return Err("the test cached nothing in the redirected folder, so the check could not catch a leak".into());
    }
    let leaked: Vec<&PathBuf> = cached.iter().filter(|f| real.join(f).is_file()).collect();
    if leaked.is_empty() {
        Ok(())
    } else {
        Err(format!("the test's cache files are in the real {} too: {leaked:?}", real.display()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rayon::prelude::*;

    /// Incident 4152: a test that forgot `redirect_local_data` wrote the person's real folder. The default is the test's own temp folder; the person's folder is
    /// reached under test only by the second, explicit name.
    #[test]
    fn a_test_that_did_not_redirect_gets_a_temp_folder_never_the_real_one() {
        assert!(running_under_test());
        assert!(exe_in_deps_or_examples(), "the test exe is in a deps folder: the rule that covers every crate's tests and examples");
        let safe = real_local_data_dir();
        assert!(safe.starts_with(std::env::temp_dir()), "{}", safe.display());
        assert_ne!(safe, real_local_data_dir_for_leak_check());
        assert_eq!(real_local_data_dir_for_leak_check(), env_local_data_dir());
    }

    /// #1053 part 2: the roaming folder (the catalog, the models, the Adobe profiles) and the profile folder (Claude's config, the export folder) are the test's own
    /// under test, not the person's.
    #[test]
    fn under_test_the_roaming_and_profile_folders_are_the_tests_own() {
        let temp = std::env::temp_dir();
        assert!(roaming_dir().starts_with(&temp), "{}", roaming_dir().display());
        assert!(profile_dir().unwrap().starts_with(&temp));
        assert_ne!(roaming_dir(), roaming_dir_for_real_catalog());
        assert_eq!(roaming_dir_for_real_catalog(), env_roaming_dir());
    }

    /// Every .rs file under crates/ and app/ (not target, .git, node_modules), as (path relative to the repo root with /, text).
    fn all_sources() -> Vec<(String, String)> {
        fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, String)>) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name();
                if p.is_dir() {
                    if name != "target" && name != ".git" && name != "node_modules" {
                        walk(root, &p, out);
                    }
                } else if p.extension().is_some_and(|x| x == "rs") {
                    if let Ok(s) = std::fs::read_to_string(&p) {
                        out.push((p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/"), s));
                    }
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let root = root.canonicalize().unwrap();
        let mut out = Vec::new();
        walk(&root, &root.join("crates"), &mut out);
        walk(&root, &root.join("app"), &mut out);
        out
    }

    /// The list stays closed: no code reads `APPDATA`, `LOCALAPPDATA` or `USERPROFILE` from the environment except `localdata.rs` (which answers a temp folder under test)
    /// and the reads allowed here by name. A new read goes through `roaming_dir`, `local_data_dir` or `profile_dir`, or is added to this list with its reason.
    #[test]
    fn no_code_reads_the_users_folders_from_the_environment_but_localdata() {
        // (file, why a read there is harmless)
        const ALLOWED: &[(&str, &str)] = &[
            ("crates/ingest/src/localdata.rs", "the one place that answers them, and the test folder under test"),
            ("crates/devtools/src/lib.rs", "the dev tool has no dependency on ingest; its reads are of the install folder's server status, never a write to the person's data"),
            ("crates/costharness/src/guard.rs", "the cost harness's own guard checks that its fake folders are not the real ones"),
            ("crates/costharness/src/main.rs", "the cost harness points the variables at its own fake folder"),
        ];
        let mut bad = Vec::new();
        for (path, text) in all_sources() {
            if ALLOWED.iter().any(|(f, _)| *f == path) {
                continue;
            }
            for (i, line) in text.lines().enumerate() {
                let code = line.trim_start();
                if code.starts_with("//") {
                    continue;
                }
                let reads = code.contains("env::var(") || code.contains("env::var_os(");
                if reads && (code.contains("APPDATA") || code.contains("USERPROFILE")) {
                    bad.push(format!("{path}:{}: {}", i + 1, code));
                }
            }
        }
        assert!(bad.is_empty(), "these read the person's folders from the environment, outside localdata.rs: {bad:#?}");
    }

    /// The names that reach the person's real catalog under test are used by the two catalog examples that act on it on purpose, and nowhere else.
    #[test]
    fn only_two_catalog_examples_open_the_real_catalog() {
        let hits = |name: &str| -> Vec<String> { all_sources().into_iter().filter(|(_, s)| s.contains(name)).map(|(p, _)| p).collect() };
        let mut open = hits(concat!("open_default", "_real"));
        open.sort();
        assert_eq!(open, ["crates/catalog/examples/add_collection.rs", "crates/catalog/examples/decode_errors.rs", "crates/catalog/src/lib.rs"], "{open:?}");
        let mut dir = hits(concat!("roaming_dir", "_for_real_catalog"));
        dir.sort();
        assert_eq!(dir, ["crates/catalog/src/lib.rs", "crates/ingest/src/localdata.rs"], "{dir:?}");
    }

    /// Only the leak check names the person's real folder under test: no other file calls `real_local_data_dir_for_leak_check`.
    #[test]
    fn only_the_leak_check_names_the_real_folder() {
        fn walk(dir: &Path, hits: &mut Vec<PathBuf>) {
            let Ok(rd) = std::fs::read_dir(dir) else { return };
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name();
                if p.is_dir() {
                    if name != "target" && name != ".git" && name != "node_modules" {
                        walk(&p, hits);
                    }
                } else if p.extension().is_some_and(|x| x == "rs") && std::fs::read_to_string(&p).is_ok_and(|s| s.contains(concat!("real_local_data_dir", "_for_leak_check"))) {
                    hits.push(p);
                }
            }
        }
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
        let mut hits = Vec::new();
        walk(&root.join("crates"), &mut hits);
        walk(&root.join("app"), &mut hits);
        assert_eq!(hits.len(), 1, "only localdata.rs names it: {hits:?}");
        assert!(hits[0].ends_with("localdata.rs"), "{hits:?}");
    }

    /// Redirects taken at once each show their own folder, on the test's thread
    /// and on the threads its work runs on (a spawned thread, a rayon worker),
    /// and a redirect, once dropped, no longer shows its folder. (It does not
    /// assert that the REAL folder is back: another test queued for its turn
    /// takes the redirect the moment this one's ends, and which one is showing
    /// is theirs, #777.)
    #[test]
    fn redirects_taken_at_once_each_show_their_own_folder_on_every_thread() {
        let base = std::env::temp_dir().join(format!("sl-localdata-redirects-{}", std::process::id()));
        std::thread::scope(|s| {
            for i in 0..6 {
                let own = base.join(format!("t{i}"));
                s.spawn(move || {
                    let _redirect = redirect_local_data(&own);
                    let want = own.join("Storylight");
                    for _ in 0..20 {
                        // Long enough for the other tests to take over if they could.
                        std::thread::sleep(std::time::Duration::from_millis(2));
                        assert_eq!(local_data_dir(), want, "on the test's own thread");
                        assert_eq!(std::thread::spawn(local_data_dir).join().unwrap(), want, "on a spawned thread");
                        let thumbs = want.join("thumbs");
                        assert!((0..8).into_par_iter().all(|_| crate::thumb_cache_dir() == thumbs), "on a rayon worker");
                    }
                    drop(_redirect);
                    assert_ne!(local_data_dir(), want, "after it ends, this test's folder is no longer shown");
                });
            }
        });
    }

    /// The leak check passes only for a folder that received files, none of
    /// which the real folder has under the same name, and names the ones it does.
    #[test]
    fn the_leak_check_names_a_cache_file_that_is_in_the_real_folder_too() {
        let base = std::env::temp_dir().join(format!("sl-localdata-leak-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (redirected, real) = (base.join("redirected"), base.join("real"));
        for (dir, name) in [("redirected", "a.jpg"), ("redirected", "b.json"), ("real", "a.jpg"), ("real", "c.jpg")] {
            let sub = base.join(dir).join(if name.ends_with("jpg") { "thumbs" } else { "analysis" });
            std::fs::create_dir_all(&sub).unwrap();
            std::fs::write(sub.join(name), b"x").unwrap();
        }
        let cached = files_under(&redirected);
        assert_eq!(cached, [Path::new("analysis").join("b.json"), Path::new("thumbs").join("a.jpg")]);

        let leak = only_here(&cached, &real).unwrap_err();
        assert!(leak.contains("a.jpg") && !leak.contains("b.json"), "names the leaked file only: {leak}");
        std::fs::remove_file(real.join("thumbs").join("a.jpg")).unwrap();
        assert_eq!(only_here(&cached, &real), Ok(()), "no same-named file in the real folder, no leak");
        assert!(only_here(&[], &real).unwrap_err().contains("cached nothing"), "an empty folder proves nothing");
        let _ = std::fs::remove_dir_all(&base);
    }
}
