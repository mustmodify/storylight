//! #1161: on an Intel UHD 630, pixels copied into a texture that does not allow storage came out as solid blocks, by chance.
//! So no texture is made to be copied into without it, but for the ones listed here, each with its reason.

use std::collections::BTreeMap;
use std::path::Path;

// #1161, measured on the PC that speckles (https://github.com/mustmodify/storylight/issues/1): textures of these formats were filled wrong there
// without storage usage. R8Unorm, R16Uint, R32Float, Rg8Unorm, Rgba8Unorm, Bgra8Unorm and Rgba16Float came out clean every time.
const AFFECTED: [&str; 4] = ["Rgba8Uint", "Rg16Uint", "Rgba16Uint", "Rgba32Float"];
const R8_CLEAN: &str = "R8Unorm: clean on the PC that speckles (github.com/mustmodify/storylight/issues/1)";
const R16_CLEAN: &str = "R16Uint: clean on the PC that speckles (github.com/mustmodify/storylight/issues/1)";
const CONTROL: &str = "the load check's own control or leftover: it has to be able to go wrong";
const CHECKED: &str = "the load check's copy of one of the app's textures, to see whether it goes wrong";
const TEST_ONLY: &str = "a test's own texture";

/// (file, the function it is made in, how many, why)
const ALLOWED: &[(&str, &str, usize, &str)] = &[
    ("crates/pipeline/src/lib.rs", "rasters_texture", 1, R8_CLEAN),
    ("crates/pipeline/src/lib.rs", "hi_rasters_texture", 1, R8_CLEAN),
    ("crates/pipeline/src/lib.rs", "fade_texture", 1, R8_CLEAN),
    ("crates/pipeline/src/lib.rs", "load_decoded", 1, R16_CLEAN),
    ("crates/pipeline/src/load_check.rs", "leave_noise", 1, CONTROL),
    ("crates/pipeline/src/load_check.rs", "control_texture", 1, CONTROL),
    ("crates/pipeline/src/load_check.rs", "layered_texture", 1, CHECKED),
    ("crates/pipeline/src/load_check.rs", "plane_texture", 1, CHECKED),
    ("crates/pipeline/src/load_check.rs", "convert_through_texture", 1, CONTROL),
    ("crates/pipeline/src/load_check.rs", "preview_through_texture", 1, CONTROL),
    ("crates/pipeline/src/lib.rs", "run_denoise_shaped", 1, TEST_ONLY),
    ("crates/pipeline/src/lib.rs", "run_gpu_pass_b", 1, TEST_ONLY),
];

fn rust_files(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("source folder") {
        let path = entry.expect("entry").path();
        if path.is_dir() {
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// The name in `line`, if it opens a function.
fn function(line: &str) -> Option<&str> {
    let at = line.find("fn ")?;
    let before = &line[..at];
    if !(before.trim().is_empty() || before.trim_start().starts_with("pub") || before.trim() == "unsafe") {
        return None;
    }
    line[at + 3..].split(|c: char| !(c.is_alphanumeric() || c == '_')).next()
}

/// Every line that asks for copies into a texture and not for storage, as (file, function) with how many.
fn found() -> BTreeMap<(String, String), usize> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let mut files = Vec::new();
    for dir in std::fs::read_dir(root.join("crates")).expect("crates") {
        let src = dir.expect("crate").path().join("src");
        if src.is_dir() {
            rust_files(&src, &mut files);
        }
    }
    rust_files(&root.join("app/src-tauri/src"), &mut files);
    assert!(files.len() > 20, "only {} source files found", files.len());
    let mut found = BTreeMap::new();
    for path in files {
        let name = path.strip_prefix(&root).expect("under the root").to_string_lossy().replace('\\', "/");
        if name.ends_with("tests/copy_usage.rs") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("source");
        let mut inside = "";
        for line in text.lines() {
            inside = function(line).unwrap_or(inside);
            if line.contains("TextureUsages::COPY_DST") && !line.contains("TextureUsages::STORAGE_BINDING") && !line.trim_start().starts_with("//") {
                *found.entry((name.clone(), inside.to_string())).or_insert(0) += 1;
            }
        }
    }
    found
}

#[test]
fn no_texture_is_copied_into_without_storage_usage_unless_listed() {
    let listed: BTreeMap<(String, String), usize> = ALLOWED.iter().map(|&(file, inside, n, why)| {
        assert!(why.len() > 20 || why == TEST_ONLY, "{file} {inside}: give a reason");
        ((file.to_string(), inside.to_string()), n)
    }).collect();
    // no listing excuses a format that was measured wrong: only the check's controls and the tests' own textures name one
    for &(file, inside, _, why) in ALLOWED.iter().filter(|a| a.3 != CONTROL && a.3 != TEST_ONLY) {
        let text = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(file)).expect("source");
        let mut at = "";
        for line in text.lines() {
            at = function(line).unwrap_or(at);
            let named = AFFECTED.iter().find(|f| line.contains(&format!("TextureFormat::{f}")));
            assert!(at != inside || named.is_none(), "{file} {inside} ({why}): {named:?} is filled wrong without STORAGE_BINDING");
        }
    }
    assert_eq!(found(), listed, "left: what the source has; right: ALLOWED. A new texture that is copied into takes STORAGE_BINDING, or a storage buffer instead");
}
