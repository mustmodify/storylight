//! Rendered pictures (#605): a photo as Develop draws it, at a fixed long edge, kept in the
//! rendered-preview cache (`storylight_ingest::rendered`) so full-view and the preview-view show an
//! edited photo without a raw decode on the way. The first view of a photo draws it (the raw
//! decode, the half-size working image, the same shaders as Develop and Export); every later one
//! reads the file. An edit is a new cache key, so there is nothing to invalidate.
//!
//! Served to the page over the `rendered://` scheme (`main.rs`, `rendered_response`).

use storylight_catalog::Catalog;
use storylight_ingest::export_file::{encode_jpeg, ExportMeta};
use storylight_ingest::rendered::{rendered_key, rendered_put, rendered_try};
use storylight_pipeline::CancelFlag;

/// The long edge full-view and the preview-view ask for (to be checked against the screen).
pub const LONG_EDGE: u32 = 2560;

/// JPEG quality of a rendered picture: it is looked at, not delivered.
const QUALITY: u8 = 88;

/// The stored edit as the cache keys it: the Develop JSON as saved, or empty for none.
fn stored_text(cat: &Catalog, path: &str) -> String {
    cat.develop_get(path).ok().flatten().map(|(json, _)| json).unwrap_or_default()
}

/// A rendered picture's key for `path` as it is now (its file and its stored edit).
fn key_for(cat: &Catalog, path: &str, long_edge: u32) -> Option<String> {
    rendered_key(path, &stored_text(cat, path), long_edge)
}

/// Trim the rendered-picture folder to `max_bytes` once, on its own low-priority thread (#605): a
/// chore by every measure, nobody waits on it, and it only touches our own disposable cache. Once
/// per launch is enough, as for the thumbnails (main.rs). The handle is for the test.
pub fn sweep_on_launch(max_bytes: u64) -> std::io::Result<std::thread::JoinHandle<(usize, u64)>> {
    std::thread::Builder::new().name("rendered-sweep".into()).spawn(move || {
        let (n, bytes) = storylight_ingest::rendered::rendered_sweep(max_bytes);
        if n > 0 {
            crate::applog::sys(&format!("rendered-picture cache swept: {n} file(s), {} MB freed", bytes / (1024 * 1024)));
        }
        (n, bytes)
    })
}

/// The picture if it is already drawn: a file read, no graphics device.
pub fn cached(cat: &Catalog, path: &str, long_edge: u32) -> Option<Vec<u8>> {
    rendered_try(&key_for(cat, path, long_edge)?)
}

/// The cached picture as pixels, for Develop to put on its viewport before the raw has decoded:
/// the photo as full-view showed it, edits included. None when nothing is drawn for it yet.
pub fn cached_rgba8(cat: &Catalog, path: &str, long_edge: u32) -> Option<(Vec<u8>, u32, u32)> {
    let img = image::load_from_memory(&cached(cat, path, long_edge)?).ok()?.to_rgba8();
    let (w, h) = img.dimensions();
    Some((img.into_raw(), w, h))
}

/// The picture of `path` at `long_edge`, and whether it came from the cache. Drawn, encoded and
/// kept when it is not there. An unreadable photo, or one that cannot be drawn, is an error with
/// the plain reason, and nothing is kept.
pub fn render(cat: &Catalog, path: &str, long_edge: u32) -> Result<(Vec<u8>, bool), String> {
    let key = key_for(cat, path, long_edge).ok_or_else(|| format!("could not read {path}"))?;
    if let Some(bytes) = rendered_try(&key) {
        return Ok((bytes, true));
    }
    let developed = crate::export::develop_photo(cat, path, Some(long_edge), &CancelFlag::default(), &mut |_, _| true)
        .map_err(|f| f.message())?;
    let img = developed.image;
    let bytes = encode_jpeg(&img.rgb, img.w, img.h, QUALITY, &ExportMeta::default()).map_err(|e| format!("{e:#}"))?;
    rendered_put(&key, &bytes);
    Ok((bytes, false))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use storylight_ingest::pathkey;

    /// A catalog and a folder of small pictures to draw, in a temp folder of the test's own.
    fn fixture(name: &str) -> (std::path::PathBuf, Arc<Catalog>, std::path::PathBuf) {
        let root = std::env::temp_dir().join(format!("sl-rendered-app-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let coll = root.join("Shoot");
        std::fs::create_dir_all(&coll).unwrap();
        let cat = Arc::new(Catalog::open_at(&root.join("t.slcat"), None, None).unwrap().0);
        cat.collection_add(&pathkey::canon_keep_case(&coll.to_string_lossy()), "Shoot", "registered").unwrap();
        (root, cat, coll)
    }

    fn picture(path: &std::path::Path, w: u32, h: u32) {
        image::RgbImage::from_fn(w, h, |x, y| image::Rgb([(x % 251) as u8, (y % 241) as u8, 90])).save(path).unwrap();
    }

    /// The launch sweep takes a folder over its cap down under it, oldest first, and leaves one
    /// under its cap alone.
    #[test]
    fn the_launch_sweep_trims_a_rendered_folder_over_its_cap() {
        let (root, _cat, _coll) = fixture("sweep");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        for k in ["k1", "k2", "k3"] {
            rendered_put(k, &[7u8; 1000]);
            std::thread::sleep(std::time::Duration::from_millis(30)); // distinct write times
        }
        let left = || std::fs::read_dir(storylight_ingest::rendered::rendered_dir()).unwrap().count();
        assert_eq!(sweep_on_launch(10_000).unwrap().join().unwrap(), (0, 0), "under its cap: nothing goes");
        assert_eq!(left(), 3);
        let (n, freed) = sweep_on_launch(2_500).unwrap().join().unwrap();
        assert_eq!((n, freed, left()), (1, 1000, 2), "over its cap: the oldest goes, down to 80% of it");
        assert!(rendered_try("k1").is_none() && rendered_try("k3").is_some(), "the oldest is the one gone");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Develop's first picture is the cached render when there is one (no GPU needed to read it).
    #[test]
    fn develop_opens_on_a_picture_full_view_drew() {
        let (root, cat, coll) = fixture("handoff");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();
        assert!(cached_rgba8(&cat, &a, 256).is_none(), "nothing drawn yet: Develop falls back to the camera's preview");
        let drawn = encode_jpeg(&vec![128u8; 64 * 32 * 3], 64, 32, QUALITY, &ExportMeta::default()).unwrap();
        rendered_put(&key_for(&cat, &a, 256).unwrap(), &drawn);
        let (rgba, w, h) = cached_rgba8(&cat, &a, 256).unwrap();
        assert_eq!((w, h), (64, 32), "the drawn picture, not the file's own pixels");
        assert_eq!(rgba.len(), 64 * 32 * 4);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Measurement, not a check (#605): `SL_MEASURE_RAW=<a raw> cargo test -p storylight --bin
    /// storylight measure_rendered -- --ignored --nocapture`. Draws the photo at 800 and 2560 px,
    /// twice each, and prints the time of each stage and the size of the file.
    #[test]
    #[ignore]
    fn measure_rendered() {
        let _own = crate::export::engine_test_lock();
        let Ok(raw) = std::env::var("SL_MEASURE_RAW") else { return };
        let (root, cat, _coll) = fixture("measure");
        for le in [800u32, 2560, 800, 2560] {
            let t0 = std::time::Instant::now();
            let d = crate::export::develop_photo(&cat, &raw, Some(le), &CancelFlag::default(), &mut |_, _| true)
                .map_err(|f| f.message())
                .unwrap();
            let t1 = std::time::Instant::now();
            let img = d.image;
            let bytes = encode_jpeg(&img.rgb, img.w, img.h, QUALITY, &ExportMeta::default()).unwrap();
            let t2 = std::time::Instant::now();
            let path = root.join(format!("m{le}.jpg"));
            std::fs::write(&path, &bytes).unwrap();
            let t3 = std::time::Instant::now();
            eprintln!(
                "MEASURE {le}px -> {}x{}: develop (decode + render) {} ms, encode {} ms, write {} ms, {} KB",
                img.w, img.h, (t1 - t0).as_millis(), (t2 - t1).as_millis(), (t3 - t2).as_millis(), bytes.len() / 1024
            );
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A picture is drawn once; the second ask reads the file. An edit draws a new one and
    /// leaves the old; nothing is enlarged; an unreadable photo is an error and keeps nothing.
    #[test]
    fn a_picture_is_drawn_once_an_edit_draws_another_and_a_missing_photo_keeps_nothing() {
        let _own = crate::export::engine_test_lock(); // one engine taker at a time (#609)
        if !crate::export::gpu_or_skip("a_picture_is_drawn_once") {
            return;
        }
        let (root, cat, coll) = fixture("once");
        let _cache = storylight_ingest::localdata::redirect_local_data(root.join("cache"));
        picture(&coll.join("a.png"), 400, 200);
        let a = coll.join("a.png").to_string_lossy().into_owned();

        let (first, hit) = render(&cat, &a, 256).unwrap();
        assert!(!hit, "the first ask draws the picture");
        assert_eq!(image::load_from_memory(&first).unwrap().to_rgb8().dimensions(), (256, 128), "fitted to the long edge");
        assert!(cached(&cat, &a, 256).is_some(), "and it is kept");
        let (again, hit) = render(&cat, &a, 256).unwrap();
        assert!(hit && again == first, "the second ask reads the file");

        let (big, _) = render(&cat, &a, 1000).unwrap();
        assert_eq!(image::load_from_memory(&big).unwrap().to_rgb8().dimensions(), (400, 200), "a source smaller than the edge is not enlarged");

        let spelled = a.replace('\\', "/").to_ascii_uppercase();
        cat.develop_set(&spelled, r#"{"exposure":2.0}"#).unwrap();
        assert!(cached(&cat, &a, 256).is_none(), "an edit is a new key: nothing is drawn for it yet");
        let (edited, hit) = render(&cat, &a, 256).unwrap();
        assert!(!hit && edited != first, "the edited photo is drawn again, and looks different");

        let gone = coll.join("gone.png").to_string_lossy().into_owned();
        assert!(render(&cat, &gone, 256).is_err(), "a photo that is not there is an error");
        assert!(cached(&cat, &gone, 256).is_none(), "and keeps nothing");
        let _ = std::fs::remove_dir_all(&root);
    }
}
