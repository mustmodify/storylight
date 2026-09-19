//! What the catalog's integration tests share (DVT-9, CONTRIBUTING section 7): a temp folder
//! of the test's own. Tests in one binary run in parallel, and `cargo test` runs from several
//! worktrees at once, so a folder named only after the test is deleted and reopened under a
//! test of another run: the name carries the process id and a counter.

#![allow(dead_code)] // each test file takes the helpers it uses

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

static NEXT: AtomicUsize = AtomicUsize::new(0);

/// A new, empty folder in the temp directory, named after `name`, this process and this call.
pub fn tmpdir(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("storylight-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Relaxed)));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// The path of a catalog file in a [`tmpdir`] of its own.
pub fn tmp(name: &str) -> PathBuf {
    tmpdir(name).join("catalog.slcat")
}

/// The schema version stamped in the catalog file at `db`.
pub fn version_of(db: &Path) -> i64 {
    let conn = rusqlite::Connection::open(db).unwrap();
    conn.query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| r.get::<_, String>(0))
        .unwrap()
        .parse()
        .unwrap()
}
