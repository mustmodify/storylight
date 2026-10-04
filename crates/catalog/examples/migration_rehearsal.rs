//! Rehearse the schema ladder against a COPY of a real catalog, and report
//! what changed. Never touches the original.
//!
//!   cargo run -p storylight-catalog --example migration_rehearsal -- <catalog.slcat>
//!
//! Exists because v3 rewrites every stored path and v4 adds an id to every
//! addressable row: both are the kind of migration you want to have already
//! watched run against real data before it runs against the only copy.

use std::collections::BTreeMap;

use anyhow::Result;
use rusqlite::Connection;

/// Row counts for every table, so the migration can be checked for losses.
fn census(conn: &Connection) -> Result<BTreeMap<String, i64>> {
    let mut names = conn.prepare(
        "SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name",
    )?;
    let tables: Vec<String> =
        names.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = BTreeMap::new();
    for t in tables {
        let n: i64 = conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0))?;
        out.insert(t, n);
    }
    Ok(out)
}

/// Every stored value that is a path, so we can prove none kept a backslash.
/// (Not `imports.destination`: it holds the folder as the OS spells it, backslashes on Windows, by design.)
const PATH_COLUMNS: &[(&str, &str)] = &[
    ("photos", "path"),
    ("develop_edits", "path"),
    ("tag_edits", "path"),
    ("recents", "path"),
    ("collections", "path"),
    ("collections", "cover_path"),
    ("names", "key"),
    ("splits", "key"),
    ("merges", "keys"),
];

fn backslashes(conn: &Connection) -> Result<Vec<(String, i64)>> {
    let mut out = Vec::new();
    for (t, c) in PATH_COLUMNS {
        let n: i64 = conn.query_row(
            &format!("SELECT count(*) FROM {t} WHERE {c} LIKE '%\\%' ESCAPE '#'"),
            [],
            |r| r.get(0),
        )?;
        if n > 0 {
            out.push((format!("{t}.{c}"), n));
        }
    }
    Ok(out)
}

fn version(conn: &Connection) -> i64 {
    conn.query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| {
        r.get::<_, String>(0)
    })
    .ok()
    .and_then(|v| v.parse().ok())
    .unwrap_or(0)
}

fn main() -> Result<()> {
    let src = std::env::args().nth(1).expect("usage: migration_rehearsal <catalog.slcat>");
    let src = std::path::PathBuf::from(src);
    let dir = std::env::temp_dir().join("storylight-migration-rehearsal");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    let copy = dir.join("catalog.slcat");

    // Copy the settled database plus its WAL, so the rehearsal sees exactly
    // what the app would see.
    std::fs::copy(&src, &copy)?;
    for suffix in ["-wal", "-shm"] {
        let mut from = src.clone().into_os_string();
        from.push(suffix);
        let mut to = copy.clone().into_os_string();
        to.push(suffix);
        let _ = std::fs::copy(std::path::PathBuf::from(from), std::path::PathBuf::from(to));
    }

    let before_conn = Connection::open(&copy)?;
    let before_version = version(&before_conn);
    let before = census(&before_conn)?;
    let before_slashes = backslashes(&before_conn)?;
    drop(before_conn);

    println!("BEFORE  schema v{before_version}");
    for (t, n) in &before {
        println!("  {t:<16} {n}");
    }
    println!("  columns still holding a backslash: {before_slashes:?}");

    // The real thing: open through the app's own code path.
    let (cat, recovery) = storylight_catalog::Catalog::open_at(&copy, None, None)?;
    if let Some(r) = recovery {
        println!("\n!! recovery path taken: {r}");
    }
    drop(cat);

    let after_conn = Connection::open(&copy)?;
    let after_version = version(&after_conn);
    let after = census(&after_conn)?;
    let after_slashes = backslashes(&after_conn)?;

    println!("\nAFTER   schema v{after_version}");
    let mut lost = false;
    for (t, n) in &after {
        let was = before.get(t).copied().unwrap_or(0);
        let mark = if *n < was {
            lost = true;
            "  <-- ROWS LOST"
        } else if *n > was {
            "  (new)"
        } else {
            ""
        };
        println!("  {t:<16} {was} -> {n}{mark}");
    }
    println!("  columns still holding a backslash: {after_slashes:?}");

    // Spot-check the two things the migrations promise.
    let sample: Vec<String> = {
        let mut st = after_conn.prepare("SELECT path FROM photos LIMIT 3")?;
        let rows = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        rows
    };
    println!("\n  sample photo paths: {sample:#?}");
    for t in ["collections", "stacks", "photos"] {
        let missing: i64 =
            after_conn.query_row(&format!("SELECT count(*) FROM {t} WHERE uuid IS NULL"), [], |r| r.get(0))?;
        let total: i64 = after_conn.query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0))?;
        println!("  {t}: {}/{total} rows have a uuid", total - missing);
    }

    println!(
        "\nRESULT: {}",
        if lost || !after_slashes.is_empty() || after_version != storylight_catalog::schema::CURRENT_VERSION {
            "FAILED — do not ship this"
        } else {
            "ok"
        }
    );
    Ok(())
}
