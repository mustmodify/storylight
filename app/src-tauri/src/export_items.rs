//! #1156 (JW 375): what an export of a selection writes. A bracket is one photo (#1113), so its selected files fold into one item:
//! the merge Storylight made of it. Every door of an export (the screen, Claude's tool, the room check, the clashes) asks here,
//! so they cannot disagree on the number.

use std::collections::HashMap;
use std::path::Path;

use storylight_catalog::Catalog;
use storylight_ingest::pathkey;
use storylight_library as lib;

/// How the paths were chosen, which decides what ONE member of a bracket means.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asked {
    /// A list of photos (the Export screen's four lists, Claude's export by filter): each bracket in it is its one picture.
    Photos,
    /// Files named (Develop's Export button, Claude's `paths` or `filenames`): one member alone is that file, two or more are the bracket.
    Files,
}

/// What an export of the selection writes.
#[derive(Debug, Default, PartialEq, serde::Serialize)]
pub struct Folded {
    /// The files to render, one each, in the order their photo first appears.
    pub paths: Vec<String>,
    /// How many brackets in the list have no merge of ours, so their middle exposure goes out.
    pub unmerged: usize,
}

/// The line for [`Folded::unmerged`], None when there is nothing to say.
pub fn unmerged_line(n: usize) -> Option<String> {
    match n {
        0 => None,
        1 => Some("1 bracket isn't merged in Storylight: its middle exposure is exported.".into()),
        n => Some(format!("{n} brackets aren't merged in Storylight: their middle exposures are exported.")),
    }
}

/// Which of our merges `name` is: 1 for `-SL-HDR.dng`, n for `-SL-HDR-n.dng`.
fn merge_number(path: &str) -> u32 {
    let stem = path.rsplit_once('.').map_or(path, |(s, _)| s);
    stem.rsplit_once('-').and_then(|(_, n)| n.parse().ok()).unwrap_or(1)
}

/// The newest of the unit's merges of ours that is still on disk.
fn merge_of(units: &crate::library_cmds::Units, unit: &str) -> Option<String> {
    units
        .iter()
        .filter(|(p, u)| *u == unit && lib::brackets::is_our_merge(p) && Path::new(p).is_file())
        .map(|(p, _)| p)
        .max_by_key(|p| merge_number(p))
        .cloned()
}

/// `paths` as the files an export renders: a bracket is our newest merge of it, else its middle exposure (the Base, which names the
/// unit); nothing is ever merged here. Off the window thread: it reads the catalog and looks for the merge's file. No header is read
/// (our own merges can be read), so a list costs no file opens.
pub fn fold(cat: &Catalog, paths: &[String], asked: Asked) -> Folded {
    let mut dirs: HashMap<String, crate::library_cmds::Units> = HashMap::new();
    // one group per photo, in the order it first appears: its unit (None: a photo of its own) and the files given for it
    let mut groups: Vec<(Option<(String, String)>, Vec<&String>)> = Vec::new();
    let mut at: HashMap<String, usize> = HashMap::new();
    for path in paths {
        let key = pathkey::canon(path);
        let dir = Path::new(&key).parent().map(|d| pathkey::canon(&pathkey::from_path(d))).unwrap_or_default();
        let units = dirs.entry(dir.clone()).or_insert_with_key(|d| crate::library_cmds::units_stored(cat, d).unwrap_or_default());
        let Some(unit) = units.get(&key).cloned() else {
            groups.push((None, vec![path]));
            continue;
        };
        match at.get(&unit) {
            // a file given twice is one member (a photo of its own given twice is left as it was)
            Some(&i) if groups[i].1.iter().any(|p| pathkey::canon(p) == key) => {}
            Some(&i) => groups[i].1.push(path),
            None => {
                at.insert(unit.clone(), groups.len());
                groups.push((Some((dir, unit)), vec![path]));
            }
        }
    }
    let mut out = Folded::default();
    for (bracket, given) in groups {
        let Some((dir, unit)) = bracket.filter(|_| asked == Asked::Photos || given.len() > 1) else {
            out.paths.push(given[0].clone());
            continue;
        };
        let picture = merge_of(&dirs[&dir], &unit).unwrap_or_else(|| {
            out.unmerged += 1;
            unit.clone()
        });
        // the caller's own spelling where it gave that file
        out.paths.push(given.iter().find(|p| pathkey::canon(p) == picture).map_or(picture, |p| (*p).clone()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library_cmds::brackets_tests::catalog_with;

    /// Three raws of a bracket (A the middle one) and the camera's JPG.
    const BRACKET: [(&str, &str, i64); 4] = [("A.CR3", "1/125", 1000), ("B.CR3", "1/500", 1000), ("C.CR3", "1/30", 1001), ("D.JPG", "1/125", 1001)];

    struct Shoot(std::path::PathBuf, std::sync::Arc<Catalog>, String);
    impl Drop for Shoot {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// [`BRACKET`] and `merges`; `on_disk` are the merges whose file is really there.
    fn shoot(name: &str, merges: &[&str], on_disk: &[&str]) -> Shoot {
        let mut shots = BRACKET.to_vec();
        shots.extend(merges.iter().map(|m| (*m, "1/125", 1000)));
        let (root, cat, dir) = catalog_with(name, &shots);
        std::fs::create_dir_all(&dir).unwrap();
        for n in on_disk {
            std::fs::write(Path::new(&dir).join(n), b"x").unwrap();
        }
        Shoot(root, cat.into(), dir)
    }

    /// `names` folded, as file names in lower case.
    fn folded(s: &Shoot, names: &[&str], asked: Asked) -> (Vec<String>, usize) {
        let paths: Vec<String> = names.iter().map(|n| format!("{}/{n}", s.2)).collect();
        let f = fold(&s.1, &paths, asked);
        (f.paths.iter().map(|p| p.rsplit('/').next().unwrap().to_lowercase()).collect(), f.unmerged)
    }

    /// #1156 (JW 375: "A"): a merged bracket and a single photo (the camera's JPG) export two files.
    #[test]
    fn a_merged_bracket_and_a_single_photo_are_two_files() {
        let s = shoot("exp-merged", &["A-SL-HDR.dng"], &["A-SL-HDR.dng"]);
        let want = (vec!["a-sl-hdr.dng".to_string(), "d.jpg".to_string()], 0);
        for asked in [Asked::Photos, Asked::Files] {
            assert_eq!(folded(&s, &["A.CR3", "B.CR3", "C.CR3", "D.JPG", "A-SL-HDR.dng"], asked), want, "{asked:?}");
            assert_eq!(folded(&s, &["B.CR3", "C.CR3", "D.JPG"], asked), want, "{asked:?}");
        }
    }

    #[test]
    fn one_member_in_a_list_of_photos_is_the_bracket_and_one_named_alone_is_itself() {
        let s = shoot("exp-one", &["A-SL-HDR.dng"], &["A-SL-HDR.dng"]);
        assert_eq!(folded(&s, &["C.CR3"], Asked::Photos).0, ["a-sl-hdr.dng"], "only a wing shortlisted");
        assert_eq!(folded(&s, &["C.CR3"], Asked::Files).0, ["c.cr3"], "Develop's Export button");
        assert_eq!(folded(&s, &["C.CR3", "C.CR3", "D.JPG"], Asked::Files).0, ["c.cr3", "d.jpg"], "the same file twice is one member");
    }

    #[test]
    fn the_newest_merge_still_on_disk_goes_out() {
        let s = shoot("exp-newest", &["A-SL-HDR.dng", "A-SL-HDR-2.dng", "A-SL-HDR-10.dng"], &["A-SL-HDR.dng", "A-SL-HDR-2.dng"]);
        assert_eq!(folded(&s, &["A.CR3"], Asked::Photos), (vec!["a-sl-hdr-2.dng".to_string()], 0));
        let gone = shoot("exp-gone", &["A-SL-HDR.dng"], &[]);
        assert_eq!(folded(&gone, &["C.CR3"], Asked::Photos), (vec!["a.cr3".to_string()], 1), "no file, no merge");
    }

    #[test]
    fn a_bracket_with_no_merge_is_its_middle_exposure_and_says_so() {
        let s = shoot("exp-unmerged", &[], &[]);
        for asked in [Asked::Photos, Asked::Files] {
            assert_eq!(folded(&s, &["C.CR3", "B.CR3", "D.JPG"], asked), (vec!["a.cr3".to_string(), "d.jpg".to_string()], 1), "{asked:?}");
        }
        assert_eq!(folded(&s, &["B.CR3"], Asked::Files), (vec!["b.cr3".to_string()], 0));
        assert_eq!(unmerged_line(1).unwrap(), "1 bracket isn't merged in Storylight: its middle exposure is exported.");
        assert_eq!(unmerged_line(3).unwrap(), "3 brackets aren't merged in Storylight: their middle exposures are exported.");
        assert_eq!(unmerged_line(0), None);
    }

    /// A merge that is Lightroom's alone is not ours: the middle exposure goes out, and a readable -HDR.dng is its own photo.
    #[test]
    fn a_bracket_only_lightroom_merged_is_its_middle_exposure() {
        let s = shoot("exp-lr", &["A-HDR.dng"], &["A-HDR.dng"]);
        assert_eq!(folded(&s, &["B.CR3", "C.CR3"], Asked::Photos).0, ["a.cr3"]);
    }

    /// The task itself: one bracket plus one single photo is two photos of progress and two results, whatever door started it.
    #[test]
    fn an_export_of_a_bracket_and_a_single_photo_counts_two() {
        let _own = crate::export::engine_test_lock(); // the export's status is one for the process
        let s = shoot("exp-task", &[], &[]);
        let out = std::env::temp_dir().join(format!("sl-exp-task-out-{}", std::process::id()));
        let paths = ["A.CR3", "B.CR3", "C.CR3", "D.JPG"].iter().map(|n| format!("{}/{n}", s.2)).collect();
        let task = crate::export::start_export(s.1.clone(), paths, Some(&out.to_string_lossy()), None, storylight_catalog::Actor::User).expect("started");
        let status = (0..600)
            .find_map(|_| {
                std::thread::sleep(std::time::Duration::from_millis(100));
                tauri::async_runtime::block_on(crate::export::export_status()).filter(|st| st.task == task && st.done)
            })
            .expect("the export ends");
        // the files here are no pictures, so each item fails, by name
        assert_eq!((status.total, status.problems.len()), (2, 2), "{:?}", status.problems);
        let _ = std::fs::remove_dir_all(&out);
    }

    #[test]
    fn two_raws_with_no_merge_are_two_photos() {
        let (root, cat, dir) = catalog_with("exp-two", &BRACKET[..2]);
        let paths: Vec<String> = ["A.CR3", "B.CR3"].iter().map(|n| format!("{dir}/{n}")).collect();
        assert_eq!(fold(&cat, &paths, Asked::Photos), Folded { paths, unmerged: 0 });
        let _ = std::fs::remove_dir_all(&root);
    }
}
