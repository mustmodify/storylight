//! Rehearse the schema ladder against a COPY of a real catalog, and report
//! what changed. Never touches the original.
//!
//!   cargo run -p storylight-catalog --example migration_rehearsal -- <catalog.slcat>
//!
//! Exists because v3 rewrites every stored path and v4 adds an id to every
//! addressable row: both are the kind of migration you want to have already
//! watched run against real data before it runs against the only copy.
//!
//! The copy is made with SQLite itself (`VACUUM INTO`, a consistent snapshot even with the app open and its WAL
//! half-written); the original is only read. Every table that exists before or after is compared, so a table a
//! migration drops is listed, and the meta keys a migration writes are printed (#402).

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

/// The meta table as key -> value, so the keys a migration wrote can be shown.
fn meta(conn: &Connection) -> BTreeMap<String, String> {
    let Ok(mut st) = conn.prepare("SELECT key, value FROM meta") else { return BTreeMap::new() };
    st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1).unwrap_or_default())))
        .map(|rows| rows.filter_map(|r| r.ok()).collect())
        .unwrap_or_default()
}

fn after_meta_has(conn: &Connection, key: &str) -> bool {
    conn.query_row("SELECT count(*) FROM meta WHERE key=?1", [key], |r| r.get::<_, i64>(0)).unwrap_or(0) > 0
}

/// A table a migration drops on purpose, and the version that drops it: its rows moved elsewhere (v14 turns
/// `pile_members` into `entries`), so its going is not a loss. Any other table that disappears is.
const DROPPED_ON_PURPOSE: &[(&str, i64)] = &[("pile_members", 14)];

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

    // A consistent snapshot through SQLite, WAL included, however the app is writing at the moment.
    {
        let from = Connection::open_with_flags(&src, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        from.execute("VACUUM INTO ?1", [copy.to_string_lossy().as_ref()])?;
    }

    let before_conn = Connection::open(&copy)?;
    let before_version = version(&before_conn);
    let before = census(&before_conn)?;
    let before_slashes = backslashes(&before_conn)?;
    let before_meta = meta(&before_conn);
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
    let tables: std::collections::BTreeSet<&String> = before.keys().chain(after.keys()).collect();
    for t in tables {
        let was = before.get(t).copied();
        let Some(n) = after.get(t).copied() else {
            // The table is gone. Fine when a migration this catalog crossed drops it on purpose; a loss otherwise.
            let on_purpose = DROPPED_ON_PURPOSE.iter().any(|(name, v)| name == t && before_version < *v && *v <= after_version);
            if !on_purpose {
                lost = true;
            }
            let mark = if on_purpose { "  (dropped by a migration, on purpose)" } else { "  <-- TABLE LOST" };
            println!("  {t:<16} {} -> (gone){mark}", was.unwrap_or(0));
            continue;
        };
        let was = was.unwrap_or(0);
        // v14 deletes, on purpose, the piles that lost every member to another pile.
        let v14_piles = t == "piles" && before_version < 14 && after_meta_has(&after_conn, "v14_dropped_memberships");
        let mark = if n < was && v14_piles {
            "  (v14 deletes piles whose members all went to another pile)"
        } else if n < was {
            lost = true;
            "  <-- ROWS LOST"
        } else if n > was {
            "  (new)"
        } else {
            ""
        };
        println!("  {t:<16} {was} -> {n}{mark}");
    }
    let after_meta = meta(&after_conn);
    let written: Vec<String> = after_meta
        .iter()
        .filter(|(k, v)| before_meta.get(*k) != Some(*v))
        .map(|(k, v)| format!("{k} = {}", if v.len() > 60 { format!("{}…", &v[..60]) } else { v.clone() }))
        .collect();
    println!("  meta keys the migrations wrote or changed: {written:#?}");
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
