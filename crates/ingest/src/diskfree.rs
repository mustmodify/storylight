//! Free space on a volume, and the check an import makes before its first byte (#424).
//!
//! One helper reads the drive (`GetDiskFreeSpaceExW`); the model download (`app/.../models.rs`) and the import both use it. An
//! import that would not fit, with the margin left over, starts nothing: no merge, no folder, no copy. A disk that fills during a
//! run that did fit is already handled per file (a failed copy, no half file).

use std::path::{Component, Path, PathBuf};

use crate::Shot;

/// What a volume reports: bytes free to this user, and its size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskSpace {
    pub avail: u64,
    pub total: u64,
}

/// An import leaves at least this much free (or [`MARGIN_PERCENT`] of the volume, whichever is larger).
pub const MARGIN_FLOOR: u64 = 2 * 1024 * 1024 * 1024;
pub const MARGIN_PERCENT: u64 = 2;

/// The margin an import keeps free on a volume of `total` bytes: 2 GB or 2% of the volume, whichever is larger.
pub fn margin(total: u64) -> u64 {
    MARGIN_FLOOR.max(total / 100 * MARGIN_PERCENT)
}

#[cfg(windows)]
mod disk {
    extern "system" {
        pub fn GetDiskFreeSpaceExW(dir: *const u16, avail: *mut u64, total: *mut u64, free: *mut u64) -> i32;
    }
}

/// The nearest folder of `path` that exists (the folder an import is about to make is not there yet); None when no ancestor is.
fn existing_ancestor(path: &Path) -> Option<PathBuf> {
    let mut p = PathBuf::from(path);
    while !p.exists() {
        if !p.pop() {
            return None;
        }
    }
    Some(p)
}

/// The free space and size of the volume holding `path` (its nearest existing folder, so a destination on another drive, a mount or a
/// junction is read where it really is). None when unreadable: then nothing is refused, a broken check must not stop what the user
/// asked for.
pub fn disk_space(path: &Path) -> Option<DiskSpace> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let p = existing_ancestor(path)?;
        let wide: Vec<u16> = p.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let (mut avail, mut total) = (0u64, 0u64);
        let ok = unsafe { disk::GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, &mut total, std::ptr::null_mut()) };
        (ok != 0).then_some(DiskSpace { avail, total })
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        None
    }
}

/// Bytes free to this user on the volume holding `path`.
pub fn free_bytes(path: &Path) -> Option<u64> {
    disk_space(path).map(|d| d.avail)
}

/// The bytes an import of `shots` into `dest_dir` will write: each file once (the same card file listed twice is one copy), and not
/// a file already in the folder at its size (a "Finish import" skips it, byte for byte). With `renamed` the copies get other names, so
/// nothing in the folder stands for them and every file counts.
pub fn bytes_to_write(shots: &[Shot], dest_dir: &Path, renamed: bool) -> u64 {
    let mut seen = std::collections::HashSet::new();
    shots
        .iter()
        .filter(|s| seen.insert(s.path.as_str()))
        .filter(|s| renamed || std::fs::metadata(dest_dir.join(&s.filename)).map_or(true, |m| !m.is_file() || m.len() != s.size))
        .map(|s| s.size)
        .sum()
}

/// "85.9 GB", in the decimal gigabytes the drive's own size is sold in.
fn gb(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / 1e9)
}

/// The drive's name for a message: `E:` for a drive path, the first folder of a network path, else the path itself.
fn volume_name(dest: &Path) -> String {
    match dest.components().next() {
        Some(Component::Prefix(p)) => {
            let s = p.as_os_str().to_string_lossy().into_owned();
            s.strip_prefix(r"\\?\").unwrap_or(&s).to_string()
        }
        _ => dest.display().to_string(),
    }
}

/// Why an import that writes `needed` bytes to `volume` is refused, if it is: it must fit with the [`margin`] left free.
pub fn space_refusal(needed: u64, space: Option<DiskSpace>, volume: &str) -> Option<String> {
    let space = space?;
    let keep = margin(space.total);
    if space.avail >= needed.saturating_add(keep) {
        return None;
    }
    Some(if space.avail < needed {
        format!("This import needs {} and {volume} has {} free. Nothing was copied.", gb(needed), gb(space.avail))
    } else {
        format!(
            "This import needs {} and {volume} has {} free, which would leave it under {} free (the least an import keeps, 2 GB or 2% of the drive). Nothing was copied.",
            gb(needed),
            gb(space.avail),
            gb(keep)
        )
    })
}

/// The check an import makes before its first byte: `Err(sentence)` when the files do not fit on the volume holding `dest_dir`.
/// `probe` reads a volume ([`disk_space`] in the app; a test hands in its own).
pub fn check_import_space(shots: &[Shot], dest_dir: &Path, renamed: bool, probe: impl Fn(&Path) -> Option<DiskSpace>) -> Result<(), String> {
    let needed = bytes_to_write(shots, dest_dir, renamed);
    if needed == 0 {
        return Ok(());
    }
    match space_refusal(needed, probe(dest_dir), &volume_name(dest_dir)) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const GB: u64 = 1_000_000_000;

    fn shot(path: &str, name: &str, size: u64) -> Shot {
        Shot { path: path.into(), filename: name.into(), captured: String::new(), epoch: 0, size, is_raw: true }
    }

    fn space(avail: u64, total: u64) -> Option<DiskSpace> {
        Some(DiskSpace { avail, total })
    }

    /// #424: short of space, the import is refused in plain words naming the volume, the need and the free space.
    #[test]
    fn an_import_that_does_not_fit_is_refused_with_the_sizes() {
        let shots = [shot("D:/a.cr3", "a.cr3", 60 * GB), shot("D:/b.cr3", "b.cr3", 25_900_000_000)];
        let why = check_import_space(&shots, Path::new(r"E:\Photography\2026\New"), false, |_| space(40_200_000_000, 1000 * GB)).unwrap_err();
        assert_eq!(why, "This import needs 85.9 GB and E: has 40.2 GB free. Nothing was copied.");
    }

    /// The margin: the files fit but would leave less than 2 GB free (or 2% of a big drive), so it is refused; one byte more room passes.
    #[test]
    fn the_margin_is_two_gb_or_two_percent_whichever_is_larger() {
        assert_eq!(margin(100 * GB), MARGIN_FLOOR, "2% of 100 GB is 2 GB: the floor");
        assert_eq!(margin(10 * GB), MARGIN_FLOOR, "a small drive keeps the floor");
        assert_eq!(margin(4_000 * GB), 80 * GB, "2% of 4 TB is 80 GB");
        let shots = [shot("D:/a.cr3", "a.cr3", 10 * GB)];
        let at = |avail: u64, total: u64| check_import_space(&shots, Path::new(r"E:\x"), false, |_| space(avail, total));
        let edge = 10 * GB + MARGIN_FLOOR;
        assert!(at(edge - 1, 100 * GB).unwrap_err().contains("would leave it under"), "one byte short of the margin");
        assert!(at(edge, 100 * GB).is_ok(), "exactly the margin is allowed");
        // 2% of a 4 TB drive is 80 GB: 10 GB + 2 GB of room is not enough there
        assert!(at(edge, 4_000 * GB).is_err());
        assert!(at(10 * GB + 80 * GB, 4_000 * GB).is_ok());
    }

    /// Duplicates are not counted: the same card file listed twice is one copy, and a file already in the folder at its size is skipped.
    #[test]
    fn duplicates_and_files_already_there_are_not_counted() {
        let dir = std::env::temp_dir().join(format!("sl-diskfree-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("there.cr3"), vec![0u8; 100]).unwrap();
        std::fs::write(dir.join("short.cr3"), vec![0u8; 10]).unwrap(); // cut short: it will be written again
        let shots = [
            shot("D:/a.cr3", "a.cr3", 1000),
            shot("D:/a.cr3", "a.cr3", 1000), // the same card file twice
            shot("D:/there.cr3", "there.cr3", 100),
            shot("D:/short.cr3", "short.cr3", 50),
        ];
        assert_eq!(bytes_to_write(&shots, &dir, false), 1000 + 50);
        assert_eq!(bytes_to_write(&shots, &dir, true), 1000 + 100 + 50, "renamed copies find nothing already there");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The volume checked is the destination's own: the probe is asked about the destination folder, and a different destination is a
    /// different question, so a full C: does not refuse an import onto a roomy E:.
    #[test]
    fn the_destinations_own_volume_is_the_one_checked() {
        let shots = [shot("D:/a.cr3", "a.cr3", 10 * GB)];
        let asked = RefCell::new(Vec::new());
        let probe = |p: &Path| {
            asked.borrow_mut().push(p.to_path_buf());
            if p.to_string_lossy().starts_with("C:") { space(5 * GB, 100 * GB) } else { space(900 * GB, 1000 * GB) }
        };
        assert!(check_import_space(&shots, Path::new(r"E:\Photography\x"), false, &probe).is_ok());
        let why = check_import_space(&shots, Path::new(r"C:\Users\jw\Pictures\x"), false, &probe).unwrap_err();
        assert!(why.contains("C: has 5.0 GB free"), "{why}");
        assert_eq!(*asked.borrow(), [PathBuf::from(r"E:\Photography\x"), PathBuf::from(r"C:\Users\jw\Pictures\x")]);
    }

    /// A drive that cannot be read refuses nothing, and an import with nothing to write needs no room.
    #[test]
    fn an_unreadable_drive_or_nothing_to_write_refuses_nothing() {
        let shots = [shot("D:/a.cr3", "a.cr3", 10 * GB)];
        assert!(check_import_space(&shots, Path::new(r"E:\x"), false, |_| None).is_ok());
        assert!(check_import_space(&[], Path::new(r"E:\x"), false, |_| space(0, 0)).is_ok());
    }

    /// The real reading works on a folder that does not exist yet (its nearest existing folder is read).
    #[cfg(windows)]
    #[test]
    fn the_real_drive_reads_for_a_folder_that_is_not_made_yet() {
        let d = disk_space(&std::env::temp_dir().join("sl-diskfree-not-made").join("deeper")).expect("the temp drive reads");
        assert!(d.total > 0 && d.avail <= d.total);
        assert!(free_bytes(&std::env::temp_dir()).is_some());
    }
}
