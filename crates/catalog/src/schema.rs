//! The numbered migration ladder.
//!
//! Replaces the arrangement CODE-REVIEW-FINDINGS.md #12 called "decorative and
//! self-clobbering": `meta.schema_version` was stamped `"1"` unconditionally at
//! the end of every open and never read, so a catalog written by a newer build
//! was silently downgraded in place, and upgrades were ad-hoc
//! `pragma_table_info` probes scattered through `open_at`.
//!
//! The rules here:
//!
//! - The version is **read** at open, migrations run in order, and the new
//!   version is stamped **only after** its migration commits.
//! - Each step runs in its own transaction, so a crash leaves the catalog at
//!   the last version that fully succeeded — never half-migrated.
//! - A catalog from a **newer** build is refused rather than opened, because
//!   opening it would mean writing a format we do not understand.
//! - The database is copied aside once before the first structural step, so
//!   there is always a way back.
//!
//! ## Adding a version
//!
//! Bump [`CURRENT_VERSION`], add an arm to [`apply`], and write the migration
//! so it is safe to run against any catalog that reached the previous version.
//! Never edit an existing arm: someone's catalog already ran it.

use anyhow::{bail, Context, Result};
use rusqlite::{Connection, OptionalExtension, Transaction};

/// The schema this build writes and understands.
pub const CURRENT_VERSION: i64 = 4;

/// Bring `conn` up to [`CURRENT_VERSION`], or explain why it cannot.
pub fn migrate(conn: &mut Connection, db_path: &std::path::Path) -> Result<()> {
    let have = read_version(conn)?;
    if have > CURRENT_VERSION {
        bail!(
            "this catalog was written by a newer version of Storylight \
             (schema v{have}); this build understands v{CURRENT_VERSION}. \
             Update Storylight rather than letting an older build write to it."
        );
    }
    if have == CURRENT_VERSION {
        return Ok(());
    }

    // One copy aside before any structural change. Cheap next to the cost of
    // getting a migration wrong on someone's only catalog.
    if have > 0 && db_path.exists() {
        let aside = db_path.with_extension(format!("slcat.pre-v{CURRENT_VERSION}"));
        if !aside.exists() {
            // A WAL-mode copy needs the -wal alongside it to be complete, so
            // checkpoint first and copy the single settled file.
            let _ = conn.pragma_update(None, "wal_checkpoint", "TRUNCATE");
            std::fs::copy(db_path, &aside)
                .with_context(|| format!("backing up catalog to {}", aside.display()))?;
        }
    }

    for v in (have + 1)..=CURRENT_VERSION {
        let tx = conn.transaction()?;
        apply(&tx, v).with_context(|| format!("applying schema migration v{v}"))?;
        tx.execute(
            "INSERT INTO meta(key,value) VALUES('schema_version', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [v.to_string()],
        )?;
        tx.commit()?;
    }
    Ok(())
}

/// The version recorded in the catalog. `0` means "never stamped" — either a
/// brand-new database or one from before the ladder existed.
fn read_version(conn: &Connection) -> Result<i64> {
    // `meta` may not exist yet on a truly fresh file.
    let has_meta: bool = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type='table' AND name='meta'",
            [],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false);
    if !has_meta {
        return Ok(0);
    }
    let raw: Option<String> = conn
        .query_row("SELECT value FROM meta WHERE key='schema_version'", [], |r| r.get(0))
        .optional()?;
    Ok(raw.and_then(|v| v.parse().ok()).unwrap_or(0))
}

fn apply(tx: &Transaction, version: i64) -> Result<()> {
    match version {
        1 => {
            tx.execute_batch(super::SCHEMA)?;
            Ok(())
        }
        2 => v2_legacy_columns(tx),
        3 => v3_portable_paths(tx),
        4 => v4_stable_ids(tx),
        other => bail!("no migration defined for schema v{other}"),
    }
}

/// v2 — reconcile catalogs built by the pre-ladder code.
///
/// Those were all stamped `"1"` regardless of which of the ad-hoc columns they
/// actually had, so v1 alone is not a reliable description of them. These
/// probes bring every legacy catalog to one known shape; on a catalog that
/// just ran v1 they all find the column present and do nothing.
fn v2_legacy_columns(tx: &Transaction) -> Result<()> {
    for (table, column, ddl) in [
        ("photos", "xmp_dirty", "ALTER TABLE photos ADD COLUMN xmp_dirty INTEGER NOT NULL DEFAULT 0"),
        ("collections", "cover_path", "ALTER TABLE collections ADD COLUMN cover_path TEXT"),
        ("photos", "decode_error", "ALTER TABLE photos ADD COLUMN decode_error TEXT"),
    ] {
        if !has_column(tx, table, column)? {
            tx.execute(ddl, [])?;
        }
    }
    Ok(())
}

/// v3 — one portable spelling for every stored path.
///
/// Keys were Windows-native and backslashed, which meant every layer below the
/// catalog had to escape them: SQL string literals, JSON payloads, JS regexes,
/// and any URL the path ever appears in. Backslashes are also not path
/// separators anywhere except Windows, so the format could not survive a port
/// or a web surface.
///
/// After this, stored paths are lowercased and forward-slashed
/// (`e:/photography/2026/shoot/img.cr3`). Windows file APIs accept forward
/// slashes natively, so nothing has to convert on the way to the filesystem;
/// only *display* converts back, in `pathkey::display`.
///
/// Every path-keyed column is rewritten. `names`, `merges` and `splits` are
/// included because their keys are grouping keys derived from paths — opaque
/// to the catalog, but path-shaped, and they must stay joinable with the rest.
fn v3_portable_paths(tx: &Transaction) -> Result<()> {
    // Straight column rewrites. REPLACE is exact and index-friendly enough at
    // catalog sizes, and lower() matches the ASCII folding the keys already use.
    for (table, column) in [
        ("photos", "path"),
        ("develop_edits", "path"),
        ("recents", "path"),
        ("collections", "path"),
        ("collections", "cover_path"),
        ("imports", "destination"),
        ("names", "key"),
        ("splits", "key"),
    ] {
        // UNIQUE constraints can collide if two rows differed only by
        // separator or case; keep the first and drop the rest rather than
        // failing the whole migration on a duplicate that was already broken.
        tx.execute(
            &format!("UPDATE OR IGNORE {table} SET {column} = replace({column}, '\\', '/')"),
            [],
        )?;
    }
    // `merges.keys` is a JSON array of grouping keys, so it is rewritten whole.
    tx.execute("UPDATE merges SET keys = replace(keys, '\\\\', '/')", [])?;

    // Path *keys* are lowercased; `collections.path` and `imports.destination`
    // are locations shown to the user, so their case is preserved.
    // Only true path *keys* are lowercased. `names.key`, `splits.key` and the
    // entries in `merges.keys` are grouping keys of the form
    // "<lowercased dir>|<original-case filename>" — opaque to the catalog, and
    // their case has to survive so they still match the keys the scan builds
    // at runtime.
    for (table, column) in [("photos", "path"), ("develop_edits", "path"), ("recents", "path")] {
        tx.execute(&format!("UPDATE OR IGNORE {table} SET {column} = lower({column})"), [])?;
    }
    Ok(())
}

/// v4 — a stable public id for everything that can be referred to from outside
/// this one catalog.
///
/// `INTEGER PRIMARY KEY` is SQLite's rowid: fast to join on, but it is a
/// position in *this* database. Two catalogs merged together collide on every
/// id, and an integer in a URL both leaks how many things exist and points at
/// a different photo in someone else's library.
///
/// So each row gains a `uuid` alongside — the integer stays as the internal
/// join key (changing that would rewrite every foreign key for no benefit),
/// and the uuid is what leaves the process: MCP arguments, exports, anything
/// web-facing.
fn v4_stable_ids(tx: &Transaction) -> Result<()> {
    for table in ["collections", "piles", "photos"] {
        if !has_column(tx, table, "uuid")? {
            tx.execute(&format!("ALTER TABLE {table} ADD COLUMN uuid TEXT"), [])?;
        }
        // Backfill existing rows in Rust: SQLite has no uuid generator, and
        // assembling one from randomblob() by hand is easy to get subtly wrong.
        let ids: Vec<i64> = {
            let mut st = tx.prepare(&format!("SELECT id FROM {table} WHERE uuid IS NULL"))?;
            let rows = st.query_map([], |r| r.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            rows
        };
        for id in ids {
            tx.execute(
                &format!("UPDATE {table} SET uuid = ?2 WHERE id = ?1"),
                rusqlite::params![id, uuid::Uuid::new_v4().to_string()],
            )?;
        }

        // ...and a trigger for every row inserted from here on. A trigger
        // rather than code at the insert sites because `photos` alone is
        // inserted from four different paths (flagging, decode failures,
        // sidecar seeding, ledger migration) and any new one would silently
        // produce a row with no public id. This cannot be a column DEFAULT:
        // SQLite has no way to add one to an existing column without
        // rebuilding the table.
        tx.execute(
            &format!(
                "CREATE TRIGGER IF NOT EXISTS {table}_uuid AFTER INSERT ON {table}
                 WHEN NEW.uuid IS NULL
                 BEGIN UPDATE {table} SET uuid = {UUID_EXPR} WHERE id = NEW.id; END"
            ),
            [],
        )?;

        tx.execute(
            &format!("CREATE UNIQUE INDEX IF NOT EXISTS idx_{table}_uuid ON {table}(uuid)"),
            [],
        )?;
    }
    Ok(())
}

/// A UUIDv4 assembled in SQL, for the insert triggers. `randomblob` draws on
/// SQLite's own CSPRNG; the literal `4` and the `89ab` pick set the version
/// and variant nibbles the format requires.
const UUID_EXPR: &str = "lower(hex(randomblob(4))) || '-' ||      lower(hex(randomblob(2))) || '-4' || substr(lower(hex(randomblob(2))), 2) || '-' ||      substr('89ab', abs(random()) % 4 + 1, 1) || substr(lower(hex(randomblob(2))), 2) || '-' ||      lower(hex(randomblob(6)))";

fn has_column(tx: &Transaction, table: &str, column: &str) -> Result<bool> {
    Ok(tx
        .query_row(
            "SELECT 1 FROM pragma_table_info(?1) WHERE name=?2",
            rusqlite::params![table, column],
            |_| Ok(true),
        )
        .optional()?
        .unwrap_or(false))
}
