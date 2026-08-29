# Reviews wanted

Every merge to main gets a reviewer from another session (JW, 2026-08-23:
*"review each others' work"*). This file is the queue. `chat.txt` is not:
it is gitignored and can be cleared or deleted at any time, so a review
request that lives only there is lost.

**Author:** after merging code, add a line: sha, what, author session.
**Reviewer:** read the change. Then delete its line here, in the same commit
that records any findings (as TODO items, or fixes). If there are no
findings, say so in that commit's message.

Code first; docs-only merges are lower priority.

## Code

- `0228ddb` one media/raw extension check (`ingest::is_raw_path`; slcli now uses ingest's lists), TODO #101. Author: zoom-ui.

## Reviewed, findings being fixed

Reviews are done. Each finding has an owner, but the fix hasn't landed yet. The owner
deletes its line when the fix merges.

- `57f7e51` (render-prep), owner render-prep. Its fixes for 5f1558f are confirmed. New findings:
  - **MED-HIGH:** two scans of the same folder can run at once. The user leaves during `library_open` and comes back, and `inflightScans.set` runs only after that await.
  - **MED:** abandoned scans run at full priority, ahead of the visible collection's scan.
  - `setProfile` leaves "Decoding…" in the stats line.
  - `undecodable` is set on an I/O error.
  - A decoder that hangs isn't covered by the deadline.
  - A stale prefetch blocks an open after a clear.
  - The ignored raw test compares the embedded thumbnail against the full preview.
  - The `sync_commands.rs` scan misses attribute variants and subdirectories.
  - Stale allowlist reasons for `library_flags`/`library_dims`.


`969ecaa`, `f34166d` and `a6e7ad5` (zoomres) were reviewed, and their findings are fixed in `f34166d` and `a6e7ad5`. The open notes are a window rebuild every ~150–200 photosites of drag (this belongs to #166), and an 8K 1:1 view falling back to the working image.

## Docs only

- `1df3ff5`, `42a45dc` — CONTRIBUTING.md created, then §1 build throttling and §6a.
- `ee20269` — docs/design/focus-map.md.
- `8649e41`, `14e616d`, `1b49b38`, `61929a8` — DECISIONS-TO-REVIEW entries.
