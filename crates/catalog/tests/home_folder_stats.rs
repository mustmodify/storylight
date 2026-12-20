//! #1059 step 2: Welcome's per-collection newest date and photo count in ONE grouped read, equal to what the per-collection reads said.

mod common;
use common::tmp;

use storylight_catalog::{Catalog, LoadedImage};

fn load(cat: &Catalog, rows: &[(&str, i64)]) {
    let imgs: Vec<LoadedImage> = rows.iter().map(|(p, t)| LoadedImage { path: (*p).into(), captured_at: Some(*t) }).collect();
    cat.load_images(&imgs).unwrap();
}

#[test]
fn the_grouped_read_equals_the_per_collection_reads_nested_empty_and_sibling_prefix() {
    let (cat, _) = Catalog::open_at(&tmp("hfs"), None).unwrap();
    for d in ["e:/p/trip", "e:/p/trip/day2", "e:/p/trip2", "e:/p/empty"] {
        cat.collection_add(d, "x", "import").unwrap();
    }
    load(
        &cat,
        &[
            ("e:/p/trip/a.jpg", 100),
            ("e:/p/trip/b.jpg", 300),
            ("e:/p/trip/day2/c.jpg", 900), // under trip, not directly in it
            ("e:/p/trip2/d.jpg", 5000),    // a sibling whose name starts the same: never counted for trip
        ],
    );
    let dirs: Vec<String> = ["e:/p/trip", "e:/p/trip/day2", "e:/p/trip2", "e:/p/empty", "e:/p/nowhere"].map(String::from).to_vec();
    let got = cat.folder_stats_for(&dirs).unwrap();
    assert_eq!(got.len(), dirs.len());
    for (d, s) in dirs.iter().zip(&got) {
        assert_eq!(s.newest, cat.captured_range_under(d).unwrap().map(|(_, hi)| hi), "{d}: newest, as captured_range_under says it");
        assert_eq!(s.photos, cat.photo_summary_in(d).unwrap().photos, "{d}: direct count, as photo_summary_in says it");
    }
    assert_eq!(got[0].newest, Some(900));
    assert_eq!(got[0].photos, 2);
    assert_eq!(got[2].newest, Some(5000));
    assert_eq!(got[3].newest, None);
    assert_eq!(got[4].photos, 0);
}
