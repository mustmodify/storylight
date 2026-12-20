//! #626 4c-2: the HDR merge's mosaic in the catalog (schema v17): one row per merge, its regions edited
//! through the Op machinery so each edit is undoable like any other change.

use storylight_catalog::ops::{By, Fact, Op};
use storylight_catalog::{Actor, Catalog, SeqId};

fn cat(tag: &str) -> Catalog {
    let d = std::env::temp_dir().join(format!("storylight-hdr-mosaic-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    Catalog::open_at(&d.join("catalog.slcat"), None).unwrap().0
}

fn by() -> By {
    By { actor: Actor::User, seq: SeqId::next() }
}

const MERGE: &str = "m-0123";
const META: &str = r#"{"algorithm":"slic-1","format":1}"#;
const REGIONS: &str = r#"[{"id":0,"choice":["auto","auto"]}]"#;
const EDITED: &str = r#"[{"id":0,"choice":["auto","exclude"]}]"#;

fn with_row(tag: &str) -> Catalog {
    let c = cat(tag);
    c.hdr_mosaic_put(MERGE, META, REGIONS, &[1, 2, 3, 4]).unwrap();
    c
}

#[test]
fn a_catalog_has_the_mosaic_table_and_no_mosaic_to_begin_with() {
    assert!(storylight_catalog::schema::CURRENT_VERSION >= 17, "the mosaic table arrived with schema 17");
    let c = cat("fresh");
    assert!(c.hdr_mosaic_get(MERGE).unwrap().is_none());
}

#[test]
fn a_mosaic_is_stored_and_read_back_whole_and_replaced_by_the_same_merge() {
    let c = with_row("roundtrip");
    let row = c.hdr_mosaic_get(MERGE).unwrap().unwrap();
    assert_eq!((row.meta.as_str(), row.regions.as_str(), row.label.as_slice()), (META, REGIONS, &[1u8, 2, 3, 4][..]));
    // making the same merge again (redo) replaces the row, never doubles it
    c.hdr_mosaic_put(MERGE, META, EDITED, &[9]).unwrap();
    let row = c.hdr_mosaic_get(MERGE).unwrap().unwrap();
    assert_eq!((row.regions.as_str(), row.label.as_slice()), (EDITED, &[9u8][..]));
}

#[test]
fn deleting_a_mosaic_removes_it_and_is_fine_when_there_is_none() {
    let c = with_row("delete");
    c.hdr_mosaic_delete(MERGE).unwrap();
    assert!(c.hdr_mosaic_get(MERGE).unwrap().is_none());
    c.hdr_mosaic_delete(MERGE).unwrap();
    c.hdr_mosaic_delete("never-was").unwrap();
}

#[test]
fn editing_the_regions_returns_the_op_that_puts_them_back() {
    let c = with_row("op");
    let op = Op::SetHdrRegions { merge: MERGE.into(), regions: EDITED.into() };
    let (inverse, again, third) = c
        .transaction(|tx| {
            let inverse = op.apply(tx, &by())?;
            assert!(!inverse.is_empty());
            assert_eq!(tx.hdr_regions_of(MERGE)?.as_deref(), Some(EDITED));
            let again = inverse.apply(tx, &by())?;
            assert_eq!(tx.hdr_regions_of(MERGE)?.as_deref(), Some(REGIONS), "undone");
            let third = again.apply(tx, &by())?;
            Ok((inverse, again, third))
        })
        .unwrap();
    assert_eq!(inverse, Op::SetHdrRegions { merge: MERGE.into(), regions: REGIONS.into() });
    assert!(again.same_effect(&op), "applying the inverse returns the op again");
    assert!(third.same_effect(&inverse));
    assert_eq!(c.hdr_mosaic_get(MERGE).unwrap().unwrap().regions, EDITED, "applied, undone, applied again");
}

#[test]
fn an_edit_that_changes_nothing_records_nothing_and_an_edit_of_a_missing_mosaic_is_a_conflict() {
    let c = with_row("noop");
    let same = Op::SetHdrRegions { merge: MERGE.into(), regions: REGIONS.into() };
    assert!(c.transaction(|tx| same.apply(tx, &by())).unwrap().is_empty());
    let missing = Op::SetHdrRegions { merge: "gone".into(), regions: EDITED.into() };
    let err = c.transaction(|tx| missing.apply(tx, &by())).unwrap_err();
    assert!(err.to_string().contains("hdr:gone"), "{err}");
}

#[test]
fn the_op_names_its_guard_key_and_its_fact() {
    let c = with_row("fact");
    let op = Op::SetHdrRegions { merge: MERGE.into(), regions: EDITED.into() };
    assert_eq!(op.targets(), vec![(storylight_catalog::ChangeKey::hdr("m-0123"), "hdr")]);
    let facts = c
        .transaction(|tx| {
            let inverse = op.apply(tx, &by())?;
            op.facts(&inverse, tx)
        })
        .unwrap();
    assert_eq!(facts, vec![Fact::HdrRegions { merge: MERGE.into() }]);
}

#[test]
fn an_edit_goes_in_the_history_and_undo_and_redo_step_it() {
    let c = with_row("history");
    let op = Op::SetHdrRegions { merge: MERGE.into(), regions: EDITED.into() };
    let (forward, inverse) = c.transaction(|tx| op.apply_recorded(tx, &by())).unwrap();
    assert_eq!(c.hdr_mosaic_get(MERGE).unwrap().unwrap().regions, EDITED);
    c.transaction(|tx| inverse.apply(tx, &by()).map(|_| ())).unwrap();
    assert_eq!(c.hdr_mosaic_get(MERGE).unwrap().unwrap().regions, REGIONS);
    c.transaction(|tx| forward.apply(tx, &by()).map(|_| ())).unwrap();
    assert_eq!(c.hdr_mosaic_get(MERGE).unwrap().unwrap().regions, EDITED);
}

#[test]
fn a_catalog_one_schema_older_gains_the_table_and_keeps_what_it_had() {
    let d = std::env::temp_dir().join(format!("storylight-hdr-mosaic-migrate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let path = d.join("catalog.slcat");
    {
        // the catalog the previous build left behind: v16, no mosaic table
        let mut conn = rusqlite::Connection::open(&path).unwrap();
        storylight_catalog::schema::migrate_to(&mut conn, &path, 16).unwrap();
        conn.execute("INSERT INTO meta(key,value) VALUES('probe','kept')", []).unwrap();
        let has: bool = conn.query_row("SELECT count(*) FROM sqlite_master WHERE name='hdr_mosaics'", [], |r| r.get::<_, i64>(0)).unwrap() > 0;
        assert!(!has, "v16 has no hdr_mosaics");
    }
    let c = Catalog::open_at(&path, None).unwrap().0;
    c.hdr_mosaic_put(MERGE, META, REGIONS, &[7]).unwrap();
    assert_eq!(c.hdr_mosaic_get(MERGE).unwrap().unwrap().label, vec![7]);
}
