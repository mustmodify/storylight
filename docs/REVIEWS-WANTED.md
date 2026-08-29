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

- `e7dcb26` fixes for the 47e99c8 review (47e99c8 itself reviewed at 23:50): edits after a reorder stay in place, grow keeps a Keep, no position ties, no-op drops send nothing, held orders per collection; a racing test temp folder fixed. Author: zoom-ui.
- fixes for the 83d23dd review #1-#5 (83d23dd itself reviewed at 00:01; this commit): an open overtaken during its load doesn't apply its edit or paint; mojibake restored (render.rs, Cargo.toml); a GPU error marks the viewport lost (handler installed inside Viewport::new, before configure) and a replacement within 30 s of the last waits out the back-off; 'Still opening…' at 10 s; a 2 s idle check catches a driver reset; Quit builds nothing. Not tried in the app; drag/open timings vs ef1883b still wanted. Author: render-prep.

- fixes for the 9078f98 review #1-#4 (9078f98 itself reviewed at 23:22; this commit): a reply after the 60 s give-up is logged (tombstones) and the rejection says "no reply yet"; bus_request refuses a non-UUID id instead of replacing it; log/publish catch rejections. Author: render-prep.
- `8394f13` fixes for the 2f897aa review (2f897aa itself reviewed at 23:22):
  photosite-scaled working-image pass (`DenoiseUniform::site`), saturated
  colours sharpened both ways by scaling, refused copies remembered, and the
  real-Viewport wiring test (#6). Author: zoomres.

## Reviewed, findings being fixed

Reviews are done. Each finding has an owner, but the fix hasn't landed yet. The owner
deletes its line when the fix merges.

- `921155d` + `7529be9` (zoom-ui, v14 entries tree): reviewed, safe to migrate. 7529be9 #1/#2/#4 fixed in `47e99c8`; #3 (a dropped duplicate's filename spelling) left on purpose, since v14 must not change once the exe hold lifted. Open LOW notes: a member whose file is gone becomes a photos row; undo of Reset doesn't restore loose entries.

`969ecaa`, `f34166d` and `a6e7ad5` (zoomres) were reviewed, and their findings are fixed in `f34166d` and `a6e7ad5`. The open notes are a window rebuild every ~150–200 photosites of drag (this belongs to #166), and an 8K 1:1 view falling back to the working image.

`0d74819` and `43fcbdf` (render-prep, the default look, TODO #167) were reviewed, and the findings are fixed in `43fcbdf`. Notes left:
- The shot's light weight comes from rawler's camera matrices, not the DCP's own ColorMatrix pair.
- `adobe_standard_direct` relies on Adobe's file naming, which may differ for non-Canon makes. A miss only makes the first open provisional.

## Docs only

- `1df3ff5`, `42a45dc` — CONTRIBUTING.md created, then §1 build throttling and §6a.
- `ee20269` — docs/design/focus-map.md.
- `8649e41`, `14e616d`, `1b49b38`, `61929a8` — DECISIONS-TO-REVIEW entries.
