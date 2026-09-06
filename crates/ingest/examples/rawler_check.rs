//! What the raw decoder (rawler) and Storylight's readers make of real files:
//! the check to run after changing rawler's version. Read-only on every path it
//! is given; `import` writes only under its scratch folder.
//!
//! `decode <file>...` prints one JSON line per file: the full decode (size,
//! samples per pixel, data type, orientation), the camera facts the catalog
//! stores (`read_exif`), `orientation_of`, and the 320 px thumbnail. A file
//! whose header does not look like a raw is reported as `skipped`, not decoded.
//!
//! `import <scratch> <file>...` copies the files into `<scratch>/card/DCIM`,
//! then does what the Import view does with a card: reads the thumbnails and
//! orientation from the card copies, imports with verify into `<scratch>/dest`,
//! and deletes the verified files from the card copy. Exits non-zero when any
//! step is not as expected.
//!
//! Usage: `cargo run -p storylight-ingest --example rawler_check -- decode <file>...`
//!        `cargo run -p storylight-ingest --example rawler_check -- import <scratch> <file>...`

use std::path::{Path, PathBuf};

use serde_json::json;

/// Run `f`, turning a panic into its message (the default hook still prints
/// where it happened).
fn guarded<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(f)).map_err(|e| {
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_else(|| "panic".into())
    })
}

/// The long and short edge of a JPEG, or why it is not one.
fn jpeg_size(bytes: &[u8]) -> Result<(u32, u32), String> {
    image::load_from_memory(bytes).map(|i| (i.width(), i.height())).map_err(|e| e.to_string())
}

fn thumb_of(p: &Path) -> Result<(u32, u32), String> {
    match guarded(|| storylight_ingest::thumbnail_jpeg(&p.to_string_lossy(), 320)) {
        Ok(Ok(bytes)) => jpeg_size(&bytes),
        Ok(Err(e)) => Err(e.to_string()),
        Err(panic) => Err(format!("panic: {panic}")),
    }
}

fn decode_json(p: &Path) -> serde_json::Value {
    match guarded(|| rawler::decode_file(p)) {
        Ok(Ok(raw)) => json!({
            "width": raw.width,
            "height": raw.height,
            "cpp": raw.cpp,
            "bps": raw.bps,
            "data": match &raw.data {
                rawler::RawImageData::Integer(v) => format!("integer x{}", v.len()),
                rawler::RawImageData::Float(v) => format!("float x{}", v.len()),
            },
            "photometric": format!("{:?}", raw.photometric),
            "orientation": format!("{:?}", raw.orientation),
            "xyz_to_cam_all_zero": raw.xyz_to_cam.iter().flatten().all(|v| *v == 0.0),
        }),
        Ok(Err(e)) => json!({ "error": format!("{e:?}") }),
        Err(panic) => json!({ "panic": panic }),
    }
}

/// The size of the picture one of rawler's extractors returns, or its error.
fn extracted(f: impl FnOnce() -> rawler::Result<image::DynamicImage>) -> serde_json::Value {
    match guarded(f) {
        Ok(Ok(img)) => json!([img.width(), img.height()]),
        Ok(Err(e)) => json!({ "error": format!("{e:?}") }),
        Err(panic) => json!({ "panic": panic }),
    }
}

fn decode(files: &[String]) {
    for f in files {
        let p = Path::new(f);
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned());
        // A zeroed or truncated header can make rawler attempt a multi-GB
        // allocation, which aborts the process past any `catch_unwind` (#127):
        // refuse such a file before rawler sees it, as every other reader does.
        if !storylight_ingest::looks_like_raw(p) {
            println!("{}", json!({ "file": name, "skipped": "unrecognizable raw header" }));
            continue;
        }
        let params = rawler::decoders::RawDecodeParams::default();
        let line = json!({
            "file": name,
            "decode": decode_json(p),
            "extract_thumbnail": extracted(|| rawler::analyze::extract_thumbnail_pixels(p, &params)),
            "extract_preview": extracted(|| rawler::analyze::extract_preview_pixels(p, &params)),
            "extract_full": extracted(|| rawler::analyze::extract_full_pixels(p, &params)),
            // Through text, as the catalog stores it (an f32 straight to a JSON
            // number would print 7.099999904632568 for 7.1).
            "exif": storylight_ingest::capture::read_exif(p)
                .and_then(|e| serde_json::to_string(&e).ok())
                .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()),
            "orientation_of": guarded(|| storylight_ingest::orientation_of(p)).map_err(|e| format!("panic: {e}")).ok(),
            "thumb": match thumb_of(p) { Ok((w, h)) => json!([w, h]), Err(e) => json!({ "error": e }) },
        });
        println!("{line}");
    }
}

/// Fails the run (once, at the end) and says what was wrong.
struct Checks(Vec<String>);

impl Checks {
    fn expect(&mut self, ok: bool, what: impl FnOnce() -> String) {
        let what = what();
        println!("{} {what}", if ok { "ok  " } else { "FAIL" });
        if !ok {
            self.0.push(what);
        }
    }
}

fn import(scratch: &Path, files: &[String]) -> Result<(), String> {
    if scratch.exists() && std::fs::read_dir(scratch).map_err(|e| e.to_string())?.next().is_some() {
        return Err(format!("{} is not empty", scratch.display()));
    }
    let originals: Vec<PathBuf> = files.iter().map(PathBuf::from).collect();
    if originals.iter().any(|p| p.starts_with(scratch)) {
        return Err("a file to import is inside the scratch folder".into());
    }
    let card_root = scratch.join("card");
    let dcim = card_root.join("DCIM").join("100CANON");
    let dest = scratch.join("dest");
    std::fs::create_dir_all(&dcim).map_err(|e| e.to_string())?;
    // The originals are only ever read; remember their size and time to prove it.
    let stamp = |p: &Path| std::fs::metadata(p).ok().map(|m| (m.len(), m.modified().ok()));
    let before: Vec<_> = originals.iter().map(|p| stamp(p)).collect();
    for p in &originals {
        let name = p.file_name().ok_or("no file name")?;
        std::fs::copy(p, dcim.join(name)).map_err(|e| format!("copy {}: {e}", p.display()))?;
    }

    let mut c = Checks(Vec::new());
    let groups = storylight_ingest::scan(&card_root.to_string_lossy(), "check-card", 600).map_err(|e| e.to_string())?;
    let shots: Vec<_> = groups.iter().flat_map(|g| g.shots.clone()).collect();
    c.expect(shots.len() == originals.len(), || format!("the card scan finds {} of {} files", shots.len(), originals.len()));

    // What the import grid shows: a thumbnail of the card file, turned upright.
    for s in &shots {
        let p = Path::new(&s.path);
        // As in `decode`, rawler never sees a file whose header does not look like
        // a raw (#127); the thumbnail below would refuse it too.
        if storylight_ingest::is_raw_path(p) && !storylight_ingest::looks_like_raw(p) {
            c.expect(false, || format!("{}: header does not look like a raw (not decoded)", s.filename));
            continue;
        }
        let exif = storylight_ingest::capture::read_exif(p);
        let (orientation, dims) = (guarded(|| storylight_ingest::orientation_of(p)).unwrap_or(1), exif.as_ref().and_then(|e| e.width.zip(e.height)));
        match (thumb_of(p), dims) {
            (Ok((tw, th)), Some((w, h))) => c.expect((tw >= th) == (w >= h), || {
                format!("{}: orientation {orientation}, thumbnail {tw}x{th} is {} like the {w}x{h} frame", s.filename, if (tw >= th) == (w >= h) { "upright" } else { "NOT upright" })
            }),
            (Ok((tw, th)), None) => println!("info {}: orientation {orientation}, thumbnail {tw}x{th} (no raw dimensions to compare)", s.filename),
            (Err(e), _) => c.expect(false, || format!("{}: no thumbnail: {e}", s.filename)),
        }
    }

    let mut copied = 0;
    for g in &groups {
        let out = storylight_ingest::import_group(&g.key, &g.shots, &dest, true, |_| {}, || {}).map_err(|e| e.to_string())?;
        c.expect(out.verified && out.failures.is_empty(), || format!("import verified {} files, failures: {:?}", out.copied, out.failures));
        copied += out.copied;
    }
    c.expect(copied == shots.len(), || format!("{copied} of {} files copied", shots.len()));
    for s in &shots {
        let (a, b) = (std::fs::read(&s.path).map_err(|e| e.to_string())?, std::fs::read(dest.join(&s.filename)).map_err(|e| e.to_string())?);
        c.expect(a == b, || format!("{}: the imported copy is byte-identical to the card file", s.filename));
    }

    // A card file with no copy must survive the delete.
    let stray = dcim.join("NOCOPY.JPG");
    if let Some(jpg) = originals.iter().find(|p| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("jpg"))) {
        std::fs::copy(jpg, &stray).map_err(|e| e.to_string())?;
    }
    let mut to_delete = shots.clone();
    if stray.exists() {
        let mut s = shots[0].clone();
        s.path = stray.to_string_lossy().into_owned();
        s.filename = "NOCOPY.JPG".into();
        s.size = std::fs::metadata(&stray).map_err(|e| e.to_string())?.len();
        to_delete.push(s);
    }
    let del = storylight_ingest::delete_verified_from_card(&to_delete, &dest, &[card_root.join("DCIM")]);
    println!("info delete: {del:?}");
    c.expect(del.deleted == shots.len() && del.failed.is_empty() && del.refused.is_none(), || format!("{} of {} verified card files deleted", del.deleted, shots.len()));
    c.expect(shots.iter().all(|s| !Path::new(&s.path).exists()), || "every verified card file is gone".into());
    c.expect(shots.iter().all(|s| dest.join(&s.filename).is_file()), || "every imported copy is still in the destination".into());
    if stray.exists() {
        c.expect(del.missing == ["NOCOPY.JPG"] && stray.is_file(), || format!("the card file with no copy is kept: missing {:?}", del.missing));
    }
    let after: Vec<_> = originals.iter().map(|p| stamp(p)).collect();
    c.expect(before == after, || "the originals' size and modified time are unchanged".into());

    if c.0.is_empty() { Ok(()) } else { Err(format!("{} check(s) failed", c.0.len())) }
}

fn main() {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("decode") => decode(&args.collect::<Vec<_>>()),
        Some("import") => {
            let scratch = PathBuf::from(args.next().expect("usage: import <scratch> <file>..."));
            let files: Vec<String> = args.collect();
            if let Err(e) = import(&scratch, &files) {
                eprintln!("IMPORT CHECK FAILED: {e}");
                std::process::exit(1);
            }
            println!("import check passed");
        }
        _ => eprintln!("usage: rawler_check decode <file>... | import <scratch> <file>..."),
    }
}
