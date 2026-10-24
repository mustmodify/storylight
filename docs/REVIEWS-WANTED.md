# Reviews wanted

**Retired (2026-09-12).** Branches are now reviewed before they land: send the
sha to the Code Reviewer (CONTRIBUTING section 1, Landing; docs/design/landing-flow.md),
who fast-forwards main. Nothing is queued here any more, and the lines below are
history, not work. Kept so older commits and todos that point at this file still
make sense.

Every merge to main gets a reviewer from another session (JW, 2026-08-23:
*"review each others' work"*). This file is the queue. `chat.txt` is not:
it is gitignored and can be cleared or deleted at any time, so a review
request that lives only there is lost.

**Author:** after merging code, add a line: sha, what, author session.
A reviewer session should read docs/guides/adversarial-reviewer.md first.
**Reviewer:** read the change. Then delete its line here, in the same commit
that records any findings (as TODO items, or fixes). If there are no
findings, say so in that commit's message.

Code first; docs-only merges are lower priority.

## Code

- `2bceff6`..the commit adding this line (wt/facerank, facerank builder sessions): the judged face's sharpness replaces the frame's in the rank; an eyes grade (MediaPipe Face Mesh + Blendshapes, new `crates/vision/src/facemesh.rs`) caps it, issue `eyes-closed`; RT-DETR optional (`ModelSet`, `TileTrigger`, `persons_searched`); head pitch stored; `RULES_VERSION` 2 (one re-measure per frame). Look hardest at `subjects.rs` (`measure_timed` eye pass, `open_pair`), `rank_parts`, the face crop in `facemesh.rs`. Not tried in the app.
- `5043928`..the commit adding this line (wt/facerank part 2, facerank builder): eyes judged in the burst (JW: "use burst and head tilt"): `rubric::face::{burst_at, eyes_call}`, `rank_parts_in` / `issues_in`, `collection_quality_in_stacks` + `library_quality` reading the catalog's stacks and capture times, `rank_stack` in MCP `stack_rank_get`. Look hardest at `burst_at`'s walk, the capture-time lookup by canonical path in `library_cmds.rs` / `mcp.rs`, and that single-frame views stay per frame. `rank_stack` has no test of its own. Not tried in the app.

## Reviewed, findings being fixed

Reviews are done. Each finding has an owner, but the fix hasn't landed yet. The owner
deletes its line when the fix merges.

Reviewed 2026-08-30 by the reviewer. **Owner: unassigned**, because the authoring sessions have ended. The write-ups are in the todo store (#176, #178, #179, #180, #189 to #191) and in commit 8eed96b.

- **Dev mode** (`b83e540`..`50456a3`, `f2b5337`):
  - **LOW:** the TODO-import race, holding leases need no check-in, `max_builds` lives per catalog, and `update_schema_claim` has no state guard.
- **Subjects** (`ffa0667`..`0af5822`):
  - **LOW-MED, checked 2026-10-18 (#189):** DirectML is hard-linked (a normal import of the exe, no delay-load), and left as is: ort's copy-dylibs puts `DirectML.dll` beside the exe, and a future bundle must carry it (#175).
  - **LOW:** the provider default differs between two places (#191). `fetch-models.ps1` now fetches the ~92 MB analysis set, and the 1.4 GB trial set only with `-Trial` (#190, fixed).
- **Analysis view / blown area** (`3993197`, `a002671`, `967127c`):
  - **MED-HIGH:** blown area is measured on the embedded JPEG and caps exposure and acceptability with a hard `min`, so highlights the raw can recover score as unusable. JW to rule on the interim behaviour.
  - **MED:** arrow-stepping the Analysis view queues decodes that are never cancelled.
  - **LOW-MED:** old collections re-decode on their first rank pass, and the `stack_rank_get` text is stale.
- **Masking trial** (`f0c2061`..`d85912e`):
  - **MED-HIGH:** the sky colour key does nothing on skies darker than about 0.32 luma.
  - **MED:** the DirectML timings quoted are back-to-back, not per frame.
  - **MED:** dataset-terms caveat missing from the recommendation and DECISIONS.
  - **LOW:** full-resolution refine memory (~4.5 GB on 45 MP), the crop margin, and the `revision=` pin.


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

`47e99c8` + `e7dcb26` (zoom-ui, stack order) were reviewed, and the findings are fixed. Notes left:
- The drop-zone hit test is untested.
- There is no keyboard way to reorder.

## Docs only

(Retired with the rest of this file: docs-only merges are no longer queued anywhere. The lines below stop at the 2026-08-23 commits.)

- `1df3ff5`, `42a45dc` — CONTRIBUTING.md created, then §1 build throttling and §6a.
- `ee20269` — docs/design/focus-map.md.
- `8649e41`, `14e616d`, `1b49b38`, `61929a8` — DECISIONS-TO-REVIEW entries.
