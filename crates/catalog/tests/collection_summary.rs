//! The per-collection facts `list_collections` reports (#163): photo count,
//! EXIF coverage and capture range for a folder's own photos, and pile counts.

use storylight_catalog::{Catalog, ExifRow, LoadedImage, NewDraftPile, PhotoSummary};

fn tmp(name: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-summary-test-{name}"));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d.join("catalog.slcat")
}

fn exif(path: &str, at: i64) -> ExifRow {
    ExifRow {
        path: path.into(),
        model: None,
        exif_json: Some("{}".into()),
        captured_at: Some(at),
        width: None,
        height: None,
    }
}

#[test]
fn summary_counts_only_the_folders_own_photos() {
    let (cat, _) = Catalog::open_at(&tmp("own"), None, None).unwrap();
    cat.collection_add("e:/photography/2025", "2025", "registered").unwrap();
    cat.collection_add("e:/photography/2025/aruba", "Aruba", "registered").unwrap();

    cat.set_exif_rows(&[exif("e:/photography/2025/a.cr3", 100), exif("e:/photography/2025/b.cr3", 300)])
        .unwrap();
    // Loaded but not yet through the EXIF pass.
    cat.load_images(&[LoadedImage { path: "e:/photography/2025/c.cr3".into(), captured_at: Some(200) }])
        .unwrap();
    // A subfolder's photo belongs to the subfolder's collection, not the parent's.
    cat.set_exif_rows(&[exif("e:/photography/2025/aruba/d.cr3", 900)]).unwrap();

    assert_eq!(
        cat.photo_summary_in("e:/photography/2025").unwrap(),
        PhotoSummary { photos: 3, indexed: 2, captured: Some((100, 300)) }
    );
    assert_eq!(
        cat.photo_summary_in(r"E:\Photography\2025\Aruba").unwrap(),
        PhotoSummary { photos: 1, indexed: 1, captured: Some((900, 900)) }
    );
    assert_eq!(cat.photo_summary_in("e:/photography/never-opened").unwrap(), PhotoSummary::default());
}

#[test]
fn pile_counts_split_stacks_from_singles() {
    let (cat, _) = Catalog::open_at(&tmp("piles"), None, None).unwrap();
    let coll = "e:/photography/shoot";
    cat.collection_add(coll, "Shoot", "import").unwrap();
    let files = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
    cat.replace_draft_piles(
        coll,
        &[
            NewDraftPile { name: None, files: files(&["a.cr3", "b.cr3"]) },
            NewDraftPile { name: None, files: files(&["c.cr3", "d.cr3", "e.cr3"]) },
            NewDraftPile { name: None, files: files(&["f.cr3"]) },
        ],
    )
    .unwrap();
    let uuid = cat
        .collections_with_ids()
        .unwrap()
        .into_iter()
        .find(|(_, p, _)| p == coll)
        .map(|(u, _, _)| u)
        .unwrap();
    assert_eq!(cat.pile_counts(&uuid).unwrap(), (2, 1));
    assert_eq!(cat.pile_counts("no-such-collection").unwrap(), (0, 0));
}
