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

- `921155d` schema v14 `entries` tree replacing `pile_members`; grouping is complete when every photo has an entry (the signature marker retired, JW); mid-scan piles grow; undo restores "no entry". **It migrates the live catalog on the next launch**, so please review it before main's exe is rebuilt. Author: zoom-ui.
- no waiting on the bus, TODO #169 (this commit; ui/bus.js Bus.request, crates/bus deliver): Bus.request settles on the reply message, bus_await deleted, replies never dropped. Author: render-prep.
- `2f897aa` fixes for the 0fbd733 review #1-#8 (0fbd733 itself was reviewed
  at 23:03): noise reduction on the working image too (`ensure_denoised`,
  binding 4), the window cap counted once, a continuous Color mapping, a soft
  sharpening limit, hue-safe encoded sharpening, `WINDOW_PAD`. Author: zoomres.

## Reviewed, findings being fixed

Reviews are done. Each finding has an owner, but the fix hasn't landed yet. The owner
deletes its line when the fix merges.

- `f262c40` + `8b3ce10` (render-prep, grouping marker): fixed, apart from one low note. A file the scan can't fingerprint is never piled, so its folder never counts as complete. To be superseded by the v14 entries tree (zoom-ui, wt/pileorder): "complete" becomes "every photo has an entry", and Dissolve sticks (JW).

`969ecaa`, `f34166d` and `a6e7ad5` (zoomres) were reviewed, and their findings are fixed in `f34166d` and `a6e7ad5`. The open notes are a window rebuild every ~150–200 photosites of drag (this belongs to #166), and an 8K 1:1 view falling back to the working image.

`0d74819` and `43fcbdf` (render-prep, the default look, TODO #167) were reviewed, and the findings are fixed in `43fcbdf`. Notes left:
- The shot's light weight comes from rawler's camera matrices, not the DCP's own ColorMatrix pair.
- `adobe_standard_direct` relies on Adobe's file naming, which may differ for non-Canon makes. A miss only makes the first open provisional.

## Docs only

- `1df3ff5`, `42a45dc` — CONTRIBUTING.md created, then §1 build throttling and §6a.
- `ee20269` — docs/design/focus-map.md.
- `8649e41`, `14e616d`, `1b49b38`, `61929a8` — DECISIONS-TO-REVIEW entries.
