//! #1070 A2b: how many public catalog functions still take the temporary `LocationArg` bridge (storylight_ingest::location::LocationArg).
//!
//! The number may only go down: each slice that moves callers to a concrete `&File` / `&Folder` flips those functions in the same sha and lowers PINNED;
//! A4 pins it at 0 and deletes the trait. A rise means a new function was written against the bridge: give it the concrete type instead.

const PINNED: usize = 11; // 27 before #1070 A2d S1 and S2 (16 fns flipped to &File; clear_last_change stays: last_change keys are not always photos, see the todo)

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "rs") {
            out.push(p);
        }
    }
}

#[test]
fn the_number_of_public_functions_taking_the_bridge_only_goes_down() {
    let mut files = Vec::new();
    walk(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"), &mut files);
    let mut found = Vec::new();
    for f in files {
        let src = std::fs::read_to_string(&f).unwrap();
        for (n, line) in src.lines().enumerate() {
            let t = line.trim_start();
            if t.starts_with("pub fn ") && t.contains("impl LocationArg") {
                found.push(format!("{}:{}", f.file_name().unwrap().to_string_lossy(), n + 1));
            }
        }
    }
    assert_eq!(found.len(), PINNED, "functions taking `impl LocationArg` (lower PINNED when it falls; it must not rise): {found:?}");
}
