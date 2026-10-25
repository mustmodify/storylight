//! Colour labels (#111): setting and clearing one, what the sidecar is told, and what a Lightroom sidecar's
//! label lands on.

mod common;
use common::{tmp, tmpdir};

use storylight_catalog::{
    color_word_slot, xmp, Actor, Catalog, Fact, Op, SeqId,
};

const A: &str = "e:/photography/2026/zoo/img_0001.cr3";

fn catalog_with_photo(name: &str) -> (Catalog, std::path::PathBuf) {
    let db = tmp(name);
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    cat.transaction(|tx| tx.set_flag(A, 0, Actor::User, SeqId::next())).unwrap();
    (cat, db)
}

fn by() -> storylight_catalog::ops::By {
    storylight_catalog::ops::By { actor: Actor::User, seq: SeqId::next() }
}

/// The default labels are the colour words Lightroom uses, in slot order.
#[test]
fn the_default_labels_are_lightrooms_colour_words() {
    let (cat, _) = catalog_with_photo("defaults");
    let names: Vec<(u8, String, String)> = cat.labels().unwrap().into_iter().map(|l| (l.slot, l.color, l.name)).collect();
    let want: Vec<(u8, String, String)> = [(1, "red", "Red"), (2, "yellow", "Yellow"), (3, "green", "Green"), (4, "blue", "Blue"), (5, "purple", "Purple")]
        .iter()
        .map(|(s, c, n)| (*s, c.to_string(), n.to_string()))
        .collect();
    assert_eq!(names, want);
    for (slot, _, name) in &want {
        assert_eq!(color_word_slot(name), Some(*slot));
        assert_eq!(color_word_slot(&name.to_uppercase()), Some(*slot), "whatever the case");
    }
    assert_eq!(color_word_slot("Select"), None, "a custom set's word is not a colour word");
}

/// A label goes on, comes off and round-trips through its inverse; setting it again is no change; the sidecar is
/// told its name when set, told to remove it when cleared here, and told nothing for a photo that never had one.
#[test]
fn a_label_round_trips_and_tells_the_sidecar_three_different_things() {
    let (cat, _) = catalog_with_photo("roundtrip");
    let label = |c: &Catalog| c.sidecar_state(A).unwrap().0.label;
    assert_eq!(label(&cat), None, "a photo that never had a label of ours claims nothing");

    let set = |slot| Op::SetLabel { path: A.into(), slot };
    let inv = cat.transaction(|tx| set(Some(1)).apply(tx, &by())).unwrap();
    assert_eq!(inv, set(None));
    assert_eq!(label(&cat).as_deref(), Some("Red"), "set: the sidecar gets the slot's name");
    assert!(cat.transaction(|tx| set(Some(1)).apply(tx, &by())).unwrap().is_empty(), "the same label is no change");

    let inv2 = cat.transaction(|tx| set(None).apply(tx, &by())).unwrap();
    assert_eq!(inv2, set(Some(1)));
    assert_eq!(label(&cat).as_deref(), Some(""), "cleared here: the sidecar's label is removed");

    cat.transaction(|tx| inv2.apply(tx, &by())).unwrap(); // undo the clear
    assert_eq!(label(&cat).as_deref(), Some("Red"), "undone: written again");

    let facts = cat.transaction(|tx| set(Some(3)).facts(&set(Some(1)), tx)).unwrap();
    assert_eq!(facts, vec![Fact::Label { path: A.into(), slot: Some(3) }]);
    assert_eq!(set(Some(2)).photos(), vec![A], "it must not create a phantom frame");
}

#[test]
fn a_slot_the_catalog_does_not_have_is_refused() {
    let (cat, _) = catalog_with_photo("badslot");
    let err = cat.transaction(|tx| Op::SetLabel { path: A.into(), slot: Some(9) }.apply(tx, &by())).unwrap_err();
    assert!(err.to_string().contains("slot 9"), "{err}");
}

/// The sidecar side of the three states: a label Lightroom wrote survives a drain that has no label of ours, is
/// replaced by one set here, and goes only when it was cleared here.
#[test]
fn a_lightroom_label_is_removed_only_when_it_was_cleared_here() {
    let dir = tmpdir("sidecar");
    let media = dir.join("IMG_0001.CR3");
    let foreign = r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmp:Label="Select"/></rdf:RDF></x:xmpmeta>"#;
    let state = |label: Option<&str>| xmp::SidecarState { flag: 1, label: label.map(str::to_string), ..Default::default() };
    let read_label = || xmp::read_sidecar(&media).and_then(|r| r.label);

    std::fs::write(xmp::sidecar_path(&media), foreign).unwrap();
    xmp::write_sidecar(&media, &state(None)).unwrap();
    assert_eq!(read_label().as_deref(), Some("Select"), "no label of ours: Lightroom's stays");
    xmp::write_sidecar(&media, &state(Some("Red"))).unwrap();
    assert_eq!(read_label().as_deref(), Some("Red"), "set here: ours replaces it");
    xmp::write_sidecar(&media, &state(Some(""))).unwrap();
    assert_eq!(read_label(), None, "cleared here: gone");
}

/// A label read from a Lightroom sidecar lands on its slot by the slot's current name, then by Lightroom's colour
/// word even after the slot was renamed (XMP-14).
#[test]
fn a_sidecar_label_lands_by_name_then_by_colour_word() {
    let dir = tmpdir("import");
    let shoot = dir.join("Shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
    cat.label_rename(2, "Maybe").unwrap(); // yellow renamed: its name is now a meaning
    let photo = |n: &str, label: &str| {
        let media = shoot.join(n);
        std::fs::write(&media, b"raw bytes").unwrap();
        xmp::write_sidecar(&media, &xmp::SidecarState { label: Some(label.into()), ..Default::default() }).unwrap();
        media
    };
    let by_word = photo("a.cr3", "Yellow"); // not the slot's name any more, but Lightroom's word
    let by_name = photo("b.cr3", "Maybe");
    let none = photo("c.cr3", "Select");
    cat.seed_dir_from_sidecars(&shoot).unwrap();
    let slot = |m: &std::path::Path| cat.transaction(|tx| tx.label_of(&m.to_string_lossy())).unwrap();
    assert_eq!(slot(&by_word), Some(2), "Lightroom's colour word");
    assert_eq!(slot(&by_name), Some(2), "the slot's own name");
    assert_eq!(slot(&none), None, "a custom label set's word has no slot");
}

/// A catalog from before colour labels carries the starter names nobody chose; moving to this version makes them the
/// colour words, and leaves a label the user renamed alone.
#[test]
fn the_starter_label_names_become_colour_words_and_a_renamed_one_stays() {
    let db = tmp("v21");
    drop(Catalog::open_at(&db, None).unwrap());
    {
        let conn = rusqlite::Connection::open(&db).unwrap();
        conn.execute_batch(
            "UPDATE labels SET name='Reject-ish' WHERE slot=1;
             UPDATE labels SET name='Maybe' WHERE slot=2;
             UPDATE labels SET name='Mine' WHERE slot=3;
             UPDATE labels SET name='Come back to this' WHERE slot=4;
             UPDATE labels SET name='Special' WHERE slot=5;
             DROP TRIGGER collections_privacy_xor_update; DROP TRIGGER collections_privacy_xor_insert;
             ALTER TABLE photos DROP COLUMN verify_source;
             ALTER TABLE imports DROP COLUMN rename;
             ALTER TABLE collections DROP COLUMN archived; ALTER TABLE collections DROP COLUMN sensitive; ALTER TABLE collections DROP COLUMN lock_hash;
             ALTER TABLE photos DROP COLUMN label_clear;
             ALTER TABLE collections DROP COLUMN missing_since;
             DROP TABLE tag_edits; DROP TABLE score_edits; ALTER TABLE collections DROP COLUMN walked; ALTER TABLE collections DROP COLUMN removed_at;
             DROP TRIGGER collections_fts_ai; DROP TRIGGER collections_fts_ad; DROP TRIGGER collections_fts_au;
             DROP TRIGGER stacks_fts_ai; DROP TRIGGER stacks_fts_ad; DROP TRIGGER stacks_fts_au;
             DROP TRIGGER photos_fts_ai; DROP TRIGGER photos_fts_ad; DROP TRIGGER photos_fts_au;
             DROP TABLE collections_fts; DROP TABLE stacks_fts; DROP TABLE photos_fts; DROP TABLE search_gen;
             ALTER TABLE photos DROP COLUMN tags;
             UPDATE meta SET value='20' WHERE key='schema_version';",
        )
        .unwrap();
    }
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    let names: Vec<String> = cat.labels().unwrap().into_iter().map(|l| l.name).collect();
    assert_eq!(names, vec!["Red", "Yellow", "Mine", "Blue", "Purple"]);
}
