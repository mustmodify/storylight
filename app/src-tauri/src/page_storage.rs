//! The page's settings (WebView2 localStorage) after the bundle identifier changed (#1119, JW 446).
//!
//! WebView2 keeps its data in `%LOCALAPPDATA%\<identifier>\EBWebView`, so under the new identifier the page would start with empty panel settings. On the
//! first start the settings are copied from the old folder: only `Default\Local Storage` (tens of KB), not the whole profile (115 MB of caches on JW's
//! machine, far too much to copy before the window). The old folder is never moved or deleted. On a machine that never ran the old identifier this does nothing.

use std::path::Path;

pub(crate) const OLD_IDENTIFIER: &str = "com.earlyasset.storylight";
pub(crate) const IDENTIFIER: &str = "com.mustmodify.storylight";
/// Where the page's settings sit under `<identifier>`.
const SETTINGS: &str = "EBWebView/Default/Local Storage";
/// The copy in progress, under the new identifier; renamed into place only when it is whole.
const PARTIAL: &str = "local-storage.copying";

#[derive(Debug, PartialEq)]
pub(crate) enum Carried {
    /// This many files.
    Copied(usize),
    /// The new identifier already has its settings: they are left as they are.
    AlreadyThere,
    /// No old settings to copy.
    Nothing,
    Failed(String),
}

/// Call before the window is made: WebView2 makes its folder with the window. Never fails the start: what went wrong comes back as `Failed`.
pub(crate) fn carry_once(local_app_data: &Path) -> Carried {
    let root = local_app_data.join(IDENTIFIER);
    let new = root.join(SETTINGS);
    let old = local_app_data.join(OLD_IDENTIFIER).join(SETTINGS);
    let partial = root.join(PARTIAL);
    // A copy a crash left half done is dropped before anything is judged.
    if partial.exists() {
        if let Err(e) = std::fs::remove_dir_all(&partial) {
            return Carried::Failed(format!("removing a half-made copy {}: {e}", partial.display()));
        }
    }
    if new.exists() {
        return Carried::AlreadyThere;
    }
    if !old.is_dir() {
        return Carried::Nothing;
    }
    let done = copy_dir(&old, &partial).and_then(|files| {
        if let Some(parent) = new.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::rename(&partial, &new)?;
        Ok(files)
    });
    match done {
        Ok(files) => Carried::Copied(files),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&partial);
            Carried::Failed(e.to_string())
        }
    }
}

/// The files of `from` into `to`, which is made; how many. leveldb's `LOCK` is an empty file a closing WebView2 may still hold: it is made anew.
fn copy_dir(from: &Path, to: &Path) -> std::io::Result<usize> {
    std::fs::create_dir_all(to)?;
    let mut files = 0;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.file_type()?.is_dir() {
            files += copy_dir(&entry.path(), &target)?;
        } else if entry.file_name() != "LOCK" {
            std::fs::copy(entry.path(), &target)?;
            files += 1;
        }
    }
    Ok(files)
}

/// The start's step: copy if needed and say what happened in the log.
pub(crate) fn carry_at_start() {
    // %LOCALAPPDATA% itself: WebView2's folders are siblings of Storylight's.
    let storylight = storylight_ingest::localdata::local_data_dir();
    let Some(local) = storylight.parent() else {
        crate::applog::warn("startup", &format!("page settings not copied: no folder above {}", storylight.display()));
        return;
    };
    match carry_once(local) {
        Carried::Copied(n) => crate::applog::sys(&format!("page settings: copied {n} files from {OLD_IDENTIFIER} to {IDENTIFIER}")),
        Carried::AlreadyThere | Carried::Nothing => crate::applog::sys("page settings: nothing to copy"),
        Carried::Failed(why) => crate::applog::warn("startup", &format!("page settings not copied from {OLD_IDENTIFIER}: {why}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("storylight-page-storage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn put(path: PathBuf, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    /// #1119: old present and new absent copies the page's storage (not the caches, not leveldb's LOCK) and leaves the old folder; a second start
    /// leaves the new folder untouched.
    #[test]
    fn the_old_page_storage_is_copied_once_and_the_old_folder_stays() {
        let root = temp("copy");
        let old = root.join(OLD_IDENTIFIER).join("EBWebView");
        let new = root.join(IDENTIFIER).join("EBWebView");
        put(old.join("Default/Local Storage/leveldb/000003.log"), "panels");
        put(old.join("Default/Local Storage/leveldb/LOCK"), "");
        put(old.join("Default/Cache/big"), "cache");

        assert_eq!(carry_once(&root), Carried::Copied(1));
        assert_eq!(std::fs::read_to_string(new.join("Default/Local Storage/leveldb/000003.log")).unwrap(), "panels");
        assert!(!new.join("Default/Cache").exists(), "only the page's storage");
        assert!(!new.join("Default/Local Storage/leveldb/LOCK").exists());
        assert_eq!(std::fs::read_to_string(old.join("Default/Local Storage/leveldb/000003.log")).unwrap(), "panels");
        assert!(old.join("Default/Cache/big").exists(), "the old folder is never touched");

        put(old.join("Default/Local Storage/leveldb/000003.log"), "changed later");
        assert_eq!(carry_once(&root), Carried::AlreadyThere);
        assert_eq!(std::fs::read_to_string(new.join("Default/Local Storage/leveldb/000003.log")).unwrap(), "panels");
        let _ = std::fs::remove_dir_all(root);
    }

    /// #1119: a failure is reported, not raised, leaves the old storage as it was and no half copy; a half copy from a crash is dropped at the next start.
    #[test]
    fn a_failed_or_half_made_copy_is_reported_and_cleared() {
        let root = temp("failed");
        let old = root.join(OLD_IDENTIFIER).join(SETTINGS);
        put(old.join("leveldb/000003.log"), "panels");
        // A file where the new folder has to be made: the copy cannot be put in place.
        put(root.join(IDENTIFIER).join("EBWebView"), "in the way");
        assert!(matches!(carry_once(&root), Carried::Failed(_)));
        assert!(!root.join(IDENTIFIER).join(PARTIAL).exists(), "no half copy left");
        assert_eq!(std::fs::read_to_string(old.join("leveldb/000003.log")).unwrap(), "panels");

        std::fs::remove_file(root.join(IDENTIFIER).join("EBWebView")).unwrap();
        put(root.join(IDENTIFIER).join(PARTIAL).join("leveldb/half"), "half");
        assert_eq!(carry_once(&root), Carried::Copied(1));
        assert!(!root.join(IDENTIFIER).join(SETTINGS).join("leveldb/half").exists());
        assert!(!root.join(IDENTIFIER).join(PARTIAL).exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// #1119: a machine that never ran the old identifier (a stranger's) gets no folder at all.
    #[test]
    fn with_no_old_storage_nothing_is_made() {
        let root = temp("nothing");
        assert_eq!(carry_once(&root), Carried::Nothing);
        assert!(!root.join(IDENTIFIER).exists());
        let _ = std::fs::remove_dir_all(root);
    }

    /// The constant and the config the window is made from name one identifier.
    #[test]
    fn the_config_carries_the_new_identifier() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        assert_eq!(conf["identifier"], IDENTIFIER);
    }
}
