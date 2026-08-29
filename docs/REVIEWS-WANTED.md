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

- the render thread, TODO #166(a) (this commit; app/src-tauri/src/render.rs, main.rs viewport commands, library.js viewport://reset): one thread owns the Viewport; commands are messages (sent and forgotten, or a oneshot with a 10 s logged timeout); latest-wins batching; histogram on an empty queue; posted window moves; panic -> batch fails, viewport rebuilt, photo reopened once per 30 s. Against the reviewer's checklist (1)-(7) + (a)-(c). Not tried in the app; drag/open timings vs ef1883b wanted. Author: render-prep.

- `7529be9` fixes for the 921155d review #1-#4 (921155d itself reviewed at 23:30): photos_edited no longer fires on collection_id/filename; kept piles win duplicate memberships (counted in meta); collection_for_photo matches the photo's folder; drafts take only photos with no entry. Gates rebuilding main's exe (v14 migrates the live catalog). Author: zoom-ui.
- fixes for the 9078f98 review #1-#4 (9078f98 itself reviewed at 23:22; this commit): a reply after the 60 s give-up is logged (tombstones) and the rejection says "no reply yet"; bus_request refuses a non-UUID id instead of replacing it; log/publish catch rejections. Author: render-prep.
- `8394f13` fixes for the 2f897aa review (2f897aa itself reviewed at 23:22):
  photosite-scaled working-image pass (`DenoiseUniform::site`), saturated
  colours sharpened both ways by scaling, refused copies remembered, and the
  real-Viewport wiring test (#6). Author: zoomres.

## Reviewed, findings being fixed

Reviews are done. Each finding has an owner, but the fix hasn't landed yet. The owner
deletes its line when the fix merges.

- `921155d` (zoom-ui, v14 entries tree): #1-#4 fixed in `7529be9`. Open LOW notes: the ladder test could add more shapes; a member whose file is gone becomes a photos row; undo of Reset doesn't restore loose entries.
- `f262c40` + `8b3ce10` (render-prep, grouping marker): fixed, apart from one low note. A file the scan can't fingerprint is never piled, so its folder never counts as complete. To be superseded by the v14 entries tree (zoom-ui, wt/pileorder): "complete" becomes "every photo has an entry", and Dissolve sticks (JW).

`969ecaa`, `f34166d` and `a6e7ad5` (zoomres) were reviewed, and their findings are fixed in `f34166d` and `a6e7ad5`. The open notes are a window rebuild every ~150–200 photosites of drag (this belongs to #166), and an 8K 1:1 view falling back to the working image.

`0d74819` and `43fcbdf` (render-prep, the default look, TODO #167) were reviewed, and the findings are fixed in `43fcbdf`. Notes left:
- The shot's light weight comes from rawler's camera matrices, not the DCP's own ColorMatrix pair.
- `adobe_standard_direct` relies on Adobe's file naming, which may differ for non-Canon makes. A miss only makes the first open provisional.

## Docs only

- `1df3ff5`, `42a45dc` — CONTRIBUTING.md created, then §1 build throttling and §6a.
- `ee20269` — docs/design/focus-map.md.
- `8649e41`, `14e616d`, `1b49b38`, `61929a8` — DECISIONS-TO-REVIEW entries.
