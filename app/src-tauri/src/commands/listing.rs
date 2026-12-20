//! `library.listing.get { path }`: the photos of a folder in capture order, read without stacking and without decoding (#1044 step 2).
//!
//! A folder never opened before has no stored stacks, so the page used to show "Stacking 0 / N" until the scan's first partial. With this the page can
//! build the folder up on screen a few photos at a time while the scan runs. The row only ENQUEUES the read and answers at once (`{ path, accepted }`):
//! the folder is read on the blocking pool, never on the command lane (a sleeping or slow drive must not stall every other command), and the answer is
//! the fact `library/listing { path, files: [{ path, name, taken? }] }` once the directory has been read. Read only: nothing is written anywhere.
//!
//! Order: by the moment the photo was taken (the file's own time, which a camera sets when it writes the file), then by name, so the order is the same
//! on every read. A folder that is not there, or is empty, answers an empty list.

use std::time::UNIX_EPOCH;

use serde_json::{json, Value};

use crate::commands::{Ctx, Run};

/// One photo of a listing.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The full path, with forward slashes.
    pub path: String,
    pub name: String,
    /// Seconds since 1970 from the file's own modified time, when the file system gave one.
    pub taken: Option<i64>,
}

/// The media files directly under `dir`, minus the ones the collection left out, in capture order. Reads the directory only.
pub fn list_folder(dir: &str, excluded: &std::collections::HashSet<String>) -> Vec<Entry> {
    let slashed = storylight_ingest::pathkey::slashes(dir);
    let base = storylight_ingest::pathkey::trim_trailing(&slashed);
    let mut out: Vec<Entry> = std::fs::read_dir(dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| crate::library_cmds::is_media_file(&e.path()))
                .filter_map(|e| {
                    let name = e.file_name().to_string_lossy().into_owned();
                    if excluded.contains(&name.to_ascii_lowercase()) {
                        return None;
                    }
                    let taken = e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64);
                    Some(Entry { path: format!("{base}/{name}"), name, taken })
                })
                .collect()
        })
        .unwrap_or_default();
    out.sort_by(|a, b| a.taken.cmp(&b.taken).then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase())));
    out
}

/// The fact's payload.
pub fn payload(path: &str, files: &[Entry]) -> Value {
    json!({ "path": path, "files": files.iter().map(|f| json!({ "path": f.path, "name": f.name, "taken": f.taken })).collect::<Vec<_>>() })
}

pub fn get(c: &Ctx) -> Result<Run, String> {
    let path = c.msg.payload.get("path").and_then(Value::as_str).filter(|p| !p.is_empty()).ok_or("library.listing.get needs a path")?.to_string();
    // what the collection left out is a catalog read (a few rows), done here; the directory read is not
    let excluded = c.cat.excluded_files(&path).map_err(|e| e.to_string())?;
    let p = path.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let files = list_folder(&p, &excluded);
        crate::bus_bridge::publish("library/listing", payload(&p, &files));
    });
    Ok(Run::Done(json!({ "path": path, "accepted": true })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(dir: &std::path::Path, name: &str) {
        std::fs::write(dir.join(name), b"raw").unwrap();
    }

    /// The folder's media files come back in capture order (then name), without the left-out ones, with other files ignored; a missing folder is empty.
    #[test]
    fn a_listing_is_the_folders_photos_in_capture_order_without_the_left_out_ones() {
        let dir = std::env::temp_dir().join(format!("sl-listing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        put(&dir, "b.cr3");
        put(&dir, "a.cr3");
        put(&dir, "c.cr3");
        put(&dir, "notes.txt");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(100);
        std::fs::File::options().write(true).open(dir.join("a.cr3")).unwrap().set_modified(later).unwrap();
        let none = std::collections::HashSet::new();
        let names = |l: &[Entry]| l.iter().map(|e| e.name.clone()).collect::<Vec<_>>();
        let all = list_folder(dir.to_str().unwrap(), &none);
        assert_eq!(names(&all), ["b.cr3", "c.cr3", "a.cr3"], "taken first (a was written last), then name: {all:?}");
        assert!(all[0].path.ends_with("/b.cr3") && !all[0].path.contains('\\'), "{}", all[0].path);
        let left_out: std::collections::HashSet<String> = ["c.cr3".to_string()].into();
        assert_eq!(names(&list_folder(dir.to_str().unwrap(), &left_out)), ["b.cr3", "a.cr3"]);
        assert!(list_folder(dir.join("gone").to_str().unwrap(), &none).is_empty());
        assert_eq!(payload("p", &all)["files"].as_array().unwrap().len(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
