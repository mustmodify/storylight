//! The rendered-preview cache (#605): a photo as Develop would draw it, kept as a JPEG on disk so
//! full-view and the preview-view can show an edited photo without decoding the raw.
//!
//! A cached picture is keyed by what it was made from: the file's identity (its path in canonical
//! form, mtime and size, as the thumbnail cache keys a file), the stored Develop edit as text, the
//! long edge it was drawn at and [`RENDER_VERSION`]. An edit is simply a new key: the old picture
//! stays until the sweep takes it, and nothing has to be told that a photo changed. Raise
//! [`RENDER_VERSION`] when the pipeline changes how a photo looks, and every picture drawn before
//! it is passed over.
//!
//! This module only keeps and finds the bytes; drawing one is the app's (it needs the graphics
//! device). The folder is `rendered` under [`crate::localdata::local_data_dir`], disposable like
//! the thumbnails.

use std::fs;
use std::path::PathBuf;

use crate::{pathkey, write_atomic};

/// What a picture was drawn by. Bump it when the pipeline changes a photo's look: the look fingerprint test (`crates/pipeline/src/tests/look_fingerprint.rs`
/// for the raw path and `app/src-tauri/src/rendered.rs` for the whole cache path) fails with "the look changed: raise RENDER_VERSION and update the table"
/// when a synthetic frame's picture differs from [`LOOK_TABLE`], so a look change cannot land without the bump (#1038).
/// 2: raised on 12-13 (it had stood at 1 since 09-20 through 44 shader commits and #1000 step 2's R5 highlights).
/// 3: raised on 12-15 for #999 (the demosaic keeps the raw's signed values below black, so a full-size draw differs near black).
/// 4: raised on 12-17 for #1079 (the Light tables are made monotonic: Highlights, Whites, Contrast, Blacks and Shadows draw a little differently).
/// 5: raised on 12-23 for #1129 (the last row of an odd-height shrunk picture was drawn from a far mip level).
/// 6: raised on 12-23 for #1129 (the installer carries DXC: covers and previews drawn with FXC, which may have the film-scan dots, are drawn once more).
/// 7: raised on 12-24 for #1146 (Saturation -100 is grey in the darkest pixels of a raw too, which kept their colour).
/// 8: raised on 12-24 for #1158 (pictures drawn on an Intel UHD 630 could be saved speckled; no look change, they are drawn once more).
/// 9: raised on 12-24 for #1161 (the same PC: raws' and removed spots' copies could come out wrong too; no look change).
pub const RENDER_VERSION: u32 = 9;

/// The look fingerprint (#1038): for each synthetic frame and edit of the tests named at [`RENDER_VERSION`], a hash of the picture it draws (8-bit,
/// as [`look_hash`] makes it). A picture that changes with no change to this table is a look change that did not raise [`RENDER_VERSION`]. Update the
/// table, and raise the version, in the same commit as the change that moves a pixel; a change that moves none (a refactor, a comment) leaves it alone.
/// The `table:` rows hash the DATA of the camera-keyed tables the render path reads (what they answer), not their source text.
pub const LOOK_TABLE: &[(&str, &str)] = &[
    ("raw/chart/defaults/fit", "0cc9b652f960b2cb"),
    ("raw/chart/grey-dark/fit", "ba8abdf9c3018d48"),
    ("raw/chart/exposure+1/fit", "ca67fb63f732dd2b"),
    ("raw/chart/hsl/fit", "eff0dc65c1f0dcec"),
    ("raw/chart/tone/fit", "f5e042157cb077cd"),
    ("raw/chart/crop25-mhc/fit", "63072985ef108c2e"),
    ("raw/chart/crop25-rcd/fit", "67b0886fb01a14eb"),
    ("raw/chart/defaults/full-mhc", "fc098d05cfc53abb"),
    ("raw/chart/defaults/full-rcd", "630320db37366c05"),
    ("raw/ramp/defaults/fit", "c6e8ffc33028121f"),
    ("raw/ramp/grey-dark/fit", "dac41ac19ac7127b"),
    ("raw/ramp/exposure+1/fit", "051a893ba0e9cc69"),
    ("raw/ramp/hsl/fit", "935c739bc257257d"),
    ("raw/ramp/tone/fit", "288b50db81b00f9c"),
    ("raw/ramp/crop25-mhc/fit", "9ccd384f4bcda1ec"),
    ("raw/ramp/crop25-rcd/fit", "c6031e890e72e88f"),
    ("raw/ramp/defaults/full-mhc", "93716111501194e7"),
    ("raw/ramp/defaults/full-rcd", "d218640798534a47"),
    ("raw/r5-14888-highlights/defaults/fit", "f875b8a71f4261aa"),
    ("raw/r5-14888-highlights/grey-dark/fit", "758628e0cfb77860"),
    ("raw/r5-14888-highlights/exposure+1/fit", "9bfda82c5d93ecd6"),
    ("raw/r5-14888-highlights/hsl/fit", "7c11726b8b7a4ef5"),
    ("raw/r5-14888-highlights/tone/fit", "6d12dc78b835474c"),
    ("raw/r5-14888-highlights/crop25-mhc/fit", "5049e96621557ea4"),
    ("raw/r5-14888-highlights/crop25-rcd/fit", "a7e4f32dd445107e"),
    ("raw/r5-14888-highlights/defaults/full-mhc", "5a8ca5823cbcc327"),
    ("raw/r5-14888-highlights/defaults/full-rcd", "19f4fe7179b0f2c5"),
    ("raw/r5-14008-highlights/defaults/fit", "71f25348c9b5eb1f"),
    ("raw/r5-14008-highlights/grey-dark/fit", "cce07a849944a007"),
    ("raw/r5-14008-highlights/exposure+1/fit", "9b994c4696220678"),
    ("raw/r5-14008-highlights/hsl/fit", "4ee1d9839940b138"),
    ("raw/r5-14008-highlights/tone/fit", "1c07e453d4b4507d"),
    ("raw/r5-14008-highlights/crop25-mhc/fit", "8db2574fb89dbe9d"),
    ("raw/r5-14008-highlights/crop25-rcd/fit", "4403b75d798aa29f"),
    ("raw/r5-14008-highlights/defaults/full-mhc", "39fa1ab21ad8a438"),
    ("raw/r5-14008-highlights/defaults/full-rcd", "a4e9a6d3406bfbf2"),
    ("raw/other-14888-highlights/defaults/fit", "b9148a0b71444c40"),
    ("raw/other-14888-highlights/grey-dark/fit", "3fd4de4859a22bff"),
    ("raw/other-14888-highlights/exposure+1/fit", "15068047f46a18aa"),
    ("raw/other-14888-highlights/hsl/fit", "1251369e920bd373"),
    ("raw/other-14888-highlights/tone/fit", "76af705435cf2e05"),
    ("raw/other-14888-highlights/crop25-mhc/fit", "5049e96621557ea4"),
    ("raw/other-14888-highlights/crop25-rcd/fit", "a7e4f32dd445107e"),
    ("raw/other-14888-highlights/defaults/full-mhc", "cda937c60031556a"),
    ("raw/other-14888-highlights/defaults/full-rcd", "5604287eb0f1009a"),
    ("table:rawwhite", "a9119e6319d1c2f8"),
    ("app/ramp/defaults", "68ea8fe78365704d"),
    ("app/ramp/exposure+1", "16aa778441612a8e"),
    ("app/ramp/hsl", "5b806f9889ca2198"),
    ("app/ramp/mask", "305d7cba71e57621"),
    ("app/ramp/crop", "7fda7892fd83ee31"),
    ("app/chart/defaults", "67ea3f8e349e1f82"),
    ("app/chart/exposure+1", "b24c825b785395ee"),
    ("app/chart/hsl", "8bb64d558cd455c3"),
    ("app/chart/mask", "4ce6ace855cd5b1e"),
    ("app/chart/crop", "44eedfd93ba05541"),
];

/// The shader compilers that have rows (#1129), by the id `storylight_pipeline::dxc::Choice::id` gives, each with the rows where it draws
/// differently from [`LOOK_TABLE`] (the Windows SDK's DXC). Every difference measured is one 8-bit step.
pub const LOOK_COMPILERS: &[(&str, &[(&str, &str)])] = &[
    ("dxc-sdk", &[]),
    // Microsoft.Direct3D.DXC 1.10.2611.19, what the installer carries
    ("dxc-1.10", &[
        ("raw/chart/defaults/full-mhc", "accf518b79694dc1"),
        ("raw/ramp/crop25-rcd/fit", "09980ee4054befb3"),
        ("raw/ramp/defaults/full-rcd", "4fb3bb0d6c6cce6c"),
        ("raw/r5-14888-highlights/defaults/full-rcd", "4a67b81ea982728d"),
        ("raw/r5-14008-highlights/defaults/full-rcd", "2fd366587b89d498"),
        ("raw/other-14888-highlights/defaults/full-rcd", "d327d88402fc793f"),
    ]),
    // the fallback with neither
    ("fxc", &[
        ("raw/chart/defaults/full-mhc", "77aa252e60c27e07"),
        ("raw/chart/defaults/full-rcd", "1832f6d495d3ef24"),
        ("raw/ramp/hsl/fit", "b530900cc40f9207"),
        ("raw/ramp/crop25-rcd/fit", "1c90a9cb46d308fb"),
        ("raw/ramp/defaults/full-mhc", "1ae16b28d7daad9c"),
        ("raw/ramp/defaults/full-rcd", "638887f31b4b8776"),
        ("raw/r5-14888-highlights/hsl/fit", "406d6bb6209f2fbc"),
        ("raw/r5-14888-highlights/crop25-rcd/fit", "03b572215cc4adca"),
        ("raw/r5-14888-highlights/defaults/full-rcd", "c6ea38364546d892"),
        ("raw/r5-14008-highlights/hsl/fit", "5f5ea61fd5cbee31"),
        ("raw/r5-14008-highlights/crop25-rcd/fit", "9894b067587ef027"),
        ("raw/r5-14008-highlights/defaults/full-mhc", "1b15d2e4cb9e2dfa"),
        ("raw/r5-14008-highlights/defaults/full-rcd", "afc7a63a91222f49"),
        ("raw/other-14888-highlights/hsl/fit", "d912de2415181429"),
        ("raw/other-14888-highlights/crop25-rcd/fit", "03b572215cc4adca"),
        ("raw/other-14888-highlights/defaults/full-rcd", "1d925529b9b56f2a"),
        ("app/ramp/hsl", "3c31033ec850132c"),
    ]),
];

/// The hash of a drawn picture: its size and 8-bit pixels, the first 16 hex digits of a blake3.
pub fn look_hash(w: u32, h: u32, rgb: &[u8]) -> String {
    let mut hasher = blake3::Hasher::new();
    hasher.update(&w.to_le_bytes());
    hasher.update(&h.to_le_bytes());
    hasher.update(rgb);
    hasher.finalize().to_hex().to_string()[..16].to_string()
}

/// The look fingerprint's verdict on `rows` (`(name, hash)` as a test drew them with `compiler`): None when each is that compiler's, else the message
/// that fails the test, with every differing row and the rows to paste. `what` names the test.
pub fn look_mismatch(compiler: &str, rows: &[(String, String)], what: &str) -> Option<String> {
    if !LOOK_COMPILERS.iter().any(|(c, _)| *c == compiler) {
        return Some(format!("no look rows for the shader compiler \"{compiler}\" ({what}): add it to LOOK_COMPILERS"));
    }
    let wrong: Vec<String> = rows
        .iter()
        .filter(|(n, h)| look_expected(compiler, n) != Some(h.as_str()))
        .map(|(n, h)| format!("{n}: table has {:?}, drawn {h}", look_expected(compiler, n)))
        .collect();
    if wrong.is_empty() {
        return None;
    }
    let table: String = rows.iter().map(|(n, h)| format!("    (\"{n}\", \"{h}\"),\n")).collect();
    Some(format!("the look changed: raise RENDER_VERSION and update the table ({what}, compiler {compiler}). Differing rows:\n  {}\nThe rows for LOOK_TABLE (replace this test's):\n{table}", wrong.join("\n  ")))
}

/// The hash `compiler` should draw for the row `name`: its own where it differs, else [`LOOK_TABLE`]'s.
pub fn look_expected(compiler: &str, name: &str) -> Option<&'static str> {
    let own = LOOK_COMPILERS.iter().find(|(c, _)| *c == compiler)?.1;
    own.iter().chain(LOOK_TABLE).find(|(n, _)| *n == name).map(|(_, h)| *h)
}

/// How large the folder may grow before a sweep trims it: a 2560 px picture of a 45 MP R5 frame is
/// about 1.6 MB at the quality it is kept at (measured, #645: 1,576 KB), so 1,000 photos are ~1.6 GB
/// and 12 GB holds about 7,500. Provisional (the Code Reviewer's call, 2026-09-20, until the Tech
/// Lead confirms; the disk budget is #633): one constant, so it is easy to change. Sharpness is
/// not traded for disk: JW's complaint was blurry tiles.
pub const RENDERED_MAX_BYTES: u64 = 12 * 1024 * 1024 * 1024;

/// The cache folder.
pub fn rendered_dir() -> PathBuf {
    crate::localdata::local_data_dir().join("rendered")
}

/// The key of the picture of `path` with the stored edit `edit` (the Develop JSON as saved; empty
/// for a photo with none) at `long_edge` pixels. None when the file cannot be read.
pub fn rendered_key(path: &str, edit: &str, long_edge: u32) -> Option<String> {
    rendered_key_at(RENDER_VERSION, path, edit, long_edge)
}

/// [`rendered_key`] as a build of `version` would make it (the test of what a bump does).
pub(crate) fn rendered_key_at(version: u32, path: &str, edit: &str, long_edge: u32) -> Option<String> {
    let md = fs::metadata(path).ok()?;
    let mtime = md.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?;
    let mut h = blake3::Hasher::new();
    h.update(pathkey::canon(path).as_bytes());
    h.update(&mtime.as_secs().to_le_bytes());
    h.update(&md.len().to_le_bytes());
    h.update(&(edit.len() as u64).to_le_bytes());
    h.update(edit.as_bytes());
    h.update(&long_edge.to_le_bytes());
    h.update(&version.to_le_bytes());
    if let Some(m) = crate::multiexp::marker(path) {
        h.update(&m);
    }
    Some(h.finalize().to_hex().to_string())
}

/// The cached picture for `key`, if it is on disk.
pub fn rendered_try(key: &str) -> Option<Vec<u8>> {
    try_in(&rendered_dir(), key)
}

/// Keep `bytes` under `key`. Written whole or not at all, so a reader never sees half a picture.
pub fn rendered_put(key: &str, bytes: &[u8]) {
    put_in(&rendered_dir(), key, bytes);
}

/// Whether the picture for `key` is already drawn: a stat, not a read.
pub fn rendered_has(key: &str) -> bool {
    has_in(&rendered_dir(), key)
}

/// Note that `key` is the newest picture drawn for `path`, so a tile can keep showing it while an
/// edit's new picture is drawn (#645).
pub fn rendered_last_set(path: &str, key: &str) {
    rendered_last_set_as(path, key, RENDER_VERSION);
}

/// [`rendered_last_set`] naming the render version the picture was drawn with (a test's way to make an older one).
#[doc(hidden)]
pub fn rendered_last_set_as(path: &str, key: &str, version: u32) {
    let _ = fs::create_dir_all(rendered_dir());
    let _ = write_atomic(&last_file(&rendered_dir(), path), format!("{key}\n{version}").as_bytes());
}

/// Whether the newest picture drawn for `path` was drawn by this [`RENDER_VERSION`]. A note with no version is an older one (#1157).
pub fn rendered_last_current(path: &str) -> bool {
    let text = fs::read_to_string(last_file(&rendered_dir(), path)).unwrap_or_default();
    text.lines().nth(1).and_then(|v| v.trim().parse::<u32>().ok()) == Some(RENDER_VERSION)
}

/// The key of the newest picture drawn for `path`, if one was noted.
pub fn rendered_last_get(path: &str) -> Option<String> {
    let text = fs::read_to_string(last_file(&rendered_dir(), path)).ok()?;
    let key = text.lines().next().unwrap_or_default().trim();
    (!key.is_empty()).then(|| key.to_string())
}

fn has_in(dir: &std::path::Path, key: &str) -> bool {
    fs::metadata(dir.join(format!("{key}.jpg"))).is_ok_and(|m| m.is_file() && m.len() > 0)
}

fn last_file(dir: &std::path::Path, path: &str) -> PathBuf {
    let name = blake3::hash(pathkey::canon(path).as_bytes()).to_hex();
    dir.join(format!("{name}.last"))
}

/// Trim the folder to `max_bytes`, oldest written first (see [`crate::thumb_cache_sweep`]), but
/// never a picture written at or after `keep_since`: the launch sweep passes the moment the app
/// started, so it cannot delete what the render fill drew this session, whatever the cap (#645).
/// Returns `(files_removed, bytes_freed)`.
pub fn rendered_sweep(max_bytes: u64, keep_since: std::time::SystemTime) -> (usize, u64) {
    crate::sweep_dir_keeping(&rendered_dir(), max_bytes, Some(keep_since))
}

// The folder is a parameter underneath so the tests keep a folder of their own: a test that
// redirects the process's local-data folder makes every other test that reads it wait or fail.
fn try_in(dir: &std::path::Path, key: &str) -> Option<Vec<u8>> {
    let bytes = fs::read(dir.join(format!("{key}.jpg"))).ok()?;
    (!bytes.is_empty()).then_some(bytes)
}

fn put_in(dir: &std::path::Path, key: &str, bytes: &[u8]) {
    let _ = fs::create_dir_all(dir);
    let _ = write_atomic(&dir.join(format!("{key}.jpg")), bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-rendered-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        fs::create_dir_all(&d).unwrap();
        d
    }

    /// #1038: a build with another `RENDER_VERSION` misses every picture an older one kept, and the same version finds its own.
    #[test]
    fn a_changed_render_version_misses_the_cache() {
        let d = scratch("version");
        let file = d.join("a.jpg");
        fs::write(&file, b"pixels").unwrap();
        let p = file.to_string_lossy().into_owned();
        let (old, now) = (rendered_key_at(RENDER_VERSION - 1, &p, "{}", 2560).unwrap(), rendered_key(&p, "{}", 2560).unwrap());
        assert_ne!(old, now, "raising the version is a new key for every photo");
        assert_eq!(now, rendered_key_at(RENDER_VERSION, &p, "{}", 2560).unwrap(), "the same version finds its own");
    }

    /// #1129: a compiler is checked against its own rows, and one with none is named rather than checked against another's.
    #[test]
    fn each_shader_compiler_has_its_own_look_rows() {
        let row = "raw/ramp/defaults/full-rcd";
        let (sdk, shipped) = (look_expected("dxc-sdk", row), look_expected("dxc-1.10", row));
        assert!(sdk.is_some() && shipped.is_some() && sdk != shipped, "{sdk:?} {shipped:?}");
        assert_eq!(look_expected("dxc-1.10", "raw/chart/defaults/fit"), look_expected("dxc-sdk", "raw/chart/defaults/fit"), "a row it draws the same");
        let rows = vec![(row.to_string(), sdk.unwrap().to_string())];
        assert!(look_mismatch("dxc-sdk", &rows, "t").is_none());
        assert!(look_mismatch("dxc-1.10", &rows, "t").is_some_and(|m| m.contains("dxc-1.10")));
        assert!(look_mismatch("dxc-9", &rows, "t").is_some_and(|m| m.contains("no look rows") && m.contains("dxc-9")));
        for (c, own) in LOOK_COMPILERS {
            assert!(own.iter().all(|(n, h)| LOOK_TABLE.iter().any(|(t, th)| t == n && th != h)), "{c}: each own row names a table row and differs from it");
        }
    }

    /// #1038: the look table has each row once, and the version is the one the table was made under or later (it was 1 until 12-13).
    #[test]
    fn the_look_table_has_each_row_once() {
        let mut names: Vec<&str> = LOOK_TABLE.iter().map(|(n, _)| *n).collect();
        let n = names.len();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), n, "a row twice");
        assert!(n > 0 && RENDER_VERSION >= 2);
    }

    #[test]
    fn a_picture_is_found_under_its_key_and_an_edit_is_a_new_key() {
        let root = scratch("find");
        let dir = root.join("rendered");
        let photo = root.join("A.CR3");
        fs::write(&photo, b"raw bytes").unwrap();
        let p = photo.to_string_lossy().into_owned();

        let plain = rendered_key(&p, "", 2560).unwrap();
        assert!(try_in(&dir, &plain).is_none(), "nothing yet");
        put_in(&dir, &plain, b"jpeg one");
        assert_eq!(try_in(&dir, &plain).as_deref(), Some(&b"jpeg one"[..]));

        let edited = rendered_key(&p, r#"{"exposure":0.5}"#, 2560).unwrap();
        assert_ne!(plain, edited, "an edit is a new key");
        assert!(try_in(&dir, &edited).is_none(), "the edited photo has no picture until one is drawn");
        assert_eq!(try_in(&dir, &plain).as_deref(), Some(&b"jpeg one"[..]), "the old picture stays");
        assert_ne!(plain, rendered_key(&p, "", 800).unwrap(), "a size is a key");
        assert_eq!(plain, rendered_key(&p, "", 2560).unwrap(), "the same inputs, the same key");
        // A multiple exposure's key carries the un-bake marker (#716): the copy made before it misses, a normal photo's
        // key is what it was.
        crate::multiexp::mark([p.as_str()]);
        assert_ne!(plain, rendered_key(&p, "", 2560).unwrap(), "a marked photo has a new key");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_sweep_never_takes_what_was_written_since_it_was_told_to_keep_it() {
        let root = scratch("keep");
        let dir = root.join("rendered");
        fs::create_dir_all(&dir).unwrap();
        let hour = std::time::Duration::from_secs(3600);
        let old_time = std::time::SystemTime::now() - hour * 2;
        for k in ["old1", "old2"] {
            let f = dir.join(format!("{k}.jpg"));
            fs::write(&f, vec![1u8; 1000]).unwrap();
            fs::File::options().write(true).open(&f).unwrap().set_modified(old_time).unwrap();
        }
        let since = std::time::SystemTime::now() - hour;
        for k in ["new1", "new2", "new3"] {
            fs::write(dir.join(format!("{k}.jpg")), vec![2u8; 1000]).unwrap();
        }
        // 5,000 bytes against a cap of 1,000: far over. Only the two old files may go.
        let (n, freed) = crate::sweep_dir_keeping(&dir, 1000, Some(since));
        assert_eq!((n, freed), (2, 2000), "the older pictures go, the ones written this session stay");
        let left = |k: &str| dir.join(format!("{k}.jpg")).is_file();
        assert!(!left("old1") && !left("old2") && left("new1") && left("new2") && left("new3"));
        // Without the protection the same folder is cut to the cap.
        let (n2, _) = crate::sweep_dir_keeping(&dir, 1000, None);
        assert!(n2 >= 2, "unprotected, the cap is the cap ({n2} removed)");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn has_is_a_stat_and_the_last_key_of_a_path_is_kept_whatever_its_spelling() {
        let root = scratch("last");
        let dir = root.join("rendered");
        assert!(!has_in(&dir, "k1"));
        put_in(&dir, "k1", b"jpeg");
        assert!(has_in(&dir, "k1"), "found after it is put");
        let _ = fs::create_dir_all(&dir);
        let _ = write_atomic(&last_file(&dir, "E:\\Shoot\\A.CR3"), b"k1");
        let text = fs::read_to_string(last_file(&dir, "e:/shoot/a.cr3")).unwrap();
        assert_eq!(text, "k1", "one path, one note, however it is spelled");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_changed_file_or_spelling_of_its_path_is_found_or_missed_as_it_should() {
        let root = scratch("identity");
        let photo = root.join("B.CR3");
        fs::write(&photo, b"first").unwrap();
        let p = photo.to_string_lossy().into_owned();
        let key = rendered_key(&p, "", 2560).unwrap();

        // The catalog spells paths in lower case, the disk in its own case, either slash.
        let lower = p.to_lowercase().replace('\\', "/");
        assert_eq!(rendered_key(&lower, "", 2560).unwrap(), key, "one file, one key, however its path is spelled");

        // The same path with other contents (a different size) is another photo.
        fs::write(&photo, b"a longer second version").unwrap();
        assert_ne!(rendered_key(&p, "", 2560).unwrap(), key, "a changed file is a new key");
        assert!(rendered_key(&root.join("missing.cr3").to_string_lossy(), "", 2560).is_none(), "an unreadable file has no key");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn a_newer_render_version_passes_over_older_pictures() {
        let root = scratch("version-sweep");
        let photo = root.join("C.CR3");
        fs::write(&photo, b"raw").unwrap();
        let p = photo.to_string_lossy().into_owned();
        // What the key would be under another version: same inputs, the version bytes changed.
        let md = fs::metadata(&photo).unwrap();
        let mtime = md.modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap();
        let mut h = blake3::Hasher::new();
        h.update(pathkey::canon(&p).as_bytes());
        h.update(&mtime.as_secs().to_le_bytes());
        h.update(&md.len().to_le_bytes());
        h.update(&0u64.to_le_bytes());
        h.update(&2560u32.to_le_bytes());
        h.update(&(RENDER_VERSION + 1).to_le_bytes());
        let next = h.finalize().to_hex().to_string();
        assert_ne!(rendered_key(&p, "", 2560).unwrap(), next, "the version is part of the key");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_sweep_takes_the_oldest_pictures_first_and_leaves_the_rest() {
        let root = scratch("sweep");
        let dir = root.join("rendered");
        fs::create_dir_all(&dir).unwrap();
        let t0 = std::time::SystemTime::now() - std::time::Duration::from_secs(1000);
        for (i, name) in ["old", "mid", "new"].iter().enumerate() {
            let path = dir.join(format!("{name}.jpg"));
            fs::write(&path, vec![0u8; 1000]).unwrap();
            let f = fs::File::options().write(true).open(&path).unwrap();
            f.set_modified(t0 + std::time::Duration::from_secs(100 * i as u64)).unwrap();
        }
        assert_eq!(crate::sweep_dir(&dir, 10_000), (0, 0), "under the cap nothing goes");
        let (n, freed) = crate::sweep_dir(&dir, 1500);
        assert!(n >= 2 && freed >= 2000, "{n} {freed}");
        assert!(dir.join("new.jpg").exists() && !dir.join("old.jpg").exists(), "the oldest went first");
        let _ = fs::remove_dir_all(&root);
    }
}
