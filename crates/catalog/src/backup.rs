//! Catalog backups (#88): one folder, `catalog-backups\`, next to the catalog, and one writer for every copy.
//!
//! A backup is a plain `.slcat` file made by `VACUUM INTO` (a settled snapshot with the WAL folded in), named
//! `catalog-<yyyy-mm-dd-hhmmss>-<why>.slcat`, where why is `exit`, `startup` or `pre-v<N>` (the copy before a schema
//! migration). Restoring one is copying it over `catalog.slcat` with the app closed; no tool, no compression.
//!
//! A new copy is made under a name of its own and checked ([`verify`]: opens read-only, passes `quick_check`, has the
//! catalog's tables) before it takes its name; only then does [`retain`] delete anything. A copy that fails is deleted and
//! no older one is touched.
//!
//! Kept ([`doomed`]): the newest 3 exit/startup copies, plus the newest of each of the last 7 days; the last 3 pre-migration
//! copies. Pre-release, so not every migration copy: a catalog more than 3 schema versions back is of no use.

use anyhow::{Context, Result};
use chrono::{Duration as Days, Local, NaiveDate, NaiveDateTime};
use std::path::{Path, PathBuf};

/// The folder's name, next to the catalog file.
pub const DIR_NAME: &str = "catalog-backups";

/// How many exit/startup copies are always kept.
const KEEP_ROUTINE: usize = 3;
/// How many days (today included) keep the newest copy of the day.
const KEEP_DAYS: i64 = 7;
/// How many migration copies are kept.
const KEEP_PRE: usize = 3;

/// Why a copy was taken.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Why {
    /// On a clean exit, after the final flush.
    Exit,
    /// At startup, when the newest copy is a day old.
    Startup,
    /// Before the migration to this schema version.
    Pre(i64),
}

impl Why {
    fn label(self) -> String {
        match self {
            Why::Exit => "exit".into(),
            Why::Startup => "startup".into(),
            Why::Pre(n) => format!("pre-v{n}"),
        }
    }

    fn parse(s: &str) -> Option<Why> {
        match s {
            "exit" => Some(Why::Exit),
            "startup" => Some(Why::Startup),
            _ => s.strip_prefix("pre-v")?.parse().ok().map(Why::Pre),
        }
    }

    fn routine(self) -> bool {
        !matches!(self, Why::Pre(_))
    }
}

/// A backup in the folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Backup {
    pub path: PathBuf,
    /// Local time in the file's name.
    pub at: NaiveDateTime,
    pub why: Why,
}

/// The backup folder for the catalog at `db_path`.
pub fn dir_of(db_path: &Path) -> PathBuf {
    db_path.parent().unwrap_or_else(|| Path::new("")).join(DIR_NAME)
}

const STAMP: &str = "%Y-%m-%d-%H%M%S";

fn file_name(at: NaiveDateTime, why: Why) -> String {
    format!("catalog-{}-{}.slcat", at.format(STAMP), why.label())
}

/// The time and reason in a backup's file name, or None for any other file.
pub fn parse_name(name: &str) -> Option<(NaiveDateTime, Why)> {
    let rest = name.strip_prefix("catalog-")?.strip_suffix(".slcat")?;
    let (stamp, why) = (rest.get(..17)?, rest.get(18..)?);
    if rest.as_bytes().get(17) != Some(&b'-') {
        return None;
    }
    Some((NaiveDateTime::parse_from_str(stamp, STAMP).ok()?, Why::parse(why)?))
}

/// The backups in `dir`, newest first. Files that are not backups are ignored.
pub fn list(dir: &Path) -> Vec<Backup> {
    let mut out: Vec<Backup> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let (at, why) = parse_name(&e.file_name().to_string_lossy())?;
            Some(Backup { path: e.path(), at, why })
        })
        .collect();
    // newest first; stamps in the same second: the higher migration version, then the name
    let version = |w: Why| if let Why::Pre(n) = w { n } else { 0 };
    out.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| version(b.why).cmp(&version(a.why))).then_with(|| b.path.cmp(&a.path)));
    out
}

/// A backup that opens and passes SQLite's own check, and has the tables a catalog has.
pub fn verify(path: &Path) -> Result<()> {
    let conn = rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let check: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    if check != "ok" {
        anyhow::bail!("the new backup failed its check: {check}");
    }
    let tables: i64 =
        conn.query_row("SELECT count(*) FROM sqlite_master WHERE type='table' AND name IN ('photos','collections')", [], |r| r.get(0))?;
    if tables != 2 {
        anyhow::bail!("the new backup is missing the photos or collections table");
    }
    Ok(())
}

/// Which of `backups` (newest first) retention deletes, as indexes, with `now` the local time.
pub fn doomed(backups: &[Backup], now: NaiveDateTime) -> Vec<usize> {
    let mut keep = vec![false; backups.len()];
    // routine copies: the newest few, and the newest of each of the last days
    let routine: Vec<usize> = (0..backups.len()).filter(|&i| backups[i].why.routine()).collect();
    for &i in routine.iter().take(KEEP_ROUTINE) {
        keep[i] = true;
    }
    let first_day: NaiveDate = now.date() - Days::days(KEEP_DAYS - 1);
    let mut seen: std::collections::HashSet<NaiveDate> = std::collections::HashSet::new();
    for &i in &routine {
        let day = backups[i].at.date();
        if day >= first_day && seen.insert(day) {
            keep[i] = true;
        }
    }
    // migration copies: the last few
    let pre: Vec<usize> = (0..backups.len()).filter(|&i| !backups[i].why.routine()).collect();
    for &i in pre.iter().take(KEEP_PRE) {
        keep[i] = true;
    }
    (0..backups.len()).filter(|&i| !keep[i]).collect()
}

/// Delete what [`doomed`] says; a file that will not go is left, never an error.
pub fn retain(dir: &Path, now: NaiveDateTime) {
    let all = list(dir);
    for i in doomed(&all, now) {
        let _ = std::fs::remove_file(&all[i].path);
    }
}

/// Take a backup of the catalog behind `conn` (any connection to it; the copy is a snapshot) into the folder next to
/// `db_path`, check it, give it its name and apply retention. Returns the new file. On any failure the copy is deleted
/// and nothing older is touched.
pub fn make(conn: &rusqlite::Connection, db_path: &Path, why: Why, now: NaiveDateTime) -> Result<PathBuf> {
    let dir = dir_of(db_path);
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    let fresh = dir.join("new.tmp");
    let _ = std::fs::remove_file(&fresh);
    let made = conn
        .execute("VACUUM INTO ?1", [fresh.to_string_lossy().into_owned()])
        .map_err(anyhow::Error::from)
        .and_then(|_| verify(&fresh));
    if let Err(e) = made {
        let _ = std::fs::remove_file(&fresh);
        return Err(e);
    }
    let named = dir.join(file_name(now, why));
    if let Err(e) = std::fs::rename(&fresh, &named) {
        let _ = std::fs::remove_file(&fresh);
        return Err(anyhow::Error::from(e).context(format!("naming the backup {}", named.display())));
    }
    retain(&dir, now);
    Ok(named)
}

/// The one-time move (#88): the `.bak1-3` and `.pre-v<N>` files an older build left beside the catalog go into the folder
/// under the new names, by their file time (the generations as `exit`), the stray `-wal`/`-shm` of those copies are
/// deleted, and retention runs. Returns how many files moved. Nothing is overwritten.
pub fn adopt_old(db_path: &Path, now: NaiveDateTime) -> usize {
    let (Some(parent), Some(base)) = (db_path.parent(), db_path.file_name().map(|n| n.to_string_lossy().into_owned())) else {
        return 0;
    };
    let dir = dir_of(db_path);
    let mut moved = 0;
    let Ok(entries) = std::fs::read_dir(if parent.as_os_str().is_empty() { Path::new(".") } else { parent }) else {
        return 0;
    };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let Some(rest) = name.strip_prefix(&format!("{base}.")) else { continue };
        let why = if matches!(rest, "bak1" | "bak2" | "bak3") {
            Some(Why::Exit)
        } else {
            rest.strip_prefix("pre-v").and_then(|n| n.parse().ok()).map(Why::Pre)
        };
        if let Some(stripped) = rest.strip_suffix("-wal").or_else(|| rest.strip_suffix("-shm")) {
            // a stray sidecar of a copy that was once opened
            if stripped.starts_with("pre-v") || stripped.starts_with("bak") {
                let _ = std::fs::remove_file(e.path());
            }
            continue;
        }
        let Some(why) = why else { continue };
        let at = e
            .metadata()
            .and_then(|m| m.modified())
            .map(|t| chrono::DateTime::<Local>::from(t).naive_local())
            .unwrap_or(now);
        if std::fs::create_dir_all(&dir).is_err() {
            return moved;
        }
        let mut target = dir.join(file_name(at, why));
        // two generations stamped in the same second: the later one a second on, never an overwrite
        let mut at = at;
        while target.exists() {
            at += Days::seconds(1);
            target = dir.join(file_name(at, why));
        }
        if std::fs::rename(e.path(), &target).is_ok() {
            moved += 1;
        }
    }
    if moved > 0 {
        retain(&dir, now);
    }
    moved
}

/// How long ago the newest backup (of any kind) was taken, by its name, or None when there is none or its time is ahead
/// of `now` (a clock that ran backwards reads as no backup, which makes one due).
pub fn newest_age(db_path: &Path, now: NaiveDateTime) -> Option<std::time::Duration> {
    let newest = list(&dir_of(db_path)).into_iter().next()?;
    (now - newest.at).to_std().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(s: &str) -> NaiveDateTime {
        NaiveDateTime::parse_from_str(s, "%Y-%m-%d %H:%M:%S").unwrap()
    }

    fn b(s: &str, why: Why) -> Backup {
        Backup { path: PathBuf::from(file_name(at(s), why)), at: at(s), why }
    }

    #[test]
    fn a_name_round_trips_and_other_files_are_not_backups() {
        for why in [Why::Exit, Why::Startup, Why::Pre(25)] {
            let n = file_name(at("2026-11-02 08:33:09"), why);
            assert_eq!(parse_name(&n), Some((at("2026-11-02 08:33:09"), why)), "{n}");
        }
        assert_eq!(file_name(at("2026-11-02 08:33:09"), Why::Pre(25)), "catalog-2026-11-02-083309-pre-v25.slcat");
        for other in ["new.tmp", "catalog.slcat", "catalog-2026-11-02-083309.slcat", "catalog-2026-11-02-083309-later.slcat", "catalog-x.slcat"] {
            assert_eq!(parse_name(other), None, "{other}");
        }
    }

    /// Ten days of three copies a day (a startup and two exits), and migration copies for v20..v25.
    #[test]
    fn retention_keeps_the_newest_three_one_a_day_for_a_week_and_three_migration_copies() {
        let mut all = Vec::new();
        for d in 1..=10 {
            for (h, why) in [(9, Why::Startup), (13, Why::Exit), (18, Why::Exit)] {
                all.push(b(&format!("2026-10-{d:02} {h:02}:00:00"), why));
            }
        }
        for (i, v) in (20..=25).enumerate() {
            all.push(b(&format!("2026-10-{:02} 07:00:00", 2 + i * 2), Why::Pre(v)));
        }
        all.sort_by(|a, b| b.at.cmp(&a.at));
        let now = at("2026-10-10 20:00:00");
        let doomed: std::collections::HashSet<usize> = doomed(&all, now).into_iter().collect();
        let kept: Vec<String> = all.iter().enumerate().filter(|(i, _)| !doomed.contains(i)).map(|(_, x)| x.path.to_string_lossy().into_owned()).collect();
        let mut want: Vec<String> = Vec::new();
        // the newest three routine copies: Oct 10 18:00, 13:00, 09:00
        for (d, h, why) in [(10, 18, Why::Exit), (10, 13, Why::Exit), (10, 9, Why::Startup)] {
            want.push(file_name(at(&format!("2026-10-{d:02} {h:02}:00:00")), why));
        }
        // the newest of each of the six earlier days of the week (Oct 4..9): the 18:00 exit
        for d in 4..=9 {
            want.push(file_name(at(&format!("2026-10-{d:02} 18:00:00")), Why::Exit));
        }
        // the last three migration copies: v25, v24, v23
        for (i, v) in (20..=25).enumerate() {
            if v >= 23 {
                want.push(file_name(at(&format!("2026-10-{:02} 07:00:00", 2 + i * 2)), Why::Pre(v)));
            }
        }
        let (mut kept, mut want) = (kept, want);
        kept.sort();
        want.sort();
        assert_eq!(kept, want);
    }

    #[test]
    fn a_future_stamp_never_makes_an_age() {
        let d = std::env::temp_dir().join(format!("sl-bk-age-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(dir_of(&d.join("catalog.slcat"))).unwrap();
        std::fs::write(dir_of(&d.join("catalog.slcat")).join(file_name(at("2026-11-03 00:00:00"), Why::Exit)), b"x").unwrap();
        assert_eq!(newest_age(&d.join("catalog.slcat"), at("2026-11-02 00:00:00")), None);
        assert_eq!(newest_age(&d.join("catalog.slcat"), at("2026-11-03 01:00:00")), Some(std::time::Duration::from_secs(3600)));
        let _ = std::fs::remove_dir_all(&d);
    }
}
