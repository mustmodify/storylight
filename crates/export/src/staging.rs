//! The staging area: where an export's finished files wait between the render and the send (step 1 to 2), and the tidy that clears them (step 4).
//!
//! It lives in the APP's own temporary area (the caller names the root), never in a folder of the person's: a crash would otherwise leave our folder
//! among their exports, and deleting inside their folders is not ours to do. Tidy and [`Staging::sweep`] touch only folders this module made, named
//! `export-<process>-<task>` under that root.

use std::path::PathBuf;
use std::time::Duration;

use crate::{Error, File, Folder};

const PREFIX: &str = "export-";

/// One export's staging folder. Dropping it deletes the folder and what is in it: on a finish, a cancel, a failure and a panic alike.
pub struct Staging {
    dir: PathBuf,
    folder: Folder,
    next: u32,
}

impl Staging {
    /// Make the staging folder for `task` under `root` (made if it is missing).
    pub fn new(root: &Folder, task: u64) -> Result<Staging, Error> {
        let dir = root.local_path().map_err(|e| Error(e.to_string()))?.join(format!("{PREFIX}{}-{task}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir); // a folder of this very name is ours and older (the same process and task id, reused)
        std::fs::create_dir_all(&dir).map_err(|e| Error(format!("could not make the staging folder: {e}")))?;
        let folder = Folder::parse(&dir.to_string_lossy()).map_err(|e| Error(e.to_string()))?;
        Ok(Staging { dir, folder, next: 1 })
    }

    /// The staging folder.
    pub fn folder(&self) -> &Folder {
        &self.folder
    }

    /// Put `bytes` in the staging folder as a new file with extension `ext` (`jpg`) and the MIME type `mime`.
    pub fn stage(&mut self, ext: &str, mime: &str, bytes: &[u8]) -> Result<File, Error> {
        let name = format!("{:06}.{}", self.next, ext.trim_start_matches('.'));
        self.next += 1;
        std::fs::write(self.dir.join(&name), bytes).map_err(|e| {
            let _ = std::fs::remove_file(self.dir.join(&name));
            Error(format!("could not stage the file: {e}"))
        })?;
        Ok(self.folder.file(&name).with_kind(mime))
    }

    /// Delete one staged file now (it has been sent), so a long export does not hold every picture at once.
    pub fn release(&mut self, staged: &File) {
        if let Ok(p) = staged.local_path() {
            if p.parent() == Some(self.dir.as_path()) {
                let _ = std::fs::remove_file(p);
            }
        }
    }

    /// Remove the staging folders under `root` that nothing has touched for `idle`: what a crash left behind. Only folders named by this module
    /// (`export-...`) go, and only whole; anything else in `root` is left alone. Returns how many were removed.
    pub fn sweep(root: &Folder, idle: Duration) -> usize {
        let Ok(root) = root.local_path() else { return 0 };
        let Ok(entries) = std::fs::read_dir(&root) else { return 0 };
        let mut removed = 0;
        for e in entries.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !name.starts_with(PREFIX) || !e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            if !is_ours(&name) {
                continue;
            }
            let quiet_for = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            if quiet_for.is_some_and(|q| q >= idle) && std::fs::remove_dir_all(e.path()).is_ok() {
                removed += 1;
            }
        }
        removed
    }

    /// Where it is on disk, for tests.
    #[cfg(test)]
    fn path(&self) -> &std::path::Path {
        &self.dir
    }
}

/// `export-<digits>-<digits>`: the whole shape this module makes, so a folder of someone's that merely starts with `export-` is not ours.
fn is_ours(name: &str) -> bool {
    let Some(rest) = name.strip_prefix(PREFIX) else { return false };
    let mut parts = rest.split('-');
    let ok = |p: Option<&str>| p.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn root(name: &str) -> (PathBuf, Folder) {
        let p = std::env::temp_dir().join(format!("sl-stage-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&p);
        std::fs::create_dir_all(&p).unwrap();
        let f = Folder::parse(&p.to_string_lossy()).unwrap();
        (p, f)
    }

    #[test]
    fn a_staged_file_is_a_file_with_its_type_and_dropping_clears_the_folder() {
        let (p, r) = root("drop");
        let dir;
        {
            let mut s = Staging::new(&r, 7).unwrap();
            dir = s.path().to_path_buf();
            let f = s.stage("jpg", "image/jpeg", b"abc").unwrap();
            assert_eq!(f.kind(), Some("image/jpeg"));
            assert_eq!(f.extension(), Some("jpg"));
            assert_eq!(std::fs::read(f.local_path().unwrap()).unwrap(), b"abc");
            let g = s.stage("jpg", "image/jpeg", b"def").unwrap();
            assert_ne!(f.name(), g.name(), "two staged files never share a name");
            s.release(&f);
            assert!(!f.local_path().unwrap().exists(), "a released file is gone at once");
            assert!(g.local_path().unwrap().exists());
        }
        assert!(!dir.exists(), "the folder goes with the staging, whatever ended the export");
        assert!(p.exists(), "the root is not ours to remove");
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn dropping_clears_the_folder_on_a_panic_too() {
        let (p, r) = root("panic");
        let dir = std::sync::Mutex::new(PathBuf::new());
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let s = Staging::new(&r, 8).unwrap();
            *dir.lock().unwrap() = s.path().to_path_buf();
            panic!("the export fell over");
        }));
        assert!(!dir.lock().unwrap().exists());
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn the_sweep_removes_only_our_quiet_folders() {
        let (p, r) = root("sweep");
        let crashed = p.join("export-999999-3");
        std::fs::create_dir_all(&crashed).unwrap();
        std::fs::write(crashed.join("000001.jpg"), b"x").unwrap();
        let theirs = p.join("export-notes");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::write(theirs.join("keep.txt"), b"y").unwrap();
        let plain = p.join("export-2026");
        std::fs::create_dir_all(&plain).unwrap();
        let file = p.join("export-1-2");
        std::fs::write(&file, b"a file, not a folder").unwrap();
        assert_eq!(Staging::sweep(&r, Duration::from_secs(3600)), 0, "a folder touched a moment ago is not stale");
        assert!(crashed.exists());
        assert_eq!(Staging::sweep(&r, Duration::ZERO), 1, "the stale folder of ours goes");
        assert!(!crashed.exists());
        assert!(theirs.join("keep.txt").exists() && plain.exists() && file.exists(), "nothing else is touched");
        let _ = std::fs::remove_dir_all(&p);
    }

    #[test]
    fn the_shape_of_our_folder_names() {
        assert!(is_ours("export-12-3") && is_ours("export-1234-99999"));
        assert!(!is_ours("export-") && !is_ours("export-1") && !is_ours("export-1-2-3") && !is_ours("export-a-1") && !is_ours("exports-1-2"));
    }
}
