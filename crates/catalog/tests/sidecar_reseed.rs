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
    cat.transaction(|tx| tx.last_change(&storylight_catalog::ChangeKey::photo_text(&key), "flag")).unwrap()
}

/// The drain: write the photo's sidecar from the catalog, then mark it clean.
fn drain(cat: &Catalog, media: &std::path::Path) {
    let key = media.to_string_lossy().into_owned();
    let (state, stamps) = cat.sidecar_state(&key).unwrap();
    xmp::write_sidecar(media, &state).unwrap();
    cat.sidecar_mark_clean(&key, &stamps).unwrap();
}

/// XMP-22: a seed says which flags it really changed, so the app can publish them like any other
/// flag change; one id for the whole seed, the id its history guard carries.
#[test]
fn a_seed_reports_the_flags_it_really_changed() {
    use storylight_catalog::FlagChange;
    let dir = scratch("report");
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let (a, b) = (shoot.join("IMG_0010.CR3"), shoot.join("IMG_0011.CR3"));
    for m in [&a, &b] {
        std::fs::write(m, b"raw").unwrap();
    }
    let sidecar = |m: &std::path::Path, flag: i8| {
        xmp::write_sidecar(m, &xmp::SidecarState { flag, label: None, params_json: None, params_version: 1, caption: None, exif_orientation: None }).unwrap()
    };
    sidecar(&a, 1);
    sidecar(&b, 0); // a sidecar that says "no flag" for a photo the catalog has never flagged: no change
    let key_a = storylight_catalog::canon(&a.to_string_lossy());

    let seeded = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!(seeded.flag_changes, vec![FlagChange { path: key_a.clone(), before: 0, after: 1 }]);
    assert!(seeded.by.starts_with("sidecar-"), "{}", seeded.by);
    assert_eq!(last_change(&cat, &a.to_string_lossy()), Some(seeded.by.clone()), "the guard carries the same id");

    let again = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert!(again.flag_changes.is_empty(), "the same sidecars are not news the second time");

    // Flipped in another program.
    std::thread::sleep(std::time::Duration::from_millis(60));
    sidecar(&a, -1);
    let flipped = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!(flipped.flag_changes, vec![FlagChange { path: key_a, before: 1, after: -1 }]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reading_back_a_sidecar_storylight_just_wrote_changes_nothing() {
    let dir = scratch("own");
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let media = shoot.join("IMG_0001.CR3");
    std::fs::write(&media, b"raw").unwrap();
    let key = media.to_string_lossy().into_owned();

    cat.set_flag(&storylight_ingest::location::File::parse(&key).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    cat.develop_set(&key, r#"{"exposure":0.5}"#).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(60)); // the drain comes later than the edit
    drain(&cat, &media);

    let edited = cat.photo_edited_at(&storylight_ingest::location::File::parse(&key).unwrap()).unwrap();
    let change = last_change(&cat, &key);
    let (flags, edits) = cat.seed_dir_from_sidecars(&shoot).unwrap().counts();
    assert_eq!((flags, edits), (0, 0), "its own sidecar seeds nothing");
    assert_eq!(cat.photo_edited_at(&storylight_ingest::location::File::parse(&key).unwrap()).unwrap(), edited, "the row is not re-stamped");
    assert_eq!(last_change(&cat, &key), change, "the history's guard for the flag is left alone");
    assert_eq!(cat.flags_under(&shoot.to_string_lossy()).unwrap().values().next(), Some(&1));

    // A sidecar that really differs (a flag changed in another program) is taken in.
    std::thread::sleep(std::time::Duration::from_millis(60));
    xmp::write_sidecar(
        &media,
        &xmp::SidecarState { flag: -1, label: None, params_json: Some(r#"{"exposure":0.5,"lens_correction":true}"#.into()), params_version: 1, caption: None, exif_orientation: None },
    )
    .unwrap();
    let (flags, edits) = cat.seed_dir_from_sidecars(&shoot).unwrap().counts();
    assert_eq!((flags, edits), (1, 0), "the changed flag is seeded, the unchanged edit is not");
    assert_eq!(cat.flags_under(&shoot.to_string_lossy()).unwrap().values().next(), Some(&-1));
    assert_ne!(last_change(&cat, &key), change, "...and it does guard the history against a stale undo");

    // A changed edit is taken in too.
    std::thread::sleep(std::time::Duration::from_millis(60));
    xmp::write_sidecar(
        &media,
        &xmp::SidecarState { flag: -1, label: None, params_json: Some(r#"{"exposure":1.5}"#.into()), params_version: 1, caption: None, exif_orientation: None },
    )
    .unwrap();
    let (flags, edits) = cat.seed_dir_from_sidecars(&shoot).unwrap().counts();
    assert_eq!((flags, edits), (0, 1));
    assert!(cat.develop_get(&key).unwrap().unwrap().0.contains("1.5"));

    let _ = std::fs::remove_dir_all(&dir);
}

/// #529: a caption set in the app reaches the sidecar on the drain, survives a reseed unchanged (it is
/// Storylight's own, so not news), a caption typed elsewhere is taken in, and one removed elsewhere
/// is cleared.
#[test]
fn a_caption_goes_to_the_sidecar_and_comes_back_on_a_reseed() {
    let dir = scratch("caption");
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let media = shoot.join("IMG_0001.CR3");
    std::fs::write(&media, b"raw").unwrap();
    let key = media.to_string_lossy().into_owned();
    let canon = storylight_catalog::canon(&key);
    let caption = |cat: &Catalog| cat.transaction(|tx| tx.caption_of(&storylight_ingest::location::File::parse(&canon).unwrap())).unwrap();

    cat.set_flag(&storylight_ingest::location::File::parse(&key).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&canon).unwrap(), Some("misty morning"))).unwrap();
    assert!(cat.sidecar_dirty().unwrap().iter().any(|p| storylight_catalog::canon(p) == canon), "a caption marks the sidecar dirty");
    std::thread::sleep(std::time::Duration::from_millis(60));
    drain(&cat, &media);
    assert_eq!(xmp::read_sidecar(&media).unwrap().caption.as_deref(), Some("misty morning"), "the drain writes dc:description");

    let edited = cat.photo_edited_at(&storylight_ingest::location::File::parse(&key).unwrap()).unwrap();
    assert_eq!(cat.seed_dir_from_sidecars(&shoot).unwrap().counts(), (0, 0), "its own sidecar seeds nothing");
    assert_eq!(cat.photo_edited_at(&storylight_ingest::location::File::parse(&key).unwrap()).unwrap(), edited, "the row is not re-stamped");
    assert_eq!(caption(&cat).as_deref(), Some("misty morning"));

    // Typed in Lightroom (the sidecar is newer than the row): taken in.
    std::thread::sleep(std::time::Duration::from_millis(60));
    let state = xmp::SidecarState { flag: 1, caption: Some("typed in Lightroom".into()), ..Default::default() };
    xmp::write_sidecar(&media, &state).unwrap();
    assert_eq!(cat.seed_dir_from_sidecars(&shoot).unwrap().counts(), (1, 0));
    assert_eq!(caption(&cat).as_deref(), Some("typed in Lightroom"));

    // Removed there: cleared here.
    std::thread::sleep(std::time::Duration::from_millis(60));
    xmp::write_sidecar(&media, &xmp::SidecarState { flag: 1, caption: Some(String::new()), ..Default::default() }).unwrap();
    assert_eq!(cat.seed_dir_from_sidecars(&shoot).unwrap().counts(), (1, 0));
    assert_eq!(caption(&cat), None);

    // A caption the catalog changed after the sidecar was written is not overwritten by it.
    cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&canon).unwrap(), Some("newer in the app"))).unwrap();
    assert_eq!(cat.seed_dir_from_sidecars(&shoot).unwrap().counts(), (0, 0));
    assert_eq!(caption(&cat).as_deref(), Some("newer in the app"));
    let _ = std::fs::remove_dir_all(&dir);
}

/// #529: a NULL caption means Storylight has no say. A Lightroom caption in a sidecar the reseed never took
/// in (the row is newer than the sidecar, a flag is pending) survives the drain; only a caption cleared in
/// Storylight (stored as the empty marker) removes it.
#[test]
fn a_drain_never_deletes_a_lightroom_caption_the_catalog_never_saw() {
    let dir = scratch("caption-lr");
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let media = shoot.join("IMG_0001.CR3");
    std::fs::write(&media, b"raw").unwrap();
    let key = media.to_string_lossy().into_owned();
    let canon = storylight_catalog::canon(&key);

    // A sidecar with a caption typed in Lightroom, written first...
    let lr = xmp::SidecarState { flag: 0, caption: Some("typed in Lightroom".into()), ..Default::default() };
    xmp::write_sidecar(&media, &lr).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(60));
    // ...then a catalog row NEWER than it, with no caption (so the reseed would never take it in), and a
    // flag change waiting to be drained.
    cat.set_flag(&storylight_ingest::location::File::parse(&key).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    assert_eq!(cat.seed_dir_from_sidecars(&shoot).unwrap().counts(), (0, 0), "the newer row wins: nothing is seeded");
    assert_eq!(cat.transaction(|tx| tx.caption_of(&storylight_ingest::location::File::parse(&canon).unwrap())).unwrap(), None);
    drain(&cat, &media);
    let after = xmp::read_sidecar(&media).unwrap();
    assert_eq!(after.caption.as_deref(), Some("typed in Lightroom"), "the drain left the Lightroom caption alone");
    assert_eq!(after.flag, Some(1), "...while writing the flag");

    // Setting a caption here replaces it; clearing it here removes it; clearing a caption that was never
    // set changes nothing.
    cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&canon).unwrap(), Some("ours"))).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(60));
    drain(&cat, &media);
    assert_eq!(xmp::read_sidecar(&media).unwrap().caption.as_deref(), Some("ours"));
    cat.transaction(|tx| tx.set_caption(&storylight_ingest::location::File::parse(&canon).unwrap(), None)).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(60));
    drain(&cat, &media);
    assert_eq!(xmp::read_sidecar(&media).unwrap().caption, None, "cleared here, removed there");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #265: a change that lands while the drain is reading must leave the photo dirty. The drain reads the state
/// and the stamps in two steps; with the state first, a flag changed between them gave the old state with the
/// new stamp, the old flag was written to the sidecar and the newer one marked clean (and so never written).
#[test]
fn a_change_landing_during_the_drains_read_is_never_marked_clean() {
    let dir = scratch("race");
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let media = shoot.join("IMG_0001.CR3");
    std::fs::write(&media, b"raw").unwrap();
    let key = media.to_string_lossy().into_owned();
    let canon = storylight_catalog::canon(&key);

    cat.set_flag(&storylight_ingest::location::File::parse(&key).unwrap(), 1, Actor::User, SeqId::next()).unwrap();
    std::thread::sleep(std::time::Duration::from_millis(20)); // distinct edited_at stamps (they are milliseconds)
    let (state, stamps) = cat
        .sidecar_state_hooked(&key, || {
            // the user rejects the photo while the drain is between its two reads
            cat.set_flag(&storylight_ingest::location::File::parse(&key).unwrap(), -1, Actor::User, SeqId::next()).unwrap();
        })
        .unwrap();
    xmp::write_sidecar(&media, &state).unwrap();
    cat.sidecar_mark_clean(&key, &stamps).unwrap();

    assert!(cat.sidecar_dirty().unwrap().contains(&canon), "the newer flag is still waiting for its drain (the sidecar got flag {})", state.flag);
    // ...and the next drain writes it.
    let (state, stamps) = cat.sidecar_state(&key).unwrap();
    assert_eq!(state.flag, -1);
    xmp::write_sidecar(&media, &state).unwrap();
    cat.sidecar_mark_clean(&key, &stamps).unwrap();
    assert!(cat.sidecar_dirty().unwrap().is_empty());
}

/// #94: a folder whose sidecars and rows are as the last seed left them is not parsed again; anything that could make a
/// seed do something is: a new Lightroom edit, a sidecar copied in with an old time, a photo the catalog forgot.
#[test]
fn an_unchanged_folder_is_not_parsed_again_but_every_change_is_seen() {
    let dir = scratch("gate");
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let (a, b) = (shoot.join("IMG_0020.CR3"), shoot.join("IMG_0021.CR3"));
    for m in [&a, &b] {
        std::fs::write(m, b"raw").unwrap();
    }
    let sidecar = |m: &std::path::Path, flag: i8| {
        xmp::write_sidecar(m, &xmp::SidecarState { flag, label: None, params_json: None, params_version: 1, caption: None, exif_orientation: None }).unwrap()
    };
    sidecar(&a, 1);

    let first = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!(first.parsed, 1);
    let again = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!(again.parsed, 0, "nothing changed: nothing parsed");

    // A new edit made in Lightroom to the already-flagged photo (a newer time) is read and taken.
    std::thread::sleep(std::time::Duration::from_millis(60));
    sidecar(&a, -1);
    let edited = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!(edited.parsed, 1);
    assert_eq!(edited.rows, 1, "the new flag was taken");
    assert_eq!(cat.seed_dir_from_sidecars(&shoot).unwrap().parsed, 0);

    // A sidecar copied in with a time older than the newest one seen: still a change.
    sidecar(&b, 1);
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400 * 30);
    std::fs::File::options().write(true).open(xmp::sidecar_path(&b)).unwrap().set_modified(old).unwrap();
    let copied = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!(copied.parsed, 2, "a new sidecar, however old it looks, brings the folder back in");
    assert_eq!(cat.seed_dir_from_sidecars(&shoot).unwrap().parsed, 0);

    // A photo the catalog forgot is seeded again from its sidecar.
    let key_a = storylight_catalog::canon(&a.to_string_lossy());
    rusqlite::Connection::open(dir.join("catalog.slcat")).unwrap().execute("DELETE FROM photos WHERE path=?1", [&key_a]).unwrap();
    let forgotten = cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert_eq!(forgotten.parsed, 2);
    assert_eq!(forgotten.rows, 1, "its flag came back from the sidecar");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #329: a folder Lightroom has cropped and rotated opens in Storylight cropped and rotated, not as if nothing was done. Only the
/// geometry comes across (Lightroom's slider values were chosen against Adobe's rendering), and only for a photo that has no
/// edit of ours: the crop is in the camera's frame, and the user's own edit is never replaced.
#[test]
fn a_seed_takes_in_lightrooms_crop_and_rotation_for_a_photo_with_no_edit_of_ours() {
    let dir = scratch("lrgeometry");
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    // The file is not a real raw, so its own orientation reads as 1: Lightroom's Orientation 6 is then a quarter-turn the user made.
    let (turned, untouched) = (shoot.join("IMG_0001.CR3"), shoot.join("IMG_0002.CR3"));
    for m in [&turned, &untouched] {
        std::fs::write(m, b"raw").unwrap();
    }
    let lr = |orientation: u32, left: &str| {
        format!(
            r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
 <rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" xmlns:tiff="http://ns.adobe.com/tiff/1.0/"
   tiff:Orientation="{orientation}" crs:HasCrop="True" crs:CropTop="0" crs:CropLeft="{left}" crs:CropBottom="0.8" crs:CropRight="0.8" crs:CropAngle="1.5" crs:Exposure2012="+0.5"/>
</rdf:RDF></x:xmpmeta>"#
        )
    };
    std::fs::write(xmp::sidecar_path(&turned), lr(6, "0.2")).unwrap();
    std::fs::write(xmp::sidecar_path(&untouched), lr(1, "0.2")).unwrap();

    let (_, edits) = cat.seed_dir_from_sidecars(&shoot).unwrap().counts();
    assert_eq!(edits, 2, "both photos got an edit");
    let edit = |m: &std::path::Path| -> serde_json::Value {
        let (json, _) = cat.develop_get(&storylight_catalog::canon(&m.to_string_lossy())).unwrap().expect("an edit");
        serde_json::from_str(&json).unwrap()
    };
    let (t, u) = (edit(&turned), edit(&untouched));
    assert_eq!(u["rotate_quarters"], serde_json::Value::Null, "{u}");
    assert!((u["crop_left"].as_f64().unwrap() - 0.2).abs() < 1e-6 && (u["crop_right"].as_f64().unwrap() - 0.2).abs() < 1e-6, "{u}");
    assert!((u["straighten"].as_f64().unwrap() - 1.5).abs() < 1e-9, "{u}");
    assert!(u.get("exposure").is_none(), "Lightroom's sliders are not imported: {u}");
    // Orientation 6 on a file whose own orientation is 1: one quarter-turn clockwise. The camera-frame rectangle x 0.2..0.8, y 0..0.8
    // lands, turned, at x 0.2..1, y 0.2..0.8: insets left 0.2, top 0.2, right 0, bottom 0.2.
    assert_eq!(t["rotate_quarters"], 1, "{t}");
    assert!((t["crop_left"].as_f64().unwrap() - 0.2).abs() < 1e-6, "{t}");
    assert!((t["crop_top"].as_f64().unwrap() - 0.2).abs() < 1e-6, "{t}");
    assert!(t["crop_right"].as_f64().unwrap().abs() < 1e-6 && (t["crop_bottom"].as_f64().unwrap() - 0.2).abs() < 1e-6, "{t}");

    // The user's own edit is never replaced by a newer Lightroom sidecar's geometry.
    std::thread::sleep(std::time::Duration::from_millis(60));
    let key = storylight_catalog::canon(&untouched.to_string_lossy());
    cat.develop_set(&key, r#"{"exposure":1.0}"#).unwrap();
    std::fs::write(xmp::sidecar_path(&untouched), lr(1, "0.3")).unwrap();
    cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert!(edit(&untouched).get("crop_left").is_none(), "an edit of ours stays as it is");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #333: a crop made in Lightroom after our write wins over our `storylight:Params`, but only when the sidecar is not as we left it AND its
/// crop is not what our params project to. Our own write-behind makes the sidecar newer, which proves nothing.
#[test]
fn lightrooms_later_crop_wins_but_our_own_write_never_counts_as_an_outside_edit() {
    let dir = scratch("lrlater");
    let (cat, _) = Catalog::open_at(&dir.join("catalog.slcat"), None).unwrap();
    let shoot = dir.join("shoot");
    std::fs::create_dir_all(&shoot).unwrap();
    let media = shoot.join("IMG_0001.CR3");
    std::fs::write(&media, b"raw").unwrap(); // not a real raw: its own orientation reads as 1
    let key = storylight_catalog::canon(&media.to_string_lossy());
    let crop_left = |cat: &Catalog| -> f64 {
        let (json, _) = cat.develop_get(&key).unwrap().expect("an edit");
        serde_json::from_str::<serde_json::Value>(&json).unwrap()["crop_left"].as_f64().unwrap_or(f64::NAN)
    };
    // What Lightroom does: rewrite the sidecar, keeping our namespace (the untested assumption, #333/#92), with another crop.
    let lightroom_edits = |from: &str, to: &str| {
        std::thread::sleep(std::time::Duration::from_millis(60));
        let side = xmp::sidecar_path(&media);
        let text = std::fs::read_to_string(&side).unwrap();
        assert!(text.contains(from), "{text}");
        std::fs::write(&side, text.replace(from, to)).unwrap();
    };

    cat.develop_set(&key, r#"{"exposure":0.5,"crop_left":0.1,"crop_right":0.1}"#).unwrap();
    drain(&cat, &media);
    // We wrote it a moment ago: not an outside edit.
    assert_eq!(cat.seed_dir_from_sidecars(&shoot).unwrap().counts().1, 0, "no edit taken in");
    assert!((crop_left(&cat) - 0.1).abs() < 1e-9);

    // Lightroom changes the crop afterwards: its geometry wins, our sliders stay.
    lightroom_edits(r#"crs:CropLeft="0.100000""#, r#"crs:CropLeft="0.300000""#);
    let (_, edits) = cat.seed_dir_from_sidecars(&shoot).unwrap().counts();
    assert_eq!(edits, 1);
    assert!((crop_left(&cat) - 0.3).abs() < 1e-6, "Lightroom's crop is taken in");
    let (json, _) = cat.develop_get(&key).unwrap().unwrap();
    assert!(json.contains(r#""exposure":0.5"#), "our sliders are untouched: {json}");
    // And it is not news the second time.
    assert_eq!(cat.seed_dir_from_sidecars(&shoot).unwrap().counts().1, 0, "no edit taken in");

    // Our next drain writes Lightroom's crop back out as ours, and stamps the sidecar again.
    drain(&cat, &media);

    // A sidecar with no recorded stamp (written before stamps were kept): the current one becomes the baseline, nothing is imported.
    for (k, _) in cat.meta_prefixed("sidecar_stamp:").unwrap() {
        cat.meta_take(&k).unwrap();
    }
    lightroom_edits(r#"crs:CropLeft="0.300000""#, r#"crs:CropLeft="0.350000""#);
    cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert!((crop_left(&cat) - 0.3).abs() < 1e-6, "no baseline: not imported");
    lightroom_edits(r#"crs:CropLeft="0.350000""#, r#"crs:CropLeft="0.450000""#);
    cat.seed_dir_from_sidecars(&shoot).unwrap();
    assert!((crop_left(&cat) - 0.45).abs() < 1e-6, "with the baseline taken, the next outside change is");
    let _ = std::fs::remove_dir_all(&dir);
}
