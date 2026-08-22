//! Persisted piles (#62): draft piles are stored rows, read back without
//! re-clustering, and edited by membership patch. Frames dropped from every
//! pile become "unpiled" rather than lost.

use storylight_catalog::{Catalog, LoadedImage, NewDraftPile};

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-piles-test-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("catalog.slcat")
}

fn files(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn draft_piles_persist_and_read_back() {
    let (cat, _) = Catalog::open_at(&tmp("persist"), None, None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();

    cat.replace_draft_piles(
        coll,
        &[
            NewDraftPile { name: None, files: files(&["a.cr3", "b.cr3", "c.cr3"]) },
            NewDraftPile { name: None, files: files(&["d.cr3", "e.cr3"]) },
        ],
    )
    .unwrap();

    let piles = cat.piles_of(coll).unwrap();
    assert_eq!(piles.len(), 2);
    assert!(piles.iter().all(|p| p.draft));
    assert_eq!(piles[0].files, files(&["a.cr3", "b.cr3", "c.cr3"]));
    assert_eq!(piles[1].files, files(&["d.cr3", "e.cr3"]));
}

#[test]
fn update_pile_images_replaces_deletes_and_unpiles() {
    let (cat, _) = Catalog::open_at(&tmp("update"), None, None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();
    cat.replace_draft_piles(
        coll,
        &[
            NewDraftPile { name: None, files: files(&["a.cr3", "b.cr3", "c.cr3"]) },
            NewDraftPile { name: None, files: files(&["d.cr3", "e.cr3"]) },
        ],
    )
    .unwrap();
    let before = cat.piles_of(coll).unwrap();
    let (x, y) = (before[0].uuid.clone(), before[1].uuid.clone());

    // Pile X: keep b,c, pull in e (moved from Y), drop a. Delete pile Y.
    cat.update_pile_images(&[
        (x.clone(), Some(files(&["b.cr3", "c.cr3", "e.cr3"]))),
        (y.clone(), None),
    ])
    .unwrap();

    let after = cat.piles_of(coll).unwrap();
    assert_eq!(after.len(), 1, "Y was deleted");
    assert_eq!(after[0].uuid, x);
    assert_eq!(after[0].files, files(&["b.cr3", "c.cr3", "e.cr3"]));

    // a.cr3 (dropped from X) and d.cr3 (was in deleted Y) are now unpiled:
    // in no pile at all, but nothing claims they were deleted from the catalog.
    let piled: Vec<&String> = after.iter().flat_map(|p| &p.files).collect();
    assert!(!piled.contains(&&"a.cr3".to_string()));
    assert!(!piled.contains(&&"d.cr3".to_string()));
}

#[test]
fn load_stores_capture_time_incrementally_without_touching_flags() {
    let (cat, _) = Catalog::open_at(&tmp("load"), None, None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();

    // A frame flagged before it was ever loaded.
    cat.set_flag("e:/photography/shoot/a.cr3", 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();

    cat.load_images(&[
        LoadedImage { path: "e:/photography/shoot/a.cr3".into(), captured_at: Some(1_700_000_000) },
        LoadedImage { path: "e:/photography/shoot/b.cr3".into(), captured_at: Some(1_700_000_060) },
    ])
    .unwrap();

    let mut imgs = cat.images_of(coll).unwrap();
    imgs.sort_by(|x, y| x.filename.cmp(&y.filename));
    assert_eq!(imgs.len(), 2);
    assert_eq!(imgs[0].filename, "a.cr3");
    assert_eq!(imgs[0].captured_at, Some(1_700_000_000));
    assert_eq!(imgs[1].captured_at, Some(1_700_000_060));

    // The pre-existing pick on a.cr3 survived the load (only captured_at moved).
    let flags = cat.flags_under(coll).unwrap();
    assert_eq!(flags.get("e:/photography/shoot/a.cr3").copied(), Some(1));
}

#[test]
fn merge_is_just_set_the_union_exclusive_membership() {
    use storylight_catalog::Actor;
    let (cat, _) = Catalog::open_at(&tmp("merge"), None, None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();
    cat.replace_draft_piles(
        coll,
        &[
            NewDraftPile { name: None, files: files(&["a.cr3", "b.cr3"]) },
            NewDraftPile { name: None, files: files(&["c.cr3", "d.cr3"]) },
        ],
    )
    .unwrap();
    let before = cat.piles_of(coll).unwrap();
    let survivor = before[0].uuid.clone();

    // Merge = set the survivor to the union. No `remove` list: c,d leave the
    // other pile on their own (exclusive membership), which empties and deletes
    // it. The survivor becomes kept.
    cat.update_pile(
        Some(&survivor),
        Some(&files(&["a.cr3", "b.cr3", "c.cr3", "d.cr3"])),
        Actor::User,
        Some(coll),
    )
    .unwrap();

    let after = cat.piles_of(coll).unwrap();
    assert_eq!(after.len(), 1, "the emptied source pile was deleted");
    assert_eq!(after[0].uuid, survivor);
    assert_eq!(after[0].files, files(&["a.cr3", "b.cr3", "c.cr3", "d.cr3"]));
    assert!(!after[0].draft, "a merged pile is kept, not a draft");

    // Create a fresh pile from two of them (survivor=None): they leave the
    // kept pile, which shrinks but survives; a,b stay put... wait, we pull c,d.
    let _new = cat
        .update_pile(None, Some(&files(&["c.cr3", "d.cr3"])), Actor::User, Some(coll))
        .unwrap()
        .unwrap();
    let piles = cat.piles_of(coll).unwrap();
    assert_eq!(piles.len(), 2, "a new pile, and the survivor minus c,d");
    let keeper = piles.iter().find(|p| p.uuid == survivor).unwrap();
    assert_eq!(keeper.files, files(&["a.cr3", "b.cr3"]), "c,d were claimed away");
}

#[test]
fn add_draft_piles_appends_without_wiping_existing() {
    let (cat, _) = Catalog::open_at(&tmp("incremental"), None, None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();

    // First pass groups two images.
    cat.add_draft_piles(coll, &[NewDraftPile { name: None, files: files(&["a.cr3", "b.cr3"]) }])
        .unwrap();
    assert_eq!(cat.piles_of(coll).unwrap().len(), 1);

    // A later pass incorporates a newly-added image — appends, doesn't replace.
    cat.add_draft_piles(coll, &[NewDraftPile { name: None, files: files(&["c.cr3"]) }])
        .unwrap();
    let piles = cat.piles_of(coll).unwrap();
    assert_eq!(piles.len(), 2, "the first draft pile survived the incremental add");
    let all: Vec<&String> = piles.iter().flat_map(|p| &p.files).collect();
    assert!(all.contains(&&"a.cr3".to_string()) && all.contains(&&"c.cr3".to_string()));
    assert!(piles.iter().all(|p| p.draft));
}

#[test]
fn re_clustering_leaves_kept_piles_alone() {
    let (cat, _) = Catalog::open_at(&tmp("kept"), None, None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();

    // A kept (user-curated) pile, and a first draft pass.
    cat.pile_create(coll, &files(&["k1.cr3", "k2.cr3"]), Some("Keepers")).unwrap();
    cat.replace_draft_piles(coll, &[NewDraftPile { name: None, files: files(&["a.cr3"]) }])
        .unwrap();
    assert_eq!(cat.piles_of(coll).unwrap().len(), 2);

    // A second clustering pass replaces the draft, but the kept pile survives.
    cat.replace_draft_piles(coll, &[NewDraftPile { name: None, files: files(&["a.cr3", "b.cr3"]) }])
        .unwrap();
    let piles = cat.piles_of(coll).unwrap();
    assert_eq!(piles.len(), 2);
    let kept: Vec<_> = piles.iter().filter(|p| !p.draft).collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name.as_deref(), Some("Keepers"));
    assert_eq!(kept[0].files, files(&["k1.cr3", "k2.cr3"]));
}
