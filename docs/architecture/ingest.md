# Architecture: ingest (import)

Up: @ARCHITECTURE.md · Source: @crates/ingest/src/lib.rs, commands
@app/src-tauri/src/ingest_cmds.rs, UI @ui/main.js · Intent: @docs/SPEC.md §5

The `ingest` crate owns getting photos off a card and into the library.
(Persistent state moved to the `catalog` crate — @docs/architecture/data.md.)

## Card safety

Storylight treats a source card as **read-only during import** — every piece of
state (names, merges, splits, import records) lives app-side in the catalog, not
on the card. The one exception is `ingest_delete_from_card` (see below): a
user-invoked action that runs only after a verified import of that event. That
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
hashes the source as it streams, flushes the copy to the drive (a flush error fails that
frame; a timestamp that cannot be set is ignored), then re-reads it and compares blake3. That
re-read is served by the operating system's file cache, so it proves the bytes
written are the bytes streamed, not that they reached the media; the flush
error is what catches a drive that failed. A file already present at the right
size is **not** assumed good: both sides are hashed before it counts, and a
different photo with the same name is never overwritten (the new one gets
`IMG_0001-2.CR3`), because the `verified` flag must never over-claim.

Deleting from the card refuses unless a verified import of the event exists,
and then removes only the frames that are **on the card** and whose identical
copy (same size and blake3, under its own name or a numbered one) is found in
the imported folder at that moment. The card is the attached drive whose volume
id is the start of the event's key, and a frame counts only if its path lies
under that drive's `DCIM` folder, so a stale list, a second backup holding the
same file, or another card at the same drive letter is left alone. Nothing is
attempted when the imported folder cannot be resolved, is on the card, contains
the card, or is on the card's drive (relinking an import to a folder on that
card is refused too; any other drive, even one with an old DCIM folder, is fine). A folder that was emptied or relinked to the wrong place, or a
second card with the same file numbers, deletes nothing. The record's content
hash is not compared: it is a hash of the card's filenames and changes once any
frame is gone, which would make a half-finished delete impossible to complete.
The rest are reported as kept (no copy), skipped (not on the card) or failed.
Removable media has no Recycle Bin. The check is the crate's
`delete_verified_from_card`, called by `ingest_delete_from_card`
(@app/src-tauri/src/ingest_cmds.rs), which runs it as a task; there is no
delete that skips it.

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
