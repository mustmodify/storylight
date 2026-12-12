# Architecture: library (collections, groupings, quality)

Up: @ARCHITECTURE.md · Source: @crates/library/src/lib.rs, commands
@app/src-tauri/src/library_cmds.rs, UI @ui/library-base.js … @ui/home.js (the Library's files, #106) · Intent: @docs/SPEC.md §5, §L-5.9b

The `library` crate turns a folder of photos into a browsable, cullable
collection. It never moves, deletes or edits originals except two explicit,
user-invoked operations: "new collection" (below) and sending an undecodable file to
the Recycle Bin (`library_recycle_file`; see the end of the next section).
It writes XMP sidecars next to originals, never into them.

## Grouping: two passes, and why

The naive approach — chain each frame to its predecessor — fragmented a
678-frame concert into 251 stacks, because one twitchy frame severs a run
permanently and a difference hash on a dim stage is noisy enough for that to
happen constantly. So `scan_collection` does:

1. **Signature per frame**: a 64-bit difference hash (structure) *plus* a 4×4
   RGB grid (colour layout, stable while the camera points at the same thing).
   `distance = 64 · (0.6·structure + 0.4·colour)`, kept on a 0–64 scale.
2. **Pass 1** grows runs, admitting a frame if it is within `max_distance`
   (12) of the run's **centroid** or within `NEIGHBOUR` (6) of the previous frame;
   capture-time gap is a hard boundary. Stacks are to be VERY similar (JW,
   2026-09-12, #580): both reaches were 22 until then, and a slowly drifting
   sequence kept joining until the cap cut it. The neighbour way in also needs
   the frame to be within `DRIFT_REACH` (2) times `max_distance` (24) of the
   run's centroid, so a burst that jitters around one look stays whole but a
   steady drift, each step small, breaks where the look has left the stack.
   There is **no cap on how many pictures a stack holds** (JW, 2026-11-29, #1026:
   the 8-picture cap of #580 "was a mistake"): only the look and the time gap end a
   stack. A bracket counts as one picture and is never split.
3. **Pass 2** unions runs whose centroids look alike and sit within a few gaps
   of each other in time — this is what lets a grouping hold **non-consecutive**
   frames. A run joins a group only if the whole group's centroid (every picture
   in it) is within `max_distance` of the run's, so a chain of runs each near the
   next cannot become one stack.

Tuned against the real concert (@crates/library/examples/grouping_sweep.rs, a
sweep of the centroid reach with the old neighbour reach): threshold 12 → 229
groupings, 22 → 78 (the default until #580), 30 → 11. The UI exposes the
centroid reach as a "Similarity: tight … very loose" slider that starts at the
default (`stackingParams` in `ui/collection-scan.js`; a test checks it equals
`StackingParams::default()`). `examples/stack_stats.rs` measures the stacks of
real folders (size histogram, stacks at or over the old cap of 8, each picture's distance to its
stack's centroid and neighbour) and draws before/after contact sheets; at the
old settings 49% of the stacks of Witchy Photo Shoot with Jo sat exactly at the
cap, 21% of the oak-chorus concert's.

This is a hand-rolled descriptor, not the CLIP embedding the spec wants
(@docs/SPEC.md §L-5.9b); that is the eventual upgrade.

## Stacks: persisted rows, read on open (#62, v14)

Automatic grouping is a starting point; the user reshapes it. **All stacks are
persisted rows** with a `draft` flag — draft (algorithm) vs kept (user); any
user edit promotes draft→kept — and since schema v14 stack membership is the
`entries` tree (docs/architecture/data.md). Opening a collection **reads** these
back (`Catalog::stacks_of` → `read_stacks` in the shell, ordered by `arrange`:
placed elements by position, then never-placed ones by capture time, then
photos with no entry) and shows them with no clustering. If every media file
in the folder has an entry, grouping is complete and no scan runs
(`completed_stacking`); otherwise the grouping owner (`stacking.rs`, asked with `stacking.ensure`) runs an
**incremental** pass — `scan_collection_into` skips photos that have an entry,
so it fingerprints and clusters only the ungrouped and **appends** their
drafts (`add_draft_stacks`, which takes only photos still without an entry,
checked in its own transaction), never disturbing existing stacks. Every file
the scan listed at its start gets an entry (loose if it isn't stacked), so the
next visit skips it; a stack the user stacked from the partial results takes in
the rest of its cluster (`grow_stacks_made_mid_scan`). Details: docs/async.md,
"Grouping is complete when every photo has an entry".

Every stack edit — merge, carve, drag-between, drag-to-unstack, dissolve, and
promoting a named draft — is the one call `Catalog::update_stack(uuid, images,
actor, collection)` (via the `stack.set` request, which also records it for
undo — @docs/design/messaging.md), enforcing
**exclusive membership**: setting a stack's members pulls those filenames out of
every other stack in the collection and deletes an emptied one, so a merge is
just "survivor = the union". A frame taken out of a stack (dissolved, dragged
out) becomes a *loose* entry of the collection, shown as a singleton, and
grouping leaves it there. `actor` (User/Algorithm/Import) sets the draft flag. The legacy
`names`/`merges`/`splits` + `extract_stack` path still exists for the initial
decorate but is being superseded by the stack rows; `Grouping.uuid` is the handle
the UI passes back, `Grouping.is_stack` (= not draft) offers "dissolve".

While a scan runs, a user edit **preempts** it: `library_pause_background`
publishes `{path, paused}` on the message bus topic `control/pause`; each scan
subscribes to that topic and ignores messages for other collections (paths
compared lowercased). The scan parks its fingerprint workers and stops
repainting, the edit applies, then it resumes where it left off. (This replaced
the old per-collection `ScanControl` mailbox — @crates/bus/src/lib.rs,
@docs/design/task-system.md §3.)

## Quality (not just sharpness)

Per-frame quality is **a composite of issues**, of which sharpness is the first.
`frame_issues(path)` returns `Vec<Issue { kind, score, detail }>`; each issue's
score and the overall score are **decimals on 0.0 (worst) .. 4.0 (best)** (`f32`
— scores get computed continuously, "4.0 less 0.1 per…", so an integer would
lose the fractions) — the same report-card scale as the `crates/metrics` health
scores (4 = an A, 0 = an F) — and the frame's score is its **lowest** issue
score (the weakest link), or 4.0 when it has no issues. The issue kinds today are `soft`, `blown`, and the
person/face kinds `subject-blown`, `face-dark`, `face-bright`,
`face-darker-than-background`, `face-uneven-light`, `face-soft` and
`eyes-closed` (`issues_in` / `subject_issues` in @crates/library/src/lib.rs); a
new one is a one-line push into that vec, and the score + UI badge fold it in
automatically.

Sharpness itself is **variance of Laplacian on the camera preview** (not the
grid thumbnail — a frame can look crisp small yet be soft enlarged), scored by
the **sharpest region** of a 6×4 grid, so "subject in focus, motion blur
elsewhere" reads as recoverable rather than useless. Thresholds are absolute,
fitted to hand-labelled frames (@crates/library/examples/quality_check.rs), and
cached on disk. Known confound: sensor noise inflates VoL, so high-ISO frames
can read too sharp. Needs recalibration across more labelled collections.

Measurement and judgement are separate. `analysis::measure` and the functions it
calls (`sharpness_of`, `tone::measure`, `blown`, `subjects`) produce
numbers and score nothing. Every 0-4 score comes from a **rubric** in
@crates/library/src/rubric/ (`sharpness.rs` the badge buckets and the rank's
log ramp, `tone.rs` exposure, contrast and colour, `blown.rs` blown area,
`subject.rs` blown area on the main person, `face.rs` the main face's light and
sharpness): a
rubric takes a value with its unit, refuses another unit, and returns a `Score`
(0.0 to 4.0) whose `Score::letter` reads the one set of A-F bands,
`storylight_grade::letter` (@crates/grade, a crate with no dependencies, so the
health metrics in @crates/metrics share it without depending on the library;
the MCP tools use it too). Weights, the weakest-link minimum and the rank's
neutral fallbacks are not rubrics and stay in `lib.rs`.

The analysis record stores **measurements, not scores** (JW, 2026-08-30).
There is **one tone measurement** (JW, 2026-08-30, "yes consistent please"):
`tone::ImageStats`, taken by `tone::measure` from the frame's cached 320 px
thumbnail, held in `Measured.stats` and copied to the catalog's `stats_json`.
The develop-state tags (`tags_from_stats`), the rank's exposure, contrast and
colour (`Measured::tone_scores`, judged through `rubric::tone` on every read)
and the Analysis view's Tone and Colour sections all read it, so no two
brightness or contrast numbers disagree, and a rubric change reaches every
frame with no decode. It carries its own version (`tone::STATS_VERSION`, field
`v`) instead of bumping `ANALYSIS_VERSION`, which would throw away sharpness,
blown area and subjects too: a measurement without the current version (the
512 px stats image records held before) is measured again by the next pass
that wants stats, from the cached thumbnail (decoding only when none is
cached), and the old scored `Measured.tone` is dropped then. Until then the old
stats still give tags and the old scores the rank; the scores are also the
fallback for a frame whose thumbnail can't be read or made at that moment. The
image-stats pass skips only catalog rows whose stats are current
(`stats_json_is_current`). The blown area keeps its own 512 px copy of the
preview (it needs connected regions), with the same white line (luma 251) as
`ImageStats.clip_high`. serde_json's
`float_roundtrip` feature is on, so a stored f64 reads back exactly and a score
judged from it equals the one judged at measure time.

**Blown area in the raw** (@crates/library/src/rawclip.rs,
@crates/library/src/rawcheck.rs): the clipped photosites on the raw's sensor
plane, counted by the raw check chore (frames the preview flags, worst per
stack and exposure first, siblings inferred) or from Develop's own decode, and
stored as `Measured.raw_blown`. Measurement stays measurement:
`rawcheck::blown_for_scoring` chooses the raw's numbers when there are any,
else the preview's, for the blown rubric, the issue and the rank. Details in
@docs/app.md, "Blown area in the raw".

**People and faces** (@crates/library/src/subjects.rs, the models through
@crates/vision): in the same decode, the preview is shrunk once to 1280 px
upright, RT-DETRv2 finds people and YuNet faces (a tiled YuNet pass when a
person is found and no face), and the person's blown area, the face's light
(brightness, against the rest of the frame, spread, left/right, top/bottom, in
stops) and sharpness are measured inside the boxes. Stored as
`Measured.subjects` (optional, no version bump) with the models' sha256 and the
rules version, so a model change measures again. The sessions are opened once
per process and shared by the chore threads (one RT-DETR + one YuNet session,
4 ONNX Runtime threads each at the lowest priority, lent under a mutex; a pair
whose run panics is dropped and a fresh one opened). Only chores detect: the
collection quality pass asks for subjects, while actions (`rank_breakdown`,
`frame_issues`, so MCP `stack_rank_get`, `frame_metrics_get` and the
`frame_render` minimum-score check) read the detections already stored. A detection that
fails is recorded as `Measured.subjects_failed` with the models' id and not
retried by the same models. Without the models
(`subjects::models_dir`: `STORYLIGHT_MODELS`, else a `models` folder next to or
above the exe) nothing is detected, no pass decodes for it, and the Analysis
view says why.

## "New collection" moves files — safely

`new_collection_request` (@app/src-tauri/src/library_cmds.rs) is the only
file-*moving* operation, and it was rewritten after an adversarial review found 11
data-loss bugs in the first version. The order guarantees the worst case is a
harmless duplicate, never a loss:

1. validate names (bare filenames in the source folder — no traversal),
2. `copy_verified` every file *before* removing any source, cleaning up on
   mismatch; after each photo's verified copy its caches are carried to the
   new path (`carry_caches`: thumbnails, analysis record, signature; hard-linked,
   the old entries stay, #315),
3. register the collection in the catalog,
4. only then remove sources; a failed removal is reported as an orphan.

If you touch this function, keep that order and re-read the review findings
first. The general lesson — verify before you delete — is the same discipline as
@docs/architecture/ingest.md.

**The other operation that removes an original: `library_recycle_file`.** It sends
one undecodable file (and the XMP sidecar it owns) to the Recycle Bin, at the user's
request, through `SHFileOperationW` with `FOF_ALLOWUNDO`: never a hard delete, because
a decoder that cannot read a file today may read it tomorrow. A card, a USB stick or a
network share has no Recycle Bin, and the shell would delete there for good, so
`recycle_refusal` refuses any drive that is not a fixed disk up front (SPEC N-4), and
`FOF_WANTNUKEWARNING` makes the shell warn where a fixed drive's bin is off or full
(#253). Only after the file is gone does the catalog forget the photo.

## Background execution

This crate has one dedicated rayon pool for the app, so nothing here contends with
foreground raw decode on the global pool:

- `index_pool` (cores/2−1 threads, below-normal priority): the grouping
  fingerprint scan (`scan_collection_into`, `signatures_of`) and the camera-data
  read of a list of paths (`read_exif_paths`).
- `chore_pool` is test-only now (`#[cfg(test)]`): the library's own whole-folder
  passes that ran on it were deleted (#1047), and the tests keep it to pin the
  claim machinery's thread priority. In the app, analysis, sharpness, image stats
  and the post-import analysis run as jobs on the work queue (@docs/async.md),
  whose workers are lowest-priority threads.

**A new per-frame chore goes on the work queue, never on `index_pool`.** Rayon workers finish their own queue before taking a new job, so a
chore on the scan's pool kept a just-opened collection on "Grouping 0/N" until the
chore was nearly done (the reason the pools were split, 2026-08-23). `scan_collection_into` streams each fingerprinted frame into a
`ScanBuffer`, and `cluster_items` is a pure function over any snapshot of it —
which is what lets the app cluster-and-show partial stacks live during a scan.
The full model (and the Lightroom research behind it): @docs/async.md.

## Known gaps

- Collections are folders + catalog rows; there is no collection *split*, only
  event and stack splits (@docs/architecture/data.md).
- Grouping's pass-2 merge only reaches ~8 minutes in time.
- Library view state is mostly in memory: the app opens on Home and the first
  Library visit reopens the last collection (@docs/app.md, "Home").
