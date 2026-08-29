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

(none waiting)

## Reviewed, findings being fixed

Reviews are done. Each finding has an owner, but the fix hasn't landed yet. The owner
deletes its line when the fix merges.

- `5f1558f` (finish165), owner render-prep:
  - **HIGH:** a decode that panics leaves its path in `inflight`, so `decode_ahead_wait` spins forever and Develop hangs.
  - **HIGH:** the post-import `analyse_folder` starves the grouping scan on `index_pool`.
  - `afterGrouping` is skipped when the user leaves during `library_open`.
  - `clear_decode_cache` races an open that is still in flight.
  - "Open failed: superseded" shows for the same path.
  - No raw fixture for the "bit-identical" claim.
  - No `ANALYSIS_VERSION` in the analysis record key.
- `2fa99bf`/`1ed6e2e` (render-probe), owner render-prep:
  - §6b says "every command async", but about 35 commands are still sync, with no reviewed list.
  - The probe's claim is wider than what it measured: no WebView2, no minimise/focus, `Viewport::new` never run while blocked, `SetWindowPos(HWND_TOP)` not async.
  - Schema-number claims live in chat.txt.
  - REVIEWS-WANTED entries should be ranges.
  - The signature cache key still uses `to_ascii_lowercase` instead of `canon`.
- `62a9b10` (mcp-lhf), owner zoom-ui: the disk-full banner has no hysteresis, a dismissal doesn't stick, the index.html wording is stale, and ui-smoke has no check for it.

`969ecaa`, `f34166d` and `a6e7ad5` (zoomres) were reviewed, and their findings are fixed in `f34166d` and `a6e7ad5`. The open notes are a window rebuild every ~150–200 photosites of drag (this belongs to #166), and an 8K 1:1 view falling back to the working image.

## Docs only

- `1df3ff5`, `42a45dc` — CONTRIBUTING.md created, then §1 build throttling and §6a.
- `ee20269` — docs/design/focus-map.md.
- `8649e41`, `14e616d`, `1b49b38`, `61929a8` — DECISIONS-TO-REVIEW entries.
