//! What is not shown because its file is not there (#1157): moved or deleted outside the app. The catalog keeps the rows and their
//! edits ([`Catalog::note_listing`]); this says what to leave out. A folder that is offline keeps everything.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use storylight_catalog::{pathkey, Catalog};

/// The names of the media files directly under `dir`, noted as that folder's listing. None when it cannot be listed whole: everything
/// the catalog holds for it is then shown.
pub(crate) fn list_media(cat: &Catalog, dir: &str) -> Option<Vec<String>> {
    let listed = (|| -> std::io::Result<Vec<String>> {
        let mut names = Vec::new();
        for e in std::fs::read_dir(dir)? {
            let e = e?;
            if crate::library_cmds::is_media_file(&e.path()) {
                names.push(e.file_name().to_string_lossy().into_owned());
            }
        }
        Ok(names)
    })();
    match listed {
        Ok(names) => {
            if let Err(e) = cat.note_listing(dir, names.iter().map(String::as_str)) {
                crate::applog::warn("catalog", &format!("what is missing from a folder was not noted: {e}"));
            }
            Some(names)
        }
        Err(e) => {
            // a drive that is not there keeps what was noted: nothing is left out of an offline folder anyway
            if !crate::reach::is_offline(cat, dir) {
                let _ = cat.forget_missing(dir);
                crate::applog::warn("catalog", &format!("a folder could not be listed ({}): everything it holds is shown", e.kind()));
            }
            None
        }
    }
}

/// The lowercased names of `dir`'s photos that are not to be shown.
pub(crate) fn in_dir(cat: &Catalog, dir: &str) -> HashSet<String> {
    let gone = cat.missing_in(dir);
    if !gone.is_empty() && crate::reach::is_offline(cat, dir) {
        return HashSet::new();
    }
    gone
}

/// [`in_dir`] asked photo by photo, one catalog read per folder: for search hits and other mixed lists.
pub(crate) struct Gone<'a> {
    cat: &'a Catalog,
    dirs: HashMap<String, HashSet<String>>,
}

impl<'a> Gone<'a> {
    pub(crate) fn new(cat: &'a Catalog) -> Self {
        Gone { cat, dirs: HashMap::new() }
    }

    pub(crate) fn has(&mut self, path: &str) -> bool {
        let key = pathkey::canon(path);
        let Some(dir) = pathkey::parent(&key) else { return false };
        let name = pathkey::file_name(&key);
        let cat = self.cat;
        self.dirs.entry(dir.to_string()).or_insert_with(|| in_dir(cat, dir)).contains(&name.to_lowercase())
    }
}

/// The command palette's hits without the photos that have gone, and the counts on a stack's or a collection's tile to match.
pub(crate) fn search_hits(cat: &Catalog, hits: Vec<storylight_catalog::SearchHit>) -> Vec<storylight_catalog::SearchHit> {
    use storylight_catalog::SearchKind;
    let mut gone = Gone::new(cat);
    hits.into_iter()
        .filter_map(|mut hit| {
            if hit.kind == SearchKind::Photo {
                return (!gone.has(&hit.path)).then_some(hit);
            }
            let missing = in_dir(cat, &hit.collection);
            if missing.is_empty() {
                return Some(hit);
            }
            let shown = crate::library_cmds::shown_stacks(cat, &hit.collection).ok()?;
            if hit.kind == SearchKind::Stack {
                let stack = shown.iter().find(|g| g.uuid.is_some() && g.name.as_deref() == Some(hit.name.as_str()))?;
                hit.member = stack.frames.first().map(|f| f.filename.clone());
                let mut names: Vec<&String> = stack.frames.iter().map(|f| &f.filename).collect();
                names.sort_by_key(|n| n.to_lowercase().ends_with(".dng")); // stable: stack order, any DNG last
                hit.members = names.into_iter().take(storylight_catalog::HIT_MEMBERS).cloned().collect();
                if let Some(f) = hit.facts.as_mut() {
                    f.photos = stack.frames.len() as i64;
                }
            } else if let Some(f) = hit.facts.as_mut() {
                f.photos = shown.iter().map(|g| g.frames.len()).sum::<usize>() as i64;
                f.stacks = shown.iter().filter(|g| g.uuid.is_some()).count() as i64;
                f.cover = f.cover.take().filter(|c| !gone.has(c)).or_else(|| shown.first().and_then(|g| g.frames.first()).map(|x| x.path.clone()));
            }
            Some(hit)
        })
        .collect()
}

/// How many photos a folder with `rows` catalog rows is shown as holding: without the missing ones, a bracket counted once (#1113).
pub(crate) fn photos_shown(cat: &Catalog, dir: &str, rows: usize) -> usize {
    let gone = in_dir(cat, dir);
    let absent = if gone.is_empty() { 0 } else { cat.images_of(dir).unwrap_or_default().iter().filter(|i| gone.contains(&i.filename.to_lowercase())).count() };
    rows.saturating_sub(absent).saturating_sub(crate::library_cmds::folded_in(cat, dir))
}

/// Whether `path` is a file that has gone from a folder that is there.
pub(crate) fn is_gone_file(cat: &Catalog, path: &str) -> bool {
    !Path::new(path).exists() && pathkey::parent(&pathkey::canon(path)).is_some_and(|dir| !crate::reach::is_offline(cat, dir))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::sync::Arc;
    use storylight_ingest::MediaResource;

    /// A library root with one folder, `Trip`, of three made-up photos, known to the catalog and grouped once.
    fn shoot(tag: &str) -> (PathBuf, Arc<Catalog>, String) {
        let base = std::env::temp_dir().join(format!("sl-missing-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let trip = base.join("lib").join("Trip");
        std::fs::create_dir_all(&trip).unwrap();
        for (i, n) in ["a.jpg", "b.jpg", "c.jpg"].iter().enumerate() {
            image::RgbImage::from_fn(64, 48, |x, y| image::Rgb([(x * (i as u32 + 1)) as u8, (y * 3) as u8, 40 * i as u8])).save(trip.join(n)).unwrap();
        }
        let cat = Arc::new(Catalog::open_at(&base.join("c.slcat"), None).unwrap().0);
        let mut s = cat.settings();
        s.folders = Some(vec![MediaResource::at(pathkey::canon_keep_case(&base.join("lib").to_string_lossy()))]);
        cat.save_settings(&s).unwrap();
        let path = pathkey::canon_keep_case(&trip.to_string_lossy());
        cat.collection_add(&path, "Trip", "registered").unwrap();
        crate::library_cmds::scan_now(&cat, &path, None).unwrap();
        (base, cat, path)
    }

    fn move_out(path: &str, names: &[&str]) -> String {
        let scans = Path::new(path).join("Scans");
        std::fs::create_dir_all(&scans).unwrap();
        for n in names {
            std::fs::rename(Path::new(path).join(n), scans.join(n)).unwrap();
        }
        pathkey::canon_keep_case(&scans.to_string_lossy())
    }

    fn sync(cat: &Catalog) {
        let none = std::sync::atomic::AtomicBool::new(false);
        crate::commands::sync::sync_folders(cat, crate::commands::sync::sync_targets(&cat.settings()), &none, &mut |_, _| {}).unwrap();
    }

    fn shown(cat: &Catalog, path: &str) -> Vec<String> {
        let mut n: Vec<String> = crate::library_cmds::open_stacks(cat, path).unwrap().iter().flat_map(|g| g.frames.iter().map(|f| f.filename.to_lowercase())).collect();
        n.sort();
        n
    }

    #[test]
    fn photos_moved_to_a_subfolder_leave_the_old_collection_after_a_synchronize_and_keep_their_rows() {
        let (base, cat, path) = shoot("sync");
        let scans = move_out(&path, &["a.jpg", "b.jpg", "c.jpg"]);
        sync(&cat);
        assert!(shown(&cat, &path).is_empty(), "the old place shows none: {:?}", shown(&cat, &path));
        assert!(crate::library_cmds::collection_photos(&cat, &path).is_empty(), "nor in the Photos view");
        assert_eq!(photos_shown(&cat, &path, 3), 0, "nor in the agent's count");
        assert_eq!(crate::library_cmds::collection_photos(&cat, &scans).len(), 3, "the new place has them");
        assert_eq!(cat.images_of(&path).unwrap().len(), 3, "no row is deleted");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn opening_a_folder_leaves_out_what_has_gone_from_it_and_shows_it_again_when_it_is_back() {
        let (base, cat, path) = shoot("open");
        let scans = move_out(&path, &["b.jpg"]);
        let reply = crate::library_cmds::completed_stacking(&cat, &path).expect("nothing new to group");
        assert_eq!(reply.iter().map(|g| g.frames.len()).sum::<usize>(), 2);
        assert_eq!(shown(&cat, &path), ["a.jpg", "c.jpg"]);
        std::fs::rename(Path::new(&scans).join("b.jpg"), Path::new(&path).join("b.jpg")).unwrap();
        crate::library_cmds::scan_now(&cat, &path, None).unwrap();
        assert_eq!(shown(&cat, &path), ["a.jpg", "b.jpg", "c.jpg"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The 12-23 log: every file moved away, and the scan of the old place still answered with all of them.
    #[test]
    fn a_folder_emptied_outside_the_app_opens_with_no_groupings() {
        let (base, cat, path) = shoot("empty");
        move_out(&path, &["a.jpg", "b.jpg", "c.jpg"]);
        assert!(crate::library_cmds::completed_stacking(&cat, &path).expect("nothing to group").is_empty());
        assert!(shown(&cat, &path).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_unplugged_root_shows_all_its_photos_even_ones_noted_missing() {
        let (base, cat, path) = shoot("offline");
        move_out(&path, &["b.jpg"]);
        sync(&cat);
        assert_eq!(shown(&cat, &path), ["a.jpg", "c.jpg"]);
        std::fs::rename(base.join("lib"), base.join("unplugged")).unwrap();
        assert_eq!(shown(&cat, &path), ["a.jpg", "b.jpg", "c.jpg"]);
        sync(&cat);
        assert_eq!(shown(&cat, &path), ["a.jpg", "b.jpg", "c.jpg"], "a Synchronize with the drive out notes nothing");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn a_folder_that_cannot_be_listed_keeps_everything() {
        let (base, cat, path) = shoot("unlistable");
        move_out(&path, &["b.jpg"]);
        sync(&cat);
        std::fs::rename(&path, base.join("away")).unwrap();
        std::fs::write(&path, b"not a folder").unwrap(); // there, and read_dir fails
        assert!(list_media(&cat, &path).is_none());
        assert!(in_dir(&cat, &path).is_empty());
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Everything the person has in a folder: rows, edits, stacks.
    fn held(cat: &Catalog, path: &str) -> String {
        let images = cat.images_of(path).unwrap();
        let edits: Vec<_> = images.iter().map(|i| cat.develop_get(&i.path).unwrap()).collect();
        let stacks: Vec<_> = cat.stacks_of(path).unwrap().into_iter().map(|s| (s.uuid, s.name, s.files, s.draft)).collect();
        format!("{images:?} {edits:?} {stacks:?}")
    }

    /// Tech Lead's condition on the two catalog writes: they change the folder's own record and nothing else.
    #[test]
    fn noting_and_forgetting_what_is_missing_changes_no_row_edit_or_stack() {
        let (base, cat, path) = shoot("writes");
        let all: Vec<String> = ["a.jpg", "b.jpg", "c.jpg"].map(String::from).to_vec();
        crate::commands::stack::update_named(&cat, "m1", &path, None, Some(&all), storylight_catalog::Actor::User, None).unwrap();
        cat.develop_set(&format!("{path}/b.jpg"), "{\"exposure\":1.0}").unwrap();
        let before = held(&cat, &path);
        let history = cat.history_list(crate::commands::history::LIBRARY, 50).unwrap().len();
        cat.note_listing(&path, ["a.jpg"]).unwrap();
        assert_eq!(cat.missing_in(&path).len(), 2);
        assert_eq!(held(&cat, &path), before);
        cat.forget_missing(&path).unwrap();
        assert!(cat.missing_in(&path).is_empty());
        assert_eq!(held(&cat, &path), before);
        assert_eq!(cat.history_list(crate::commands::history::LIBRARY, 50).unwrap().len(), history, "nothing to undo");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Code Reviewer's and Tech Lead's condition: undo and redo never touch the record.
    #[test]
    fn undo_and_redo_leave_what_is_missing_as_noted() {
        let (base, cat, path) = shoot("undo");
        let two: Vec<String> = ["a.jpg", "c.jpg"].map(String::from).to_vec();
        crate::commands::stack::update_named(&cat, "m1", &path, None, Some(&two), storylight_catalog::Actor::User, None).unwrap();
        cat.note_listing(&path, ["a.jpg", "c.jpg"]).unwrap();
        let noted = cat.missing_in(&path);
        for redo in [false, true] {
            let name = if redo { crate::commands::history::REDO } else { crate::commands::history::UNDO };
            let reply = crate::commands::history::handle(&cat, &storylight_bus::Message::backend(name, serde_json::json!({ "scope": "library" })), redo).unwrap();
            assert_eq!(reply["status"], "applied", "{reply}");
            assert_eq!(cat.missing_in(&path), noted);
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The other places a photo is listed or counted: the palette's hits and tiles, and a collection's tile.
    #[test]
    fn search_and_the_collection_tile_leave_out_what_has_gone() {
        let (base, cat, path) = shoot("search");
        move_out(&path, &["b.jpg"]);
        sync(&cat);
        let hits = search_hits(&cat, cat.search("jpg", 50).unwrap());
        assert!(!hits.iter().any(|h| h.path.to_lowercase().ends_with("/trip/b.jpg")), "{hits:?}");
        assert!(hits.iter().any(|h| h.path.to_lowercase().ends_with("/trip/a.jpg")), "{hits:?}");
        let collection = search_hits(&cat, cat.search("Trip", 50).unwrap()).into_iter().find(|h| h.kind == storylight_catalog::SearchKind::Collection).expect("the collection");
        assert_eq!(collection.facts.expect("its tile's facts").photos, 2);
        assert_eq!(crate::reach::describe_from_catalog(&cat, &path, "Trip", None, crate::reach::State::Online).count, 2);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #1186: a stack hit names at most four of its photos for its square, in stack order with a DNG last, and none that has gone.
    #[test]
    fn a_stack_hit_names_the_photos_its_square_is_drawn_from() {
        let (base, cat, path) = shoot("members");
        for n in ["d.jpg", "e.jpg", "0.dng"] {
            std::fs::copy(Path::new(&path).join("a.jpg"), Path::new(&path).join(n)).unwrap();
        }
        crate::library_cmds::scan_now(&cat, &path, None).unwrap();
        let all: Vec<String> = ["0.dng", "a.jpg", "b.jpg", "c.jpg", "d.jpg", "e.jpg"].map(String::from).to_vec();
        crate::commands::stack::update_named(&cat, "m1", &path, None, Some(&all), storylight_catalog::Actor::User, Some(("k1", Some("golden hour")))).unwrap();
        let members = |cat: &Catalog| {
            let hit = search_hits(cat, cat.search("golden", 10).unwrap()).into_iter().find(|h| h.kind == storylight_catalog::SearchKind::Stack).expect("the stack");
            hit.members.iter().map(|m| m.to_lowercase()).collect::<Vec<_>>()
        };
        assert_eq!(members(&cat), ["a.jpg", "b.jpg", "c.jpg", "d.jpg"]);
        move_out(&path, &["b.jpg"]);
        sync(&cat);
        assert_eq!(members(&cat), ["a.jpg", "c.jpg", "d.jpg", "e.jpg"]);
        let _ = std::fs::remove_dir_all(&base);
    }

    /// The page sends the frames it shows; a member it does not show stays in the stored stack.
    #[test]
    fn an_edit_of_a_stack_with_a_hidden_member_keeps_it_in_the_stored_stack() {
        let (base, cat, path) = shoot("edit");
        let all: Vec<String> = ["a.jpg", "b.jpg", "c.jpg"].map(String::from).to_vec();
        let uuid = crate::commands::stack::update_named(&cat, "m1", &path, None, Some(&all), storylight_catalog::Actor::User, None).unwrap().unwrap();
        move_out(&path, &["b.jpg"]);
        sync(&cat);
        // the person takes c out of the stack: the page sends the one frame it still shows in it
        crate::commands::stack::update_named(&cat, "m2", &path, Some(&uuid), Some(&["a.jpg".to_string()]), storylight_catalog::Actor::User, None).unwrap();
        let mut files = cat.stacks_of(&path).unwrap().into_iter().find(|s| s.uuid == uuid).unwrap().files;
        files.sort();
        assert_eq!(files, ["a.jpg", "b.jpg"]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
