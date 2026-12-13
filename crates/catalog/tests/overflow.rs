//! #870 slice 1: the read-in-place Overflow places. A temp-dir pair stands in for E: (the library) and M: (Overflow); nothing here touches a drive.

use std::path::Path;
use storylight_catalog::{Actor, Catalog, SeqId};
use storylight_ingest::{OverflowRoot, Settings};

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
fn the_walk_skips_the_excluded_and_duplicate_years_and_is_born_sensitive_under_nudes_etc() {
    let (base, cat, lib, m) = setup("walk");
    for y in ["2025", "2026"] {
        put(&lib.join(y), "e.cr3");
    }
    put(&m.join("2024").join("Trip"), "a.cr3");
    put(&m.join("2025"), "dup.cr3"); // E has 2025 too: an E/M duplicate
    put(&m.join("2026"), "left.cr3"); // named in exclude
    put(&m.join("1999"), "b.cr3");
    put(&m.join("Nudes Etc"), "n.cr3");
    put(&m.join("Nudes Etc").join("sub"), "n2.cr3");
    put(&m.join(".storylight-deleted").join("1000"), "held.cr3"); // the holding folder: a dot folder, never walked
    let o = OverflowRoot {
        path: m.to_string_lossy().into_owned(),
        name: "Overflow".into(),
        read_only: true,
        exclude: vec![m.join("2026").to_string_lossy().into_owned()],
        sensitive: vec![m.join("Nudes Etc").to_string_lossy().into_owned()],
    };
    let s = Settings { library_root: lib.to_string_lossy().into_owned(), overflow: vec![o.clone()], ..Settings::default() };
    cat.save_settings(&s).unwrap();
    let rules = storylight_catalog::walk_rules_for(&s, &o);
    let added = cat.walk_register_with(&m, true, true, &|| false, &rules).unwrap();
    let mut names: Vec<String> = added.iter().map(|p| last(p)).collect();
    names.sort();
    assert_eq!(names, vec!["1999", "Nudes Etc", "Trip", "sub"], "2025 (E has it), 2026 (excluded) and the holding folder are not registered: {added:?}");
    let mut sensitive: Vec<String> = cat
        .collections_with_ids()
        .unwrap()
        .into_iter()
        .filter(|(_, p, _)| cat.collection_privacy(p).map(|x| x.sensitive).unwrap_or(false))
        .map(|(_, p, _)| last(&p))
        .collect();
    sensitive.sort();
    assert_eq!(sensitive, vec!["Nudes Etc", "sub"], "Nudes Etc and everything under it was registered Sensitive, nothing else");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn an_overflow_photos_flags_never_write_a_sidecar_and_stay_dirty_while_the_librarys_do() {
    let (base, cat, lib, m) = setup("sidecar");
    let s = Settings {
        library_root: lib.to_string_lossy().into_owned(),
        overflow: vec![OverflowRoot { path: m.to_string_lossy().into_owned(), name: "Overflow".into(), read_only: true, ..Default::default() }],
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

#[test]
fn the_breadcrumb_keeps_the_overflow_places_and_the_librarys_file_is_unchanged() {
    let (base, cat, lib, m) = setup("crumb");
    let o = OverflowRoot {
        path: m.to_string_lossy().into_owned(),
        name: "Overflow".into(),
        read_only: true,
        exclude: vec![m.join("2026").to_string_lossy().into_owned()],
        sensitive: vec![m.join("Nudes Etc").to_string_lossy().into_owned()],
    };
    cat.save_settings(&Settings { library_root: lib.to_string_lossy().into_owned(), overflow: vec![o.clone()], ..Settings::default() }).unwrap();
    let file = base.join("overflow-roots.json");
    assert!(file.is_file(), "written beside the catalog");
    let back: Vec<OverflowRoot> = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
    assert_eq!(back, vec![OverflowRoot { name: "media".into(), ..o }], "the place is named by its folder (#896), the folder's own name");
    assert_eq!(std::fs::read_to_string(base.join("library-root.txt")).unwrap().trim(), lib.to_string_lossy(), "the library's file is unchanged: one line");
    cat.save_settings(&Settings { library_root: lib.to_string_lossy().into_owned(), ..Settings::default() }).unwrap();
    assert!(!file.exists(), "with no Overflow place the file goes");
    let _ = std::fs::remove_dir_all(&base);
}

#[test]
fn the_startup_prune_tests_a_folder_below_the_root_it_is_in() {
    let (base, cat, lib, _m) = setup("prune");
    // a root that itself sits under an underscore folder is the user's choice: only what is BELOW the root counts
    let o = base.join("M2").join("_overflow").join("media");
    std::fs::create_dir_all(&o).unwrap();
    let canon = |p: std::path::PathBuf| p.to_string_lossy().replace('\\', "/");
    cat.save_settings(&Settings {
        library_root: lib.to_string_lossy().into_owned(),
        overflow: vec![OverflowRoot { path: o.to_string_lossy().into_owned(), name: "Overflow".into(), read_only: true, ..Default::default() }],
        ..Settings::default()
    })
    .unwrap();
    cat.collection_add(&canon(o.join("1999")), "1999", "registered").unwrap();
    cat.collection_add(&canon(o.join("_scratch")), "scratch", "registered").unwrap();
    let removed = cat.prune_excluded_collections().unwrap();
    assert_eq!(removed, vec!["scratch".to_string()], "the underscore folder BELOW the root goes, the root's own underscore does not count");
    let _ = std::fs::remove_dir_all(&base);
}
