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

- `5d89ac0` fixes for the 57f7e51 review: one scan per folder visit, setProfile
  stats line, undecodable only on real failures, stricter sync-command scan,
  five reads made async; #5/#6 kept as limits (DECISIONS). Author: render-prep.
- `1d3b97f` `task/progress` on the bus at each 20 % step, TODO #133. Author: zoom-ui.
- `b496acd` `pathkey::DirPrefix` type (TODO #107; a compile_fail doctest pins it). Author: zoom-ui.
- `374ea76` capture sharpening (TODO #78 part 1): `sharpen_ratio` in display.wgsl,
  DevelopEdit sharpen_* + `is_raw`, the Sharpening section and its per-photo
  default in develop.js. Author: zoomres.

## Reviewed, findings being fixed

Reviews are done. Each finding has an owner, but the fix hasn't landed yet. The owner
deletes its line when the fix merges.



`969ecaa`, `f34166d` and `a6e7ad5` (zoomres) were reviewed, and their findings are fixed in `f34166d` and `a6e7ad5`. The open notes are a window rebuild every ~150–200 photosites of drag (this belongs to #166), and an 8K 1:1 view falling back to the working image.

## Docs only

- `1df3ff5`, `42a45dc` — CONTRIBUTING.md created, then §1 build throttling and §6a.
- `ee20269` — docs/design/focus-map.md.
- `8649e41`, `14e616d`, `1b49b38`, `61929a8` — DECISIONS-TO-REVIEW entries.
