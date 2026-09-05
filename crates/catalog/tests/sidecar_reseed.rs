//! Storylight's own sidecar is not news to Storylight: reading it back after a
//! drain changes nothing, so the history entries for those photos stay undoable
//! (#209). A sidecar that really differs (edited elsewhere) is still taken in.

use std::path::PathBuf;
use storylight_catalog::{xmp, Actor, Catalog, SeqId};

fn scratch(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-reseed-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn last_change(cat: &Catalog, key: &str) -> Option<String> {
    let key = storylight_catalog::canon(key);
    cat.transaction(|tx| tx.last_change(&key, "flag")).unwrap()
}

/// The drain: write the photo's sidecar from the catalog, then mark it clean.
fn drain(cat: &Catalog, media: &std::path::Path) {
    let key = media.to_string_lossy().into_owned();
    let (state, stamps) = cat.sidecar_state(&key).unwrap();
    xmp::write_sidecar(media, &state).unwrap();
    cat.sidecar_mark_clean(&key, &stamps).unwrap();
}

#[test]
fn reading_back_a_sidecar_storylight_just_wrote_changes_nothing() {
    let dir = scratch("own");
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None, None).unwrap();
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let media = shoot.join("IMG_0001.CR3");
    std::fs::write(&media, b"raw").unwrap();
    let key = media.to_string_lossy().into_owned();

    cat.set_flag(&key, 1, Actor::User, SeqId::next()).unwrap();
    cat.develop_set(&key, r#"{"exposure":0.5}"#).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(60)); // the drain comes later than the edit
    drain(&cat, &media);

    let edited = cat.photo_edited_at(&key).unwrap();
    let change = last_change(&cat, &key);
    let (flags, edits) = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!((flags, edits), (0, 0), "its own sidecar seeds nothing");
    assert_eq!(cat.photo_edited_at(&key).unwrap(), edited, "the row is not re-stamped");
    assert_eq!(last_change(&cat, &key), change, "the history's guard for the flag is left alone");
    assert_eq!(cat.flags_under(&shoot.to_string_lossy()).unwrap().values().next(), Some(&1));

    // A sidecar that really differs (a flag changed in another program) is taken in.
    std::thread::sleep(std::time::Duration::from_millis(60));
    xmp::write_sidecar(
        &media,
        &xmp::SidecarState { flag: -1, label: None, params_json: Some(r#"{"exposure":0.5}"#.into()), params_version: 1 },
    )
    .unwrap();
    let (flags, edits) = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!((flags, edits), (1, 0), "the changed flag is seeded, the unchanged edit is not");
    assert_eq!(cat.flags_under(&shoot.to_string_lossy()).unwrap().values().next(), Some(&-1));
    assert_ne!(last_change(&cat, &key), change, "...and it does guard the history against a stale undo");

    // A changed edit is taken in too.
    std::thread::sleep(std::time::Duration::from_millis(60));
    xmp::write_sidecar(
        &media,
        &xmp::SidecarState { flag: -1, label: None, params_json: Some(r#"{"exposure":1.5}"#.into()), params_version: 1 },
    )
    .unwrap();
    let (flags, edits) = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!((flags, edits), (0, 1));
    assert!(cat.develop_get(&key).unwrap().unwrap().0.contains("1.5"));

    let _ = std::fs::remove_dir_all(&dir);
}
