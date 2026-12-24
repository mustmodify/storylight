//! Whether a collection can be reached right now (#870 slice 3, "offline").
//!
//! Three states: ONLINE (the folder is there), OFFLINE (the collection sits in a root whose drive is not there: an unplugged M:), MISSING (its root is
//! there, or it has none, and the folder is not). Only missing is "Not found on disk". An offline collection keeps everything the catalog holds
//! (name, count, dates, cover, stacks, flags, edits, thumbnails) and nothing is marked missing or deleted; it comes back by itself when the drive does.
//!
//! The root's own presence is asked ONCE per root per [`Reach`] (one `is_dir` for the whole answer, not one per folder: a dead drive can make each
//! ask slow). And a collection in an Overflow root is never LISTED here, online or not: its tile is built from the catalog (the survey's B3: with
//! 58,000 photos, listing and stat-ing every folder on each Library open is the one real cost of the change).

use std::collections::HashMap;
use std::path::Path;

use storylight_catalog::{media_resource_of, Catalog};
use storylight_ingest as ing;
use storylight_library as lib;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Online,
    Offline,
    Missing,
}

pub struct Reach {
    settings: ing::Settings,
    roots: HashMap<String, bool>,
}

impl Reach {
    pub fn new(cat: &Catalog) -> Self {
        Self { settings: cat.settings(), roots: HashMap::new() }
    }

    /// The state of the collection at `path`. Its root is asked once; its own folder is one `is_dir` (a stat, not a listing).
    pub fn state(&mut self, path: &str) -> State {
        match media_resource_of(&self.settings, path) {
            Some(r) => {
                let on = *self.roots.entry(ing::pathkey::canon(&r.path)).or_insert_with(|| Path::new(&r.path).is_dir());
                if !on {
                    State::Offline
                } else if Path::new(path).is_dir() {
                    State::Online
                } else {
                    State::Missing
                }
            }
            None => {
                if Path::new(path).is_dir() {
                    State::Online
                } else {
                    State::Missing
                }
            }
        }
    }

    /// Is this collection answered from the catalog, not from its folder: in an Overflow root (never listed), or in any root that is offline?
    pub fn from_catalog(&mut self, path: &str) -> bool {
        media_resource_of(&self.settings, path).is_some_and(|r| r.read_only) || self.state(path) == State::Offline
    }
}

impl Reach {
    /// Is this collection inside an Overflow place (the Library page's "Overflow" place, #884)? Settings only, no disk.
    pub fn is_read_only(&self, path: &str) -> bool {
        media_resource_of(&self.settings, path).is_some_and(|r| r.read_only)
    }

    /// The listed folder that holds this collection, as the settings spell it (the Library page's place, #896); empty for a collection in none.
    pub fn place_of(&self, path: &str) -> String {
        media_resource_of(&self.settings, path).map(|r| r.path).unwrap_or_default()
    }
}

/// One listed folder and whether it is there now (Settings > Organize > Folders shows Online or Offline, #884, #896). One `is_dir` each.
#[derive(serde::Serialize, Clone, Debug, PartialEq, Eq)]
pub struct PlaceState {
    pub path: String,
    pub online: bool,
    /// Imports go into this folder (it holds the import destination): the others are read in place (#896).
    pub writable: bool,
}

/// Each listed folder (#896), in the list's order: whether it is there now, and whether it is the one imports go into. An unplugged drive reads offline.
pub fn folder_states(settings: &ing::Settings) -> Vec<PlaceState> {
    let lib = ing::pathkey::canon(settings.default_import_path());
    settings
        .folders
        .iter()
        .flatten()
        .map(|o| PlaceState { path: o.path.clone(), online: !o.path.trim().is_empty() && Path::new(o.path.trim()).is_dir(), writable: !lib.is_empty() && ing::pathkey::canon(&o.path) == lib })
        .collect()
}

/// Is the collection at `path` offline right now? For the code that would otherwise scan a folder that is not there.
pub fn is_offline(cat: &Catalog, path: &str) -> bool {
    Reach::new(cat).state(path) == State::Offline
}

fn fmt_local(ts: i64) -> String {
    use chrono::{DateTime, Local};
    DateTime::from_timestamp(ts, 0).map(|t| t.with_timezone(&Local).naive_local().format("%Y-%m-%d %H:%M:%S").to_string()).unwrap_or_default()
}

/// The collection as the catalog knows it: how many photos it has stored, their capture range, the pinned cover or its earliest photo. No folder is
/// read. Bytes are not known this way (0). `present` is "can be opened": true for an offline collection too (only missing is refused).
pub fn describe_from_catalog(cat: &Catalog, path: &str, name: &str, cover: Option<&str>, state: State) -> lib::Collection {
    let s = cat.photo_summary_in(path).unwrap_or_default();
    let (start, end) = match s.captured {
        Some((lo, hi)) => (fmt_local(lo), fmt_local(hi)),
        None => (String::new(), String::new()),
    };
    let place = storylight_ingest::place::Place::folder_text(path);
    lib::Collection {
        present: state != State::Missing,
        offline: state == State::Offline,
        path: path.to_string(),
        shown: place.as_ref().map(|p| p.shown.clone()).unwrap_or_else(|| path.to_string()),
        leaf: place.map(|p| p.leaf).unwrap_or_else(|| path.to_string()),
        name: name.to_string(),
        count: crate::missing::photos_shown(cat, path, s.photos), // a bracket is one photo (#1113); what has gone is not counted (#1157)
        unread: s.photos == 0,
        total_bytes: 0,
        start,
        end,
        cover: cover.map(String::from).or_else(|| {
            if crate::missing::in_dir(cat, path).is_empty() {
                cat.first_photo_in(path).ok().flatten()
            } else {
                crate::library_cmds::collection_photos(cat, path).into_iter().next().map(|p| p.0)
            }
        }),
    }
}

/// One collection described the right way for where it is: from its folder when it is online in the library (or in no root), from the catalog when
/// it is in an Overflow root or its root is offline.
pub fn describe(cat: &Catalog, reach: &mut Reach, path: &str, name: &str, cover: Option<&str>) -> lib::Collection {
    if reach.from_catalog(path) {
        let st = reach.state(path);
        describe_from_catalog(cat, path, name, cover, st)
    } else {
        let files = lib::media_listing(path);
        let mut c = lib::describe_collection_from(path, name, cover, &files);
        c.count -= crate::library_cmds::folded_among(&crate::library_cmds::units_stored(cat, path).unwrap_or_default(), &files); // #1113
        c
    }
}

/// [`lib::collections_from_registry`] with [`describe`]: the registry's entries once each, newest first.
pub fn collections_described(cat: &Catalog, entries: &[(String, String, Option<String>)]) -> Vec<lib::Collection> {
    let mut reach = Reach::new(cat);
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut out: Vec<lib::Collection> = Vec::new();
    for (path, name, cover) in entries {
        if seen.insert(path.to_ascii_lowercase()) {
            out.push(describe(cat, &mut reach, path, name, cover.as_deref()));
        }
    }
    out.sort_by(|a, b| b.start.cmp(&a.start));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use storylight_ingest::MediaResource;

    fn put(dir: &Path, name: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(dir.join(name), b"raw").unwrap();
    }

    /// A temp-dir pair stands in for E: and M: (nothing here touches a drive): the library, an Overflow root, and a catalog that knows both.
    fn world(name: &str) -> (std::path::PathBuf, Catalog, std::path::PathBuf, std::path::PathBuf) {
        let base = std::env::temp_dir().join(format!("sl-reach-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let (lib_dir, m) = (base.join("E"), base.join("M").join("media"));
        std::fs::create_dir_all(&lib_dir).unwrap();
        std::fs::create_dir_all(&m).unwrap();
        let cat = Catalog::open_at(&base.join("c.slcat"), None).unwrap().0;
        let mut s = cat.settings();
        s.folders = Some(vec![MediaResource::at(ing::pathkey::canon_keep_case(&lib_dir.to_string_lossy()))]);
        s.folders.get_or_insert_with(Vec::new).push(MediaResource::read_only_at(ing::pathkey::canon_keep_case(&m.to_string_lossy())));
        cat.save_settings(&s).unwrap();
        (base, cat, lib_dir, m)
    }

    fn register(cat: &Catalog, dir: &Path, files: &[&str]) -> String {
        let p = ing::pathkey::canon_keep_case(&dir.to_string_lossy());
        cat.collection_add(&p, &ing::pathkey::display_name(&p), "registered").unwrap();
        for f in files {
            cat.set_flag(&storylight_ingest::location::File::parse(&format!("{p}/{f}")).unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();
        }
        p
    }

    #[test]
    fn a_root_that_is_not_there_makes_its_collections_offline_and_a_missing_folder_in_a_present_root_is_missing() {
        let (base, cat, lib_dir, m) = world("states");
        put(&m.join("1999"), "a.cr3");
        put(&lib_dir.join("2026"), "b.cr3");
        let (on_m, on_e) = (ing::pathkey::canon_keep_case(&m.join("1999").to_string_lossy()), ing::pathkey::canon_keep_case(&lib_dir.join("2026").to_string_lossy()));
        let gone = ing::pathkey::canon_keep_case(&m.join("deleted-folder").to_string_lossy());
        let mut r = Reach::new(&cat);
        assert_eq!((r.state(&on_m), r.state(&on_e), r.state(&gone)), (State::Online, State::Online, State::Missing), "M is plugged in: a folder that is not there is missing");
        std::fs::remove_dir_all(base.join("M")).unwrap(); // unplug M
        let mut r = Reach::new(&cat);
        assert_eq!((r.state(&on_m), r.state(&gone), r.state(&on_e)), (State::Offline, State::Offline, State::Online), "every collection of the unplugged root is offline, none missing");
        assert!(is_offline(&cat, &on_m) && !is_offline(&cat, &on_e));
        assert_eq!(Reach::new(&cat).state("D:/not/in/any/root"), State::Missing, "a folder in no root is missing as before");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_offline_collection_keeps_its_name_count_dates_and_cover_from_the_catalog_and_is_never_listed() {
        let (base, cat, _lib, m) = world("tile");
        let dir = m.join("1999").join("Trip");
        put(&dir, "a.cr3"); // on disk now; gone with the drive below
        let p = register(&cat, &dir, &["a.cr3", "b.cr3", "c.cr3"]);
        std::fs::remove_dir_all(base.join("M")).unwrap();
        let tiles = collections_described(&cat, &[(p.clone(), "Trip".into(), None)]);
        let t = &tiles[0];
        assert_eq!((t.name.as_str(), t.count, t.present, t.offline), ("Trip", 3, true, true), "kept from the catalog, can be opened, says offline: {t:?}");
        assert!(t.cover.is_some(), "the earliest stored photo is the cover");
        let pinned = describe(&cat, &mut Reach::new(&cat), &p, "Trip", Some("M:/pinned.cr3"));
        assert_eq!(pinned.cover.as_deref(), Some("M:/pinned.cr3"), "a pinned cover wins");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn an_overflow_collection_is_answered_from_the_catalog_even_while_it_is_plugged_in() {
        let (base, cat, lib_dir, m) = world("online");
        let dir = m.join("2001").join("Day");
        for f in ["x.cr3", "y.cr3", "z.cr3", "w.cr3"] {
            put(&dir, f); // four files on disk
        }
        let p = register(&cat, &dir, &["x.cr3"]); // the catalog has read ONE of them
        let t = describe(&cat, &mut Reach::new(&cat), &p, "Day", None);
        assert_eq!((t.count, t.present, t.offline), (1, true, false), "the count is the catalog's, so the folder was not listed");
        let lib_coll = lib_dir.join("2026").join("S");
        put(&lib_coll, "a.cr3");
        let lp = ing::pathkey::canon_keep_case(&lib_coll.to_string_lossy());
        cat.collection_add(&lp, "S", "registered").unwrap();
        assert_eq!(describe(&cat, &mut Reach::new(&cat), &lp, "S", None).count, 1, "a library collection is still read from its folder");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// #59: a collection answered from the catalog that the catalog holds no photo of (an Overflow folder that was only registered, never opened) is
    /// marked unread, so the screen says "not read yet" instead of "0 photos"; one with photos is not, and one described from its folder never is.
    #[test]
    fn a_catalog_answered_collection_with_no_photo_recorded_is_unread() {
        let (base, cat, lib_dir, m) = world("unread");
        let (never, opened) = (m.join("2001").join("Never"), m.join("2001").join("Opened"));
        put(&never, "a.cr3");
        put(&opened, "b.cr3");
        let never_p = register(&cat, &never, &[]); // registered by "Read Overflow now": folder listings only
        let opened_p = register(&cat, &opened, &["b.cr3"]); // opened once: the catalog has a photo of it
        let t = describe(&cat, &mut Reach::new(&cat), &never_p, "Never", None);
        assert!(t.unread && t.count == 0, "never opened: not known, not empty: {t:?}");
        let o = describe(&cat, &mut Reach::new(&cat), &opened_p, "Opened", None);
        assert!(!o.unread && o.count == 1, "opened: its photos are the catalog's: {o:?}");
        // an offline root too: the tile is the catalog's, and a never-opened one is unread
        std::fs::remove_dir_all(base.join("M")).unwrap();
        assert!(describe(&cat, &mut Reach::new(&cat), &never_p, "Never", None).unread, "offline and never read");
        // a library folder is described from the folder: it has files, it is never marked
        let lib_coll = lib_dir.join("2026").join("S");
        put(&lib_coll, "a.cr3");
        let lp = ing::pathkey::canon_keep_case(&lib_coll.to_string_lossy());
        cat.collection_add(&lp, "S", "registered").unwrap();
        let l = describe(&cat, &mut Reach::new(&cat), &lp, "S", None);
        assert!(!l.unread && l.count == 1, "{l:?}");
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn the_overflow_flag_and_the_place_states_follow_the_settings_and_the_drive() {
        let (base, cat, lib_dir, m) = world("places");
        let (ov, lp) = (m.join("1999"), lib_dir.join("2026"));
        put(&ov, "a.cr3");
        put(&lp, "b.cr3");
        let (ov, lp) = (ing::pathkey::canon_keep_case(&ov.to_string_lossy()), ing::pathkey::canon_keep_case(&lp.to_string_lossy()));
        let r = Reach::new(&cat);
        assert!(r.is_read_only(&ov) && !r.is_read_only(&lp), "only a collection inside an Overflow place is Overflow");
        let s = cat.settings();
        let st = folder_states(&s);
        assert_eq!((st.len(), st[0].online, st[0].writable, st[1].online, st[1].writable), (2, true, true, true, false), "plugged in: the library folder first, the one imports go into: {st:?}");
        std::fs::remove_dir_all(base.join("M")).unwrap();
        assert!(!folder_states(&s)[1].online && folder_states(&s)[0].online, "unplugged: offline, and still listed");
        let mut blank = s.clone();
        blank.folders.as_mut().unwrap()[1].path = "  ".into();
        assert!(!folder_states(&blank)[1].online, "an empty path is not online");
        let _ = std::fs::remove_dir_all(&base);
    }
}
