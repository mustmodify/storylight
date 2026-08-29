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

- grouping-complete marker (this merge; see the commit adding `completed_grouping`): JW's 'finished_grouping_set'. Author: reviewer draft, finished by render-prep.
- `b9ad280` noise reduction (Luminance / Color, `denoise` in display.wgsl) and
  Masking judged on displayed brightness (Sobel over encoded luma after
  Exposure); per-file Detail defaults generalised (`per_file`, `rawDef`).
  TODO #78. Author: zoomres.

## Reviewed, findings being fixed

Reviews are done. Each finding has an owner, but the fix hasn't landed yet. The owner
deletes its line when the fix merges.

`969ecaa`, `f34166d` and `a6e7ad5` (zoomres) were reviewed, and their findings are fixed in `f34166d` and `a6e7ad5`. The open notes are a window rebuild every ~150–200 photosites of drag (this belongs to #166), and an 8K 1:1 view falling back to the working image.

`374ea76` and `626776a` (zoomres, sharpening) were reviewed, and the findings are fixed in `626776a`. Two notes are left for TODO #78:
- The purely relative Masking edge (`max(blur, 1e-4)`) treats deep-shadow noise as edges, so Masking no longer spares it. Judge it on a real dark frame.
- `ui/library.js` `RAW_EXTS` is an unpinned JS copy of ingest's list.

`0d74819` and `43fcbdf` (render-prep, the default look, TODO #167) were reviewed, and the findings are fixed in `43fcbdf`. Notes left:
- The shot's light weight comes from rawler's camera matrices, not the DCP's own ColorMatrix pair.
- `adobe_standard_direct` relies on Adobe's file naming, which may differ for non-Canon makes. A miss only makes the first open provisional.

## Docs only

- `1df3ff5`, `42a45dc` — CONTRIBUTING.md created, then §1 build throttling and §6a.
- `ee20269` — docs/design/focus-map.md.
- `8649e41`, `14e616d`, `1b49b38`, `61929a8` — DECISIONS-TO-REVIEW entries.
