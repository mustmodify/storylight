//! Where an import goes inside a folder of the list, a MediaResource (#1096 slice 6, R17 to R19): the folder an import lands in is
//! `<folder>\<subfolder>\<import name>`, the subfolder being one text with `/` between levels (`2026`, `2025/Africa`).
//! This module builds that path and checks the subfolder, lists the folders already there (bounded, so a huge
//! folder cannot stall the page that asks), and finds what the last import into each folder used (the page stores it, through
//! `ingest.settings.set`, when an import starts).

use crate::{pathkey, sanitize_folder_name, Settings};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What the most recent import into one folder of the list used: the subfolder text, and whether the "Into subfolder" box was on.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(default)]
pub struct ImportLast {
    /// The folder, as the settings list it.
    pub root: String,
    /// The subfolder as typed, levels separated by `/` (empty when none was used).
    pub subfolder: String,
    pub on: bool,
}

/// How many levels a subfolder may have, and how many folders a listing returns: bounds, not features.
const MAX_LEVELS: usize = 8;
const LIST_LEVEL1_MAX: usize = 300;
const LIST_TOTAL_MAX: usize = 600;

/// The levels of a typed subfolder, or why it is refused. Empty text is no levels. `.` and `..`, a name Windows refuses
/// (`<>:"|?*`, control characters, a trailing dot or space) and more than eight levels are refused.
pub fn subfolder_parts(sub: &str) -> Result<Vec<String>, String> {
    let mut out = Vec::new();
    for part in crate::location::parts(sub).map(str::trim).filter(|p| !p.is_empty()) {
        if part == "." || part == ".." {
            return Err("A folder name can't be . or ..".into());
        }
        if part.chars().any(|c| "<>:\"|?*".contains(c) || (c as u32) < 0x20) {
            return Err(format!("A folder name can't contain any of < > : \" | ? * ({part})"));
        }
        if part.ends_with('.') {
            return Err(format!("A folder name can't end with a dot ({part})"));
        }
        out.push(part.to_string());
    }
    if out.len() > MAX_LEVELS {
        return Err(format!("At most {MAX_LEVELS} levels of subfolder"));
    }
    Ok(out)
}

/// Where an import would go, and what of that is already on disk.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Resolved {
    /// `<folder>\<subfolder>\<import name>`: the folder the import copies into.
    pub dest: String,
    /// The folder of the list is there.
    pub root_exists: bool,
    /// The subfolder is there (true when there is none).
    pub sub_exists: bool,
    /// The import's own folder is there already.
    pub dest_exists: bool,
}

/// The import's folder in `root`: below `sub` when `sub_on` and it names something, and named after the import (made safe as a folder
/// name). The folder is not made. An error says why the subfolder is refused.
pub fn resolve(root: &str, sub_on: bool, sub: &str, name: &str) -> Result<Resolved, String> {
    let root = root.trim();
    if root.is_empty() {
        return Err("Choose a folder first".into());
    }
    let mut dir = PathBuf::from(root);
    let mut sub_dir = dir.clone();
    if sub_on {
        for part in subfolder_parts(sub)? {
            dir.push(&part);
        }
        sub_dir = dir.clone();
    }
    dir.push(sanitize_folder_name(name));
    Ok(Resolved {
        dest: dir.to_string_lossy().into_owned(),
        root_exists: Path::new(root).is_dir(),
        sub_exists: sub_dir.is_dir(),
        dest_exists: dir.is_dir(),
    })
}

/// The folders already in `root`, one and two levels down, as `2026` and `2025/Africa`, sorted, hidden and system folders left out. At most
/// a few hundred, whatever is there (the answer feeds a suggestion list).
pub fn subfolders(root: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for first in child_dirs(Path::new(root.trim())).into_iter().take(LIST_LEVEL1_MAX) {
        out.push(first.clone());
        if out.len() >= LIST_TOTAL_MAX {
            break;
        }
        for second in child_dirs(&Path::new(root.trim()).join(&first)) {
            if out.len() >= LIST_TOTAL_MAX {
                break;
            }
            out.push(format!("{first}/{second}"));
        }
    }
    out.sort_by_key(|s| s.to_lowercase());
    out
}

fn child_dirs(dir: &Path) -> Vec<String> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.') && !n.starts_with('$'))
        .collect();
    names.sort_by_key(|s| s.to_lowercase());
    names
}

/// What the last import into `root` used, if any.
pub fn last_for<'a>(settings: &'a Settings, root: &str) -> Option<&'a ImportLast> {
    let key = pathkey::canon(root);
    settings.import_last.iter().find(|l| pathkey::canon(&l.root) == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("sl-dest-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_subfolder_is_levels_split_on_either_slash_and_refused_when_windows_would() {
        assert_eq!(subfolder_parts("2025/Quillon").unwrap(), vec!["2025", "Quillon"]);
        assert_eq!(subfolder_parts(" 2025 \\ Quillon/ ").unwrap(), vec!["2025", "Quillon"]);
        assert!(subfolder_parts("").unwrap().is_empty());
        for bad in ["..", "a/../b", "a:b", "a?", "wisp."] {
            assert!(subfolder_parts(bad).is_err(), "{bad}");
        }
        assert!(subfolder_parts("a/b/c/d/e/f/g/h/i").is_err());
    }

    #[test]
    fn the_import_goes_below_the_subfolder_only_when_the_box_is_on() {
        let on = resolve("D:/Zorbland", true, "2026/Tarn", "Fen: day 1").unwrap();
        assert!(on.dest.replace('\\', "/").ends_with("Zorbland/2026/Tarn/Fen - day 1"), "{}", on.dest);
        let off = resolve("D:/Zorbland", false, "2026/Tarn", "Fen").unwrap();
        assert!(off.dest.replace('\\', "/").ends_with("Zorbland/Fen"), "{}", off.dest);
        assert!(resolve("D:/Zorbland", true, "..", "Fen").is_err());
        assert!(resolve("", true, "", "Fen").is_err());
        // a subfolder typed while the box is off is not looked at
        assert!(resolve("D:/Zorbland", false, "a:b", "Fen").is_ok());
    }

    #[test]
    fn what_is_on_disk_is_reported_so_a_new_folder_can_be_marked() {
        let root = scratch("exists");
        std::fs::create_dir_all(root.join("2026").join("Vale")).unwrap();
        let r = root.to_string_lossy().into_owned();
        let here = resolve(&r, true, "2026", "Vale").unwrap();
        assert!(here.root_exists && here.sub_exists && here.dest_exists);
        let new_sub = resolve(&r, true, "2027/Nook", "Vale").unwrap();
        assert!(new_sub.root_exists && !new_sub.sub_exists && !new_sub.dest_exists);
        let none = resolve(&r, false, "", "Brand new").unwrap();
        assert!(none.sub_exists && !none.dest_exists, "no subfolder: the folder itself is the place");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_listing_is_two_levels_sorted_and_leaves_out_files_and_hidden_folders() {
        let root = scratch("list");
        for d in ["2026/Vale", "2026/Nook", "2025", ".git/objects", "$Trash"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        std::fs::write(root.join("notes.txt"), b"x").unwrap();
        std::fs::create_dir_all(root.join("2025").join("a").join("deep")).unwrap();
        let got = subfolders(&root.to_string_lossy());
        assert_eq!(got, vec!["2025", "2025/a", "2026", "2026/Nook", "2026/Vale"]);
        assert!(subfolders("Z:/no/such/place").is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_listing_is_bounded() {
        let root = scratch("bound");
        for i in 0..(LIST_LEVEL1_MAX + 40) {
            std::fs::create_dir_all(root.join(format!("f{i:04}"))).unwrap();
        }
        assert_eq!(subfolders(&root.to_string_lossy()).len(), LIST_LEVEL1_MAX);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_last_subfolder_is_found_per_folder_whatever_the_slashes_and_survives_the_blob() {
        let mut s = Settings::default();
        s.import_last = vec![
            ImportLast { root: "D:/Zorbland".into(), subfolder: "2027".into(), on: true },
            ImportLast { root: "E:/Plinth".into(), subfolder: String::new(), on: false },
        ];
        s.import_last_root = "D:/Zorbland".into();
        assert_eq!(last_for(&s, "d:\\zorbland").unwrap().subfolder, "2027");
        assert!(!last_for(&s, "E:/Plinth").unwrap().on);
        assert!(last_for(&s, "F:/Other").is_none());
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.import_last, s.import_last);
        assert_eq!(back.import_last_root, "D:/Zorbland");
    }

    #[test]
    fn an_older_settings_blob_has_no_last_folders() {
        let old = Settings::from_stored(&serde_json::from_str(r#"{"library_root":"E:/p","gap_secs":60}"#).unwrap()).unwrap();
        assert!(old.import_last.is_empty() && old.import_last_root.is_empty());
    }
}
