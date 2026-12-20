//! Persisted stacks (#62): draft stacks are stored rows, read back without
//! re-clustering, and edited by membership patch. Frames dropped from every
//! stack become "unstacked" rather than lost.

mod common;
use common::{tmp};

use storylight_catalog::{Catalog, LoadedImage, NewDraftStack};

fn files(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

#[test]
fn draft_stacks_persist_and_read_back() {
    let (cat, _) = Catalog::open_at(&tmp("persist"), None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();

    cat.replace_draft_stacks(
        coll,
        &[
            NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3", "c.cr3"]) },
            NewDraftStack { name: None, files: files(&["d.cr3", "e.cr3"]) },
        ],
    )
    .unwrap();

    let stacks = cat.stacks_of(coll).unwrap();
    assert_eq!(stacks.len(), 2);
    assert!(stacks.iter().all(|p| p.draft));
    assert_eq!(stacks[0].files, files(&["a.cr3", "b.cr3", "c.cr3"]));
    assert_eq!(stacks[1].files, files(&["d.cr3", "e.cr3"]));
}

#[test]
fn update_stack_images_replaces_deletes_and_unstacks() {
    let (cat, _) = Catalog::open_at(&tmp("update"), None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();
    cat.replace_draft_stacks(
        coll,
        &[
            NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3", "c.cr3"]) },
            NewDraftStack { name: None, files: files(&["d.cr3", "e.cr3"]) },
        ],
    )
    .unwrap();
    let before = cat.stacks_of(coll).unwrap();
    let (x, y) = (before[0].uuid.clone(), before[1].uuid.clone());

    // Stack X: keep b,c, pull in e (moved from Y), drop a. Delete stack Y.
    cat.update_stack_images(&[
        (x.clone(), Some(files(&["b.cr3", "c.cr3", "e.cr3"]))),
        (y.clone(), None),
    ])
    .unwrap();

    let after = cat.stacks_of(coll).unwrap();
    assert_eq!(after.len(), 1, "Y was deleted");
    assert_eq!(after[0].uuid, x);
    assert_eq!(after[0].files, files(&["b.cr3", "c.cr3", "e.cr3"]));

    // a.cr3 (dropped from X) and d.cr3 (was in deleted Y) are now unstacked:
    // in no stack at all, but nothing claims they were deleted from the catalog.
    let stacked: Vec<&String> = after.iter().flat_map(|p| &p.files).collect();
    assert!(!stacked.contains(&&"a.cr3".to_string()));
    assert!(!stacked.contains(&&"d.cr3".to_string()));
}

#[test]
fn load_stores_capture_time_incrementally_without_touching_flags() {
    let (cat, _) = Catalog::open_at(&tmp("load"), None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();

    // A frame flagged before it was ever loaded.
    cat.set_flag(&storylight_ingest::location::File::parse("e:/photography/shoot/a.cr3").unwrap(), 1, storylight_catalog::Actor::User, storylight_catalog::SeqId::next()).unwrap();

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
    let (cat, _) = Catalog::open_at(&tmp("merge"), None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();
    cat.replace_draft_stacks(
        coll,
        &[
            NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3"]) },
            NewDraftStack { name: None, files: files(&["c.cr3", "d.cr3"]) },
        ],
    )
    .unwrap();
    let before = cat.stacks_of(coll).unwrap();
    let survivor = before[0].uuid.clone();

    // Merge = set the survivor to the union. No `remove` list: c,d leave the
    // other stack on their own (exclusive membership), which empties and deletes
    // it. The survivor becomes kept.
    cat.update_stack(
        Some(&survivor),
        Some(&files(&["a.cr3", "b.cr3", "c.cr3", "d.cr3"])),
        Actor::User,
        Some(coll),
    )
    .unwrap();

    let after = cat.stacks_of(coll).unwrap();
    assert_eq!(after.len(), 1, "the emptied source stack was deleted");
    assert_eq!(after[0].uuid, survivor);
    assert_eq!(after[0].files, files(&["a.cr3", "b.cr3", "c.cr3", "d.cr3"]));
    assert!(!after[0].draft, "a merged stack is kept, not a draft");

    // Create a fresh stack from two of them (survivor=None): they leave the
    // kept stack, which shrinks but survives; a,b stay put... wait, we pull c,d.
    let _new = cat
        .update_stack(None, Some(&files(&["c.cr3", "d.cr3"])), Actor::User, Some(coll))
        .unwrap()
        .unwrap();
    let stacks = cat.stacks_of(coll).unwrap();
    assert_eq!(stacks.len(), 2, "a new stack, and the survivor minus c,d");
    let keeper = stacks.iter().find(|p| p.uuid == survivor).unwrap();
    assert_eq!(keeper.files, files(&["a.cr3", "b.cr3"]), "c,d were claimed away");
}

#[test]
fn add_draft_stacks_appends_without_wiping_existing() {
    let (cat, _) = Catalog::open_at(&tmp("incremental"), None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();

    // First pass groups two images.
    cat.add_draft_stacks(coll, &[NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3"]) }])
        .unwrap();
    assert_eq!(cat.stacks_of(coll).unwrap().len(), 1);

    // A later pass incorporates a newly-added image — appends, doesn't replace.
    cat.add_draft_stacks(coll, &[NewDraftStack { name: None, files: files(&["c.cr3"]) }])
        .unwrap();
    let stacks = cat.stacks_of(coll).unwrap();
    assert_eq!(stacks.len(), 2, "the first draft stack survived the incremental add");
    let all: Vec<&String> = stacks.iter().flat_map(|p| &p.files).collect();
    assert!(all.contains(&&"a.cr3".to_string()) && all.contains(&&"c.cr3".to_string()));
    assert!(stacks.iter().all(|p| p.draft));
}

#[test]
fn re_clustering_leaves_kept_stacks_alone() {
    let (cat, _) = Catalog::open_at(&tmp("kept"), None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();

    // A kept (user-curated) stack, and a first draft pass.
    cat.stack_create(coll, &files(&["k1.cr3", "k2.cr3"]), Some("Keepers")).unwrap();
    cat.replace_draft_stacks(coll, &[NewDraftStack { name: None, files: files(&["a.cr3"]) }])
        .unwrap();
    assert_eq!(cat.stacks_of(coll).unwrap().len(), 2);

    // A second clustering pass replaces the draft, but the kept stack survives.
    cat.replace_draft_stacks(coll, &[NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3"]) }])
        .unwrap();
    let stacks = cat.stacks_of(coll).unwrap();
    assert_eq!(stacks.len(), 2);
    let kept: Vec<_> = stacks.iter().filter(|p| !p.draft).collect();
    assert_eq!(kept.len(), 1);
    assert_eq!(kept[0].name.as_deref(), Some("Keepers"));
    assert_eq!(kept[0].files, files(&["k1.cr3", "k2.cr3"]));
}

/// Home shows the newest KEPT stacks (#300). Every scan adds drafts, so the newest
/// stacks of the whole catalog are drafts and the stacks the user made are not among
/// them; `kept_stacks_all` is the kept ones alone, across collections, oldest first.
#[test]
fn kept_stacks_all_is_the_users_stacks_not_the_newest_drafts() {
    let (cat, _) = Catalog::open_at(&tmp("kept-all"), None).unwrap();
    let (old, new) = ("e:/photography/old-shoot", "e:/photography/new-import");
    cat.collection_add(old, "Old", "import").unwrap();
    cat.collection_add(new, "New", "import").unwrap();
    cat.stack_create(old, &files(&["k1.cr3", "k2.cr3"]), Some("Mine")).unwrap();
    // A fresh 1,300-frame import: twelve draft stacks, all newer than the stack above.
    let drafts: Vec<NewDraftStack> = (0..12)
        .map(|i| NewDraftStack { name: None, files: files(&[&format!("d{i}a.cr3"), &format!("d{i}b.cr3")]) })
        .collect();
    cat.replace_draft_stacks(new, &drafts).unwrap();
    cat.stack_create(new, &files(&["k3.cr3"]), Some("Also mine")).unwrap();

    let newest_ten: Vec<_> = cat.stacks_all().unwrap().into_iter().rev().take(10).collect();
    assert!(
        newest_ten.iter().all(|p| p.name.as_deref() != Some("Mine")),
        "the older kept stack is crowded out of the newest ten of all stacks (what Home used to show)"
    );

    let kept = cat.kept_stacks_all().unwrap();
    let names: Vec<_> = kept.iter().map(|p| p.name.as_deref().unwrap_or("")).collect();
    assert_eq!(names, vec!["Mine", "Also mine"], "only the kept stacks, oldest first");
    assert_eq!(kept[0].collection, old);
    assert_eq!(kept[1].collection, new);
}

/// LIB-90: a stack with no members is not kept. Setting an existing stack's members to nothing deletes it (its frames become
/// loose), and creating a stack from no files is refused.
#[test]
fn an_empty_membership_deletes_the_stack_and_a_stack_is_never_created_empty() {
    let (cat, _) = Catalog::open_at(&tmp("empty-stack"), None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();
    cat.replace_draft_stacks(
        coll,
        &[NewDraftStack { name: None, files: files(&["a.cr3", "b.cr3"]) }, NewDraftStack { name: None, files: files(&["c.cr3", "d.cr3"]) }],
    )
    .unwrap();
    let before = cat.stacks_of(coll).unwrap();
    let x = before[0].uuid.clone();
    cat.update_stack_images(&[(x.clone(), Some(Vec::new()))]).unwrap();
    let after = cat.stacks_of(coll).unwrap();
    assert_eq!(after.len(), 1, "the emptied stack is gone: {after:?}");
    assert_ne!(after[0].uuid, x);
    let created = cat.update_stack(None, Some(&[]), storylight_catalog::Actor::User, Some(coll));
    assert!(created.is_err(), "no stack from no files");
    assert_eq!(cat.stacks_of(coll).unwrap().len(), 1);
}
