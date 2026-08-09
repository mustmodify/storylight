# Architecture: the data model & where state lives

Up: @ARCHITECTURE.md · Source: @crates/catalog/src/lib.rs (`Catalog`, the
schema constant), @crates/catalog/src/xmp.rs (sidecars),
@crates/catalog/src/migrate.rs (the one-shot JSON-ledger migration)

The catalog is real now: **all persistent state lives in one WAL-mode SQLite
database**, `%APPDATA%\Storylight\catalog.slcat` (SPEC's `.slcat`, @docs/SPEC.md
§L-5.1), plus content-addressed caches and per-photo XMP sidecars. The old JSON
ledger is retired; on first run after the update it is migrated in a single
transaction and renamed to `ingest-ledger.json.migrated` (rename happens last,
so a crash mid-migration retries losslessly).

## The hierarchy

```
catalog ─┬─ collection (a folder on disk = one imported shoot)
         │     └─ grouping (a run of similar frames; drawn as a pile)
         │           └─ image (one file)
         └─ …
```

"Library" is the UI's word for the catalog. A *grouping* is derived
(clustering + user edits), not a folder. See @docs/architecture/library.md.

## On disk

| What | Where | Notes |
|---|---|---|
| The catalog | `%APPDATA%\Storylight\catalog.slcat` | WAL, `synchronous=NORMAL`, foreign keys on |
| Catalog backups | `catalog.slcat.bak1..3` | `VACUUM INTO` on clean exit, rotating |
| Library-root breadcrumb | `%APPDATA%\Storylight\library-root.txt` | written on every settings save — the DB must never be the only place that knows where the library is |
| Label-name defaults | `%APPDATA%\Storylight\label-defaults.json` | app-level defaults copied into each new catalog |
| XMP sidecars | `IMG_1234.xmp` next to each raw | flags + develop edits, LR-compatible; written by a 2 s debounce thread |
| Thumbnail cache | `%LOCALAPPDATA%\Storylight\thumbs\<blake3>.jpg` | keyed by path+mtime+size; written atomically |
| Sharpness cache | `%LOCALAPPDATA%\Storylight\sharpness\<blake3>.txt` | two floats per frame |

## The schema (v1, one line each)

- `settings` — key/value; the app settings as one JSON blob under `app`.
- `collections` — path (UNIQUE NOCASE), display name, source (`import` or
  `registered`).
- `photos` — path (UNIQUE NOCASE, stored lowercased), flag (−1/0/1),
  `label_slot`, `xmp_dirty`, collection back-reference.
- `labels` — slots 1..8: a swatch `color` and a user-nameable `name`
  ("Good", "Come back to this"); renaming is per-catalog and never touches
  photos. Schema + seeding only so far — the labeling UI is a later feature.
- `imports` — per-event import records (destination, verified, content hash,
  extra copies as JSON).
- `names`, `merges`, `splits` — scoped `event` (import screen) or `grouping`
  (library); merge sets and split lists migrate verbatim as opaque keys.
- `piles`, `pile_members` — the authoritative user-made piles, by filename,
  creation-ordered (Home shows newest first).
- `recents` — kind (`collection`/`photo`) + path + viewed_at, capped on write.
- `develop_edits` — per-photo `DevelopEdit` JSON (UI units; new sliders are
  additive via `serde(default)`), `params_version`, `xmp_dirty`.
- `meta` — `schema_version`, `migrated_from`.

**Every table also carries `created_at` and `updated_at`** (schema v5), in
unix seconds, maintained by the database rather than by whoever is writing:
`created_at` from a column `DEFAULT` on a fresh catalog and an `AFTER INSERT`
trigger on a migrated one, `updated_at` from an `AFTER UPDATE` trigger, since
SQLite has no `ON UPDATE` clause. A writer that sets `updated_at` explicitly
wins — the triggers are guarded with `WHEN NEW.updated_at IS OLD.updated_at`.
Two details are worth knowing before touching them:

- **`photos.updated_at` and `develop_edits.updated_at` are load-bearing
  version tokens**, not decoration: the sidecar drain reads a stamp, writes
  the XMP, and clears `xmp_dirty` only if the stamp is unchanged, and the
  reconcile pass compares the stamp against the sidecar's mtime to decide
  which side wins. Their triggers are therefore `AFTER UPDATE OF <content
  columns>`, so clearing a dirty bit is not mistaken for an edit. **A column
  added to either table must be added to that list** (`STAMPED` in
  `schema.rs`) or edits to it won't stamp.
- **`develop_edits.updated_at` is in milliseconds** — the one exception to
  seconds. It predates the convention and the drain compares it exactly, so
  it keeps its unit; `STAMPED` gives that table a millisecond `now`.

`Connection` is `Send` but not `Sync`: the `Catalog` holds it in a `Mutex`,
same pattern as the viewport. WAL means readers never block the writer — a
pick/reject keystroke is one UPSERT (single-digit ms), and the scan ticker
never touches the DB at all (decoration data is prefetched once per scan).

## Keys (the subtle bit)

Identity has to survive re-scans, re-inserting a card, and shooting more into a
shoot. So:

- **Event key** = `volume serial | first filename | start epoch`. Excludes the
  file count on purpose, so a name survives adding frames; a separate content
  hash flags "frames added since import".
- **Grouping key** = `collection path | first filename`.
- **Pile** is identified by the *set of filenames* it contains, not a key —
  which is exactly why it is robust to re-clustering while merges/splits (keyed
  by fragile auto keys) are not.
- **Flags and develop edits are keyed by absolute path** (case-insensitive;
  flags store lowercase), so they survive re-clustering and follow the photo
  between piles.

## XMP sidecars

Written by a background debounce thread (~2 s) whenever a flag or develop edit
changes (`xmp_dirty` on `photos` / `develop_edits`), atomically (temp+rename),
flushed on exit. Content, all attribute-form on one `rdf:Description`:

- `xmpDM:pick` (1/0/−1) + `xmpDM:good` (True/False, removed when unflagged) —
  what LR Classic ≥ 13.2 reads for pick flags.
- `xmp:Label` — the label NAME string (LR custom label sets match on names).
- `crs:` mappings for sliders whose units translate directly: Exposure2012
  (stops), Contrast/Highlights/Shadows/Whites/Blacks2012, Vibrance,
  Saturation, ProcessVersion 11.0. **Never `crs:Temperature`/`Tint`** — ours
  are −100..100 relative, LR's absolute Kelvin; writing them would corrupt
  LR's white balance.
- `storylight:` namespace (`http://storylight.app/xmp/1.0/`): `Flag`,
  `ParamsVersion`, `Params` = the full DevelopEdit JSON — the authoritative
  round-trip payload; crs is interop-only.

Foreign (LR-authored) sidecars are merged into, preserving every property we
don't own; unparseable ones are backed up as `.xmp.storylight-bak` first. LR
reads `.xmp` sidecars **only for proprietary raws** — don't promise interop
for JPEG/TIFF/DNG (those expect embedded XMP).

The reader runs on import and on every library scan: files with a sidecar and
no fresher DB row are seeded (preferring `storylight:*`, falling back to
`xmpDM:pick`/`xmp:Label`), which is also how a rebuilt catalog recovers.

## Corruption & recovery

`PRAGMA integrity_check` on open. A corrupt catalog is renamed to
`catalog.slcat.corrupt-<timestamp>` (never silently zeroed — the old ledger's
failure mode), a fresh one is built, collections re-register by walking the
library root from the breadcrumb, and flags/edits re-seed from sidecars as
collections are scanned. Rotating `VACUUM INTO` backups on clean exit are the
belt to those suspenders.

## Invariants to preserve

- **Never write to a source card.** All state is app-side. (@docs/architecture/ingest.md)
- **Verify before you delete.** Both `delete_from_card` and the "new collection"
  move require a hash-verified copy first. (@docs/architecture/library.md)
- **Originals are read-only** except explicit user-invoked move/delete —
  sidecars sit *next to* the raw but the raw itself is never touched.
- **The catalog is never the only copy of user judgment**: flags and edits
  mirror to sidecars; the library root mirrors to the breadcrumb.
