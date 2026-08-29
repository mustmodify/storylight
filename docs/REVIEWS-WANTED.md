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

- import fixes (this commit; the reviewer's three bugs for JW): one import per group key (backend ImportingKey + UI `importing` map kept across render; delete refused while importing); confirm() replaced by askUser over the plugin's dialog.confirm (window.confirm answered yes via a truthy Promise; now overridden to answer no), with a test that the UI calls no bare confirm and every dialog API it uses is allowed; imports recorded as started before copying, an unverified import shows "didn't finish" + Finish import (same folder), stale `.tmp.<pid>.<n>` copies swept. Not tried in the app. Author: render-prep.

- `9684529` a dissolved pile's photos keep its place without tying (e7dcb26 review note). Author: zoom-ui.

## Reviewed, findings being fixed

Reviews are done. Each finding has an owner, but the fix hasn't landed yet. The owner
deletes its line when the fix merges.

- `921155d` + `7529be9` (zoom-ui, v14 entries tree): reviewed, safe to migrate. 7529be9 #1/#2/#4 fixed in `47e99c8`; #3 (a dropped duplicate's filename spelling) left on purpose, since v14 must not change once the exe hold lifted. Open LOW notes: a member whose file is gone becomes a photos row; undo of Reset doesn't restore loose entries.

`969ecaa`, `f34166d` and `a6e7ad5` (zoomres) were reviewed, and their findings are fixed in `f34166d` and `a6e7ad5`. The open notes are a window rebuild every ~150–200 photosites of drag (this belongs to #166), and an 8K 1:1 view falling back to the working image.

`0d74819` and `43fcbdf` (render-prep, the default look, TODO #167) were reviewed, and the findings are fixed in `43fcbdf`. Notes left:
- The shot's light weight comes from rawler's camera matrices, not the DCP's own ColorMatrix pair.
- `adobe_standard_direct` relies on Adobe's file naming, which may differ for non-Canon makes. A miss only makes the first open provisional.

`9078f98` + `c5ae2ef` (render-prep, no waiting on the bus) were reviewed: no findings left.

`c6e3b72`, `83d23dd` and `e0648f6` (render-prep, the render thread) were reviewed, and the findings are fixed in `e0648f6`. Notes left:
- A microseconds-wide gap between the post-load `OPEN_GEN` check and the paint.
- Untested in the app: the real wgpu error and device-lost callbacks, the WM_SIZE redraw, and a panicking drop.
- Drag and open timings against `ef1883b` are still to be measured.

`b9ad280`, `0fbd733`, `2f897aa` and `8394f13` (zoomres, noise reduction) were reviewed, and the findings are fixed. Notes left:
- The colour rings on a raw's working copy are rounded to whole texels (2/4/4 photosites, not 1/3/5).
- A big JPEG costs ~55 ms of GPU time per NR drag frame.
- The histogram shows the image before NR.

`47e99c8` + `e7dcb26` (zoom-ui, pile order) were reviewed, and the findings are fixed. Notes left:
- The drop-zone hit test is untested.
- There is no keyboard way to reorder.

## Docs only

- `1df3ff5`, `42a45dc` — CONTRIBUTING.md created, then §1 build throttling and §6a.
- `ee20269` — docs/design/focus-map.md.
- `8649e41`, `14e616d`, `1b49b38`, `61929a8` — DECISIONS-TO-REVIEW entries.
