//! #151: the rasters of AI masks in the catalog (schema v18): a catalog the build before left behind
//! opens, keeps everything, and gains the table; a raster is written once and goes with its photo.

mod common;
use common::{tmp, version_of};

use rusqlite::Connection;
use storylight_catalog::{schema, Catalog};

/// A catalog as the build before left it: v17, one collection, two photos.
fn v17_catalog(db: &std::path::Path) {
    let mut conn = Connection::open(db).unwrap();
    schema::migrate_to(&mut conn, db, 17).unwrap();
    conn.execute_batch(
        r#"
        INSERT INTO collections(id, path, name, source) VALUES(1, 'e:/photography/shoot', 'Shoot', 'import');
        INSERT INTO photos(id, path, collection_id, filename, flag) VALUES
          (1, 'e:/photography/shoot/a.cr3', 1, 'a.cr3', 1),
          (2, 'e:/photography/shoot/b.cr3', 1, 'b.cr3', 0);
        "#,
    )
    .unwrap();
    let has: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE name='mask_rasters'", [], |r| r.get(0)).unwrap();
    assert_eq!(has, 0, "v17 has no mask_rasters");
}

#[test]
fn a_v17_catalog_opens_keeps_its_photos_and_gains_the_raster_table() {
    let db = tmp("mask-raster-migrate");
    v17_catalog(&db);
    assert_eq!(version_of(&db), 17);

    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    assert_eq!(version_of(&db), schema::CURRENT_VERSION);
    let conn = Connection::open(&db).unwrap();
    let photos: i64 = conn.query_row("SELECT count(*) FROM photos", [], |r| r.get(0)).unwrap();
    assert_eq!(photos, 2, "the photos are all still there");
    assert!(cat.mask_raster_get("r1").unwrap().is_none(), "and no raster to begin with");
    cat.mask_raster_put("r1", 1, 4, 2, &[0, 1, 2, 3, 4, 5, 6, 7], "test").unwrap();
    assert_eq!(cat.mask_raster_get("r1").unwrap().unwrap().alpha, vec![0, 1, 2, 3, 4, 5, 6, 7]);
}

#[test]
fn a_raster_is_written_once_sized_right_and_goes_with_its_photo() {
    let db = tmp("mask-raster-rules");
    v17_catalog(&db);
    let (cat, _) = Catalog::open_at(&db, None).unwrap();

    cat.mask_raster_put("r1", 1, 2, 2, &[9, 9, 9, 9], "sky").unwrap();
    cat.mask_raster_put("r1", 1, 2, 2, &[1, 1, 1, 1], "again").unwrap();
    let row = cat.mask_raster_get("r1").unwrap().unwrap();
    assert_eq!((row.w, row.h, row.alpha.as_slice(), row.source.as_str()), (2, 2, &[9u8, 9, 9, 9][..], "sky"), "the same id is the same raster");

    assert!(cat.mask_raster_put("bad", 1, 2, 2, &[1, 2, 3], "x").is_err(), "a raster that is not w x h bytes is refused");
    assert!(cat.mask_raster_get("bad").unwrap().is_none());

    cat.mask_raster_put("r2", 2, 1, 1, &[5], "plants").unwrap();
    cat.mask_raster_delete("r2").unwrap();
    cat.mask_raster_delete("r2").unwrap();
    assert!(cat.mask_raster_get("r2").unwrap().is_none(), "dropped, and dropping again is fine");

    let conn = Connection::open(&db).unwrap();
    conn.execute_batch("PRAGMA foreign_keys=ON; DELETE FROM photos WHERE id=1;").unwrap();
    assert!(cat.mask_raster_get("r1").unwrap().is_none(), "a deleted photo takes its rasters with it");
}

/// #861 (measure only, ignored): what a precise-edges raster costs the catalog at 1024, 2048 and 4096 px long side (3:2 pictures): the
/// bytes it adds to the file, the time to write it and to read it back. Numbers go to stderr; `SL_861_OUT` names a text file to append to.
#[test]
#[ignore]
fn raster_cost_at_1024_2048_4096() {
    use std::time::Instant;
    let db = tmp("mask-raster-861");
    v17_catalog(&db);
    let (cat, _) = Catalog::open_at(&db, None).unwrap();
    let size_of = |p: &std::path::Path| {
        let wal = std::path::PathBuf::from(format!("{}-wal", p.display()));
        std::fs::metadata(p).map(|m| m.len()).unwrap_or(0) + std::fs::metadata(&wal).map(|m| m.len()).unwrap_or(0)
    };
    let mut report = String::new();
    for (i, long) in [1024u32, 2048, 4096].into_iter().enumerate() {
        let (w, h) = (long, long * 2 / 3);
        // a smooth sky with a hard edge and some grain: the bytes are stored as they are, whatever they hold
        let alpha: Vec<u8> = (0..w as usize * h as usize).map(|k| ((k % w as usize) * 255 / w as usize) as u8 ^ ((k * 2654435761) >> 29) as u8 & 3).collect();
        let before = size_of(&db);
        let t = Instant::now();
        cat.mask_raster_put(&format!("m{i}"), 1, w, h, &alpha, "861").unwrap();
        let put_ms = t.elapsed().as_secs_f64() * 1000.0;
        let grown = size_of(&db) - before;
        let mut gets = Vec::new();
        for _ in 0..9 {
            let t = Instant::now();
            let row = cat.mask_raster_get(&format!("m{i}")).unwrap().unwrap();
            gets.push(t.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(row.alpha.len(), alpha.len());
        }
        gets.sort_by(|a, b| a.partial_cmp(b).unwrap());
        report += &format!(
            "{w}x{h}: raw {:.2} MB, catalog file grew {:.2} MB, put {put_ms:.1} ms, get p50 {:.1} ms (min {:.1}, max {:.1}; the first reads are warm: the file was just written)\n",
            alpha.len() as f64 / 1e6,
            grown as f64 / 1e6,
            gets[4],
            gets[0],
            gets[8]
        );
    }
    eprintln!("{report}");
    if let Ok(out) = std::env::var("SL_861_OUT") {
        use std::io::Write;
        std::fs::OpenOptions::new().create(true).append(true).open(out).unwrap().write_all(report.as_bytes()).unwrap();
    }
}
