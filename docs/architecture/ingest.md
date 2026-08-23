# Architecture: ingest (import)

Up: @ARCHITECTURE.md · Source: @crates/ingest/src/lib.rs, commands
@app/src-tauri/src/ingest_cmds.rs, UI @ui/main.js · Intent: @docs/SPEC.md §5

The `ingest` crate owns getting photos off a card and into the library.
(Persistent state moved to the `catalog` crate — @docs/architecture/data.md.)

## Card safety

Storylight treats a source card as **read-only during import** — every piece of
state (names, merges, splits, import records) lives app-side in the catalog, not
on the card. The one exception is `delete_from_card` (see below): a user-invoked
action that runs only after a verified import of exactly that content. That
deliberate, confirmed delete aside, Storylight never modifies a card — and never
as a side effect of anything else.

## Event grouping

`scan(root, volume_id, gap_secs)` walks a drive's `DCIM`, reads each file's
**mtime as capture time** (on a camera-written card the mtime *is* the capture
time, and reading it is orders of magnitude faster than parsing EXIF for
thousands of files), sorts, and cuts a new **event** wherever the gap exceeds
`gap_secs` — default **one hour**, because an event is a whole shoot. On a real
card, 90 s gave 77 events where an hour gave 11. See @docs/SPEC.md §L-5.9a for
why this is deliberately not the minute-scale threshold used for library scenes.

## Verified import (the data-safety core)

`import_group` copies each file with a streaming 1 MB loop that **preserves
mtime** (a plain copy stamps today's date on every file — this bit us once),
hashes the source as it streams, then re-reads the destination and compares
blake3. Copy and verify interleave per file (the bytes are still in cache right
after the write). A file already present at the right size is **not** assumed
good: with verify on, both sides are hashed before it counts — because the
`verified` flag is what gates deleting originals, so it must never over-claim.

Deleting from the card refuses unless a verified import of *exactly this
content* exists and the destination folder is still present. Removable media has
no Recycle Bin. The guard lives in the command `ingest_delete_from_card`
(@app/src-tauri/src/ingest_cmds.rs); the crate's `delete_from_card` just removes
the files it is given, so never call it without that check.

`copy_verified` (public) is the reusable form of this discipline; the library's
"new collection" move uses it too (@docs/architecture/library.md).

## State

Import records, event names/merges/splits, and settings live in the SQLite
catalog (@docs/architecture/data.md); the commands in
@app/src-tauri/src/ingest_cmds.rs read and write it through typed accessors.
`struct Ledger` (@crates/ingest/src/lib.rs) is the retired JSON ledger's
shape, kept only as the migration source type; the pure helpers here
(`apply_splits`, `apply_merges`, `decorate`, `record_*`) take plain maps and
vecs the command fetches.

**Keys are the subtle part.** An event is keyed by
`volume serial | first filename | start epoch`, deliberately excluding the file
count so a name survives shooting *more* into the same event; a separate content
hash detects frames added since an import. Groupings are keyed by
`collection path | first filename`.

## Known gaps

- No split for a *collection* (only events and groupings).
- Timestamp fidelity depends on the camera; `scan` groups by file mtime, and a
  file whose metadata or mtime can't be read is **silently dropped** from the
  scan (a `filter_map` in @crates/ingest/src/lib.rs) — no warning anywhere.
