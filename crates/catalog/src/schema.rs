//! The numbered migration ladder.
//!
//! `meta.schema_version` records how far the catalog has been migrated. It is read at every open, and every structural change is
//! a numbered step of this ladder; nothing else probes the schema to decide what to alter.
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
pub const CURRENT_VERSION: i64 = 38;

/// Bring `conn` up to [`CURRENT_VERSION`], or explain why it cannot.
pub fn migrate(conn: &mut Connection, db_path: &std::path::Path) -> Result<()> {
    migrate_to(conn, db_path, CURRENT_VERSION)
}

/// Bring `conn` up to `target` (at most [`CURRENT_VERSION`]): the ladder up to
/// a past version, so a test can build the catalog an older build left behind.
pub fn migrate_to(conn: &mut Connection, db_path: &std::path::Path, target: i64) -> Result<()> {
    let have = read_version(conn)?;
    if have > CURRENT_VERSION {
        bail!(
            "this catalog was written by a newer version of Storylight \
             (schema v{have}); this build understands v{CURRENT_VERSION}. \
             Update Storylight rather than letting an older build write to it."
        );
    }
    if have >= target {
        return Ok(());
    }

    // One copy before any structural change, into catalog-backups\ like every other backup (#88): cheap next to the
    // cost of getting a migration wrong on someone's only catalog. A settled snapshot (VACUUM INTO), checked.
    if have > 0 && db_path.exists() {
        let dir = crate::backup::dir_of(db_path);
        let taken = crate::backup::list(&dir).iter().any(|b| b.why == crate::backup::Why::Pre(CURRENT_VERSION));
        if !taken {
            crate::backup::make(conn, db_path, crate::backup::Why::Pre(CURRENT_VERSION), chrono::Local::now().naive_local())
                .with_context(|| format!("backing up catalog to {}", dir.display()))?;
        }
    }

    for v in (have + 1)..=target {
        // A step that rebuilds a table other tables point at (v37: photos) must run with foreign keys OFF, or the DROP would delete
        // every row that cascades from it. The pragma cannot change inside a transaction, so it is set around the step; SQLite documents
        // this order for a table rebuild. It is put back whatever the step does, and the step checks the keys itself before it commits.
        let keys_off = v == 37;
        let keys_were_on: bool = conn.query_row("PRAGMA foreign_keys", [], |r| r.get(0))?;
        if keys_off {
            conn.pragma_update(None, "foreign_keys", "OFF")?;
        }
        let stepped = (|| -> Result<()> {
            let tx = conn.transaction()?;
            apply(&tx, v).with_context(|| format!("applying schema migration v{v}"))?;
            tx.execute(
                "INSERT INTO meta(key,value) VALUES('schema_version', ?1)
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                [v.to_string()],
            )?;
            tx.commit()?;
            Ok(())
        })();
        if keys_off && keys_were_on {
            conn.pragma_update(None, "foreign_keys", "ON")?;
        }
        stepped?;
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
    // 0 means the row is absent. A value that is there but not a number is an error: reading it as 0 would run the whole ladder over
    // a catalog that is already migrated, and fail at a later step (CAT-43).
    match raw {
        None => Ok(0),
        Some(v) => v.trim().parse().map_err(|_| anyhow::anyhow!("the catalog's schema_version is {v:?}, not a number: the file is damaged")),
    }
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
        5 => v5_timestamps(tx),
        6 => v6_edited_at(tx),
        7 => v7_draft_piles(tx),
        8 => v8_captured_at(tx),
        9 => v9_develop_edits_default(tx),
        10 => v10_exif(tx),
        11 => v11_image_stats(tx),
        12 => v12_dimensions(tx),
        13 => v13_history(tx),
        14 => v14_entries(tx),
        15 => v15_ops_history(tx),
        16 => v16_stack_rename(tx),
        17 => v17_hdr_mosaics(tx),
        18 => v18_mask_rasters(tx),
        19 => v19_caption(tx),
        20 => v20_verify_failed(tx),
        21 => v21_color_labels(tx),
        22 => v22_missing_since(tx),
        23 => v23_tag_edits(tx),
        24 => v24_search(tx),
        25 => v25_score_edits(tx),
        26 => v26_collection_removed(tx),
        27 => v27_photos_collection_index(tx),
        28 => v28_collection_walked(tx),
        29 => v29_collection_privacy(tx),
        30 => v30_import_rename(tx),
        31 => v31_verify_source(tx),
        32 => v32_shortlist(tx),
        33 => v33_monotonic_edited_at(tx),
        34 => v34_excluded(tx),
        35 => v35_auto_runs(tx),
        36 => v36_collection_statuses(tx),
        37 => v37_keep_flag(tx),
        38 => v38_export_receipts(tx),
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
        // UNIQUE constraints can collide if two rows differed only by separator or case. `OR IGNORE` skips the row that would
        // collide, so it keeps its backslashes (it is NOT dropped and not converted): the migration does not fail on a duplicate
        // that was already broken.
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

/// One table's timestamp treatment. Everything about v5 that is not uniform
/// across the schema lives here rather than in the loop.
struct Stamped {
    table: &'static str,
    /// SQL for `updated_at`'s "now". Seconds everywhere but `develop_edits`.
    now: &'static str,
    /// Where a backfilled `created_at` comes from for rows that predate the
    /// column. `None` means "no better answer than now".
    seed: Option<&'static str>,
    /// When set, the update trigger is `AFTER UPDATE OF <these>` — it fires
    /// only when one of these columns is named in the `SET` clause. Used to
    /// keep pure bookkeeping writes from counting as modifications.
    content: Option<&'static str>,
}

/// Unix seconds — the unit for every timestamp in the catalog except one.
const NOW_SECS: &str = "unixepoch()";

/// Unix milliseconds, for `develop_edits.updated_at` alone.
const NOW_MILLIS: &str = "CAST(unixepoch('subsec') * 1000 AS INTEGER)";

const STAMPED: &[Stamped] = &[
    Stamped { table: "meta", now: NOW_SECS, seed: None, content: None },
    Stamped { table: "settings", now: NOW_SECS, seed: None, content: None },
    Stamped { table: "collections", now: NOW_SECS, seed: None, content: None },
    Stamped { table: "labels", now: NOW_SECS, seed: None, content: None },
    Stamped { table: "names", now: NOW_SECS, seed: None, content: None },
    Stamped { table: "merges", now: NOW_SECS, seed: None, content: None },
    Stamped { table: "splits", now: NOW_SECS, seed: None, content: None },
    Stamped { table: "piles", now: NOW_SECS, seed: None, content: None },
    Stamped { table: "pile_members", now: NOW_SECS, seed: None, content: None },
    // Both of these already carry a timestamp of their own, and it is a
    // better answer for a backfilled `created_at` than "now" is.
    // `imported_at` is a datetime string; `unixepoch()` returns NULL rather
    // than failing if one does not parse, hence the COALESCE.
    Stamped {
        table: "imports",
        now: NOW_SECS,
        seed: Some("COALESCE(unixepoch(imported_at), unixepoch())"),
        content: None,
    },
    Stamped { table: "recents", now: NOW_SECS, seed: Some("viewed_at"), content: None },
    // The two exceptions, and the reason `Stamped` has a `content` field.
    //
    // `photos.updated_at` and `develop_edits.updated_at` are not decoration:
    // the XMP sidecar drain reads a stamp, writes the sidecar, then clears
    // the dirty bit only if the stamp is still what it read
    // (`clear_dirty_if_unchanged`), and the reconcile pass compares the stamp
    // against the sidecar's mtime to decide which side wins. A blanket
    // trigger would bump the stamp on the `xmp_dirty=0` write itself, making
    // a bookkeeping write look like an edit and letting the catalog win a
    // conflict it should lose. `AFTER UPDATE OF <content columns>` keeps the
    // trigger off those writes. v6 drops these two triggers for ordinary ones
    // and moves the content list to the `{table}_edited` triggers, so a column
    // added later follows the steps in docs/architecture/data.md, not this
    // list.
    Stamped {
        table: "photos",
        now: NOW_SECS,
        seed: None,
        content: Some("path, collection_id, filename, mtime, size, flag, label_slot, decode_error"),
    },
    Stamped {
        table: "develop_edits",
        // Milliseconds: this column predates the convention, and the drain
        // compares it exactly, so it keeps its unit. Writers set it
        // explicitly on every edit; the trigger is the backstop for a writer
        // that forgets.
        now: NOW_MILLIS,
        seed: None,
        content: Some("params, params_version"),
    },
];

/// v5 — `created_at` and `updated_at` on every table, maintained by the
/// database rather than by whoever happens to be writing.
///
/// Before this, timestamps were ad hoc: `collections` and `piles` had
/// `created_at`, `photos` and `develop_edits` had `updated_at`, `imports` had
/// `imported_at`, `recents` had `viewed_at`, and seven tables had nothing at
/// all — so "when did this row appear?" was answerable for some rows and not
/// others. That question turned out to matter: 115 of 120 collections were
/// registered in one two-second burst by the corruption rebuild on
/// 2026-08-09, and `created_at` is the only reason that is knowable.
///
/// Both columns are unix **seconds** (the exception is noted on [`STAMPED`]),
/// and both are stamped by trigger rather than at the call sites, for the same
/// reason v4's uuid is: `photos` alone is inserted from four different paths,
/// and a new one must not be able to produce a row with no timestamps.
///
/// Two SQLite constraints shape the implementation:
///
/// - **`ALTER TABLE ADD COLUMN` cannot take a non-constant `DEFAULT`**, so
///   `unixepoch()` is not available to it. The column arrives nullable,
///   existing rows are backfilled once, and the insert trigger stamps
///   everything from there on. A catalog that migrated therefore has nullable
///   timestamp columns where a fresh one has `NOT NULL DEFAULT (unixepoch())`
///   — the same shape difference v4's `uuid` already has. Both are always
///   populated in practice; only a table rebuild could unify the declaration,
///   which is not worth doing to two dozen columns.
/// - **There is no `ON UPDATE` clause**, which is why `updated_at` needs an
///   `AFTER UPDATE` trigger at all. Each one is guarded with
///   `WHEN NEW.updated_at IS OLD.updated_at`, so a writer that sets the
///   column explicitly wins, and the trigger's own write cannot re-fire it.
fn v5_timestamps(tx: &Transaction) -> Result<()> {
    for spec in STAMPED {
        let t = spec.table;
        for column in ["created_at", "updated_at"] {
            if !has_column(tx, t, column)? {
                tx.execute(&format!("ALTER TABLE {t} ADD COLUMN {column} INTEGER"), [])?;
            }
        }

        // Backfill. A row that predates the column has no recoverable
        // creation time beyond what the table already stored, so `seed` is
        // the best available answer and "now" is the fallback: a lie about
        // the past, but a consistent one, and better than a NULL every
        // consumer has to special-case.
        let seed = spec.seed.unwrap_or(NOW_SECS);
        tx.execute(&format!("UPDATE {t} SET created_at = {seed} WHERE created_at IS NULL"), [])?;
        // `updated_at` starts equal to `created_at` — an unmodified row, which
        // is what these are. Guarded by the NULL check, so the two tables that
        // already had a populated `updated_at` (including the one in
        // milliseconds) keep every value they had.
        tx.execute(
            &format!("UPDATE {t} SET updated_at = created_at WHERE updated_at IS NULL"),
            [],
        )?;

        let now = spec.now;
        tx.execute(
            &format!(
                "CREATE TRIGGER IF NOT EXISTS {t}_stamp_insert AFTER INSERT ON {t}
                 WHEN NEW.created_at IS NULL OR NEW.updated_at IS NULL
                 BEGIN UPDATE {t}
                         SET created_at = COALESCE(NEW.created_at, {NOW_SECS}),
                             updated_at = COALESCE(NEW.updated_at, {now})
                       WHERE rowid = NEW.rowid; END"
            ),
            [],
        )?;

        // `rowid` rather than a primary key: half these tables key on a text
        // or composite primary key, and every one of them is a rowid table.
        let of = spec.content.map(|c| format!(" OF {c}")).unwrap_or_default();
        tx.execute(
            &format!(
                "CREATE TRIGGER IF NOT EXISTS {t}_stamp_update AFTER UPDATE{of} ON {t}
                 WHEN NEW.updated_at IS OLD.updated_at
                 BEGIN UPDATE {t} SET updated_at = {now} WHERE rowid = NEW.rowid; END"
            ),
            [],
        )?;
    }
    Ok(())
}

/// The content columns the v6 `{table}_edited` triggers were created with, per
/// table. Only `v6_edited_at` reads it, so it is frozen with that shipped
/// migration. The live lists are in the last migration to create each trigger
/// (`photos_edited`, `develop_edits_edited`); `docs/architecture/data.md` says
/// where. A new user-edit column goes in a new migration that recreates the
/// trigger, not in here.
const EDITED_BY: &[(&str, &str)] = &[
    ("photos", "path, collection_id, filename, mtime, size, flag, label_slot, decode_error"),
    ("develop_edits", "params, params_version"),
];

/// v6 — separate "this row was touched" from "this photo was edited".
///
/// v5 gave every table `updated_at` and then had to special-case two of them,
/// because `photos.updated_at` and `develop_edits.updated_at` were already
/// doing a second job: they are the version token the XMP sidecar drain does
/// its compare-and-swap on (`sidecar_state` reads a stamp, `sidecar_mark_clean`
/// clears `xmp_dirty` only if that stamp is unchanged), and the value the
/// reconcile pass compares against a sidecar's mtime to decide which side is
/// newer. So `updated_at` could not mean what it means everywhere else — any
/// bookkeeping write would have looked like an edit — and v5 kept it honest
/// with `AFTER UPDATE OF <content columns>` triggers.
///
/// That was a workaround for one column doing two jobs. Now there are two:
///
/// - `updated_at` goes back to the ordinary meaning — **any** write touches
///   it, on every table, no exceptions. Integer seconds.
/// - `edited_at` is the version token, on the two tables that need one, and
///   only content columns bump it.
///
/// `edited_at` is `REAL`: unix seconds **with a fractional part**
/// (`unixepoch('subsec')`). Seconds is the unit everywhere else, and the
/// decimal carries the sub-second resolution `develop_edits` needs — you can
/// release two sliders inside one second and the drain has to tell those apart.
/// That also retires the last unit split in the schema: `develop_edits.updated_at`
/// was in milliseconds, and this migration converts it to seconds like every
/// other `updated_at`.
///
/// A welcome side effect: `photos.updated_at` was whole seconds, so the
/// reconcile pass compared `row_secs < sidecar_ms / 1000` with ties going to
/// the database — a sidecar Lightroom wrote in the *same second* as a drain
/// was discarded. Comparing `REAL` seconds against the sidecar's millisecond
/// mtime closes that window.
fn v6_edited_at(tx: &Transaction) -> Result<()> {
    for (table, content) in EDITED_BY {
        if !has_column(tx, table, "edited_at")? {
            tx.execute(&format!("ALTER TABLE {table} ADD COLUMN edited_at REAL"), [])?;
        }

        // Backfill from the column that was carrying the meaning. photos was
        // in seconds and converts straight across; develop_edits was in
        // milliseconds.
        let from = if *table == "develop_edits" {
            "updated_at / 1000.0"
        } else {
            "CAST(updated_at AS REAL)"
        };
        tx.execute(
            &format!("UPDATE {table} SET edited_at = {from} WHERE edited_at IS NULL"),
            [],
        )?;

        // v5's content-scoped update trigger becomes an ordinary one: with
        // edited_at carrying the version token, updated_at has no reason to
        // skip a bookkeeping write any more.
        tx.execute(&format!("DROP TRIGGER IF EXISTS {table}_stamp_update"), [])?;
        tx.execute(
            &format!(
                "CREATE TRIGGER {table}_stamp_update AFTER UPDATE ON {table}
                 WHEN NEW.updated_at IS OLD.updated_at
                 BEGIN UPDATE {table} SET updated_at = {NOW_SECS} WHERE rowid = NEW.rowid; END"
            ),
            [],
        )?;

        // And edited_at picks up the job the OF-list used to do.
        tx.execute(
            &format!(
                "CREATE TRIGGER IF NOT EXISTS {table}_edited_insert AFTER INSERT ON {table}
                 WHEN NEW.edited_at IS NULL
                 BEGIN UPDATE {table} SET edited_at = {NOW_SUBSEC} WHERE rowid = NEW.rowid; END"
            ),
            [],
        )?;
        tx.execute(
            &format!(
                "CREATE TRIGGER IF NOT EXISTS {table}_edited AFTER UPDATE OF {content} ON {table}
                 WHEN NEW.edited_at IS OLD.edited_at
                 BEGIN UPDATE {table} SET edited_at = {NOW_SUBSEC} WHERE rowid = NEW.rowid; END"
            ),
            [],
        )?;
    }

    // The last millisecond column in the schema. Guarded by magnitude rather
    // than a flag: 1e11 seconds is the year 5138, so anything above it is a
    // millisecond value and anything below it has already been converted (or
    // was written as seconds by a build after this migration).
    tx.execute(
        "UPDATE develop_edits SET updated_at = CAST(updated_at / 1000 AS INTEGER)
         WHERE updated_at > 100000000000",
        [],
    )?;
    Ok(())
}

/// v7 — draft piles become persisted rows.
///
/// Until now the `piles` table held only *kept* piles (user-curated: named,
/// merged, split, carved). The clustering algorithm's suggestions — draft piles
/// — were ephemeral, recomputed on every collection open. That made opening a
/// collection re-cluster every frame, and gave a draft pile no id to address.
///
/// The `draft` flag lets both live in one table: `1` = a draft (disposable, a
/// re-cluster may replace it), `0` = kept (never overwritten by clustering).
/// Existing rows are all kept piles, so the `NOT NULL DEFAULT 0` is already
/// correct for them and no backfill is needed.
fn v7_draft_piles(tx: &Transaction) -> Result<()> {
    if !has_column(tx, "piles", "draft")? {
        tx.execute("ALTER TABLE piles ADD COLUMN draft INTEGER NOT NULL DEFAULT 0", [])?;
    }
    Ok(())
}

/// v8 — store each image's EXIF capture time.
///
/// Capture time was computed during the scan (from EXIF, or mtime as a
/// fallback) and never stored, so showing a collection meant re-deriving it —
/// which is part of why opening one re-did a full pass. The Load action now
/// writes it here once, and open reads it. Nullable: an image that hasn't been
/// loaded yet has no capture time, and callers fall back to mtime.
///
/// Not a *content* column (it's intrinsic metadata, not a user edit), so it is
/// deliberately absent from v6's `EDITED_BY` list — writing it must not bump
/// `edited_at` or dirty the sidecar.
fn v8_captured_at(tx: &Transaction) -> Result<()> {
    if !has_column(tx, "photos", "captured_at")? {
        tx.execute("ALTER TABLE photos ADD COLUMN captured_at INTEGER", [])?;
    }
    Ok(())
}

/// v9 — restore the `DEFAULT (unixepoch())` on `develop_edits.updated_at`.
///
/// Catalogs created before the base schema gained that default kept an
/// `updated_at INTEGER NOT NULL` column with **no default** — `CREATE TABLE IF
/// NOT EXISTS` never retrofits an existing table. `develop_set`'s insert doesn't
/// supply `updated_at` (it's meant to be DB-stamped), and the `AFTER INSERT`
/// stamp trigger can't help because SQLite checks NOT NULL *during* the insert,
/// before the trigger runs — so every first edit to a photo died with
/// "NOT NULL constraint failed: develop_edits.updated_at", silently dropped.
///
/// SQLite can't ALTER a column default, so rebuild the table to the current base
/// shape and re-create its four triggers (standardised to **seconds** — an older
/// catalog's `stamp_insert` still emitted the pre-migration millisecond form).
/// The *update* path was never broken: `stamp_update` bumps `updated_at` on any
/// update that didn't set it, which covers `develop_set`'s ON CONFLICT branch.
/// Idempotent — a catalog already on the good shape rebuilds to the same thing;
/// the table is small (one row per edited photo). The ladder backs the catalog
/// up to `.pre-v9` before this runs.
/// v10 — store each image's camera facts (EXIF), read once during indexing.
///
/// `camera_model` is the hot field (DCP profile match, camera-fact tags, the
/// info readout), promoted to its own column; the full bag — make, serial, lens,
/// ISO, shutter, aperture, focal length, orientation, capture time — lives in the
/// `exif` JSON blob, so adding a field later needs no migration. Both nullable
/// and both **non-content** (intrinsic metadata, not a user edit) — like
/// `captured_at` (v8) they must not be in v6's `EDITED_BY` list, so writing them
/// never bumps `edited_at` or dirties the sidecar. A background EXIF pass fills
/// them in; `captured_at` (already a column) is upgraded from mtime to the real
/// EXIF time at the same time.
fn v10_exif(tx: &Transaction) -> Result<()> {
    if !has_column(tx, "photos", "camera_model")? {
        tx.execute("ALTER TABLE photos ADD COLUMN camera_model TEXT", [])?;
    }
    if !has_column(tx, "photos", "exif")? {
        tx.execute("ALTER TABLE photos ADD COLUMN exif TEXT", [])?;
    }
    Ok(())
}

/// v11 — store each image's coarse develop-state statistics (exposure, contrast,
/// clipping, chroma, colour balance), measured once from the preview. Non-content
/// (intrinsic analysis, not a user edit), nullable, one JSON blob — same shape as
/// `exif` (v10). A background pass fills it; tags derive from it on read (#120).
fn v11_image_stats(tx: &Transaction) -> Result<()> {
    if !has_column(tx, "photos", "stats")? {
        tx.execute("ALTER TABLE photos ADD COLUMN stats TEXT", [])?;
    }
    Ok(())
}

/// v12 — store each image's display-oriented pixel dimensions (width, height),
/// so orientation (`height > width` = portrait) and aspect are a column read
/// instead of a per-image load-time probe (the drawer's `data-ar`, the welcome
/// grid's off-DOM orientation probe). Nullable, non-content (intrinsic metadata,
/// not a user edit — like `captured_at`/`exif`, kept out of v6's `EDITED_BY`).
/// The EXIF pass fills them from the file's header, never a pixel decode
/// (rawler's EXIF struct carries no dimensions); existing images backfill
/// because the pass now skips on `width IS NULL`, not `exif IS NULL`.
fn v12_dimensions(tx: &Transaction) -> Result<()> {
    if !has_column(tx, "photos", "width")? {
        tx.execute("ALTER TABLE photos ADD COLUMN width INTEGER", [])?;
    }
    if !has_column(tx, "photos", "height")? {
        tx.execute("ALTER TABLE photos ADD COLUMN height INTEGER", [])?;
    }
    Ok(())
}

/// v13 — undo history, recorded by the receivers that apply changes (JW,
/// 2026-08-23: "record old state … on the receiver end").
///
/// `history` is one row per undoable change: its `scope` (`library`, later
/// `image:<path>` for Develop), the id of the request message that made it
/// (`msg_id`), and the before/after `changes` as JSON — each also noting the
/// message that had changed that photo before. `undone = 1` rows are the redo
/// stack.
///
/// `last_change` is JW's conflict check: per photo and per kind of field, the
/// id of the last message that changed it. An undo only applies if every photo
/// it touches still names the entry's `msg_id` (nothing changed it since), and
/// puts back the earlier message's id; a redo requires that earlier id.
fn v13_history(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS history (
          id INTEGER PRIMARY KEY,
          scope TEXT NOT NULL,
          msg_id TEXT NOT NULL,
          topic TEXT NOT NULL,
          actor TEXT NOT NULL,
          label TEXT NOT NULL,
          changes TEXT NOT NULL,
          undone INTEGER NOT NULL DEFAULT 0,
          created_at REAL NOT NULL DEFAULT (unixepoch('subsec')));
        CREATE INDEX IF NOT EXISTS history_scope ON history(scope, id);

        CREATE TABLE IF NOT EXISTS last_change (
          path TEXT NOT NULL COLLATE NOCASE,
          field TEXT NOT NULL,
          msg_id TEXT NOT NULL,
          PRIMARY KEY (path, field)) WITHOUT ROWID;
        "#,
    )?;
    Ok(())
}

/// v15 — undo history by inverse (docs/design/commands-and-ops.md, #526).
///
/// A history row is now the change as an `Op` (`op`), the Op that reverses it
/// (`inverse`) and, per target, the message that had last changed it before
/// (`prev`); the per-topic `changes` JSON is gone. `effects_undo` and
/// `effects_redo` are the after-commit effects a step runs (empty until a
/// command declares some).
///
/// No migration of old rows (JW: nothing is sacred before release, except photo
/// files): the table is recreated, so the history starts empty.
fn v15_ops_history(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        r#"
        DROP TABLE IF EXISTS history;
        CREATE TABLE history (
          id INTEGER PRIMARY KEY,
          scope TEXT NOT NULL,
          msg_id TEXT NOT NULL,
          topic TEXT NOT NULL,
          actor TEXT NOT NULL,
          label TEXT NOT NULL,
          op TEXT NOT NULL,
          inverse TEXT NOT NULL,
          prev TEXT NOT NULL DEFAULT '[]',
          effects_undo TEXT NOT NULL DEFAULT '[]',
          effects_redo TEXT NOT NULL DEFAULT '[]',
          undone INTEGER NOT NULL DEFAULT 0,
          created_at REAL NOT NULL DEFAULT (unixepoch('subsec')));
        CREATE INDEX history_scope ON history(scope, id);
        DELETE FROM last_change;
        DELETE FROM meta WHERE key='grouping_keys_history_rekeyed';
        "#,
    )?;
    Ok(())
}

/// v14 — the catalog as a tree of positioned elements (TODO #131/#140; JW
/// 2026-08-29 chose a polymorphic tree over the existing tables).
///
/// `entries` holds one row per pile and per photo: its parent (a collection
/// or a pile) and its `position` among that parent's children. It replaces
/// `pile_members` as the one record of pile membership, so "which pile" and
/// "where" can't disagree. `position` NULL means never placed: shown by
/// capture time. A photo with **no** entry hasn't been grouped yet: the
/// incremental scan clusters only those, and until then it shows at the end
/// of its collection (`photos.collection_id`, JW's fallback against limbo).
///
/// Triggers keep the tree whole: a new pile gets an entry under its
/// collection; a deleted pile's photos stay as loose entries under the
/// collection; a deleted photo or collection takes its entries with it.
///
/// First, `photos_edited` stops firing on `collection_id` and `filename`.
/// They are where a photo is, not what its sidecar says, and this migration
/// and every pile write now set them. `edited_at` is what sidecar seeding
/// compares with a sidecar's mtime, so bumping it would make the catalog
/// ignore Lightroom's flags and labels from then on.
fn v14_entries(tx: &Transaction) -> Result<()> {
    use storylight_ingest::pathkey;

    tx.execute_batch(&format!(
        "DROP TRIGGER IF EXISTS photos_edited;
         CREATE TRIGGER photos_edited AFTER UPDATE OF path, mtime, size, flag, label_slot, decode_error ON photos
           WHEN NEW.edited_at IS OLD.edited_at
           BEGIN UPDATE photos SET edited_at = {NOW_SUBSEC} WHERE rowid = NEW.rowid; END;"
    ))?;

    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS entries (
          parent_kind TEXT NOT NULL CHECK (parent_kind IN ('collection','pile')),
          parent_id INTEGER NOT NULL,
          child_kind TEXT NOT NULL CHECK (child_kind IN ('pile','photo')),
          child_id INTEGER NOT NULL,
          position INTEGER,
          created_at INTEGER NOT NULL DEFAULT (unixepoch()),
          updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
          UNIQUE (child_kind, child_id));
        CREATE INDEX IF NOT EXISTS entries_parent ON entries(parent_kind, parent_id, position);

        CREATE TRIGGER IF NOT EXISTS entries_stamp_update AFTER UPDATE ON entries
          WHEN NEW.updated_at IS OLD.updated_at
          BEGIN UPDATE entries SET updated_at = unixepoch() WHERE rowid = NEW.rowid; END;

        CREATE TRIGGER IF NOT EXISTS piles_entry_insert AFTER INSERT ON piles
          BEGIN INSERT OR IGNORE INTO entries(parent_kind, parent_id, child_kind, child_id)
                VALUES('collection', NEW.collection_id, 'pile', NEW.id); END;

        CREATE TRIGGER IF NOT EXISTS piles_entry_delete AFTER DELETE ON piles
          BEGIN
            DELETE FROM entries WHERE child_kind='pile' AND child_id=OLD.id;
            UPDATE entries SET parent_kind='collection', parent_id=OLD.collection_id, position=NULL
              WHERE parent_kind='pile' AND parent_id=OLD.id;
          END;

        CREATE TRIGGER IF NOT EXISTS photos_entry_delete AFTER DELETE ON photos
          BEGIN DELETE FROM entries WHERE child_kind='photo' AND child_id=OLD.id; END;

        CREATE TRIGGER IF NOT EXISTS collections_entry_delete AFTER DELETE ON collections
          BEGIN DELETE FROM entries WHERE parent_kind='collection' AND parent_id=OLD.id; END;
        "#,
    )?;

    // Every photo row knows its collection: the fallback for a photo whose
    // entry is ever missing. Direct children of the folder only.
    let colls: Vec<(i64, String)> = {
        let mut st = tx.prepare("SELECT id, path FROM collections")?;
        let v = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        v
    };
    for (id, path) in &colls {
        let prefix = pathkey::dir_prefix(path);
        tx.execute(
            "UPDATE photos SET collection_id=?1
             WHERE collection_id IS NULL
               AND substr(path, 1, length(?2)) = ?2
               AND instr(substr(path, length(?2) + 1), '/') = 0",
            rusqlite::params![id, prefix.as_str()],
        )?;
    }

    // Piles: one entry each under their collection, unplaced.
    tx.execute(
        "INSERT OR IGNORE INTO entries(parent_kind, parent_id, child_kind, child_id)
         SELECT 'collection', collection_id, 'pile', id FROM piles",
        [],
    )?;

    // Members: each becomes a photo row (if it had none) with an entry under
    // its pile, positioned in the old member order. The old table let a photo
    // sit in two piles; a photo has one entry now, so kept piles go first and
    // win over drafts, then the newest pile. The dropped duplicates are counted
    // in `meta` (`v14_dropped_memberships`).
    let members: Vec<(i64, i64, String, String)> = {
        let mut st = tx.prepare(
            "SELECT m.pile_id, p.collection_id, c.path, m.filename FROM pile_members m
             JOIN piles p ON p.id = m.pile_id JOIN collections c ON c.id = p.collection_id
             ORDER BY p.draft, m.pile_id DESC, m.rowid",
        )?;
        let v = st
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        v
    };
    let mut last_pile = None;
    let mut pos = 0i64;
    let mut dropped = 0i64;
    for (pile, coll, coll_path, filename) in members {
        if last_pile != Some(pile) {
            last_pile = Some(pile);
            pos = 0;
        }
        tx.execute(
            "INSERT INTO photos(path, collection_id, filename) VALUES(?1, ?2, ?3)
             ON CONFLICT(path) DO UPDATE SET
               collection_id=COALESCE(photos.collection_id, excluded.collection_id),
               filename=excluded.filename",
            rusqlite::params![pathkey::canon(&pathkey::join(&coll_path, &filename)), coll, filename],
        )?;
        let photo: i64 = tx.query_row(
            "SELECT id FROM photos WHERE path=?1",
            [pathkey::canon(&pathkey::join(&coll_path, &filename))],
            |r| r.get(0),
        )?;
        let added = tx.execute(
            "INSERT INTO entries(parent_kind, parent_id, child_kind, child_id, position)
             VALUES('pile', ?1, 'photo', ?2, ?3)
             ON CONFLICT(child_kind, child_id) DO NOTHING",
            rusqlite::params![pile, photo, pos],
        )?;
        if added == 0 {
            dropped += 1;
        } else {
            pos += 1;
        }
    }
    if dropped > 0 {
        tx.execute(
            "INSERT INTO meta(key, value) VALUES('v14_dropped_memberships', ?1)
             ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            [dropped.to_string()],
        )?;
    }
    // A pile that lost every member to another goes (its entry with it).
    tx.execute(
        "DELETE FROM piles WHERE id NOT IN (SELECT parent_id FROM entries WHERE parent_kind='pile')",
        [],
    )?;
    tx.execute_batch("DROP TABLE IF EXISTS pile_members;")?;
    Ok(())
}

fn v9_develop_edits_default(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        r#"
        CREATE TABLE develop_edits_new (
          path TEXT PRIMARY KEY COLLATE NOCASE,
          params TEXT NOT NULL,
          params_version INTEGER NOT NULL DEFAULT 1,
          created_at INTEGER NOT NULL DEFAULT (unixepoch()),
          updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
          edited_at REAL NOT NULL DEFAULT (unixepoch('subsec')),
          xmp_dirty INTEGER NOT NULL DEFAULT 1);

        INSERT INTO develop_edits_new(path, params, params_version, created_at, updated_at, edited_at, xmp_dirty)
        SELECT path, params, params_version,
               COALESCE(created_at, unixepoch()),
               COALESCE(updated_at, unixepoch()),
               COALESCE(edited_at, unixepoch('subsec')),
               xmp_dirty
          FROM develop_edits;

        DROP TABLE develop_edits;
        ALTER TABLE develop_edits_new RENAME TO develop_edits;

        CREATE TRIGGER develop_edits_stamp_insert AFTER INSERT ON develop_edits
          WHEN NEW.created_at IS NULL OR NEW.updated_at IS NULL
          BEGIN UPDATE develop_edits
                  SET created_at = COALESCE(NEW.created_at, unixepoch()),
                      updated_at = COALESCE(NEW.updated_at, unixepoch())
                WHERE rowid = NEW.rowid; END;

        CREATE TRIGGER develop_edits_stamp_update AFTER UPDATE ON develop_edits
          WHEN NEW.updated_at IS OLD.updated_at
          BEGIN UPDATE develop_edits SET updated_at = unixepoch() WHERE rowid = NEW.rowid; END;

        CREATE TRIGGER develop_edits_edited_insert AFTER INSERT ON develop_edits
          WHEN NEW.edited_at IS NULL
          BEGIN UPDATE develop_edits SET edited_at = unixepoch('subsec') WHERE rowid = NEW.rowid; END;

        CREATE TRIGGER develop_edits_edited AFTER UPDATE OF params, params_version ON develop_edits
          WHEN NEW.edited_at IS OLD.edited_at
          BEGIN UPDATE develop_edits SET edited_at = unixepoch('subsec') WHERE rowid = NEW.rowid; END;
        "#,
    )?;
    Ok(())
}

/// Unix seconds carrying a fractional part, for `edited_at`.
const NOW_SUBSEC: &str = "unixepoch('subsec')";

/// A UUIDv4 assembled in SQL, for the insert triggers. `randomblob` draws on
/// SQLite's own CSPRNG; the literal `4` and the `89ab` pick set the version
/// and variant nibbles the format requires.
pub(crate) const UUID_EXPR: &str = "lower(hex(randomblob(4))) || '-' ||      lower(hex(randomblob(2))) || '-4' || substr(lower(hex(randomblob(2))), 2) || '-' ||      substr('89ab', abs(random()) % 4 + 1, 1) || substr(lower(hex(randomblob(2))), 2) || '-' ||      lower(hex(randomblob(6)))";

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

/// v16 — pile becomes stack (#590): one word for the concept.
///
/// The `piles` table is `stacks`, the kind strings in `entries` say 'stack', and
/// what the history and the last-change marks stored about stacks says it too, so
/// a catalog written by an earlier build keeps its kept stacks, their members and
/// its undo. The older steps still spell the old word: they build what that build
/// had, and this step turns it into what this one expects.
///
/// `entries` has its kinds in CHECK constraints, which SQLite cannot alter, so it
/// is rebuilt (through a temporary table: renaming it would make SQLite check the
/// triggers that name it while it is missing). The triggers and the index on
/// `piles` are recreated under the new names.
fn v16_stack_rename(tx: &Transaction) -> Result<()> {
    let attached = |table: &str| -> Result<Vec<(String, String, String)>> {
        let mut st = tx.prepare(
            "SELECT type, name, sql FROM sqlite_master
             WHERE tbl_name=?1 AND type IN ('trigger','index') AND sql IS NOT NULL",
        )?;
        let rows = st.query_map([table], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    };
    let on_piles = attached("piles")?;
    let on_entries = attached("entries")?;
    for (kind, name, _) in &on_piles {
        tx.execute_batch(&format!("DROP {kind} {name}"))?;
    }
    tx.execute_batch(
        r#"
        CREATE TEMP TABLE entries_keep AS
          SELECT parent_kind, parent_id, child_kind, child_id, position, created_at, updated_at FROM entries;
        DROP TABLE entries;
        CREATE TABLE entries (
          parent_kind TEXT NOT NULL CHECK (parent_kind IN ('collection','stack')),
          parent_id INTEGER NOT NULL,
          child_kind TEXT NOT NULL CHECK (child_kind IN ('stack','photo')),
          child_id INTEGER NOT NULL,
          position INTEGER,
          created_at INTEGER NOT NULL DEFAULT (unixepoch()),
          updated_at INTEGER NOT NULL DEFAULT (unixepoch()),
          UNIQUE (child_kind, child_id));
        INSERT INTO entries(parent_kind, parent_id, child_kind, child_id, position, created_at, updated_at)
          SELECT CASE parent_kind WHEN 'pile' THEN 'stack' ELSE parent_kind END, parent_id,
                 CASE child_kind WHEN 'pile' THEN 'stack' ELSE child_kind END, child_id,
                 position, created_at, updated_at
          FROM entries_keep;
        DROP TABLE entries_keep;
        ALTER TABLE piles RENAME TO stacks;
        "#,
    )?;
    for (_, _, sql) in &on_entries {
        tx.execute_batch(sql)?;
    }
    for (_, name, sql) in &on_piles {
        let renamed = sql.replace(name.as_str(), &name.replace("piles", "stacks"));
        tx.execute_batch(&renamed.replace("piles", "stacks").replace("'pile'", "'stack'"))?;
    }
    // What was stored about stacks: the marks of the last change, and the history
    // (topic, label and the ops, which spell the old word as `set_piles`, the
    // `piles` list, a `pile` element and `pile:<uuid>` keys).
    tx.execute_batch(
        r#"
        UPDATE last_change SET path = 'stack:' || substr(path, 6) WHERE path LIKE 'pile:%';
        UPDATE last_change SET field = 'stack' WHERE field = 'pile';
        UPDATE history SET label = replace(replace(label, 'piles', 'stacks'), 'pile', 'stack')
          WHERE topic LIKE 'pile.%';
        UPDATE history SET topic = 'stack.' || substr(topic, 6) WHERE topic LIKE 'pile.%';
        "#,
    )?;
    for col in ["op", "inverse", "prev"] {
        tx.execute_batch(&format!(
            r#"UPDATE history SET {col} = replace(replace(replace(replace({col},
               'set_piles', 'set_stacks'), '"piles"', '"stacks"'), '"pile"', '"stack"'), 'pile:', 'stack:')"#
        ))?;
    }
    Ok(())
}

/// v18 - the rasters of AI masks (#151): where a model said the sky, the plants or the subject is.
///
/// One row per raster, keyed by an id the mask's edit holds (the edit says which raster, so undo and
/// redo move between rasters without touching them: a row is written once and never changed).
/// `alpha` is one byte per pixel, `w` x `h`, row by row, over the EXIF-oriented picture; `source` says
/// what made it (the model and what it was asked for, as text). `photo_id` lets a photo's rasters go
/// with it. Computed and stored with the edit (JW 178), never re-made silently.
fn v18_mask_rasters(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS mask_rasters (
          id TEXT PRIMARY KEY,
          photo_id INTEGER NOT NULL REFERENCES photos(id) ON DELETE CASCADE,
          w INTEGER NOT NULL,
          h INTEGER NOT NULL,
          alpha BLOB NOT NULL,
          source TEXT NOT NULL DEFAULT '',
          created_at INTEGER NOT NULL DEFAULT (unixepoch()));
        CREATE INDEX IF NOT EXISTS idx_mask_rasters_photo ON mask_rasters(photo_id);
        "#,
    )?;
    Ok(())
}

/// v17 - the mosaic of an HDR merge (#626 4c-2): the regions the Eligibility tab edits.
///
/// One row per merge, keyed by the merge's id (the history entry that made it), so undo, backup and
/// delete cover it with the rest of the catalog. `meta` is what never changes after the merge (the
/// segmentation's tile statistics and features, as text); `regions` is the part the user's edits change
/// (their choices, Refine and Recombine), small, so an edit's history entry stays small; `label` is the
/// tile of every working pixel (u16 little endian). The mosaic is made once and never re-made silently.
fn v17_hdr_mosaics(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        r#"
        CREATE TABLE IF NOT EXISTS hdr_mosaics (
          merge TEXT PRIMARY KEY,
          meta TEXT NOT NULL,
          regions TEXT NOT NULL,
          label BLOB NOT NULL,
          created_at INTEGER NOT NULL DEFAULT (unixepoch()),
          updated_at INTEGER NOT NULL DEFAULT (unixepoch()));
        "#,
    )?;
    Ok(())
}

/// v20 — a copy that failed the background verify (#565): `photos.verify_failed`, the reason (text), `NULL`
/// for a photo that did not. Not in `photos_edited`'s column list: a note about how a copy went is not an edit
/// of the photo, so it does not bump `edited_at` or make its sidecar stale.
fn v20_verify_failed(tx: &Transaction) -> Result<()> {
    tx.execute_batch("ALTER TABLE photos ADD COLUMN verify_failed TEXT;")?;
    Ok(())
}

/// v24 — full-text search (#697). Trigram FTS5 tables over the text a person searches: collection names,
/// stack names, and each photo's filename, caption and tags (`photos.tags`, a space-separated line, NULL until filled).
/// External-content tables (the rows are not stored twice), kept current by triggers in the writer's own transaction, so a
/// caption, a rename or an import is searchable the moment it commits. `search_gen` counts changes to the words people
/// type (for the typo vocabulary).
fn v24_search(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE photos ADD COLUMN tags TEXT;
         CREATE VIRTUAL TABLE collections_fts USING fts5(name, content='collections', content_rowid='id', tokenize='trigram remove_diacritics 1');
         CREATE VIRTUAL TABLE stacks_fts USING fts5(name, content='stacks', content_rowid='id', tokenize='trigram remove_diacritics 1');
         CREATE VIRTUAL TABLE photos_fts USING fts5(filename, caption, tags, content='photos', content_rowid='id', tokenize='trigram remove_diacritics 1');
         CREATE TABLE search_gen(id INTEGER PRIMARY KEY CHECK (id = 1), gen INTEGER NOT NULL);
         INSERT INTO search_gen(id, gen) VALUES (1, 0);

         CREATE TRIGGER collections_fts_ai AFTER INSERT ON collections BEGIN
           INSERT INTO collections_fts(rowid, name) VALUES (new.id, new.name);
           UPDATE search_gen SET gen = gen + 1;
         END;
         CREATE TRIGGER collections_fts_ad AFTER DELETE ON collections BEGIN
           INSERT INTO collections_fts(collections_fts, rowid, name) VALUES ('delete', old.id, old.name);
           UPDATE search_gen SET gen = gen + 1;
         END;
         CREATE TRIGGER collections_fts_au AFTER UPDATE OF name ON collections BEGIN
           INSERT INTO collections_fts(collections_fts, rowid, name) VALUES ('delete', old.id, old.name);
           INSERT INTO collections_fts(rowid, name) VALUES (new.id, new.name);
           UPDATE search_gen SET gen = gen + 1;
         END;

         CREATE TRIGGER stacks_fts_ai AFTER INSERT ON stacks BEGIN
           INSERT INTO stacks_fts(rowid, name) VALUES (new.id, new.name);
           UPDATE search_gen SET gen = gen + 1;
         END;
         CREATE TRIGGER stacks_fts_ad AFTER DELETE ON stacks BEGIN
           INSERT INTO stacks_fts(stacks_fts, rowid, name) VALUES ('delete', old.id, old.name);
           UPDATE search_gen SET gen = gen + 1;
         END;
         CREATE TRIGGER stacks_fts_au AFTER UPDATE OF name ON stacks BEGIN
           INSERT INTO stacks_fts(stacks_fts, rowid, name) VALUES ('delete', old.id, old.name);
           INSERT INTO stacks_fts(rowid, name) VALUES (new.id, new.name);
           UPDATE search_gen SET gen = gen + 1;
         END;

         CREATE TRIGGER photos_fts_ai AFTER INSERT ON photos BEGIN
           INSERT INTO photos_fts(rowid, filename, caption, tags) VALUES (new.id, new.filename, new.caption, new.tags);
         END;
         CREATE TRIGGER photos_fts_ad AFTER DELETE ON photos BEGIN
           INSERT INTO photos_fts(photos_fts, rowid, filename, caption, tags) VALUES ('delete', old.id, old.filename, old.caption, old.tags);
         END;
         CREATE TRIGGER photos_fts_au AFTER UPDATE OF filename, caption, tags ON photos BEGIN
           INSERT INTO photos_fts(photos_fts, rowid, filename, caption, tags) VALUES ('delete', old.id, old.filename, old.caption, old.tags);
           INSERT INTO photos_fts(rowid, filename, caption, tags) VALUES (new.id, new.filename, new.caption, new.tags);
         END;

         INSERT INTO collections_fts(collections_fts) VALUES ('rebuild');
         INSERT INTO stacks_fts(stacks_fts) VALUES ('rebuild');
         INSERT INTO photos_fts(photos_fts) VALUES ('rebuild');",
)?;
    Ok(())
}

/// v31 — which card file a bad copy was made from (#661): `photos.verify_source` is the card file's key, size and hash (tab-separated) beside
/// the `verify_failed` mark, so a clean re-copy of that same card file can clear the mark, and a clean copy of another photo with the same name
/// cannot. `NULL` for every mark made before: those are cleared by Dismiss as before.
fn v31_verify_source(tx: &Transaction) -> Result<()> {
    tx.execute_batch("ALTER TABLE photos ADD COLUMN verify_source TEXT;")?;
    Ok(())
}

/// v30 — the names an import gave its copies (#794, Rename images): `imports.rename` is the JSON of a `RenameRecord` (the name typed and, for
/// each card file, the name of its copy), or '' for an import whose copies kept the card's names. It is how Finish import, Verify, Import N
/// new and Delete from card find a card file's copy after a rename. No existing row changes meaning: '' is every import so far.
fn v30_import_rename(tx: &Transaction) -> Result<()> {
    tx.execute_batch("ALTER TABLE imports ADD COLUMN rename TEXT NOT NULL DEFAULT '';")?;
    Ok(())
}

/// v29 — collection privacy (#707): `collections.archived`, `.sensitive` (0 or 1) and `.lock_hash` (the salted slow hash of the collection's
/// own password, `NULL` for not locked; the password itself is never stored). A collection is Archived or Sensitive, never both: SQLite cannot
/// add a CHECK across two columns to a table that exists, so two triggers refuse the pair. The flags inherit down the folder tree on read
/// (`privacy.rs`); a row keeps only its own.
fn v29_collection_privacy(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE collections ADD COLUMN archived INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE collections ADD COLUMN sensitive INTEGER NOT NULL DEFAULT 0;
         ALTER TABLE collections ADD COLUMN lock_hash TEXT;
         CREATE TRIGGER collections_privacy_xor_update BEFORE UPDATE OF archived, sensitive ON collections
           WHEN NEW.archived <> 0 AND NEW.sensitive <> 0
           BEGIN SELECT RAISE(ABORT, 'a collection is Archived or Sensitive, not both'); END;
         CREATE TRIGGER collections_privacy_xor_insert BEFORE INSERT ON collections
           WHEN NEW.archived <> 0 AND NEW.sensitive <> 0
           BEGIN SELECT RAISE(ABORT, 'a collection is Archived or Sensitive, not both'); END;",
    )?;
    Ok(())
}

/// v28 — a collection the library walk found (#324): `collections.walked` is 1 for a folder the background walk of the
/// library root, or of a folder added with Add collection, registered by itself, 0 for one the user added or imported
/// (the default, so every collection that exists keeps its meaning). The `source` column cannot say it: it is
/// `CHECK (source IN ('import','registered'))`, and changing a CHECK means rebuilding a table that stacks and photos
/// reference. #89 and #61 read the mark to tell a walked folder from a deliberate one.
fn v28_collection_walked(tx: &Transaction) -> Result<()> {
    tx.execute_batch("ALTER TABLE collections ADD COLUMN walked INTEGER NOT NULL DEFAULT 0;")?;
    Ok(())
}

/// v27 — the photos-by-collection index (#386): the base text (`SCHEMA`) creates `idx_photos_collection`, but a catalog the
/// pre-ladder code left at v1 never ran it, and no later arm made it. Idempotent, so a catalog that has it is unchanged.
fn v27_photos_collection_index(tx: &Transaction) -> Result<()> {
    tx.execute_batch("CREATE INDEX IF NOT EXISTS idx_photos_collection ON photos(collection_id);")?;
    Ok(())
}

/// v26 — a collection can be forgotten without losing anything (#55): `collections.removed_at` is the unix time the user (or
/// Claude) removed it from the library, NULL while it is there. Nothing else is touched (the photos, stacks, flags and edits
/// stay, and no file is), so undo, or adding the folder again, brings it back whole. Every listing of collections leaves a
/// removed one out.
fn v26_collection_removed(tx: &Transaction) -> Result<()> {
    tx.execute_batch("ALTER TABLE collections ADD COLUMN removed_at INTEGER;")?;
    Ok(())
}

/// v32 — the collection shortlist (#839): `shortlist`, one row per photo on its collection's shortlist (the photos to publish).
/// Catalog only: nothing reaches a sidecar (it is a worklist, not Lightroom data, so it is its own table and not a column of
/// `photos`, whose trigger would dirty the sidecar), independent of stacks and flags, and keyed by path like `score_edits` so it
/// follows a moved or renamed photo and reads by a folder's path prefix as flags do.
fn v32_shortlist(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE shortlist (
             path TEXT NOT NULL COLLATE NOCASE PRIMARY KEY,
             at   REAL NOT NULL DEFAULT (unixepoch('subsec'))
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

/// v34 — photos removed from Storylight (#859). `excluded` lists the paths a person took out of a collection: the background folder
/// walk must not add them again, and a trigger on `photos` skips any insert of such a path (every place that adds a row, the scan
/// included, is covered without each knowing). An explicit import of the file, or undoing the removal, deletes the entry first.
/// `content_key` is for the duplicate skip (#795) to learn, NULL for now.
fn v34_excluded(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE excluded (
             path          TEXT NOT NULL COLLATE NOCASE PRIMARY KEY,
             collection_id INTEGER NOT NULL,
             filename      TEXT NOT NULL,
             removed_at    INTEGER NOT NULL DEFAULT (unixepoch()),
             content_key   TEXT
         ) WITHOUT ROWID;
         CREATE INDEX excluded_collection ON excluded(collection_id);
         CREATE TRIGGER photos_not_excluded BEFORE INSERT ON photos
           WHEN EXISTS (SELECT 1 FROM excluded WHERE path = NEW.path)
           BEGIN SELECT RAISE(IGNORE); END;
         CREATE TRIGGER develop_edits_not_excluded BEFORE INSERT ON develop_edits
           WHEN EXISTS (SELECT 1 FROM excluded WHERE path = NEW.path)
           BEGIN SELECT RAISE(IGNORE); END;",
    )?;
    Ok(())
}

/// v35 — the record of Auto's runs (#864): `auto_runs`, one row per photo per run of Auto, written when the setting 'Store data to train Auto'
/// is on. What Auto proposed and measured is kept here so that, later, Auto can be tuned to the user's taste from the gap between its proposal and
/// the photo's own edit (read at that time: what the user ends with is not copied). Keyed by path like `develop_edits` (the same canonical key, so
/// it follows a moved photo), never updated, outside the library history on purpose (an undo of Auto is itself the signal, so it must not take
/// the row away). `options` and `texture` are JSON text: the parts Auto ran with, and what Auto Texture decided (or why it skipped);
/// `reading` is the one number Auto measured, `proposal` the eight values at full strength.
fn v35_auto_runs(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE auto_runs (
             id           INTEGER PRIMARY KEY,
             path         TEXT NOT NULL COLLATE NOCASE,
             at           INTEGER NOT NULL,
             auto_version INTEGER NOT NULL,
             source       TEXT NOT NULL,
             options      TEXT NOT NULL,
             strength     REAL NOT NULL,
             proposal     TEXT NOT NULL,
             reading      REAL NOT NULL,
             texture      TEXT
         );
         CREATE INDEX auto_runs_path ON auto_runs(path, at);",
    )?;
    Ok(())
}

/// v36 — collection statuses (#922): `collection_statuses`, the user's own list of named, coloured statuses (a SEPARATE list from the photo colour
/// labels), and `collections.status_id`, the one status a collection has (NULL: none). The list starts with JW's three words in his order:
/// Unprocessed (orange), To post (blue), Done and posted (green). No existing collection is given one: nothing is guessed. `status_id` has no
/// foreign key on purpose; removing a status moves its collections in the same transaction (`Catalog::collection_statuses_replace`).
fn v36_collection_statuses(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE collection_statuses (
             id       INTEGER PRIMARY KEY,
             position INTEGER NOT NULL,
             name     TEXT NOT NULL COLLATE NOCASE UNIQUE,
             color    TEXT NOT NULL
         );
         INSERT INTO collection_statuses(position, name, color) VALUES (0, 'Unprocessed', 'orange'), (1, 'To post', 'blue'), (2, 'Done and posted', 'green');
         ALTER TABLE collections ADD COLUMN status_id INTEGER;",
    )?;
    Ok(())
}

/// v38 — export receipts (#1071): `export_receipts`, one row per file an export made: the photo, where it went, how big, its fingerprint, when, and the
/// export task (what an undo of that export takes away together). A new empty table and its index: no existing table or row is touched, nothing is
/// copied or rewritten, so it cannot lose picture data and takes the same few milliseconds on any catalog. `UNIQUE(task, location)` makes a redo's
/// second insert a no-op. It also keeps what the export ran with and how long it took (#1066): the long edge, the source's size, the quality steps
/// that ran and the stage times, the input of the time estimate.
fn v38_export_receipts(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE export_receipts (
             id          INTEGER PRIMARY KEY,
             photo       TEXT NOT NULL,
             destination TEXT NOT NULL,
             location    TEXT NOT NULL,
             bytes       INTEGER NOT NULL,
             fingerprint TEXT NOT NULL,
             at_ms       INTEGER NOT NULL,
             task        INTEGER NOT NULL,
             long_edge   INTEGER,
             mp_milli    INTEGER NOT NULL DEFAULT 0,
             steps       TEXT NOT NULL DEFAULT '',
             render_ms   INTEGER NOT NULL DEFAULT 0,
             write_ms    INTEGER NOT NULL DEFAULT 0,
             UNIQUE (task, location)
         );
         CREATE INDEX export_receipts_photo ON export_receipts(photo);",
    )?;
    Ok(())
}

/// v33 — `edited_at` never goes backwards or stands still (#658). Two writes to one `photos` or `develop_edits` row inside the same
/// millisecond used to share a stamp, so `sidecar_mark_clean`'s match on `edited_at` could clear the dirty bit for the newer change.
/// The two update triggers now stamp `max(now, the old stamp + 1 ms)`. (The upserts in `lib.rs` that set `edited_at` themselves say the
/// same in their own statement.) The triggers keep their column lists: `photos_edited` is v19's, `develop_edits_edited` v9's.
fn v33_monotonic_edited_at(tx: &Transaction) -> Result<()> {
    tx.execute_batch(&format!(
        "DROP TRIGGER IF EXISTS photos_edited;
         CREATE TRIGGER photos_edited AFTER UPDATE OF path, mtime, size, flag, label_slot, decode_error, caption ON photos
           WHEN NEW.edited_at IS OLD.edited_at
           BEGIN UPDATE photos SET edited_at = max({NOW_SUBSEC}, OLD.edited_at + 0.001) WHERE rowid = NEW.rowid; END;
         DROP TRIGGER IF EXISTS develop_edits_edited;
         CREATE TRIGGER develop_edits_edited AFTER UPDATE OF params, params_version ON develop_edits
           WHEN NEW.edited_at IS OLD.edited_at
           BEGIN UPDATE develop_edits SET edited_at = max({NOW_SUBSEC}, OLD.edited_at + 0.001) WHERE rowid = NEW.rowid; END;"
    ))?;
    Ok(())
}

/// v25 — hand scores (#710): `score_edits`, one row per photo the user scored by hand, in hundredths of a point (0 to
/// 430). The measured score is never changed or stored here: re-measuring leaves this alone, and removing the row
/// brings the measured score back. Keyed by path like `tag_edits`.
fn v25_score_edits(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE score_edits (
             path  TEXT NOT NULL COLLATE NOCASE PRIMARY KEY,
             score INTEGER NOT NULL CHECK (score BETWEEN 0 AND 430),
             at    REAL NOT NULL DEFAULT (unixepoch('subsec'))
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

/// v23 — hand-corrected tags (#691): `tag_edits`, one row per photo and tag the user added (`'add'`) or removed
/// (`'remove'`) against what the analysis says. Tags themselves are never stored (they are read from the analysis); this
/// is the small list applied on top, and re-measuring never touches it. Keyed by path like `develop_edits`.
fn v23_tag_edits(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE tag_edits (
             path TEXT NOT NULL COLLATE NOCASE,
             tag  TEXT NOT NULL,
             edit TEXT NOT NULL CHECK (edit IN ('add','remove')),
             at   REAL NOT NULL DEFAULT (unixepoch('subsec')),
             PRIMARY KEY (path, tag)
         ) WITHOUT ROWID;",
    )?;
    Ok(())
}

/// v22 — Synchronize (#686): `collections.missing_since` is the unix time a Synchronize first found the collection's
/// folder gone from the disk; NULL while it is there. Nothing is deleted for it.
fn v22_missing_since(tx: &Transaction) -> Result<()> {
    tx.execute_batch("ALTER TABLE collections ADD COLUMN missing_since INTEGER;")?;
    Ok(())
}

/// v21 — colour labels (#111): `photos.label_clear` is 1 when the label was cleared here, so the sidecar drain
/// removes the `xmp:Label` it wrote (and only then: a photo that never had a label of ours leaves a Lightroom
/// label alone, as a caption does), and the starter label names that were never the user's become the colour
/// words Lightroom uses (a slot still carrying its old starter name; a renamed one stays as it is).
fn v21_color_labels(tx: &Transaction) -> Result<()> {
    tx.execute_batch(
        "ALTER TABLE photos ADD COLUMN label_clear INTEGER NOT NULL DEFAULT 0;
         UPDATE labels SET name='Red'    WHERE slot=1 AND name='Reject-ish';
         UPDATE labels SET name='Yellow' WHERE slot=2 AND name='Maybe';
         UPDATE labels SET name='Green'  WHERE slot=3 AND name='Good';
         UPDATE labels SET name='Blue'   WHERE slot=4 AND name='Come back to this';
         UPDATE labels SET name='Purple' WHERE slot=5 AND name='Special';",
    )?;
    Ok(())
}

/// v19 — a photo's caption (#529): `photos.caption`, text the user wrote, `NULL` for none.
///
/// A caption is a user edit, so `photos_edited` fires on it: that bumps `edited_at` and the sidecar
/// drain writes it (`dc:description`). The trigger is recreated with `caption` in its column list.
fn v19_caption(tx: &Transaction) -> Result<()> {
    tx.execute_batch(&format!(
        "ALTER TABLE photos ADD COLUMN caption TEXT;
         DROP TRIGGER IF EXISTS photos_edited;
         CREATE TRIGGER photos_edited AFTER UPDATE OF path, mtime, size, flag, label_slot, decode_error, caption ON photos
           WHEN NEW.edited_at IS OLD.edited_at
           BEGIN UPDATE photos SET edited_at = {NOW_SUBSEC} WHERE rowid = NEW.rowid; END;"
    ))?;
    Ok(())
}

/// v37 — the Keep flag (#1073). `photos.flag` is -1 (reject), 0 (undecided: what "unflagged" was), 1 (pick) and now 2 (Keep: JW's middle flag,
/// seen as unflagged by Lightroom, which has none). A CHECK cannot be altered, so the table is rebuilt the way SQLite documents it: a new
/// table with the same text but for the CHECK, every row copied under its own id, the old one dropped, the new one renamed, and the triggers
/// and indexes the old one had put back from their own stored text (read from `sqlite_master`, so none written later is forgotten). The
/// caller has foreign keys OFF for this step (mask rasters hang off a photo by a cascade and a DROP would take them); the rows are counted
/// and the keys checked before it commits, and any difference undoes the step. No value changes: every stored 0 already means undecided.
/// Does this table text have a CHECK whose own brackets name `flag` (a column or table CHECK on the flag)? A CHECK on another column does not count.
fn check_names_flag(sql: &str) -> bool {
    let upper = sql.to_ascii_uppercase();
    let mut from = 0;
    while let Some(i) = upper[from..].find("CHECK") {
        let start = from + i + "CHECK".len();
        from = start;
        let rest = &sql[start..];
        let Some(open) = rest.find('(') else { continue };
        if !rest[..open].trim().is_empty() {
            continue;
        }
        let mut depth = 0;
        let mut end = rest.len();
        for (k, c) in rest[open..].char_indices() {
            match c {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = open + k;
                        break;
                    }
                }
                _ => {}
            }
        }
        if rest[open..end].to_ascii_lowercase().contains("flag") {
            return true;
        }
    }
    false
}

fn v37_keep_flag(tx: &Transaction) -> Result<()> {
    let sql: String = tx.query_row("SELECT sql FROM sqlite_master WHERE type='table' AND name='photos'", [], |r| r.get(0))?;
    const OLD: &str = "flag IN (-1,0,1)";
    const NEW: &str = "flag IN (-1,0,1,2)";
    // (compared without spaces and case, so a table made from a spelling like "flag IN (-1, 0, 1, 2)" is the new text too)
    let squeezed: String = sql.chars().filter(|c| !c.is_whitespace()).collect::<String>().to_ascii_lowercase();
    if sql.contains(NEW) || squeezed.contains("flagin(-1,0,1,2)") {
        // Built from this version's text already: nothing to rebuild.
        return Ok(());
    }
    // A photos table walked up from the first versions never had a CHECK on the flag (only a table made from the later full text has one): it already takes a 2,
    // so there is nothing to rebuild. "Has a CHECK on the flag" is: some CHECK( whose own text, up to its closing bracket, names flag.
    if !check_names_flag(&sql) {
        return Ok(());
    }
    // Any other spelling is not guessed at: stamping 37 over a CHECK that still refuses a Keep would fail later, at a flag press.
    anyhow::ensure!(sql.contains(OLD), "the photos table does not have the flag check v37 expects; its text is: {sql}");
    // Rows that already point at a photo that is gone (an older build ran with keys off) are not this step's to fix or to fail on.
    let orphans_before: i64 = tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
    let mut objects: Vec<String> = Vec::new();
    {
        let mut st = tx.prepare("SELECT sql FROM sqlite_master WHERE tbl_name='photos' AND type IN ('index','trigger') AND sql IS NOT NULL ORDER BY type DESC, rowid")?;
        for r in st.query_map([], |r| r.get::<_, String>(0))? {
            objects.push(r?);
        }
    }
    let columns: Vec<String> = {
        let mut st = tx.prepare("SELECT name FROM pragma_table_info('photos') ORDER BY cid")?;
        let v = st.query_map([], |r| r.get::<_, String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        v
    };
    let open = sql.find('(').ok_or_else(|| anyhow::anyhow!("the photos table text has no column list"))?;
    let rows_before: i64 = tx.query_row("SELECT count(*) FROM photos", [], |r| r.get(0))?;
    tx.execute_batch(&format!("CREATE TABLE photos_new {}", sql[open..].replacen(OLD, NEW, 1)))?;
    let list = columns.iter().map(|c| format!("\"{c}\"")).collect::<Vec<_>>().join(", ");
    tx.execute_batch(&format!("INSERT INTO photos_new({list}) SELECT {list} FROM photos;"))?;
    let rows_after: i64 = tx.query_row("SELECT count(*) FROM photos_new", [], |r| r.get(0))?;
    anyhow::ensure!(rows_before == rows_after, "the photos rebuild copied {rows_after} of {rows_before} rows");
    // The new table is renamed onto the old name AFTER the old one is dropped (the order SQLite documents): the tables that say
    // `REFERENCES photos` keep that text and resolve again once the name exists. The other order would rewrite them to the old table.
    tx.execute_batch("DROP TABLE photos; ALTER TABLE photos_new RENAME TO photos;")?;
    // The order of these is irrelevant: no index or trigger of photos names another.
    for o in &objects {
        tx.execute_batch(o)?;
    }
    let now: String = tx.query_row("SELECT sql FROM sqlite_master WHERE type='table' AND name='photos'", [], |r| r.get(0))?;
    anyhow::ensure!(now.contains(NEW), "the photos rebuild did not take: {now}");
    let orphans_after: i64 = tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| r.get(0))?;
    anyhow::ensure!(orphans_after <= orphans_before, "the photos rebuild left {} more rows pointing at a photo that is gone", orphans_after - orphans_before);
    Ok(())
}

#[cfg(test)]
mod v37_tests {
    use super::check_names_flag;

    #[test]
    fn a_check_on_the_flag_is_found_and_one_on_another_column_or_none_is_not() {
        assert!(check_names_flag("CREATE TABLE photos (id INTEGER, flag INTEGER NOT NULL DEFAULT 0 CHECK (flag IN (-1,0,1)), x TEXT)"));
        assert!(check_names_flag("CREATE TABLE photos (id INTEGER, flag INTEGER, check(flag in (-1, 0, 1, 2)))"));
        assert!(!check_names_flag("CREATE TABLE photos (id INTEGER, flag INTEGER NOT NULL DEFAULT 0, x TEXT)"));
        assert!(!check_names_flag("CREATE TABLE photos (id INTEGER, flag INTEGER NOT NULL DEFAULT 0, w INTEGER CHECK (w > 0))"), "a CHECK on another column");
        assert!(!check_names_flag("CREATE TABLE photos (flag INTEGER, checked INTEGER)"), "a word that only starts like CHECK");
    }
}
