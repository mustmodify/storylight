# Architecture: ingest (import)

Up: @ARCHITECTURE.md · Source: @crates/ingest/src/lib.rs, commands
@app/src-tauri/src/ingest_cmds.rs, UI @ui/main.js · Intent: @docs/SPEC.md §5

The `ingest` crate owns getting photos off a card and into the library.
It is also the workspace's base crate: most of its modules (thumbnails and their cache, the app-wide
`Settings`, `pathkey`, `localdata`, the content key, the rendered and denoise caches, `rawwhite`, passwords) are
shared by other crates and are not about import (@ARCHITECTURE.md, the crate table). This note covers the import.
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
hashes the source as it streams (blake3), and flushes the copy to the drive (a
flush error fails that frame; a timestamp that cannot be set is ignored). The
staged copy is checked by `copycheck::check_copy` before it is published: its
length equals the source's, and its header looks like its extension's (the box
sizes of a CR3/MP4/MOV, a movie beginning with any box whose type is text;
byte-order mark, magic number and first IFD of the TIFF-based raws and tif, a
later IFD that leaves the file ending the walk, accepted; the signature of a
RAF, JPEG, PNG or AVI). The check reads a few small pieces of the file, rejects
only what is certainly broken and accepts a file it cannot judge. A copy that
fails is removed, nothing appears at its real name, and the file is reported
in `failures`. The exception is a file on the card that is itself broken (0
bytes, or cut short because the card was pulled or the battery died): when the
header check fails the copy (the right length, a wrong header) and fails the
card's own file in the same way (`copycheck::check_header` on the source,
read-only; the same reason text), the copy is faithful to a file nothing can
make whole. It is published as it is, kept in `copied_files` with its hash like
any fresh copy, and reported in `ImportOutcome.warnings` (one sentence per
file) rather than `failures`, so the event can still be verified and Delete
from card works for it by the rule below. A copy of the wrong size, a copy
whose header fails where the card's file passes, and one whose header fails
differently from the card file's are damaged copies and stay failures. The
size-and-header check adds nothing to `bytes_verified`, the progress figure
that counts only bytes whose hash has been compared.

The hash taken while copying is kept: `ImportOutcome.copied_files` lists the
files this run freshly copied (name, destination, size, hash). `verify_copies`
hashes those files again from the library drive, one at a time, and reports
any that is there and the wrong size or not the hash that came off the source
(`bad`). One that is no longer there, moved to a new collection or recycled
since the copy, is listed apart (`moved`), neither checked nor bad: deleting
from the card hashes every card file against its copy again and keeps any file
that has none. It is the only thing that catches a flipped bit inside the
picture data, and it is what lets a fresh copy count as verified:
`import_group(verify: true)` runs it before returning, and the app passes
`false` and runs it as a background `verify` chore after the import record is
written (@app/src-tauri/src/ingest_cmds.rs), also when other files of the
import failed. The chore hashes on a thread of its own at the lowest OS
priority, like the library's chore pools (CPU scheduling only: its disk reads
keep normal I/O priority). A report that hashed at least one
copy and found no bad one marks that record verified, by one
conditional UPDATE of its row (`import_mark_verified`) that applies only while
the row is still the record the import wrote; it does not when the import had
a failed file, and an extra copy never changes the primary record. A report
whose copies were all gone (`checked` 0) marks nothing: nothing was read. The
chore emits `ingest://verify-progress` (`key`, `destination`, `done`, `total`,
`current`) ahead of every file, for the Import screen's "verifying file N of
M". A bad copy is logged and named in `ingest://verified`, and is not moved or
deleted; the screen lists it and offers Copy again (@docs/app.md, Import). With
`verify_after_copy` off no chore runs, so `verified` stays false when files
were freshly copied. The reads of a small import may be served by the
operating system's file cache, so they prove the
bytes written are the bytes streamed, not that they reached the media; the
flush error is what catches a drive that failed. A file already present at the
right size is **not** assumed good: both sides are hashed before it counts
(and then needs no verify of its own), and a different photo with the same
name is never overwritten (the new one gets `IMG_0001-2.CR3`), because the
`verified` flag must never over-claim.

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

`copy_verified` (public) re-reads the staged copy before publishing it; the
library's "new collection" move uses it (@docs/architecture/library.md).

`import_group_landing` is `import_group` that also calls
`on_landed(Landed { path, mtime })` for each file as it lands (copied and
published, or found already there and compared), in the order of the shots; a
failed file is not announced. The app records the landed files and announces
them in 250 ms batches (`app/src-tauri/src/landing.rs`, #559).

## State

Import records, event names/merges/splits, and settings live in the SQLite
catalog (@docs/architecture/data.md); the commands in
@app/src-tauri/src/ingest_cmds.rs read and write it through typed accessors.
The pure helpers here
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
