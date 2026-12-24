//! Synchronize (#686): bring the catalog up to what the library root holds on disk.
//!
//! Every folder under the root that directly holds media becomes a collection and each of its files a photo row, with no
//! decode and no header read (EXIF, thumbnails and grouping come from the passes that run when a collection is opened).
//! Running it again adds only what is new and never touches a row that exists. What has gone from the disk is noted, not
//! deleted: a collection whose folder is gone gets `missing_since`, a photo row whose file is gone is counted. One
//! transaction per folder, so a cancel leaves whole folders.

use super::*;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};

/// How deep below the root the walk goes: a loop guard, not a limit anyone meets.
const MAX_DEPTH: usize = 16;

/// What one Synchronize did.
#[derive(Debug, Default, Clone, PartialEq, serde::Serialize)]
pub struct SyncReport {
    /// Folders holding media that were found (new or known).
    pub folders: u32,
    pub new_folders: u32,
    pub new_photos: u32,
    /// Collections under the root whose folder is not on the disk.
    pub missing_folders: u32,
    /// Photo rows under the root whose file is not on the disk.
    pub missing_photos: u32,
    /// Stopped by the cancel before the end; the missing counts are then not worked out.
    pub cancelled: bool,
}

/// A folder holding media, and the names of those files.
struct Folder {
    dir: PathBuf,
    files: Vec<String>,
    /// Every entry was read, so what is not in `files` is not there.
    whole: bool,
}

/// Is `p` a junction or symlink (anything the walk must not follow)?
fn is_reparse_point(p: &Path) -> bool {
    let Ok(m) = std::fs::symlink_metadata(p) else { return true };
    if m.file_type().is_symlink() {
        return true;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if m.file_attributes() & 0x400 != 0 {
            return true;
        }
    }
    false
}

/// Every folder under `root` (not `root` itself) that was listed, in path order, each with the media it directly holds (maybe none). Reparse points are not
/// followed, excluded folders ([`Catalog::is_excluded_dir`]) are not entered, and the walk stops at [`MAX_DEPTH`].
fn media_folders(root: &Path, rules: &WalkRules, cancel: &AtomicBool) -> Vec<Folder> {
    let mut found = Vec::new();
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut files = Vec::new();
        let mut whole = true;
        for e in rd {
            let Ok(e) = e else {
                whole = false;
                continue;
            };
            let p = e.path();
            let Ok(ft) = e.file_type() else {
                whole = false;
                continue;
            };
            if ft.is_dir() {
                let skip = p.file_name().map(|n| Catalog::is_excluded_dir(&n.to_string_lossy())).unwrap_or(true) || rules.excludes(&p);
                if !skip && depth < MAX_DEPTH && !is_reparse_point(&p) {
                    stack.push((p, depth + 1));
                }
            } else if ft.is_file() && ing::is_media_path(&p) {
                files.push(e.file_name().to_string_lossy().into_owned());
            }
        }
        if depth > 0 {
            files.sort();
            found.push(Folder { dir, files, whole });
        }
    }
    found.sort_by(|a, b| a.dir.cmp(&b.dir));
    found
}

impl Catalog {
    /// Collections whose folder was not on the disk at the last Synchronize (`missing_since` is set).
    pub fn collections_missing(&self) -> Result<Vec<String>> {
        let conn = self.reader();
        let mut st = conn.prepare("SELECT path FROM collections WHERE missing_since IS NOT NULL ORDER BY id")?;
        let rows = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<String>>>()?;
        Ok(rows)
    }

    /// Synchronize the catalog with the folders under `root`. `progress(done, total)` is called before the first folder
    /// (0 of M) and after each. An error when `root` is not a folder: an unplugged drive must not read as every
    /// collection gone.
    pub fn sync_library(&self, root: &str, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<SyncReport> {
        self.sync_library_with(root, &WalkRules::default(), cancel, progress)
    }

    /// [`Self::sync_library`] for one listed folder with that folder's own rules (#898, [`crate::walk_rules_for`] and
    /// [`crate::library_walk_rules`]): a folder in `rules.exclude` is not entered, and a collection found in or under a
    /// `rules.sensitive` folder is registered Sensitive in the statement that creates it. A collection that is already known is left as it is.
    pub fn sync_library_with(&self, root: &str, rules: &WalkRules, cancel: &AtomicBool, progress: &mut dyn FnMut(usize, usize)) -> Result<SyncReport> {
        let root_dir = PathBuf::from(root.trim());
        anyhow::ensure!(root_dir.is_dir(), "the library folder {} is not there", root_dir.display());
        let listed = media_folders(&root_dir, rules, cancel);
        let folders: Vec<&Folder> = listed.iter().filter(|f| !f.files.is_empty()).collect();
        let mut report = SyncReport { folders: folders.len() as u32, ..Default::default() };
        progress(0, folders.len());
        for (i, f) in folders.iter().enumerate() {
            if cancel.load(Ordering::Relaxed) {
                report.cancelled = true;
                return Ok(report);
            }
            let (new_folder, new_photos) = self.sync_folder(f, rules)?;
            report.new_folders += new_folder as u32;
            report.new_photos += new_photos;
            progress(i + 1, folders.len());
        }
        if cancel.load(Ordering::Relaxed) {
            report.cancelled = true;
            return Ok(report);
        }
        self.note_missing(&root_dir, &listed, &mut report)?;
        // #1157: the photos whose files have left a folder this walk listed stop being shown
        for f in listed.iter().filter(|f| f.whole) {
            self.note_listing(&pathkey::from_path(&f.dir), f.files.iter().map(String::as_str))?;
        }
        Ok(report)
    }

    /// The folders under `root` that are not collections yet, added as Synchronize adds them (the same rules), and nothing else (#1138): a known
    /// collection is not read, a removed one stays removed (its row stays), nothing is marked missing. Returns (folders checked, folders added).
    pub fn add_new_folders(&self, root: &str, rules: &WalkRules, cancel: &AtomicBool) -> Result<(usize, usize)> {
        let root_dir = PathBuf::from(root.trim());
        anyhow::ensure!(root_dir.is_dir(), "the folder is not there");
        let mut folders = media_folders(&root_dir, rules, cancel);
        folders.retain(|f| !f.files.is_empty());
        let mut added = 0;
        for f in &folders {
            if cancel.load(Ordering::Relaxed) {
                break;
            }
            let path = pathkey::canon_keep_case(&pathkey::from_path(&f.dir));
            let known: i64 = self.reader().query_row("SELECT count(*) FROM collections WHERE path=?1 COLLATE NOCASE", [&path], |r| r.get(0))?;
            if known == 0 {
                added += self.sync_folder(f, rules)?.0 as usize;
            }
        }
        Ok((folders.len(), added))
    }

    /// One folder in one transaction: its collection, then a row for each file that has none.
    fn sync_folder(&self, f: &Folder, rules: &WalkRules) -> Result<(bool, u32)> {
        let path = pathkey::canon_keep_case(&pathkey::from_path(&f.dir));
        let name = f.dir.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        self.transaction(|tx| {
            let tx = &tx.tx;
            // a folder the Sensitive rule covers is born Sensitive: one statement, so it is never visible in between (#707)
            let added = tx.execute(
                "INSERT INTO collections(path,name,source,sensitive) VALUES(?1,?2,'registered',?3) ON CONFLICT(path) DO NOTHING",
                params![path, name, rules.is_sensitive(&path) as i64],
            )?;
            let coll: i64 = tx.query_row("SELECT id FROM collections WHERE path=?1", [&path], |r| r.get(0))?;
            tx.execute("UPDATE collections SET missing_since=NULL WHERE id=?1 AND missing_since IS NOT NULL", [coll])?;
            let mut new = 0u32;
            let mut insert = tx.prepare("INSERT OR IGNORE INTO photos(path, collection_id, filename, edited_at) VALUES(?1, ?2, ?3, 0)")?;
            let mut adopt = tx.prepare("UPDATE photos SET collection_id=?2 WHERE path=?1 AND collection_id IS NULL")?;
            for file in &f.files {
                let key = pathkey::canon(&pathkey::join(&path, file));
                let n = insert.execute(params![key, coll, file])?;
                if n == 0 {
                    adopt.execute(params![key, coll])?;
                }
                new += n as u32;
            }
            Ok((added > 0, new))
        })
    }

    /// After a full walk: set or clear `missing_since` on the collections under the root, and count the rows whose
    /// file is not on the disk. Nothing is deleted.
    fn note_missing(&self, root: &Path, walked: &[Folder], report: &mut SyncReport) -> Result<()> {
        let under = format!("{}/", pathkey::trim_trailing(&pathkey::canon(&pathkey::from_path(root))));
        let listed: HashMap<String, std::collections::HashSet<String>> = walked
            .iter()
            .map(|f| (pathkey::canon(&pathkey::from_path(&f.dir)), f.files.iter().map(|n| n.to_lowercase()).collect()))
            .collect();
        self.transaction(|tx| {
            let tx = &tx.tx;
            let colls: Vec<(i64, String)> = {
                let mut st = tx.prepare("SELECT id, path FROM collections")?;
                let rows = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
                rows
            };
            for (id, path) in colls {
                if !pathkey::canon(&path).starts_with(&under) {
                    continue;
                }
                if Path::new(&path).is_dir() {
                    tx.execute("UPDATE collections SET missing_since=NULL WHERE id=?1 AND missing_since IS NOT NULL", [id])?;
                    if let Some(files) = listed.get(&pathkey::canon(&path)) {
                        let mut st = tx.prepare("SELECT filename FROM photos WHERE collection_id=?1")?;
                        let names = st.query_map([id], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                        report.missing_photos += names.iter().filter(|n| !files.contains(&n.to_lowercase())).count() as u32;
                    }
                } else {
                    tx.execute("UPDATE collections SET missing_since=unixepoch() WHERE id=?1 AND missing_since IS NULL", [id])?;
                    report.missing_folders += 1;
                    let n: i64 = tx.query_row("SELECT count(*) FROM photos WHERE collection_id=?1", [id], |r| r.get(0))?;
                    report.missing_photos += n as u32;
                }
            }
            Ok(())
        })
    }
}
