//! #870 slice 1: the read-in-place Overflow places. A temp-dir pair stands in for E: (the library) and M: (Overflow); nothing here touches a drive.

use std::path::Path;
use storylight_catalog::{Actor, Catalog, SeqId};
use storylight_ingest::{MediaResource, Settings};

fn setup(name: &str) -> (std::path::PathBuf, Catalog, std::path::PathBuf, std::path::PathBuf) {
    let base = std::env::temp_dir().join(format!("sl-overflow-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (lib, m) = (base.join("E"), base.join("M").join("media"));
    std::fs::create_dir_all(&lib).unwrap();
    std::fs::create_dir_all(&m).unwrap();
    let (cat, _) = Catalog::open_at(&base.join("c.slcat"), None).unwrap();
    (base, cat, lib, m)
}

fn put(dir: &Path, name: &str) {
    std::fs::create_dir_all(dir).unwrap();
    std::fs::write(dir.join(name), b"raw").unwrap();
}

struct Quiet;
impl storylight_catalog::writer::DrainSink for Quiet {
    fn warn(&self, _: &str) {}
    fn unwritable(&self, _: usize, _: &[String]) {}
}

fn last(p: &str) -> String {
    p.rsplit('/').next().unwrap().to_string()
}

#[test]
fn the_walk_skips_the_excluded_and_duplicate_years_and_is_born_sensitive_under_a_hidden_folder() {
    let (base, cat, lib, m) = setup("walk");
    for y in ["2025", "2026"] {
        put(&lib.join(y), "e.cr3");
    }
    put(&m.join("2024").join("Trip"), "a.cr3");
    put(&m.join("2025"), "dup.cr3"); // E has 2025 too: an E/M duplicate
    put(&m.join("2026"), "left.cr3"); // named in exclude
    put(&m.join("1999"), "b.cr3");
    put(&m.join("Private"), "n.cr3");
    put(&m.join("Private").join("sub"), "n2.cr3");
    put(&m.join(".storylight-deleted").join("1000"), "held.cr3"); // the holding folder: a dot folder, never walked
    let o = MediaResource {
        path: m.to_string_lossy().into_owned(),
        name: "Overflow".into(),
        read_only: true,
        exclude: vec![m.join("2026").to_string_lossy().into_owned()],
        sensitive: vec![m.join("Private").to_string_lossy().into_owned()],
        ..Default::default()
    };
    let s = Settings { folders: Some(vec![MediaResource::at(lib.to_string_lossy()), o.clone()]), ..Settings::default() };
    cat.save_settings(&s).unwrap();
    let rules = storylight_catalog::walk_rules_for(&s, &o);
    let added = cat.walk_register_with(&m, true, true, &|| false, &rules).unwrap();
    let mut names: Vec<String> = added.iter().map(|p| last(p)).collect();
    names.sort();
    assert_eq!(names, vec!["1999", "Private", "Trip", "sub"], "2025 (E has it), 2026 (excluded) and the holding folder are not registered: {added:?}");
    let mut sensitive: Vec<String> = cat
        .collections_with_ids()
        .unwrap()
        .into_iter()
        .filter(|(_, p, _)| cat.collection_privacy(p).map(|x| x.sensitive).unwrap_or(false))
        .map(|(_, p, _)| last(&p))
        .collect();
    sensitive.sort();
    assert_eq!(sensitive, vec!["Private", "sub"], "Private and everything under it was registered Sensitive, nothing else");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn an_overflow_photos_flags_never_write_a_sidecar_and_stay_dirty_while_the_librarys_do() {
    let (base, cat, lib, m) = setup("sidecar");
    let s = Settings {
        folders: Some(vec![MediaResource::at(lib.to_string_lossy()), MediaResource::read_only_at(m.to_string_lossy())]),
        ..Settings::default()
    };
    cat.save_settings(&s).unwrap();
    put(&lib.join("s"), "l.CR3");
    put(&m.join("t"), "o.CR3");
    for p in [lib.join("s").join("l.CR3"), m.join("t").join("o.CR3")] {
        cat.set_flag(&storylight_ingest::location::File::parse(&p.to_string_lossy()).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    }
    let n = storylight_catalog::writer::drain_shared(&cat, None, &Quiet);
    assert_eq!(n, 1, "one sidecar written: the library's");
    assert!(storylight_catalog::xmp::sidecar_path(&lib.join("s").join("l.CR3")).is_file());
    assert!(!storylight_catalog::xmp::sidecar_path(&m.join("t").join("o.CR3")).exists(), "nothing is written beside an Overflow photo");
    assert_eq!(cat.sidecar_dirty().unwrap().len(), 1, "its row stays dirty, so a later 'write them' drains it");
    let _ = std::fs::remove_dir_all(&base);
}

/// #1137: one file beside the catalog holds the whole list, for a rebuild. It is written when the list is empty too, so an old list cannot come back.
#[test]
fn the_breadcrumb_holds_the_whole_list_and_is_written_when_it_is_empty() {
    let (base, cat, lib, m) = setup("crumb");
    let o = MediaResource { exclude: vec![m.join("2026").to_string_lossy().into_owned()], ..MediaResource::read_only_at(m.to_string_lossy()) };
    cat.save_settings(&Settings { folders: Some(vec![MediaResource::at(lib.to_string_lossy()), o]), ..Settings::default() }).unwrap();
    let read = || serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(base.join("media-resources.json")).unwrap()).unwrap();
    assert_eq!(read()["folders"].as_array().unwrap().len(), 2);
    assert_eq!(read()["import_destination"], serde_json::json!(lib.to_string_lossy()));
    assert!(!base.join("media-resources.json.tmp").exists(), "no temp file is left behind");
    cat.save_settings(&Settings::default()).unwrap();
    assert_eq!(read()["folders"], serde_json::json!([]));
    let _ = std::fs::remove_dir_all(&base);
}

/// A damaged catalog gets the whole list back: from the new file; from the two files of an older build only when the new one is not there; and an
/// EMPTY new file beats a stale old one.
#[test]
fn a_rebuild_takes_the_new_breadcrumb_and_only_without_it_the_old_two() {
    let damaged = |tag: &str, new: Option<&str>| {
        let (base, cat, lib, m) = setup(tag);
        drop(cat);
        std::fs::write(base.join("library-root.txt"), lib.to_string_lossy().as_bytes()).unwrap();
        std::fs::write(base.join("overflow-roots.json"), serde_json::to_string(&[MediaResource::read_only_at(m.to_string_lossy())]).unwrap()).unwrap();
        let _ = std::fs::remove_file(base.join("media-resources.json"));
        if let Some(n) = new {
            std::fs::write(base.join("media-resources.json"), n.replace("LIB", &lib.to_string_lossy().replace('\\', "/"))).unwrap();
        }
        for ext in ["slcat-wal", "slcat-shm"] {
            let _ = std::fs::remove_file(base.join(format!("c.{ext}")));
        }
        std::fs::write(base.join("c.slcat"), b"not a database, at all").unwrap();
        let (cat, _) = Catalog::open_at(&base.join("c.slcat"), None).unwrap();
        let folders = cat.settings().list().iter().map(|f| (f.name.clone(), f.read_only)).collect::<Vec<_>>();
        drop(cat);
        let _ = std::fs::remove_dir_all(&base);
        folders
    };
    let f = |n: &str, ro: bool| (n.to_string(), ro);
    let new = r#"{"folders":[{"path":"LIB","name":"Kept"},{"path":"F:/more","name":"More"}],"import_destination":"LIB"}"#;
    assert_eq!(damaged("rebuild-new", Some(new)), [f("Kept", false), f("More", false)]);
    assert_eq!(damaged("rebuild-old", None), [f("E", false), f("media", true)]);
    assert_eq!(damaged("rebuild-empty", Some(r#"{"folders":[]}"#)), [] as [(String, bool); 0]);
}

#[test]
fn the_startup_prune_tests_a_folder_below_the_root_it_is_in() {
    let (base, cat, lib, _m) = setup("prune");
    // a root that itself sits under an underscore folder is the user's choice: only what is BELOW the root counts
    let o = base.join("M2").join("_overflow").join("media");
    std::fs::create_dir_all(&o).unwrap();
    let canon = |p: std::path::PathBuf| p.to_string_lossy().replace('\\', "/");
    cat.save_settings(&Settings {
        folders: Some(vec![MediaResource::at(lib.to_string_lossy()), MediaResource::read_only_at(o.to_string_lossy())]),
        ..Settings::default()
    })
    .unwrap();
    cat.collection_add(&canon(o.join("1999")), "1999", "registered").unwrap();
    cat.collection_add(&canon(o.join("_scratch")), "scratch", "registered").unwrap();
    let removed = cat.prune_excluded_collections().unwrap();
    assert_eq!(removed, vec!["scratch".to_string()], "the underscore folder BELOW the root goes, the root's own underscore does not count");
    let _ = std::fs::remove_dir_all(&base);
}
