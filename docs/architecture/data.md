# Architecture: the data model & where state lives

Up: @ARCHITECTURE.md · Source: @crates/catalog/src/lib.rs (`Catalog`),
@crates/catalog/src/schema.rs (`CURRENT_VERSION`, the migration ladder),
@crates/catalog/src/xmp.rs (sidecars)

The catalog is real now: **all persistent state lives in one WAL-mode SQLite
database**, `%APPDATA%\Storylight\catalog.slcat` (SPEC's `.slcat`, @docs/SPEC.md
§L-5.1), plus content-addressed caches and per-photo XMP sidecars. The old JSON
ledger is gone (nothing reads an `ingest-ledger.json` any more; the migration
from it was deleted in the pre-release clean-up).

## The hierarchy

```
catalog ─┬─ collection (a folder on disk = one imported shoot)
         │     └─ stack (a run of similar frames, or one you made)
         │           └─ image (one file)
         └─ …
```

"Library" is the UI's word for the catalog. A *stack* is derived
(clustering + user edits), not a folder. See @docs/architecture/library.md.

## On disk

| What | Where | Notes |
|---|---|---|
| The catalog | `%APPDATA%\Storylight\catalog.slcat` | WAL, `synchronous=NORMAL`, foreign keys on |
| Catalog backups | `%APPDATA%\Storylight\catalog-backups\catalog-<time>-<exit\|startup\|pre-vN>.slcat` | `VACUUM INTO`, checked before it is kept; one writer, `crates/catalog/src/backup.rs`. Kept: newest 3 exit/startup copies, the newest of each of the last 7 days, the last 3 pre-migration copies. How to restore one: @docs/app.md |
| Pre-migration copy | the same folder, `...-pre-vN.slcat` | N = the target version; one copy taken before any schema migration |
| Folder-list breadcrumb | `%APPDATA%\Storylight\media-resources.json` | written on every settings save (an empty list too): the DB must never be the only place that knows where the photos are, and it is what a corruption rebuild starts from |
| Label-name defaults | `%APPDATA%\Storylight\label-defaults.json` | app-level defaults copied into each new catalog |
| XMP sidecars | `IMG_1234.xmp` next to each raw | flags + develop edits, LR-compatible; written by a 2 s debounce thread |
| Thumbnail cache | `%LOCALAPPDATA%\Storylight\thumbs\<blake3>.jpg` | keyed by the file's content key (its size and a hash of its first and last 256 KB, @crates/ingest/src/contentkey.rs, #50), the size asked for and the multi-exposure and DNG markers; an entry made under the older path+mtime+size key is linked under the new one the first time it is asked for, and the older entry ages out in the size-capped sweep; written atomically |
| Analysis cache | `%LOCALAPPDATA%\Storylight\analysis\<key>.json` | keyed by the content key (#50; older records are adopted like thumbnails; a capped sweep at launch); one JSON record per frame: sharpness, image stats, subjects, raw blown check (@crates/library/src/analysis.rs; the old `sharpness\<blake3>.txt` files are only read as a legacy fallback) |
| Signature cache | `%LOCALAPPDATA%\Storylight\signatures\` | grouping signatures, keyed by the content key (#50; older ones adopted; capped sweep at launch) (@crates/library/src/lib.rs) |
| Logs | `%LOCALAPPDATA%\Storylight\logs\storylight-YYYY-MM-DD.log` | daily files, pruned after 5 days (@app/src-tauri/src/applog.rs) |

## The schema (one line each; the current version is `CURRENT_VERSION` in @crates/catalog/src/schema.rs)

- `settings` — key/value; the app settings as one JSON blob under `app`.
- `collections` — path (UNIQUE NOCASE), display name, source (`import` or
  `registered`), `cover_path` (the photo chosen as the collection's cover),
  `missing_since` (v22, #686: the unix time a Synchronize first
  found the folder gone from the disk, NULL while it is there; nothing is
  deleted for it, and it clears when the folder returns).
- `photos` — path (UNIQUE NOCASE, stored lowercased), flag (−1/0/1),
  `label_slot`, `xmp_dirty`, `decode_error` (why a file would not decode, NULL
  when it does), collection back-reference, plus per-photo analysis
  written by the background passes: `captured_at` (EXIF capture time, v8),
  `camera_model` + `exif` (a JSON blob of camera/lens/ISO/shutter/focal/…, v10),
  `stats` (a JSON blob of develop-state analysis — exposure/contrast/clipping/
  chroma/colour, v11), and `width`/`height` (display-oriented pixel dimensions —
  the EXIF orientation is already applied, so `height > width` = portrait — v12).
  All are **non-content** (intrinsic metadata, not user edits) — writing them
  never moves `edited_at` or dirties the sidecar. Tags (#120) derive from
  `exif`/`stats` on read; nothing stores the tags themselves. Dimensions come from
  the file's header in the EXIF pass, never a pixel decode (a DNG's from its raw
  IFD, any other raw's from a `dummy` decode; rawler's EXIF struct carries none);
  that pass selects on `width IS NULL`, so pre-v12 rows backfill on the next open.
  They are the raw frame's size, not the camera's cropped image area: a Canon R5
  portrait CR3 stores 5586 × 8352 where Windows Explorer reports 5463 × 8191 (a
  ~2% difference, measured on one file). Orientation is right either way;
  anything that needs the visible aspect to the pixel should not trust these.
  Develop's working image is NOT this size: since #219 it is the camera's default
  crop (8192 × 5464 on an R5, what Lightroom shows), so the sensor's masked
  optical-black border no longer reaches the picture, the histogram or the crop
  readout. Making these stored dimensions the visible frame too is a separate change.
- `labels` — slots 1..8: a swatch `color` and a user-nameable `name`
  ("Good", "Come back to this"); renaming is per-catalog and never touches
  photos. Schema + seeding only so far — the labeling UI is a later feature.
- `imports` — per-event import records (destination, verified, content hash,
  extra copies as JSON).
- `names`, `merges`, `splits` — scoped `event` (import screen) or `grouping`
  (library); merge sets and split lists migrate verbatim as opaque keys.
- `stacks` — **all** stacks, creation-ordered (Home shows newest first). Each
  carries a `draft` flag (schema v7): `draft=1` is a clustering suggestion (a
  re-cluster may replace it), `draft=0` a user-kept stack (never overwritten).
- `entries` (schema v14) — **the catalog as a tree** (JW, 2026-08-29: every
  element is first-class, with a position, and can have children). One row per
  stack and per photo: `parent_kind`/`parent_id` (a collection or a stack),
  `child_kind`/`child_id` (a stack or a photo), and `position` among the
  parent's children. A polymorphic link table over the existing tables, so each
  kind keeps its own columns. It is the one record of stack membership (it
  replaced `stack_members`), and membership is **exclusive** by construction: a
  photo has one entry, so `update_stack` (the one write behind merge/carve/drag/
  dissolve) setting a stack's members takes them out of any other stack, and an
  emptied stack is deleted. A photo has three states:
  - **in a stack** — an entry under the stack;
  - **loose** — an entry under the collection: a single the scan left alone, or
    a photo the user dissolved or dragged out. Grouping leaves it be;
  - **no entry** — not grouped yet. The incremental scan clusters only these,
    and until then the photo shows at the end of its collection
    (`photos.collection_id`, JW's fallback against limbo).

  `position` NULL means never placed: shown after the placed elements, by
  capture time (so plain capture order until the user reorders). The user's
  drag sends a collection's whole new order (`stack.order.set`), which places every
  stack and loose photo in it. Triggers keep the
  tree whole: a new stack gets an entry under its collection, a deleted stack's
  photos become loose, a deleted photo or collection takes its entries with it.
  Grouping-complete is "every media file has an entry" (docs/async.md). The first
  design (JW, 2026-08-29) was a folder-signature marker in `meta`; with this tree
  JW chose to retire it (`lib::folder_signature` and the `grouped:` row, git 8b3ce10),
  because the entries answer the same question and cannot disagree with the tree.

  *JW's rules for the tree (2026-08-29, #131/#140), and the agents' choices:*
  - Regrouping from scratch (Reset to drafts) clears the order; an unfinished grouping keeps
    it, and so does a finished one.
  - A dissolved or dragged-out photo is a loose entry, so grouping leaves it apart (a photo
    with no entry is "not grouped yet"; one with a loose entry was placed).
  - Reordering a photo grouping hasn't handled yet: "I would keep the order info in the UI
    until you're done. Losing a position or three isn't as big a deal as having to create
    entries we aren't ready for." No entry is made early.
  - A stack made from the partial results of a running scan takes in the rest of its cluster
    when the scan finishes (`grow_stacks_made_mid_scan`; JW picked this over keeping the
    leftovers as a separate stack). Stacks from before the scan never grow.
  - Agents' choices, not JW's: undoing a stack made before grouping had its photos returns
    them to no entry, so they are grouped; once a mid-scan stack has grown, undoing it reports
    "changed since", like undo after a regroup; the scan gives an entry to every file it listed
    at its start, including one it couldn't read, and to none that arrived mid-scan.
  - The v14 migration gives unstacked photos no entry (so they are grouped once more after the
    upgrade; separated singles may cluster that one time). Where the old table had a photo in
    two stacks it keeps it in the kept stack over a draft, else the newest stack, counts the dropped
    duplicates in `meta` (`v14_dropped_memberships`) and removes stacks left empty.
  - **Where things go after a reorder** (agents, review of 47e99c8/e7dcb26; JW's rule "new
    stacks get appended", 2026-08-22, applies to stacks the *scan* finds): a stack the *user*
    makes, and photos they dissolve or drag out, keep the place where it happened: a new stack
    takes the earliest place its photos had, loosened photos take their stack's place (one apart,
    in the stack's order). A drop on the spot it came from records nothing (`set_members` /
    `loosen_stack` hints in crates/catalog/src/lib.rs).
- `recents` — kind (`collection`/`photo`) + path + viewed_at, capped on write.
- `develop_edits` — per-photo `DevelopEdit` JSON (UI units; new sliders are
  additive via `serde(default)`), `params_version`, `xmp_dirty`.
- `meta` — `schema_version` and small keyed values.

**Every table also carries `created_at` and `updated_at`** (schema v5), in
unix seconds, maintained by the database rather than by whoever is writing:
`created_at` from a column `DEFAULT` on a fresh catalog and an `AFTER INSERT`
trigger on a migrated one, `updated_at` from an `AFTER UPDATE` trigger, since
SQLite has no `ON UPDATE` clause. **Any** write touches `updated_at` — it means
what it means in Rails, with two deliberate exceptions (v13+): `history` is an append-only log with only `created_at`
(fractional seconds), and `last_change` has neither column. A writer that sets it explicitly
wins; the triggers are guarded with `WHEN NEW.updated_at IS OLD.updated_at`.

**`photos` and `develop_edits` also carry `edited_at`** (schema v6): `REAL`
unix seconds *with a fractional part*, bumped only when a content column
changes (`AFTER UPDATE OF ...`). This is the version token, and it is separate
from `updated_at` because it does a job an ordinary timestamp cannot:

- The **sidecar drain** reads `edited_at` alongside the state
  (`sidecar_state`), writes the XMP, then clears `xmp_dirty` only for rows
  whose stamp is unchanged (`sidecar_mark_clean`) — a compare-and-swap, so a
  flag pressed mid-write stays dirty instead of being silently marked clean.
- The **reconcile pass** compares it against a sidecar's mtime to decide
  which side is newer.

Both break if a bookkeeping write moves the stamp, which is why clearing
`xmp_dirty` must not — it touches `updated_at` and leaves `edited_at` alone.
The fraction carries the sub-second resolution the drain needs (two slider
releases inside one second must be distinguishable) in the same unit as every
other timestamp; v6 retired the millisecond `develop_edits.updated_at` that
used to serve that purpose. **A user-edit column added to either table needs a
new migration** (claim its number first, @CONTRIBUTING.md section 4) that
drops and recreates that table's trigger with the column added to its
`AFTER UPDATE OF` list, or edits to the column will not stamp. The live list is
in the highest-numbered migration that creates each trigger: search `schema.rs`
for `photos_edited` and `develop_edits_edited` (today `v14_entries` and
`v9_develop_edits_default`). Copy the current list from there, and update those
migration names here in the same commit. `EDITED_BY` in `schema.rs` is not it:
it is the v6 list that `v6_edited_at` created the triggers with, so it is frozen
with that shipped migration, and adding to it never reaches the live triggers.
A bookkeeping column (`captured_at`, `exif`, `collection_id`) stays out of the
list.

**Schema v7 and v8** (2026-08-15, #62): v7 adds `stacks.draft` (draft vs kept —
see the `stacks` note above). v8 adds `photos.captured_at` (EXIF capture time in
unix seconds, nullable until loaded), so a collection can be shown from storage
without re-deriving times; it is deliberately **not** in `photos_edited`'s
column list — writing it must not bump `edited_at` or dirty the sidecar.

**Schema v9–v11** (2026-08-22): **v9** rebuilds `develop_edits` to restore the
`DEFAULT (unixepoch())` on `updated_at` — a catalog created before the base
schema gained that default had a `NOT NULL` column with no default, so the first
develop edit to each photo failed (`NOT NULL constraint failed`) and was silently
dropped; SQLite can't ALTER a column default, hence a table rebuild. **v10** adds
`photos.camera_model` + `photos.exif`; **v11** adds `photos.stats` — the analysis
blobs above, both non-content. **v12** adds `photos.width`/`height` (see the
`photos` note above). The current schema version is `CURRENT_VERSION` in
@crates/catalog/src/schema.rs; a new migration is the next number after it. v13 added the undo
`history` table and `last_change` (per photo and field, the id of the last
message that changed it); **v15** recreated `history` to hold each change as an
`Op` and its inverse (`op`, `inverse`, `prev`, and `effects_undo`/`effects_redo`
for after-commit effects, empty so far), with no migration of old rows — see
@docs/design/messaging.md.

**Why triggers and not the call sites** (decided 2026-08-09, don't re-litigate):
Rails stamps timestamps in code because ActiveRecord is a single door every
write passes through. There is no equivalent here — 44 hand-written write
statements in this crate alone, four separate insert paths for `photos`
(flagging, decode failures, sidecar seeding), reached from
the app, `slcli`, the MCP server and the schema ladder. A rule in one writer would not
cover the others, which is the same reason v4 stamps `uuid` from a trigger.
It is a hybrid rather than either/or: every trigger is guarded with
`WHEN NEW.<col> IS OLD.<col>`, so a call site that sets the column explicitly
wins and the trigger becomes a no-op — the sidecar drain relies on this, and a
bulk migration can use it to skip the trigger entirely.

Measured cost (20k rows, same schema with and without the triggers): **+0.005 ms
per keystroke** (0.023 → 0.029 ms for one UPSERT), +19 ms for a 20k-row import,
and +52 ms for a bulk `UPDATE` across 20k rows — the last is 2–3× the row
writes, since each row's update fires another. Percentages look alarming on the
bulk case only because its baseline is 5 ms. What would change the decision: a
repository layer with one write path, or trigger action-at-a-distance costing
someone a debugging session.

## Keys (the subtle bit)

Identity has to survive re-scans, re-inserting a card, and shooting more into a
shoot. So:

- **Event key** = `volume serial | first filename | start epoch`. Excludes the
  file count on purpose, so a name survives adding frames; a separate content
  hash flags "frames added since import".
- **Grouping key** = `collection path | first filename` — a display/reconcile
  handle, recomputed from a stack's earliest frame.
- **A persisted stack has a `uuid`** (schema v4), the stable id `update_stack`
  addresses. Its membership is its photos' entries (exclusive across the
  collection), so it is robust to re-clustering; the key above is derived for
  display, not identity.
- **Flags and develop edits are keyed by absolute path**, so they survive
  re-clustering and follow the photo between stacks. Since schema v3 the path
  keys `photos.path`, `develop_edits.path` and `recents.path` are stored
  **lowercased with forward slashes**; `collections.path` and
  `imports.destination` get forward slashes but keep their case (they are shown
  to the user).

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
- The crop: `crs:HasCrop`, `CropLeft/Top/Right/Bottom` and `CropAngle`, written only when the edit HAS a crop (an uncropped photo
  claims nothing and leaves a Lightroom crop alone). Lightroom stores the kept rectangle's coordinates in the camera's own frame,
  where we store insets in the displayed frame, so the mapping goes through the file's `tiff:Orientation` (without it nothing of
  the geometry is claimed); `CropAngle` is minus the straighten. It is converted both ways, so a crop made in Lightroom reads back.
- What is claimed, and what is left to Lightroom: a `crs` slider is claimed only when its value is non-zero (a zero would overwrite
  Lightroom's own value for a property we never touched); `xmp:Label` has three states (nothing set claims nothing, an empty
  label clears it, a name writes it); `crs:ProcessVersion` is written only where the sidecar has none (a raw edited in
  Lightroom 15.4 must not say 11.0 after a Storylight write, #327); the caption goes in `dc:description` the same way.
- `storylight:` namespace (`http://storylight.app/xmp/1.0/`): `Flag`,
  `ParamsVersion`, `Params` = the full DevelopEdit JSON — the authoritative
  round-trip payload; crs is interop-only.

Foreign (LR-authored) sidecars are merged into, preserving every property we
don't own; unparseable ones are backed up as `.xmp.storylight-bak` first. LR
reads `.xmp` sidecars **only for proprietary raws** — don't promise interop
for JPEG/TIFF/DNG (those expect embedded XMP).

**RAW+JPEG pairs: the raw wins** (JW, 2026-08-23; `xmp::owns_sidecar`). The
name is stem-based, so `IMG_0001.CR3` and `IMG_0001.JPG` map onto one
`IMG_0001.xmp`. The raw owns it; a non-raw beside a same-stem raw neither reads
nor writes it, and its flag and edits live in the catalog only — so a rebuild
does not recover them. Two non-raws sharing a stem (JPG + TIFF) still collide.

The reader runs on import and on every library scan: files with a sidecar and
no fresher DB row are seeded (preferring `storylight:*`, falling back to
`xmpDM:pick`/`xmp:Label`), which is also how a rebuilt catalog recovers.

## Corruption & recovery

`PRAGMA quick_check` on open — deliberately not `integrity_check`, which
cross-verifies index content against the whole file and is too slow for every
open (finding #24, @crates/catalog/src/lib.rs). A corrupt catalog is renamed to
`catalog.slcat.corrupt-<timestamp>` (never silently zeroed — the old ledger's
failure mode), a fresh one is built, collections re-register by walking the
library root from the breadcrumb, and flags/edits re-seed from sidecars as
collections are scanned. A folder the rebuild registers is marked `walked`
(found, not chosen: #89), the same mark the library walk uses, until the user or
Claude acts on it, when the mark clears and it is the user's. Rotating
`VACUUM INTO` backups on clean exit are the belt to those suspenders.

## Invariants to preserve

- **Never write to a source card.** All state is app-side. (@docs/architecture/ingest.md)
- **Verify before you delete.** Both `ingest_delete_from_card` and the "new
  collection" move require a hash-verified copy first. (@docs/architecture/library.md)
- **Originals are read-only** except explicit user-invoked move/delete —
  sidecars sit *next to* the raw but the raw itself is never touched.
- **What is mirrored, and what is catalog-only.** Flags and edits mirror to
  the XMP sidecars (`storylight:Flag`, `ParamsVersion` and `Params`, the `crs`
  interop values and `xmp:Label`), and the library root mirrors to the
  breadcrumb. Catalog-ONLY: stack membership, kept stacks, stack names, grid
  order (the `entries` table), the undo history, and the flag and edits of a
  non-raw beside a same-stem raw. If the catalog is corrupt and no usable
  backup exists, those are lost without a word, so the rotating backups are the
  only protection they have. Whether to narrow this invariant or mirror stack
  identity, position and name outside the database is JW's call (logged in
  the question store, question 192).
