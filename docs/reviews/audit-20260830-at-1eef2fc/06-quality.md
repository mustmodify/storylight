## Quality, analysis, ranking and vision (QLT)

This area turns each photo into stored measurements and then into grades and ranks. It covers the analysis record (`analysis::measure`), the rubrics, the quality/rank pass, the person and face detectors (`subjects`, `crates/vision`), the Analysis view and its presenter, and the trial examples. The core design is sound: one decode feeds every measure, and rubrics judge stored values when they are read. The problems come from concurrency and scheduling around that design, plus a lot of docs and naming that no longer match the code. Fix these first:
- **QLT-2:** a blocking per-frame Claim inside rayon workers can deadlock the chore pool on cold CR3 collections.
- **QLT-1:** ranks and trophies appear only after the whole pass, with no progress shown and no neighbour-first order.
- **QLT-3 / QLT-8:** user actions wait behind lowest-priority chores, both for the detector pair and for the frame's Claim.
- **QLT-5:** one transient detector failure permanently marks the rest of a pass as failed, and the Analysis view mislabels those frames as not measured yet.

### HIGH

**QLT-1 · Ranks and trophies arrive only when the whole quality pass ends; frames are measured in directory order, not neighbour-first, and the task shows no progress** — sequencing · CONFIRMED · found by S07, P03, P07, S13 (×4)
- **Where:** `app/src-tauri/src/library_cmds.rs:1224` (also `:1230`, `:1248`; `crates/library/src/lib.rs:1494-1532`, `lib.rs:1221-1237`; `app/src-tauri/src/ingest_cmds.rs:357-364`; `ui/library.js:893-896`, `ui/library.js:1560-1590`, `ui/library.js:2089`; `docs/design/best-of-stack.md:164`)
- **What:** `library_quality` waits for `collection_quality` to cover every frame, then returns one map and publishes one `quality/ranked`. Its task Spec total is 0, so the Tasks panel shows no n-of-N, even though `collection_quality_progress` exists. Frames go in walkdir order, not open pile and visible stacks first. `docs/async.md` says partial results ship early. `analyse_folder` has the same order and also has total 0.
- **Scenario:** Workload: the first open of a ~1300-frame collection that was not measured at import, such as an existing Lightroom folder. Current: no trophy, winner cover or soft badge for about 7.5 min, estimated from the measured 617 s for Witchy's 1797-frame first pass. Everything then appears at once, and meanwhile the panel shows an indeterminate 'Sharpness' bar. Proposed: measure the open pile first and publish per pile. Expected (estimated): the open pile's winner in ~3-4 s for a 10-frame stack.
- **Fix (recommendation):** Cheap first step: pass `paths.len()` as the total and wire the progress counter into `tasks::progress`. Then take a priority order from the UI (open pile, then visible stacks, then the rest), publish `quality/ranked` per pile with that pile's scores, and have the UI merge partial results into `qualityScores`. Apply the same to `analyse_folder`.
- **Verifier:** Confirmed on every link (throwaway progress counter at lib.rs:1495, total 0, a single publish at the end, no streaming path). One verifier argued for MED: imports are usually measured already, the grid stays usable and results are cached, and best-of-stack.md records the end-of-pass message as a v1 stand-in. The other kept the impact as large, because the cost lands on the first cull of every new shoot.

**QLT-2 · Frame Claim blocks inside rayon workers whose CR3 JPEG decode work-steals other measure() jobs: chore-pool deadlock** — concurrency · CONFIRMED · found by U28
- **Where:** `crates/library/src/analysis.rs:249` (also `analysis.rs:281`, `analysis.rs:193-199`; `crates/library/src/lib.rs:1203`, `lib.rs:1230`, `lib.rs:1514`; `ui/library.js:893`; `app/src-tauri/src/tasks.rs:351`; `Cargo.lock` jpeg-decoder 0.3.2 depends on rayon)
- **What:** `measure()` takes a per-frame Claim, a plain Condvar wait, and holds it across the preview decode. For a CR3, rawler decodes the preview through image 0.24 with `jpeg_rayon`. jpeg-decoder then uses `rayon::in_place_scope` and `par_chunks_mut` on the current pool, which is `chore_pool`. While a rayon worker waits on that join, it can steal other queued jobs, including another pass's `measure()` items. If a stolen item wants the frame this worker already holds, or a frame held by a worker nested the same way, `Claim::take` never returns. This was traced from source, not reproduced.
- **Scenario:** The user opens a never-measured CR3 collection. `afterGrouping` starts `library_quality` and `library_image_stats` together. Both are uncapped IndexCpu chores that `par_iter` the same walkdir list on `chore_pool`. Worker A holds X for stats, enters the parallel colour conversion, steals the quality job for X, and waits on itself. Effects: the pass never finishes and no `quality/ranked` is sent. The Analysis view and MCP `rank_stack` on X hang, and `rank_stack` hangs while holding HEAVY. The worker is lost until restart. Even without a cycle, nesting stacks a second ~135 MB preview decode under the first Claim.
- **Fix (recommendation):** Never block on the Claim inside a rayon worker. Either try-claim and, when the frame is busy, skip it or re-read the stored record, or run `guarded_decode` on a plain thread or separate pool so jpeg-decoder cannot steal chore jobs. Add a test that runs two `chore_pool` passes over the same raw folder. The existing race test uses `std::thread` and a JPEG decoded by zune-jpeg, so it cannot catch this.
- **Verifier:** Every link was traced through rawler 0.6, image 0.24.9, jpeg-decoder and rayon-core sources; nothing was run. Severity is HIGH, not CRITICAL, because the hang is probabilistic. It needs a pool of 2 or more workers (6 or more logical cores) and a cold collection. Raise it to CRITICAL if a repro shows it on most cold opens.

### MED

**QLT-3 · The Analysis view and the MCP tool get_frame_analysis run the person/face detectors inside a user action, at lowest priority, behind the chore queue** — main-thread · CONFIRMED · found by U19, S07, S13, P03, U30, X07 (×6)
- **Where:** `crates/library/src/presenter.rs:177` (also `crates/library/src/subjects.rs:224`, `subjects.rs:290-299`, `subjects.rs:309-336`; `crates/library/src/analysis.rs:249`; `app/src-tauri/src/library_cmds.rs:1843-1850`; `app/src-tauri/src/mcp.rs:952`; `docs/architecture/library.md:130`; `docs/DECISIONS-TO-REVIEW.md:848-853`)
- **What:** `FrameFacts::gather` calls `measure` with `subjects: true`, so the Analysis tab and `get_frame_analysis` run RT-DETR and YuNet inline. That contradicts "Only chores detect" and "Actions never run the detectors". The request competes for the single session pair through a Condvar with `notify_one` and no queue order. The ONNX Runtime threads run at THREAD_PRIORITY_LOWEST. The request may also first wait on a chore's Claim for the same frame.
- **Scenario:** During a first quality pass (5 chore threads, ~225-345 ms of detection per frame), the user opens Analysis on an unmeasured frame. It decodes (~0.25-0.9 s), then waits behind up to 4 chore threads for the pair (estimated ~0.2-1.4 s), then detects on lowest-priority threads. If the pass already holds that frame's Claim, the view waits for the whole chore-priority decode and detection instead.
- **Fix (recommendation):** Either have the presenter read stored detections (`subjects: false`) and show 'not measured yet' with a click to measure now, or give user requests their own lane: a normal-priority session, or a FIFO queue that serves actions first. Then update library.md and app.md to list which callers detect.
- **Verifier:** Mechanism verified (SESSIONS=1, unfair Condvar, LOWEST ORT priority, Claim wait). The 'main-thread' category is wrong: `photo_analysis` runs on `spawn_blocking`, so the window thread is never blocked. The cost is extra latency on an unmeasured frame while a pass runs, plus misleading docs.
- Related: REVIEWS-WANTED 'Analysis view / blown area' MED covers the uncancelled decodes from arrow-stepping. The priority inversion described here is not tracked.

**QLT-4 · analysis::measure resizes the full 45 MP preview three or four separate times with slow filters; the resizes cost about twice the decode** — sequencing · CONFIRMED · found by P03, P07, U30 (×3)
- **Where:** `crates/library/src/analysis.rs:292` (also `analysis.rs:289`, `analysis.rs:311`; `crates/library/src/lib.rs:1003-1005`, `lib.rs:1013-1020`, `lib.rs:1163-1165`; `crates/library/src/subjects.rs:507-511`; `crates/ingest/src/lib.rs:441-442`)
- **What:** One decode feeds several products, and each one is shrunk separately from full resolution:
  - sharpness: grayscale, then Triangle to 1000x1000
  - stats/blown: Triangle to 512x512, ~322 ms measured
  - subjects: box_down then Triangle, ~86 ms measured
  - the thumbnail when missing: ~117 ms measured

  The subjects code already shows that box-down first is about 4x cheaper. Peak transient memory per chore thread is about 135 MB RGB plus 45 MB luma plus the resize buffers.
- **Scenario:** Workload: a cold measure of 1300 CR3s. Current (from the measured parts): about 0.55-0.65 s of resizing per frame against ~0.25 s of decoding. Proposed: one integer box_down to ~1600-2000 px, shared by stats, subjects and the thumbnail. Expected (estimated): ~300-400 ms less CPU per frame, about 7-8 CPU-min per 1300 frames, or ~1.5 min of wall time on 5 chore threads.
- **Fix (recommendation):** Build a shared downscale pyramid in `measure`. Keep sharpness from full resolution, or re-fit it. Re-verify the tag and blown thresholds on Witchy, with an ANALYSIS_VERSION bump if the values move.
- **Verifier:** Each resize was confirmed. Caveats: this is lowest-priority chore time, and the parity tests at analysis.rs:375-376 assert exact equality, so sharpness must stay full-res and stats need re-verification. The pass is detector-bound today, so the wall-clock gain is mostly visible without detectors.

**QLT-5 · A transient detection failure marks every remaining frame of the pass as failed for good, and Analysis then says 'hasn't been measured yet'** — error-handling · CONFIRMED · found by S13, U28, S07 (×3)
- **Where:** `crates/library/src/analysis.rs:306` (also `analysis.rs:237`; `crates/library/src/subjects.rs:309-336`, `subjects.rs:497`, `subjects.rs:535`; `crates/library/src/presenter.rs:648-654`)
- **What:** Any `None` from `subjects::measure` stores `subjects_failed` = the current models id, and that frame is never retried for those models. `None` covers frame-specific errors and also pool-level ones: a panicked pair whose reopen fails, or a provider that errs on every frame (device lost, out of memory). The People and faces section then says the frame 'hasn't been measured yet', which is false.
- **Scenario:** A run panics mid-pass and the reopen fails, for example while memory is short. Each remaining frame retries the open, fails and is marked failed. Those frames permanently lose their face and person measures, their people tags and the face terms in their rank, while Analysis says they simply haven't been reached. The only recovery is new model files or a RULES_VERSION bump.
- **Fix (recommendation):** Mark `subjects_failed` only for a model-run error on that frame's input. Have `Detectors::with` return a distinct 'pool unavailable' outcome that leaves the record untouched. Add a presenter branch that reads `subjects_failed` and says that detection failed on this frame for these models.
- **Verifier:** Confirmed. One correction: later callers retry `open_pair` before returning `None`, so each one is not instant. DECISIONS:854 records the per-models-id memory on purpose, but not the pool-level case or the misleading text. Uncommon trigger, hence MED.
- Related: DECISIONS 2026-08-30 'A failed detection is remembered per models id' (deliberate). The user-visible bug described here is not tracked.

**QLT-6 · The Analysis tooltip says people are kept from confidence 0.45; the code keeps 0.4, or 0.6 for boxes under 1% of the frame** — docs-drift · CONFIRMED · found by U19, S07, S13 (×3)
- **Where:** `crates/library/src/presenter.rs:655` (also `crates/library/src/subjects.rs:57-61`; `presenter.rs:418-529`, `presenter.rs:607`, `presenter.rs:766`; `docs/app.md:452`)
- **What:** The People and faces note says 'confidence 0.45 or more'. The code has PERSON_THRESHOLD 0.4 and SMALL_PERSON_THRESHOLD 0.6 for boxes under 1% of the frame, which matches app.md. The note also leaves out the small-box rule.
- **Scenario:** A person box at 0.42 is shown and counted, while the note beside it says only 0.45 and above are kept.
- **Fix (recommendation):** Build the note with `format!` from the constants (PERSON_THRESHOLD, SMALL_PERSON, SMALL_PERSON_THRESHOLD, FACE_THRESHOLD, TILED_FACE_THRESHOLD).
- **Verifier:** Confirmed. The face (0.6) and tiled (0.8) values in the note do match the constants.

**QLT-8 · An action's measure() can wait on a lowest-priority chore holding the frame's Claim through detection, contrary to quality_inputs' doc** — concurrency · CONFIRMED · found by U28, U18 (×2)
- **Where:** `crates/library/src/lib.rs:1245` (also `lib.rs:1244`; `crates/library/src/analysis.rs:249`, `analysis.rs:300-308`; `crates/library/src/subjects.rs:224`, `subjects.rs:309`, `subjects.rs:346`; `crates/library/src/presenter.rs:177`; `app/src-tauri/src/library_cmds.rs:1843`; `app/src-tauri/src/mcp.rs:820-821`, `mcp.rs:1089`)
- **What:** The doc says an action 'never waits ... for a chore holding them'. But `measure` takes `Claim::take` before it reads the record, and a chore holds the Claim across the decode and detection. So `rank_breakdown` and `frame_issues` block on any frame a chore is measuring, even when the stored record already has what they want. The holder runs at THREAD_PRIORITY_LOWEST, so this is a priority inversion. Magnitude is a hypothesis: about 0.35 s per collided frame, likely more under load.
- **Scenario:** An agent calls `rank_stack` right after a cold collection opens. For each stack frame the quality chore is mid-detection on, the normal-priority request waits for the chore's decode (~443 ms) plus detection (~350 ms), and longer while render or decode work starves the lowest-priority holder.
- **Fix (recommendation):** Read the record without the Claim first and return if it satisfies `want`. Claim only when a decode is needed, or release the Claim before detection. Correct the doc.
- **Verifier:** The doc mismatch is exact. No UI freeze, because the callers run off the window thread. Only frames in flight collide (about cores/2-1 at a time). The real loss is waiting on warm records plus the inversion under load.

**QLT-9 · Model files are searched up to the drive root (C:\models) and loaded without checking the known sha256** — security · CONFIRMED · found by U30, S13 (×2)
- **Where:** `crates/library/src/subjects.rs:192` (also `subjects.rs:201`, `subjects.rs:250-275`; `crates/vision/MODELS.md:9-14`)
- **What:** `models_dir` walks every ancestor of the exe and takes the first `models` folder that holds both filenames. On Windows a standard user can create `C:\models`. Each file's full sha256 is already computed for the model id, but it is never compared with the hashes in MODELS.md.
- **Scenario:** An install under `C:\Program Files\Storylight` with no models beside it walks up to `C:\`. Another local account plants both ONNX files in `C:\models`. Every user's analysis chore then loads them. At best that gives wrong detections, which feed rank and issues. At worst it exposes ONNX Runtime parser bugs (hypothesis).
- **Fix (recommendation):** Compare the full sha256 against a const table of the MODELS.md hashes and refuse a mismatch. Limit the search to the exe folder, the per-user app-data models folder and the repo-root dev path.
- **Verifier:** Confirmed. DECISIONS records the 'next to the exe or above it' search but not the planted-file risk, so this is not a deliberate decision. Code execution is a hypothesis, so MED rather than HIGH.

**QLT-10 · After an ANALYSIS_VERSION bump, sharpness comes back from the legacy sharpness cache instead of being measured again** — correctness · CONFIRMED · found by S07
- **Where:** `crates/library/src/analysis.rs:259` (also `analysis.rs:50`, `analysis.rs:168`, `analysis.rs:175`, `analysis.rs:434`)
- **What:** `read_record` drops a record from another version, leaving `m.sharp` as `None`. `measure` then fills it from `old_sharpness()`, the legacy `sharpness/*.txt` cache, so no decode happens for sharpness. The legacy number is then stored under the new version. That defeats the stated purpose of ANALYSIS_VERSION.
- **Scenario:** A future change to sharpness bumps the version to 2. Every frame that still has a legacy `.txt` file keeps the old number under v2 and is never re-measured. The test `a_record_from_another_version_is_measured_again` passes only because its frame has no `.txt`.
- **Fix (recommendation):** Read `old_sharpness` only while ANALYSIS_VERSION == 1, or delete the migration. Add a test with a legacy `.txt` plus a version bump.
- **Verifier:** Confirmed latent: nothing writes the `.txt` files any more, but existing ones are read. It fires only on the documented bump procedure, so it is a trap for the next bump.

**QLT-11 · Comment and DECISIONS say only the quality pass runs the detectors; four paths do** — docs-drift · CONFIRMED · found by S13
- **Where:** `crates/library/src/lib.rs:1243` (also `docs/DECISIONS-TO-REVIEW.md:848-852`; `lib.rs:1208`, `lib.rs:1229`; `crates/library/src/presenter.rs:177`; `app/src-tauri/src/mcp.rs:952`; `docs/app.md:460-462`)
- **What:** `quality_inputs` and DECISIONS 2026-08-30 say that only the quality pass detects and that actions never run the detectors. In fact detection also runs in `analyse_folder`, `image_stats_under`, the Analysis view and MCP `get_frame_analysis`. app.md mentions only chores.
- **Scenario:** A builder trusting the comment adds a `get_frame_analysis`-style call to an action path and gets the detector queueing described in QLT-3.
- **Fix (recommendation):** List every `subjects: true` caller in the comment, DECISIONS and app.md, or make actions read stored detections only (see QLT-3).
- **Verifier:** Confirmed: a recorded decision is contradicted by an action path. Misleading docs, MED.

**QLT-12 · Blown area measured on the embedded JPEG caps exposure and acceptability with a hard min, so highlights the raw can recover still score as failures** — correctness · CONFIRMED · found by S07

Tracked: REVIEWS-WANTED (Analysis view / blown area) and TODO #170. Details are in "Already tracked, still true" below.

**QLT-13 · A frame that can't be measured scores acceptability 4.0 (clean) and a neutral rank of 2.05, so it can win the trophy and the cover** — correctness · CONFIRMED · found by S07
- **Where:** `crates/library/src/lib.rs:1523` (also `lib.rs:1323-1324`, `lib.rs:1371`; `app/src-tauri/src/mcp.rs:900`, `mcp.rs:917`, `mcp.rs:1090`; `crates/library/src/presenter.rs:169`; `ui/library.js:1646`)
- **What:** When sharpness, blown area and subjects are all missing (for example an undecodable preview), `issues_of` returns no issues, which folds to a clean 4.0. `rank_parts` fills in neutral values that give a rank of 2.048, while a soft frame (best_region < 90) ranks at most 1.6. The Analysis view shows a dash for the same frame, so the two surfaces disagree.
- **Scenario:** A low-light burst of 5 frames: 4 are soft, and one is a truncated CR3 from a failed card copy. The drawer gives the trophy and the pile cover to the broken frame. MCP `get_frame_metrics` prints 'issues: none (clean 4.0)', and the `render_frames` gate lets it through.
- **Fix (recommendation):** Add an 'unmeasured' issue (or carry the undecodable state in FrameQuality) so its acceptability is None or 0. Rank unmeasured frames last in `rankFrames`, `paintTrophy` and `rank_stack`.
- **Verifier:** Traced and confirmed. Correction: the drawer figure does show the decode badge when the catalog knows the file is undecodable, but the trophy and cover still go to that frame.

**QLT-14 · The judged-face size bar is a share of the upright height, so the same face is judged in landscape and not in portrait** — correctness · CONFIRMED · found by U29
- **Where:** `crates/library/src/rubric/face.rs:154` (also `face.rs:153-155`; `crates/library/src/subjects.rs:82-83`; `crates/library/src/presenter.rs:756`)
- **What:** `MIN_FACE_HEIGHT = 0.04` is compared with the face's height as a fraction of the upright frame. That height is the long side in portrait and the short side in landscape, so on a 3:2 sensor the bar is 1.5x more pixels in portrait. Separately, faces are sorted by area but filtered by height. That second effect is rare, because YuNet boxes are near-square.
- **Scenario:** A 180 px-tall face on a 6000x4000 frame is 4.5% of the height in landscape, so it is judged. In portrait it is 3.0%, so it is 'not judged: too small'. Vertical group and environmental portraits lose their face issues and the exposure cap.
- **Fix (recommendation):** Use a pixel bar or a share of the short side. Re-check the Witchy calibration and add a portrait-shaped test.
- **Verifier:** Confirmed: on 6000x4000 the bar is 240 px in portrait against 160 px in landscape. DECISIONS records the 4% bar but nothing about orientation.

**QLT-15 · FrameTags::stored always stats the file and reads its analysis record, even for camera or develop tags** — perf · CONFIRMED · found by U18
- **Where:** `crates/library/src/tags.rs:79` (also `app/src-tauri/src/mcp.rs:563-565`, `mcp.rs:589-595`; `crates/library/src/analysis.rs:214-216`)
- **What:** `search_by_tag` and the frame listings call `FrameTags::stored` for every catalog row. Each call stats the photo and reads and parses its record, and reads a second file on a miss. This happens even when the wanted tag comes from the EXIF or stats data already in the row.
- **Scenario:** `search_by_tag('low-light')` over ~50k frames: an estimated 5-12 s warm, much more on a cold disk. Offline network shares pay an SMB timeout per stat.
- **Fix (recommendation):** Filter on camera and develop tags first, and read the record only for matches, or for every row when the wanted tag is a people tag. Better still, store the people tags in the catalog row.
- **Verifier:** Confirmed; it runs only from MCP tools. Caveat: `search_by_tag` prints co-occurring people tags for its matches, so the matches still need the record. docs/building-mcp-tools.md:69 is also stale.

**QLT-16 · +key cost per megapixel divides by the +gff window area and leaves out the key's margin, so the doc's '~32 s per 45 MP' is about 2x too high** — correctness · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/mask_trial.rs:822` (also `mask_trial.rs:349`, `mask_trial.rs:872`; `docs/design/masking-trial.md:194`)
- **What:** The megapixel figure is the +gff processed area, but +key pads by an extra `key_radius`, so it processes a much larger window. The +key ms/MP figure, and the 45 MP extrapolation built on it, are therefore inflated.
- **Scenario:** With the defaults, the code divides by 0.300 MP while +key processes 0.646 MP, a 2.15x overstatement. Corrected, the doc's 721 ms/MP and ~32 s per mask become ~335 ms/MP and ~15 s (estimated). That number feeds the on-hold masking decision (TODO #176).
- **Fix (recommendation):** Divide by the area actually processed, and re-derive the doc's +key row.
- **Verifier:** Confirmed: the operations are linear in area. The doc calls its timings an 'upper bound', which softens this, but the extrapolated figure is wrong as stated.

### LOW

**QLT-17 · The quality pass is still called "sharpness" everywhere (task kind, label, log, perf budget, button), though it measures blown area, tone and people too** — naming-drift · CONFIRMED · found by R04, S07, S13, R03, R05, R01 (×6)
- **Where:** `app/src-tauri/src/library_cmds.rs:1215` (also `library_cmds.rs:1214-1243`, `library_cmds.rs:1331-1333`; `crates/library/src/lib.rs:1239`, `lib.rs:1273-1282`, `lib.rs:1293`, `lib.rs:1494`; `ui/library.js:1476`, `ui/library.js:1533-1593`, `ui/library.js:2087`, `ui/library.js:2938`, `ui/library.js:2948`; `ARCHITECTURE.md:164`; `docs/async.md:286`)
- **What:** The doc for `library_quality` says it returns sharpness 0..4, but it returns FrameQuality {score, rank_score, issues}. The names still say sharpness:
  - the task (kind 'sharpness', label 'Sharpness <coll>')
  - the log ('sharpness pass') and its 40 ms/frame perf budget
  - the button ('Check sharpness' / 'Sharpness ✓')
  - `qualityScores`' comment ('0(useless)..4(sharp)')

  The pass also runs blown area, tone and the detectors, and drives trophies, order and covers. The button mostly just relabels itself, because the pass runs automatically after grouping.
- **Scenario:** The Tasks panel shows 'Sharpness Witchy…' for minutes while the work is mostly detection. The 40 ms budget likely warns on every first pass. A builder looking for where face detection is triggered won't search for 'sharpness'.
- **Fix (recommendation):** Rename everything to the quality or ranking pass:
  - task kind 'quality', with a label JW picks
  - `qualityScores` → `frameQuality`, `ensureQuality` → `ensureRanking`
  - the button to 'Rank frames' or similar

  Fix the doc comments and ARCHITECTURE.md:164. Budget first passes separately or drop the 40 ms number.
- **Verifier:** Naming drift confirmed in Rust, JS and docs. The 345 ms/frame figure was not verified.
- Also covers QLT-52.

**QLT-18 · The full-size decoded preview stays alive while waiting for the single detector pair** — resource · CONFIRMED · found by U28, S13 (×2)
- **Where:** `crates/library/src/analysis.rs:300` (also `analysis.rs:309-316`; `crates/library/src/subjects.rs:224`, `subjects.rs:309`, `subjects.rs:518-534`)
- **What:** The ~135 MB full preview stays alive while `subjects::measure` waits for the one detector pair. Chore workers pile up at the pair, each holding its preview.
- **Scenario:** With 7 chore workers on 16 cores, up to ~6 can wait at once, holding an estimated ~0.8-1 GB for the whole pass.
- **Fix (recommendation):** Split detection into prepare and detect, and drop the full preview before waiting. Note that `measure_face` crops the full preview after detection, so only the face crops can be kept, or that measure has to change.
- **Verifier:** The memory mechanism is confirmed. The suggested fix is wrong as first written, because `measure_face` needs the full RGB after detection.

**QLT-19 · Versioning is all-or-nothing and leaves blown_of out: a blown change leaves stale data, and any bump throws away the detections too** — data-safety · CONFIRMED · found by U28, S07 (×2)
- **Where:** `crates/library/src/analysis.rs:50` (also `analysis.rs:96`, `analysis.rs:168`; `crates/library/src/blown.rs:19`, `blown.rs:21`; `crates/library/src/lib.rs:1163`; `crates/library/src/subjects.rs:46`)
- **What:** The ANALYSIS_VERSION contract does not name `blown_of` or its thresholds, and blown is filled only when it is missing. So a change to the blown definition never re-measures stored values. In the other direction, any version mismatch discards the whole record, detections included.
- **Scenario:** (1) BLOWN_LUMA moves from 251 to 250, and one shoot mixes two definitions. (2) A sharpness-only bump re-detects every frame: roughly 620 s of CPU for Witchy's 1797 frames (estimated).
- **Fix (recommendation):** Name `blown_of` in the contract, or better, give each field its own small version.
- **Verifier:** Confirmed at :50-53, :291, :296 and :168.

**QLT-20 · Slow shutter speeds round to wrong fractions ('1/3 s' for 0.4 s, '1/1 s' for 0.8 s)** — correctness · CONFIRMED · found by U21
- **Where:** `crates/ingest/src/capture.rs:596` (also `capture.rs:161`, `capture.rs:322`, `capture.rs:590`)
- **What:** Every sub-second exposure is formatted as 1/round(d/n). So 2/5 and 3/10 become '1/3', 3/5 becomes '1/2', and 4/5 becomes '1/1'. The documented '0.5s' output can never happen. A 0/x exposure prints '0s' and is tagged long-exposure.
- **Scenario:** A 0.8 s tripod shot shows 'Shutter 1/1 s'.
- **Fix (recommendation):** Use 1/N only when n divides d (or d/n is within ~2% of an integer); otherwise print decimal seconds. Treat n == 0 as unknown.
- **Verifier:** Confirmed by working each case.

**QLT-21 · Each measured frame re-parses the raw header 2-3 extra times for orientation the catalog already stores** — perf · CONFIRMED · found by P03
- **Where:** `crates/ingest/src/lib.rs:442` (also `crates/library/src/subjects.rs:501`; `crates/ingest/src/lib.rs:563-574`; `crates/pipeline/src/lib.rs:1841`)
- **What:** `thumbnail_jpeg_from_rgb` and `subjects::measure` each re-open the file and parse its metadata for orientation, and `decode_raw` re-opens it too.
- **Scenario:** An estimated 8-25 s of CPU per 1300-frame cold measure, and ~5 ms per Develop open.
- **Fix (recommendation):** Pass the orientation in, from the catalog or from the first parse.
- **Verifier:** The parses are real and happen only on the decode path. The overhead is a few percent next to the decode, and the per-collection figure is unmeasured.

**QLT-22 · subjects_sheet doc promises face numbers printed under each tile; the sheet has no text** — docs-drift · CONFIRMED · found by U36
- **Where:** `crates/library/examples/subjects_sheet.rs:9` (also `subjects_sheet.rs:42`, `subjects_sheet.rs:61-74`)
- **What:** The numbers go only to stdout, and nothing draws text on the sheet. Frames with no detection are skipped silently. Each frame is also decoded twice.
- **Scenario:** JW opens sheet.jpg to judge the face measures and finds unlabelled tiles, with some frames missing.
- **Fix (recommendation):** Draw the numbers (sheet.rs already has an ab_glyph font) or fix the doc. Emit a tile or line for frames with no detections.
- **Verifier:** Confirmed: only circle and rect drawing are imported.

**QLT-23 · Record and thumbnail stamps keep whole seconds only** — correctness · CONFIRMED · found by U28
- **Where:** `crates/library/src/analysis.rs:145` (also `analysis.rs:285`; `crates/ingest/src/lib.rs:662`)
- **What:** The cache stamp is mtime in whole seconds plus file size. A same-second, same-length rewrite therefore keeps the stale record and thumbnail.
- **Scenario:** An external batch script re-encodes a JPEG in place twice within a second at a fixed size.
- **Fix (recommendation):** Use nanosecond mtime in both keys, alongside a planned re-measure or with a fallback that still reads the seconds key.
- **Verifier:** The mechanism is confirmed but only an unusual external rewrite triggers it.

**QLT-24 · The undecodable mark is keyed only on the file's stamp, so a decoder upgrade never retries** — correctness · CONFIRMED · found by U28
- **Where:** `crates/library/src/analysis.rs:285` (also `analysis.rs:50-53`, `analysis.rs:68-71`, `analysis.rs:272`; `crates/library/src/lib.rs:971`)
- **What:** `undecodable` is set whenever `guarded_decode` returns `None`, and is retried only when the file changes. A rawler or `looks_like_raw` improvement, or the cache being written by a different build, never clears it. All measurements stay blocked, and the rank falls back to neutral values.
- **Scenario:** HEIF/PQ CR3s shot before support landed stay unmeasured after the update. Likewise, a branch with a decode regression marks frames undecodable in the shared cache, and main then never measures them.
- **Fix (recommendation):** Store the decoder or build id that failed (as `subjects_failed` does with the models id), and treat a mismatch as undecided.
- **Verifier:** Confirmed: the flag is a bare bool and the record key holds only path+mtime+size. The HDR-PQ example and the cross-build scenario were not verified.
- Also covers QLT-73.

**QLT-25 · The Want and module docs say a decode measures everything, but blown and subjects are measured only when asked; Want::blown is now dead configuration** — docs-drift · CONFIRMED · found by U28
- **Where:** `crates/library/src/analysis.rs:31` (also `analysis.rs:6-8`, `analysis.rs:241-243`, `analysis.rs:296`; `crates/library/src/lib.rs:1208`, `lib.rs:1229`, `lib.rs:1247`; `crates/library/src/presenter.rs:177`)
- **What:** The summary docs say a decode measures everything, but blown runs only when `want.blown` and detection only when needed. Every production caller sets `blown: true`; only the tests pass false.
- **Scenario:** A new caller with `Want { sharp: true, .. }` skips blown, and the next chore decodes the CR3 again (~884 ms).
- **Fix (recommendation):** Always run `blown_of` on a decode and remove `Want::blown`, or correct both docs.
- **Verifier:** Confirmed. The field-level docs are correct; only the summary lines contradict them.

**QLT-26 · Analysis cache is never swept; old-spelling records are copied, not moved** — resource · CONFIRMED · found by U28
- **Where:** `crates/library/src/analysis.rs:325` (also `analysis.rs:18-19`, `analysis.rs:250-256`; `crates/ingest/src/lib.rs:613`)
- **What:** The old-key record is never removed after being re-written under the new key, and nothing sweeps the analysis directory. The thumbnail cache has a sweep; this cache does not.
- **Scenario:** Duplicates and orphans from moves and edits accumulate slowly over years.
- **Fix (recommendation):** Delete the old file after a successful move, and add a capped sweep next to `thumb_cache_sweep`.
- **Verifier:** Confirmed. The doc's 'moved' (and DECISIONS:841) overstates it. Growth is slow.

**QLT-27 · 'Must match exactly' sharpness equivalence is tested only on a JPEG; the raw branch, which uses two different `image` crate versions, runs only in an ignored env-gated test** — test-gap · CONFIRMED · found by X08
- **Where:** `crates/library/src/analysis.rs:370` (also `analysis.rs:388`; `crates/library/src/lib.rs:982`, `lib.rs:1013`, `lib.rs:1170`)
- **What:** The always-run equivalence test feeds only a JPEG. The raw path (image 0.24 `to_luma8` against image 0.25 `grayscale`) is covered only by an `#[ignore]` test that needs `STORYLIGHT_TEST_RAW`.
- **Scenario:** The finding feared a one-level luma difference that would move frames near a bucket edge.
- **Fix (recommendation):** Add a default-run raw fixture, or convert both paths through the same function. Run the ignored test once on a real CR3 and record the result.
- **Verifier:** The coverage gap is real, but the hypothesised wrong number is refuted. Both crate versions share the same integer `rgb_to_luma`, so Rgb8 input gives identical bytes. A difference could appear only if rawler ever returned non-Rgb8.

**QLT-28 · Stale comments on what quality covers: 'sharpness is only the first issue', 'v1 uses only signals that need no model'** — docs-drift · CONFIRMED · found by U18
- **Where:** `crates/library/src/lib.rs:1302` (also `lib.rs:1250-1253`, `lib.rs:1415`; `docs/architecture/library.md:76`, `library.md:82-84`)
- **What:** The comments say faces wait on the model runtime and that exposure issues come 'later'. In fact the rank already uses `subject_light_score`, and `issues_of` already emits blown, subject-blown and six face-* issues.
- **Scenario:** A reader concludes that the rank ignores people.
- **Fix (recommendation):** Rewrite the comments and library.md's Quality paragraph to list today's issues and rank inputs.
- **Verifier:** Confirmed against `rank_parts` and `issues_of`.

**QLT-29 · The weakest-link acceptability fold is duplicated in four places, and callers measure each frame twice** — refactor · CONFIRMED · found by U18
- **Where:** `crates/library/src/lib.rs:1523` (also `app/src-tauri/src/mcp.rs:820-824`, `mcp.rs:898-899`, `mcp.rs:1089-1090`)
- **What:** The fold `fold(4.0, f32::min)` is repeated in mcp.rs, although library.md says it 'stays in lib.rs'. Callers also pair `rank_breakdown` with `frame_issues`, which runs `measure` twice per frame.
- **Scenario:** A change to the aggregation has to be made in several places. `rank_stack` on 20 warm frames does 40 record reads.
- **Fix (recommendation):** Add one `frame_quality(path)` that does a single measure and returns the issues, score, rank and parts, and use it everywhere.
- **Verifier:** Confirmed, with a fifth copy at presenter.rs:932. The cost is small.

**QLT-30 · Pool placement in docs is wrong, and the EXIF chore runs on the grouping scan's index_pool** — sequencing · CONFIRMED · found by S08
- **Where:** `crates/library/src/lib.rs:582` (also `lib.rs:332-338`, `lib.rs:559-563`; `docs/async.md:127-134`; `app/src-tauri/src/library_cmds.rs:1255-1257`, `library_cmds.rs:1316-1318`)
- **What:** `read_exif_under` (a Chore) and `load_captures` install on `index_pool`, the pool `chore_pool` exists to keep free. The docs also place each pass wrongly: async.md puts sharpness on `index_pool`, and library_cmds puts stats on 'the below-normal index pool'. Both actually run on `chore_pool`.
- **Scenario:** An EXIF pass over 1300 frames can hold another collection's grouping scan at 0/N for an estimated 0.5-2.5 s.
- **Fix (recommendation):** Move `read_exif_under` to `chore_pool` (with `wait_for_scans`) or document why it stays, and fix the docs.
- **Verifier:** Confirmed; the millisecond magnitude is estimated.

**QLT-31 · Analysis `Row.grade` holds the 0-4 number, but the README glossary says the number is the score and the letter is the grade** — naming-drift · CONFIRMED · found by R03
- **Where:** `crates/library/src/presenter.rs:107` (also `ui/analysis.js:99`; `ui/main.js:202`; `README.md:114`; `docs/app.md:393`)
- **What:** `Row.grade: Option<f32>` is the numeric score, and it appears in the MCP JSON too. Meanwhile `metrics::Score::grade` returns the letter.
- **Scenario:** A builder adding a letter column finds a float under 'grade' and either mislabels it or adds a clashing field.
- **Fix (recommendation):** Rename it to `score`, with a serde alias for one release if the MCP shape matters.
- **Verifier:** Confirmed; no DECISIONS entry chooses 'grade' for the number.

**QLT-32 · Report status and detector text misstate why values are missing** — ux · CONFIRMED · found by U19
- **Where:** `crates/library/src/presenter.rs:225` (also `presenter.rs:651-652`; `crates/library/src/analysis.rs:247`, `analysis.rs:306`; `app/src-tauri/src/main.rs:1425`)
- **What:** Three wrong or missing messages:
  1. Any catalog `decode_error`, including one from a thumbnail of a locked file, produces 'nothing could be measured', even when the measurements succeeded.
  2. After a subjects run, the (None, Ok) case means the detection failed or the file is missing, not 'not measured yet'.
  3. A missing file gets no status at all.
- **Scenario:** Lightroom holds a CR3 open while its thumbnail is requested. Later Analysis shows real values under a 'nothing could be measured' banner. Or the card is unplugged, and Analysis shows all dashes plus 'not measured yet'.
- **Fix (recommendation):** Derive the status from the record: decode_error only when nothing was measured, 'file not found' when the stamp fails, and 'detection failed' when `subjects_failed` matches.
- **Verifier:** Confirmed all three. The sticky `decode_error` on a locked file also blocks the thumbnail for good (main.rs:1406); that is outside this finding.

**QLT-33 · `graded` stamps the rubric's own unit on every value, so the rubric unit check can never refuse a presenter row** — refactor · CONFIRMED · found by U19
- **Where:** `crates/library/src/presenter.rs:350` (also `crates/library/src/rubric/mod.rs:15`; `presenter.rs:480`)
- **What:** `graded` builds `Quantity::new(value, rubric.unit())`, so the presenter, which is the rubric guard's main client, can never fail the guard. Only the Tone exposure row states its units.
- **Scenario:** A future row passes a 0..100 percentage into a FrameFraction rubric and silently grades an F.
- **Fix (recommendation):** Make `graded` take a Quantity, so each call site states its unit.
- **Verifier:** Confirmed; maintainability only.

**QLT-34 · Colour cast row and the 512 px notes read the analysis record's stats, but the Tags section and search read the catalog's** — correctness · CONFIRMED · found by U19
- **Where:** `crates/library/src/presenter.rs:590` (also `presenter.rs:165`, `presenter.rs:386`, `presenter.rs:394`; `docs/app.md:414`)
- **What:** The Colour cast row derives its tags from the analysis record, while the Tags section and search use the catalog copy. The two can disagree until the stats chore writes the row. The no-repeat test checks only names.
- **Scenario:** Colour shows 'warm' while Tags shows a dash, and `search_by_tag warm-cast` misses the frame.
- **Fix (recommendation):** Derive the cast from the same input as the tags, or label which source it comes from, and extend the test to compare values.
- **Verifier:** Confirmed.

**QLT-35 · PersonSection hard-codes the first person as '(judged)' instead of asking rubric::subject::judged** — naming-drift · CONFIRMED · found by U19
- **Where:** `crates/library/src/presenter.rs:696` (also `crates/library/src/rubric/subject.rs:64`; `presenter.rs:741`)
- **What:** PersonSection labels index 0 as judged, while FaceSection asks `face::judged`.
- **Scenario:** If `subject::judged` changes, the report will label the wrong box as judged.
- **Fix (recommendation):** Use `subject::judged` with `ptr::eq`, as FaceSection does.
- **Verifier:** Correct today; the risk is drift only.

**QLT-37 · The Unit guard can't tell the face's sharpness from the frame's, and unit docs and names have drifted** — naming-drift · CONFIRMED · found by U29
- **Where:** `crates/library/src/rubric/mod.rs:73` (also `mod.rs:3-4`, `mod.rs:76`, `mod.rs:96-98`; `crates/library/src/rubric/face.rs:141`; `crates/library/src/rubric/sharpness.rs:17`; `crates/library/src/subjects.rs:629`)
- **What:** Three drifts:
  - `LaplacianVariance` covers both the frame's best-tile VoL and the face crop's VoL, which sit on very different scales.
  - `MeanBrightness` is documented as 'of the frame' but is also used for the face.
  - `Quantity::fraction` builds only FrameFraction, and the module doc omits `subjects`.
- **Scenario:** Passing a face VoL of 79 into SharpnessBuckets compiles and grades 0 instead of an A.
- **Fix (recommendation):** Split the unit, neutralise the MeanBrightness doc, rename the constructor to `frame_fraction`, and add `subjects` to the doc.
- **Verifier:** Confirmed; no cross-use exists today, so the risk is latent.

**QLT-36 · blown.rs module doc: its log-scale example and 'good ends sit above' claim don't match the constants** — docs-drift · CONFIRMED · found by U29
- **Where:** `crates/library/src/rubric/blown.rs:6` (also `blown.rs:12-14`)
- **What:** The doc's '0.2% vs 2%' example falls outside the log ramp, which covers 0.25%-2.5% only. The 'sit above' wording for the share end is doubtful.
- **Scenario:** Going from 0.2% to 0.4% costs 0.82 of a grade; going from 2% to 4% costs 0.39. Those are not 'about as much worse', so a tuner would misjudge the curve's ends.
- **Fix (recommendation):** Use an in-range example and reword the share end.
- **Verifier:** The first mismatch is confirmed. The second depends on how the parenthetical is read.

**QLT-38 · Shared rubric helpers duplicated: `falling`, the log ramp, and 'the worse of two scores'** — refactor · CONFIRMED · found by U29
- **Where:** `crates/library/src/rubric/subject.rs:17` (also `crates/library/src/rubric/blown.rs:23-27`, `blown.rs:69`; `crates/library/src/rubric/sharpness.rs:50-54`; `crates/library/src/rubric/face.rs:143-147`, `face.rs:171`, `face.rs:175-181`; `subject.rs:76`; `crates/library/src/lib.rs:1284-1296`, `lib.rs:1425`)
- **What:** Duplicated helpers:
  - `falling` is written twice.
  - The log ramp is written twice.
  - The min of two Scores is hand-written five times.
  - `sharpness_score` is a one-line wrapper that restates the module doc.
- **Scenario:** A fix to `falling` in blown.rs leaves the person-level blown grade on the old curve.
- **Fix (recommendation):** Put `falling`, `log_rising` and `Score::min` in rubric/mod.rs. Drop the wrapper's duplicated doc.
- **Verifier:** Confirmed.

**QLT-39 · Tone and sharpness thresholds are unnamed literals, and the Analysis text repeats them as prose** — style · CONFIRMED · found by U29
- **Where:** `crates/library/src/rubric/tone.rs:38` (also `tone.rs:39-47`, `tone.rs:64`, `tone.rs:81`; `crates/library/src/rubric/sharpness.rs:20-29`; `crates/library/src/presenter.rs:497-529`, `presenter.rs:766`)
- **What:** Tone and SharpnessBuckets inline their thresholds without names or reasons, and the presenter notes restate them as literal text. The face-height note hard-codes values that already exist as constants.
- **Scenario:** A Contrast retune changes every grade while the tooltip keeps the old numbers.
- **Fix (recommendation):** Name the constants with their reasons, and build the notes with `format!`.
- **Verifier:** Confirmed. A retune would fail tone.rs's pinned tests, but those would simply be updated and the prose would still be left stale.

**QLT-40 · Equivalence tests copy 'the function this replaced' and freeze the rubric formulas** — comment-rule · CONFIRMED · found by U29
- **Where:** `crates/library/src/rubric/tone.rs:95` (also `tone.rs:98-166`; `crates/library/src/rubric/sharpness.rs:61-87`, `sharpness.rs:94-123`; `app/src-tauri/src/mcp.rs:1844-1888`)
- **What:** The tests keep copies of removed functions (`old_tone_of`, `old_exposure`, `old_sharpness_score` and others) with 'this replaced' comments. One of them names a function that no longer exists. Together they pin each rubric bit for bit to its pre-refactor formula.
- **Scenario:** JW retunes Exposure. The 'identical to the old' tests fail, the builder edits the 'old' copy, and from then on the test names are false.
- **Fix (recommendation):** Replace the copies with golden-value tests of current behaviour, or delete them, and remove the history wording.
- **Verifier:** Confirmed; maintainability only.

**QLT-42 · Detectors::with strands queued callers when a reopen after a panic fails** — concurrency · CONFIRMED · found by S13
- **Where:** `crates/library/src/subjects.rs:327` (also `subjects.rs:28-29`, `subjects.rs:233-237`; `crates/library/src/analysis.rs:186-200`)
- **What:** When `open_pair` fails and the count drops back to 0, the function returns without `notify_all`. Callers already waiting then sleep until some later open succeeds, which may be never. Each stranded chore thread holds a Claim. The struct docs ('opened once per process') are also wrong after a panic.
- **Scenario:** With max=1, A panics and wakes B. B's reopen fails, and C is never woken. C holds frame X's Claim, so Analysis on X hangs.
- **Fix (recommendation):** Call `notify_all` on the failure path and update the docs.
- **Verifier:** Traced with max=1. It needs a panic followed by a failed open, which is rare.

**QLT-43 · Lost wakeup in Detectors::with when a pair open fails while another pair was returned** — concurrency · CONFIRMED · found by U30
- **Where:** `crates/library/src/subjects.rs:329`
- **What:** After a failed open, the code waits without first checking for a pair returned while the lock was dropped. That notify was already lost, so the thread can sleep forever. It also retries the failed open on every wake.
- **Scenario:** With `STORYLIGHT_VISION_SESSIONS=2`: B's open fails while A returns pair 1. B waits, no more frames arrive, and B never wakes.
- **Fix (recommendation):** `continue` to the top of the loop to pop a free pair first, and remember the failure.
- **Verifier:** Confirmed; reachable only with sessions set to 2 or more.

**QLT-44 · The detectors' id requires opening a full session pair, which then stays resident for the life of the process** — resource · CONFIRMED · found by U30
- **Where:** `crates/library/src/subjects.rs:270` (also `subjects.rs:268`; `crates/library/src/analysis.rs:270`; `crates/library/src/presenter.rs:179`)
- **What:** `availability()` is called before the code knows whether detection is needed. The first call hashes ~81 MB and opens both sessions, which are never closed, even when only the id string was needed.
- **Scenario:** In a fully measured catalog, the first `measure` still pays ~420 ms to open the pair and keeps an estimated 100-300 MB resident until exit.
- **Fix (recommendation):** Build the id from cached hashes, open sessions lazily inside `with()`, and drop idle pairs.
- **Verifier:** Confirmed: the open happens once per process, so the cost is memory plus a single open.

**QLT-45 · Detector open and run errors are dropped; the frame is marked failed with no reason kept** — error-handling · CONFIRMED · found by U30
- **Where:** `crates/library/src/subjects.rs:535` (also `subjects.rs:321`; `crates/library/src/analysis.rs:306`)
- **What:** The `open_pair` error and the `detect()` error are both discarded. Nothing logs or stores the reason, so a systematic failure leaves nothing to debug from.
- **Scenario:** A re-exported RT-DETR without a `logits` output: every frame fails silently, and Analysis shows no people section with no reason.
- **Fix (recommendation):** Store the reason with the failed id, or log it once per id, and show it in Analysis.
- **Verifier:** Confirmed.

**QLT-46 · The downscale's linear-brightness map is built for every frame, including frames with no faces** — perf · CONFIRMED · found by U30
- **Where:** `crates/library/src/subjects.rs:557` (also `subjects.rs:476`)
- **What:** `Lin::of(&small)` runs about 1.1 M `powf` calls and allocates a 4.4 MB Vec on every frame, but only face measurement uses it.
- **Scenario:** An estimated 10-25 ms of CPU per face-less frame.
- **Fix (recommendation):** Build it only when there are faces, and use a 256-entry LUT.
- **Verifier:** Confirmed. Its share of the 27 ms stage is unverified, and it runs on a lowest-priority thread.

**QLT-47 · 'Linear brightness' face measures linearise gamma-domain luma, not luminance** — correctness · CONFIRMED · found by U30
- **Where:** `crates/library/src/subjects.rs:609` (also `subjects.rs:137`, `subjects.rs:657`)
- **What:** The code computes `linear(luma8(p))`, which decodes gamma-domain luma, rather than the luminance of linearised RGB. The error grows with saturation.
- **Scenario:** Foliage reads ~0.19 stop dark, and pure red 2.5 stops. The thresholds were fitted on this measure, so results are consistent today.
- **Fix (recommendation):** Linearise each channel through a LUT and re-check the thresholds, or say 'linearised luma' in the docs.
- **Verifier:** Confirmed (foliage example ~0.17-0.19 stop). The real issue is the doc wording.

**QLT-48 · tags_of gives 'no-people' and 'face' together when RT-DETR finds nobody but YuNet finds a face** — correctness · CONFIRMED · found by U30
- **Where:** `crates/library/src/subjects.rs:727` (also `crates/library/src/tags.rs:69`)
- **What:** 'no-people' is decided from the person boxes alone, and 'face' is added independently.
- **Scenario:** A close portrait whose person box scores 0.35 is tagged ['no-people', 'face'].
- **Fix (recommendation):** Emit 'no-people' only when both persons and faces are empty.
- **Verifier:** Confirmed; no test covers this case.

**QLT-49 · The quality pass re-reads every frame's analysis record and re-ranks on every collection visit** — perf · CONFIRMED · found by P06
- **Where:** `ui/library.js:893` (also `crates/library/src/lib.rs:1246-1248`, `lib.rs:1500-1531`; `app/src-tauri/src/library_cmds.rs:1218-1250`)
- **What:** Every visit resets `qualityScores` and re-runs `library_quality`. That reads every record and always publishes `quality/ranked`, which rebuilds every card.
- **Scenario:** Re-entering a measured 4000-frame collection costs an estimated 0.3-1 s of IO plus a repaint.
- **Fix (recommendation):** Memoize per folder until a new measurement or file arrives, and publish only on change.
- **Verifier:** Confirmed; the IO figure is unmeasured.

**QLT-50 · Stepping the Analysis view decodes each frame's 45 MP preview a second time, for its 1024 px photo** — perf · CONFIRMED · found by X07
- **Where:** `ui/analysis.js:173` (also `ui/analysis.js:24`; `crates/library/src/analysis.rs:309-315`)
- **What:** The 1024 px thumbnail key is never pre-warmed, because `measure` stores only the 320 px one. Each new frame therefore needs a full decode just to show the photo, and an unmeasured frame is decoded twice at once.
- **Scenario:** An estimated ~300-450 ms per step, with two concurrent decodes on unmeasured frames.
- **Fix (recommendation):** Have `measure` also store the 1024 px thumbnail, or show the 320 px one first and swap.
- **Verifier:** Confirmed. The memory estimate in the finding looks high (~135 MB plus buffers per decode).

**QLT-51 · Analysis arrow keys stop working after the 'Show people and faces' checkbox is clicked, and ignore the keymap** — ux · CONFIRMED · found by U33
- **Where:** `ui/analysis.js:218` (also `ui/library.js:193-194`, `ui/library.js:3248-3251`)
- **What:** The key handler skips any `input`, so a focused checkbox swallows the arrows. Develop and Analysis also hard-code the arrow keys and ignore the `KEYMAP.next` / `KEYMAP.prev` bindings.
- **Scenario:** The user ticks the checkbox, presses ArrowRight, and nothing happens. A rebound 'n' does not work in Develop or Analysis.
- **Fix (recommendation):** Skip only text-entry targets, and match on `KEYMAP`.
- **Verifier:** Confirmed. In Develop the range-slider skip is arguably intended.

**QLT-53 · "Check sharpness" button state is lost on re-render; after the pass it still reads "Check sharpness"** — ux · CONFIRMED · found by U07
- **Where:** `ui/library.js:1564` (also `ui/library.js:851`, `ui/library.js:865`, `ui/library.js:1533-1537`, `ui/library.js:1586-1591`)
- **What:** `ensureQuality` captures the button before `renderCollectionLive` replaces it, so its updates go to a detached node.
- **Scenario:** During the pass the visible button is enabled and clicking it does nothing. Afterwards it still says 'Check sharpness'.
- **Fix (recommendation):** Look the button up again in `finally`, and render the in-progress state from `qualityRunning`.
- **Verifier:** Confirmed.

**QLT-54 · The drawer and MCP rank_stack can pick different winners on tied rank scores** — correctness · CONFIRMED · found by S07
- **Where:** `ui/library.js:1636` (also `ui/library.js:1652`; `app/src-tauri/src/mcp.rs:830`; `docs/design/best-of-stack.md:152`)
- **What:** The UI breaks ties by capture order, while the spec and `rank_stack` use sharpness, then filename.
- **Scenario:** For duplicate frames, the drawer crowns a different #1 row than the one MCP lists first.
- **Fix (recommendation):** Use one comparator, ideally rank order computed in Rust.
- **Verifier:** Confirmed, but milder than stated: on an exact tie, `rank_stack` marks the frames '[tied for top]' with no '[winner]'.

**QLT-55 · FrameTags::of_kind matches on a string id with a silent fallthrough to people** — refactor · CONFIRMED · found by U18
- **Where:** `crates/library/src/tags.rs:84` (also `tags.rs:27-32`, `tags.rs:53`)
- **What:** Any kind id other than camera or develop returns the people tags.
- **Scenario:** Adding a 'quality' kind compiles and lists people tags under it.
- **Fix (recommendation):** Make the kind an enum so the match is exhaustive.
- **Verifier:** Confirmed; maintainability only.

**QLT-56 · Two definitions of 'clipped highlight' in one crate (tone >= 250 vs stats/blown >= 251), and tone.rs claims to own it** — naming-drift · CONFIRMED · found by U18
- **Where:** `crates/library/src/tone.rs:59` (also `tone.rs:7-8`; `crates/library/src/lib.rs:1071-1076`; `docs/DECISIONS-TO-REVIEW.md:466`)
- **What:** Tone counts clipping from bin 250, while stats and blown use luma ≥ 251. No reason for the difference is recorded.
- **Scenario:** Analysis can show 'hi clip 4%' next to 'blown 0%'.
- **Fix (recommendation):** Name the thresholds in one place with their reason, or align tone to 251.
- **Verifier:** Confirmed. The two passes also read different images, so their values would differ anyway.

**QLT-57 · Shared helpers duplicated across both trial examples and the crate** — refactor · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/mask_trial.rs:326` (also `mask_trial.rs:112`, `mask_trial.rs:308`, `mask_trial.rs:374-390`, `mask_trial.rs:440`, `mask_trial.rs:607`, `mask_trial.rs:621-628`; `crates/vision/examples/person_trial.rs:154-172`, `person_trial.rs:233-244`, `person_trial.rs:277`, `person_trial.rs:294-301`; `crates/vision/src/refine.rs:55`, `refine.rs:261-270`)
- **What:** `sample_window` is a third copy of the bilinear sampler. The font, JPEG, fit, stats, list-parser and label helpers are each written twice.
- **Scenario:** A fix to `resize_bilinear` would not reach `sample_window`. The JPEG qualities already differ (90 vs 88).
- **Fix (recommendation):** Add `Want::label()` and a shared sampler, plus an `examples/common` module.
- **Verifier:** Confirmed. `ms_since` is `pub(crate)`, so the examples cannot call it today.

**QLT-59 · Group indices hard-coded in mask_trial instead of read from ade20k::GROUPS** — style · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/mask_trial.rs:518` (also `mask_trial.rs:46`, `mask_trial.rs:811`)
- **What:** The group indices repeat the order of GROUPS with nothing tying them together.
- **Scenario:** Reordering GROUPS silently mislabels windows.
- **Fix (recommendation):** Export named indices from ade20k.rs.
- **Verifier:** Confirmed.

**QLT-60 · mask_trial decodes and shrinks every frame once per provider, despite 'decodes ... once'** — perf · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/mask_trial.rs:652` (also `mask_trial.rs:3-5`, `mask_trial.rs:658`, `mask_trial.rs:667`)
- **What:** The provider loop wraps the frame loop, so each provider repeats the decode and the shrink.
- **Scenario:** About 23 s of repeated work per extra provider on the 31-frame list (estimated from the doc's medians).
- **Fix (recommendation):** Swap the loops, or fix the header comment.
- **Verifier:** Confirmed. Correction: peak memory is not doubled, because each frame's buffer is dropped before the next pass.

**QLT-61 · mask_trial's only warm-up sits inside the bench, so `--bench 0` or an undecodable first frame gives cold first-frame timings** — correctness · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/mask_trial.rs:679` (also `mask_trial.rs:658-663`; `docs/design/masking-trial.md:164`)
- **What:** The warm-up runs only when frame 0 decodes and bench > 0. Otherwise there is no warm-up and no note in the summary.
- **Scenario:** With `--bench 0`, the first frame's timings include DirectML compilation.
- **Fix (recommendation):** Warm up on the first frame that decodes, separately from the bench, and log when the bench is skipped.
- **Verifier:** Confirmed; an edge case under the default settings.

**QLT-62 · Per-frame-loop timings are not 'after ~0.5 s of CPU decoding' for any detector except the first** — docs-drift · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/person_trial.rs:322` (also `person_trial.rs:143-151`, `person_trial.rs:375-376`; `docs/design/person-detection-trial.md:148`, `person-detection-trial.md:183-186`)
- **What:** Only the first set's yunet640 runs straight after the decode. RT-DETR on DirectML runs after about 500 ms of YuNet work, so the explanation of the loop timing does not describe what was measured.
- **Scenario:** The 160 ms loop figure behind recommendation 4 measures a different idle pattern from the one described. Hypothesis: the conclusion probably still holds.
- **Fix (recommendation):** Describe the real order, or time each detector straight after the decode.
- **Verifier:** Confirmed. The doc already calls the explanation 'not proven'.

**QLT-63 · person_trial aborts the whole run on any single detector or bench-decode error, losing every CSV** — error-handling · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/person_trial.rs:376` (also `person_trial.rs:328`, `person_trial.rs:334`, `person_trial.rs:450-452`)
- **What:** A `?` on a per-frame detector error exits the program, and every CSV is written only at the end.
- **Scenario:** A DirectML 'device removed' error on frame 40 of 55 loses all results.
- **Fix (recommendation):** Record errors per frame, as mask_trial does, and skip the bench when the first frame does not decode.
- **Verifier:** Confirmed; experiment tool only.

**QLT-65 · Two Triangle resizes of the same 1280 px downscale on every analysed frame (RT-DETR stretch and YuNet letterbox)** — perf · CONFIRMED · found by U31
- **Where:** `crates/vision/src/geom.rs:109` (also `geom.rs:128`; `crates/vision/src/rtdetr.rs:68`; `crates/vision/src/yunet.rs:100`; `crates/library/src/subjects.rs:521`)
- **What:** The image is resized separately for RT-DETR and for YuNet. The YuNet resize is close to a 2:1 halving, which a box average does much more cheaply.
- **Scenario:** An estimated ~6 ms per frame saved, ~11 s over 1797 frames. That is small next to RT-DETR's ~205 ms run.
- **Fix (recommendation):** Box-average when the scale is an integer reciprocal, or pass YuNet a precomputed half-size image.
- **Verifier:** Confirmed. The halving is exact in x only (853 rows becomes 427), so the odd row needs care.

**QLT-67 · Two tile-layout helpers in one crate, and tile::grid takes only a square tile, so its one caller has to work around it** — refactor · CONFIRMED · found by U31
- **Where:** `crates/vision/src/tile.rs:36` (also `tile.rs:25`; `crates/vision/src/yunet.rs:215`; `crates/vision/examples/mask_trial.rs:261`)
- **What:** `yunet::tile_origins` and `tile::starts` both answer the same tiling question with different spacing. `grid` takes only a square tile, so mask_trial works around it.
- **Scenario:** A fix to one helper does not reach the other.
- **Fix (recommendation):** Make `starts` public or give `grid` a (w, h) signature, and delete `tile_origins`.
- **Verifier:** Confirmed; maintainability only.

**QLT-68 · detect_tiles always builds a square self.size canvas, while detect honours a fixed non-square model input** — correctness · CONFIRMED · found by U31
- **Where:** `crates/vision/src/yunet.rs:153` (also `yunet.rs:85`, `yunet.rs:92`, `yunet.rs:149`)
- **What:** For a fixed-input model, `detect_tiles` builds a square canvas regardless of the model's shape.
- **Scenario:** With a 640x480 export, every tiled pass fails in ORT, and those frames end up with `subjects_failed`.
- **Fix (recommendation):** Take the tile size from the model's fixed (w, h).
- **Verifier:** Confirmed; only a hypothetical non-square export triggers it.

**QLT-69 · YuNet landmarks are not clamped to the image while the box is, so stored landmark fractions can fall outside 0..1** — correctness · CONFIRMED · found by U31
- **Where:** `crates/vision/src/yunet.rs:207` (also `crates/library/src/subjects.rs:25`, `subjects.rs:565`; `ui/analysis.js:60`)
- **What:** Landmarks are not clamped, although the stored format is documented as 0..1.
- **Scenario:** For a face cut by the frame edge, an eye is stored at -0.01 and drawn outside the photo. `measure_face` clamps, so it is safe today.
- **Fix (recommendation):** Clamp the landmarks, or change the doc.
- **Verifier:** Confirmed; how often this happens on real frames is unmeasured.

**QLT-70 · YuNet decode bounds-checks only cls/obj; bbox and kps slices can panic, and the pair is then reopened and panics again on every frame** — error-handling · CONFIRMED · found by U31
- **Where:** `crates/vision/src/yunet.rs:52` (also `yunet.rs:57`; `crates/vision/src/yolo.rs:32`, `yolo.rs:35`; `crates/library/src/subjects.rs:337`)
- **What:** Output lengths are not checked before slicing, so a model with a different layout panics instead of returning an error.
- **Scenario:** A re-exported YuNet causes a panic, a pair reopen (~0.1-0.65 s) and a failed frame, on every frame.
- **Fix (recommendation):** Check the output lengths up front and return an error.
- **Verifier:** Confirmed. It needs a non-standard model, which is reachable because `models_dir` does not check hashes (QLT-9).

**QLT-71 · The analysis record is rewritten by whichever build reaches a frame, which drops newer fields and ping-pongs subject detection between builds** — perf · CONFIRMED · found by P-C1
- **Where:** `crates/library/src/analysis.rs:325` (also `analysis.rs:62-108`, `analysis.rs:135-140`, `analysis.rs:167-169`, `analysis.rs:237-239`, `analysis.rs:270-271`; `crates/library/src/subjects.rs:271-275`)
- **What:** All builds share one analysis directory. `Measured` has no catch-all, so serde drops fields a build doesn't know. The models id includes RULES_VERSION, so builds with different ids each redo the other's detection.
- **Scenario:** This is live today: the snapshot has RULES_VERSION 1 and main has 2, and main also adds `raw_blown` and `stats.v`. Alternating exes re-decodes and re-detects every frame, roughly 15-30+ min of chore CPU per 2000-frame switch (estimated).
- **Fix (recommendation):** Add `#[serde(flatten)]` to keep unknown fields. Keep subjects per models id. Use per-worktree cache dirs for dev builds.
- **Verifier:** Confirmed. LOW because it only hits JW's multi-worktree workflow, and the CPU is background chore time.

**QLT-72 · The thumbnail, signature and catalog stats caches carry no generator version, so each build trusts the others' output** — correctness · CONFIRMED · found by P-C1
- **Where:** `crates/ingest/src/lib.rs:657` (also `crates/library/src/lib.rs:259-276`; `crates/library/src/analysis.rs:265`, `analysis.rs:309-322`; `app/src-tauri/src/library_cmds.rs:1339`)
- **What:** None of these cache keys records which code version produced them, so a change to `thumbnail_jpeg`, `signature` or `stats_of` stays invisible until the file changes.
- **Scenario:** Hypothesis: a thumbnail fix on one branch leaves old tiles everywhere. No rule change is in flight now.
- **Fix (recommendation):** Add a rules constant to each key, and use per-worktree cache dirs.
- **Verifier:** Confirmed. Correction: ImageStats comes from the full preview decode, not the thumbnail; only tone and the signature use the cached thumbnail.

**QLT-74 · Health sampler re-enumerates and opens every volume (cards and external disks) 40 times a minute to score one disk** — perf · CONFIRMED · found by P-C5
- **Where:** `crates/metrics/src/lib.rs:304` (also `crates/metrics/src/lib.rs:330`; `app/src-tauri/src/health.rs:32`, `health.rs:155`)
- **What:** `Disks::refresh(false)` re-enumerates and opens every fixed and removable volume every 1.5 s, but only the app-data disk's free space is used. The loop never backs off.
- **Scenario:** About 160 volume opens and IOCTLs a minute on a machine with 4 volumes. Hypothesis: this may keep card readers awake or make an eject report 'in use'.
- **Fix (recommendation):** Call `GetDiskFreeSpaceExW` on the working path every 30-60 s, and back off CPU and memory sampling when idle.
- **Verifier:** Confirmed in sysinfo 0.33.1. The side effects are untested hypotheses.

**QLT-76 · ONNX Runtime sessions and their CPU arena stay resident for the life of the process after the first detection** — resource · PLAUSIBLE · found by S13, X07 (×2)
- **Where:** `crates/library/src/subjects.rs:358` (also `crates/vision/src/provider.rs:166-199`)
- **What:** The detector pool is cached forever, and CPU sessions keep ORT's default memory arena. The model weights and arena likely stay allocated while Develop runs.
- **Scenario:** If the arena grows as expected, an estimated low hundreds of MB stay held after the post-import pass, which goes against the good-neighbour rule.
- **Fix (recommendation):** Disable the CPU arena, or drop the pool after an idle timeout (reopen costs ~0.4 s). Measure the working set before and after.
- **Verifier:** That the memory stays resident is real. Its size is not measured.

**QLT-77 · orientation_of parses raw metadata outside any panic guard when called from analysis and subjects** — error-handling · PLAUSIBLE · found by S14
- **Where:** `crates/ingest/src/lib.rs:442` (also `crates/ingest/src/lib.rs:563-573`; `crates/library/src/analysis.rs:311`; `crates/library/src/subjects.rs:501`)
- **What:** rawler metadata parsing runs outside `guarded_decode` and `catch_unwind`, contrary to CONTRIBUTING 6a.
- **Scenario:** If a raw's metadata trips a rawler panic, the collection pass would fail with a full trace. `run_blocking` catches it, so the app stays up.
- **Fix (recommendation):** Read the orientation once inside the guarded decode and pass it in.
- **Verifier:** Path confirmed; no specific file that triggers it is known.

**QLT-78 · A non-finite float anywhere in a record makes it unreadable, so the frame is re-decoded on every pass (hypothesis)** — error-handling · PLAUSIBLE · found by U28
- **Where:** `crates/library/src/analysis.rs:168` (also `analysis.rs:327`; `crates/library/src/subjects.rs:85`, `subjects.rs:112`)
- **What:** NaN is serialised as null, which then fails to parse, and `read_record` swallows the error.
- **Scenario:** If a detector ever returns a NaN box coordinate, that frame would be re-decoded and re-detected on every pass, with no log line.
- **Fix (recommendation):** Reject or clamp non-finite values before writing, and log parse failures.
- **Verifier:** The mechanism is real. No code path that actually produces a NaN was found.

**QLT-79 · Sharpness and exposure 'scores' show the rank's neutral fallbacks (0.5, 0.6) as measured, graded values** — correctness · PLAUSIBLE · found by U19
- **Where:** `crates/library/src/presenter.rs:167` (also `presenter.rs:374`, `presenter.rs:550`, `presenter.rs:565`; `crates/library/src/lib.rs:1323-1324`)
- **What:** The sub-score rows show `rank_parts`' default values as if they were measured, which breaks the presenter's 'unmeasured is None' contract.
- **Scenario:** If a raw has an undecodable preview but a cached thumbnail, the report would show 'Sharpness score 0.5' next to a dash for 'Sharpest region'.
- **Fix (recommendation):** Take each row's value from its own measurement, and mark defaulted rank inputs.
- **Verifier:** The code matches the finding. Whether ingest produces a thumbnail for such a file is unverified.

**QLT-80 · The 'main person' is the most confident detection, which need not be the subject or the person whose face is judged** — correctness · PLAUSIBLE · found by U29
- **Where:** `crates/library/src/rubric/subject.rs:64` (also `crates/library/src/rubric/face.rs:153-155`; `crates/library/src/subjects.rs:552`, `subjects.rs:583`; `crates/library/src/lib.rs:1422-1426`)
- **What:** `judged` takes `persons.first()`, which is the most confident detection. Nothing ties the judged person to the judged face, and both depend on the sort order set in subjects.rs.
- **Scenario:** Likely case: a bride in a blown white dress at 0.93 confidence and a guest behind her at 0.96. The guest is graded for blown, while the bride's face is the one judged.
- **Fix (recommendation):** Choose the judged person explicitly, for example the largest, or the one containing the judged face, using `max_by`. Related to TODO #174.
- **Verifier:** Confirmed in code. Impact on real shoots is unverified.

**QLT-81 · Rank and badge paths call `judge` directly, so the unit and NaN guard only runs in the presenter** — style · PLAUSIBLE · found by U29
- **Where:** `crates/library/src/rubric/tone.rs:87` (also `tone.rs:88`; `crates/library/src/rubric/mod.rs:108-113`; `crates/library/src/lib.rs:1295`, `lib.rs:1323`)
- **What:** Rank paths call `judge` directly on bare values, which turns NaN into 0, while `score` (used by the presenter) returns None.
- **Scenario:** If a record ever held a non-finite tone value, Analysis would show a dash while the rank used 0. Today's code cannot produce one.
- **Fix (recommendation):** Route the rank through `score`, or make `judge` non-public.
- **Verifier:** Confirmed. Correction: the rank fallback applies to all three tone values or none, not per component.

**QLT-82 · Opt-in DirectML detection shares the GPU with the app's wgpu device; a device removal there takes Develop down too (hypothesis)** — error-handling · PLAUSIBLE · found by S13
- **Where:** `crates/vision/src/provider.rs:177` (also `crates/library/src/subjects.rs:205-213`; `docs/design/masking-trial.md:176-181`)
- **What:** With the provider set to gpu, detection shares the high-performance adapter with the viewport, and nothing recovers from a device-removed error.
- **Scenario:** If detection triggers a TDR, the Develop viewport device might be lost too, and later frames fail for good (QLT-5).
- **Fix (recommendation):** Document the risk, and treat device-removed as 'pool unavailable' with a fallback to CPU.
- **Verifier:** Opt-in only. The cited evidence weakens the Develop-loss claim: the masking trial's 887A0005 was BiRefNet only, with no driver reset logged. The 'failed for good' part holds.

**QLT-83 · quality/ranked is published before library_quality returns its data, so the UI repaints twice and other listeners repaint with no data** — sequencing · PLAUSIBLE · found by P-C3
- **Where:** `app/src-tauri/src/library_cmds.rs:1248` (also `ui/library.js:2015`, `ui/library.js:1572-1577`, `ui/library.js:1984-1992`)
- **What:** The fact carries no scores and is published before the reply, so the requester calls `refreshRanking` twice.
- **Scenario:** A re-run inside an already-open collection likely rebuilds every card twice (tens of ms). On re-entry the first pass is a near no-op.
- **Fix (recommendation):** Publish the scores in the fact and repaint only from it, or ignore the fact for a pass the UI itself requested.
- **Verifier:** The double refresh is real, but the stated scenario is wrong: `updateCovers` exits early on empty scores after re-entry. library.js is the only listener.

### NIT

**QLT-84 · Tag-kind notes misstate the thresholds the code applies** — docs-drift · CONFIRMED · found by U21, U18 (×2)
- **Where:** `crates/library/src/tags.rs:37` (also `tags.rs:43`; `crates/ingest/src/capture.rs:501`, `capture.rs:547-557`, `capture.rs:595-600`; `crates/library/src/lib.rs:1074`)
- **What:** Three mismatches:
  - The 'night (21-05 h)' note is wrong: 05:xx is untagged.
  - The capture.rs comment calls 18-21 untagged, but hour 18 is tagged daylight.
  - A 0/x shutter prints '0s' and is tagged long-exposure.
- **Scenario:** A 05:30 frame or an 18:40 winter frame is tagged differently from what the note says.
- **Fix (recommendation):** Say 21:00-04:59 and 06:00-18:59, fix the comment, and treat n == 0 as unknown.
- **Verifier:** Confirmed. The 'pure white' wording is not a real mismatch, because presenter.rs defines it as luma ≥ 251.

**QLT-85 · Comments narrate history: 'added without bumping', 'was not bumped for it', 'before records were keyed', 'review of 5f1558f'** — comment-rule · CONFIRMED · found by S07, U28 (×2)
- **Where:** `crates/library/src/analysis.rs:91` (also `analysis.rs:18-19`, `analysis.rs:76`, `analysis.rs:84-86`, `analysis.rs:98-99`, `analysis.rs:161-162`, `analysis.rs:449-450`; `crates/library/src/lib.rs:310`, `lib.rs:1306`; `ui/score.js:12`; `ui/library.js:1553`, `ui/library.js:1579`; `crates/ingest/src/lib.rs:649`)
- **What:** These comments describe how the code got here, not what it does now, which breaks the comments-describe-current-only rule.
- **Scenario:** For example, 'ANALYSIS_VERSION was not bumped for it' and the citation of a review commit.
- **Fix (recommendation):** Rewrite them as current rules, and move the history into commit messages.
- **Verifier:** Confirmed for the analysis.rs and lib.rs sites; the ui/ and ingest sites were not opened.

**QLT-86 · measure_face's doc comment is attached to struct Lin and names a parameter that is now a Lin** — style · CONFIRMED · found by U30, S13 (×2)
- **Where:** `crates/library/src/subjects.rs:597` (also `subjects.rs:13`, `subjects.rs:615`; `crates/vision/src/lib.rs:15-16`; `crates/vision/src/refine.rs:216-217`)
- **What:** `measure_face`'s doc runs into `Lin`'s doc, so `measure_face` has none, and its `small` parameter is described wrongly.
- **Scenario:** rustdoc shows `Lin` as 'Fill in a face's light and sharpness…'.
- **Fix (recommendation):** Move the lines above `fn measure_face` and fix the parameter description.
- **Verifier:** Confirmed.

**QLT-87 · rank_dump doc says it uses the thumbnail + sharpness caches; it reads and writes the analysis record** — docs-drift · CONFIRMED · found by U36
- **Where:** `crates/library/examples/rank_dump.rs:3` (also `rank_dump.rs:32`; `crates/library/src/lib.rs:1352`; `crates/library/src/analysis.rs:244`)
- **What:** The example actually writes the app's real analysis records, and it panics on a NaN rank via `partial_cmp().unwrap()`.
- **Scenario:** A reader expects only cache reads, but the run writes a record for every frame.
- **Fix (recommendation):** Reword the doc and sort with `total_cmp`.
- **Verifier:** Confirmed.

**QLT-88 · quality_check and sharpness_eval only work on one shoot (_T1A7560-7710) and divide by zero elsewhere** — style · CONFIRMED · found by U36
- **Where:** `crates/library/examples/sharpness_eval.rs:10` (also `sharpness_eval.rs:8-9`, `sharpness_eval.rs:21-30`; `crates/library/examples/quality_check.rs:10-13`)
- **What:** The frame names are hard-coded and the two lists are duplicates. quality_check runs the detectors on every frame without the doc saying so.
- **Scenario:** On another folder, both examples print only headers.
- **Fix (recommendation):** Take the names as arguments with a documented default, and deduplicate the lists.
- **Verifier:** Confirmed, but the divide-by-zero is overstated: the loop never runs on another folder.

**QLT-89 · put_subjects is a test helper compiled into the app, and it writes without the Claim** — style · CONFIRMED · found by U28
- **Where:** `crates/library/src/analysis.rs:223` (also `crates/library/src/lib.rs:1489`)
- **What:** The helper is always compiled and does read-modify-write without the Claim.
- **Scenario:** A put racing a chore on the same frame could be lost.
- **Fix (recommendation):** Take the Claim, and gate it behind `cfg(test)` or a feature.
- **Verifier:** Confirmed. The race is speculative, because the test runs isolated.

**QLT-90 · blown.rs module doc names only the 512 px stats image, but blown_of also measures person boxes on the 1280 px detection copy** — docs-drift · CONFIRMED · found by U28
- **Where:** `crates/library/src/blown.rs:10` (also `blown.rs:60-64`; `crates/library/src/subjects.rs:548`)
- **What:** The doc leaves out the second caller and does not mention that the 512 px image is squashed. There is also a double blank line and an overlong doc line.
- **Scenario:** A tuner assumes 512 px numbers for person boxes, which actually come from the 1280 px copy.
- **Fix (recommendation):** List both callers and their scales, and tidy lines 60-64.
- **Verifier:** Confirmed.

**QLT-91 · FrameFacts.issues doc says None when sharpness is unmeasured; it is Some whenever blown or subjects is measured** — style · CONFIRMED · found by U19
- **Where:** `crates/library/src/presenter.rs:130` (also `presenter.rs:169`)
- **What:** The comment no longer matches `from_measured`.
- **Scenario:** A frame with only blown area measured shows an acceptability of 4.0, not a dash.
- **Fix (recommendation):** Fix the comment.
- **Verifier:** Confirmed.

**QLT-92 · Percent precision differs across rows with the same unit** — style · CONFIRMED · found by U19
- **Where:** `crates/library/src/presenter.rs:338` (also `presenter.rs:494`, `presenter.rs:502`)
- **What:** `pct()` rounds to one decimal, while the Tone clip rows use two.
- **Scenario:** 0.26% shows as 0.3 with grade 3.9.
- **Fix (recommendation):** Use one helper with two decimals for every '% of frame' row.
- **Verifier:** The mismatch is confirmed. The finding's 0.12% example is wrong, because LARGEST_GOOD is 0.25%.

**QLT-93 · FaceSharpness and the judged-face order have no direct tests** — test-gap · CONFIRMED · found by U29
- **Where:** `crates/library/src/rubric/face.rs:134` (also `face.rs:196-275`; `crates/library/src/rubric/subject.rs:79-123`)
- **What:** Nothing tests FaceSharpness's ends or its log ramp, and nothing tests that `judged` is independent of input order.
- **Scenario:** A change of the ramp to linear passes every test.
- **Fix (recommendation):** Add end and midpoint assertions, and an out-of-order input test.
- **Verifier:** Confirmed. Swapping the constants would actually fail an existing test.

**QLT-94 · Unused rubric API: `Rubric::id`, `Exposure::id` and `Score::MIN`** — style · CONFIRMED · found by U29
- **Where:** `crates/library/src/rubric/mod.rs:103` (also `mod.rs:38`; `crates/library/src/rubric/tone.rs:24-26`; every `fn id` in the rubric files)
- **What:** No rubric id is ever called, despite the doc saying 'for logs and tests'.
- **Scenario:** 14 `id` bodies are kept for nothing.
- **Fix (recommendation):** Use the ids or remove them, and drop `Score::MIN`.
- **Verifier:** Confirmed by grep.

**QLT-95 · Dead 'dynamic' model path in mask_trial (Kind::Sem.dynamic, DIMS_LAND, DIMS_PORT)** — style · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/mask_trial.rs:126` (also `mask_trial.rs:123-125`, `mask_trial.rs:153-154`, `mask_trial.rs:199`)
- **What:** Every spec sets `dynamic: false`, so this path is dead, and dynamic exports were found to be wrong anyway.
- **Scenario:** A reader takes dynamic exports to be a supported configuration.
- **Fix (recommendation):** Remove it.
- **Verifier:** Confirmed.

**QLT-96 · Usage header leaves out four flags; small inconsistencies in the log format** — docs-drift · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/mask_trial.rs:21` (also `mask_trial.rs:102-105`; `crates/vision/examples/person_trial.rs:123`)
- **What:** The `--gff-*` and `--key-*` flags are missing from the header. person_trial logs 'Gpu' / 'Cpu' and has a stray ' , '.
- **Scenario:** The key-spread flag can't be found from the header, and a grep for 'gpu' misses the session lines.
- **Fix (recommendation):** Document the flags, and use the shared label helper.
- **Verifier:** Confirmed.

**QLT-97 · Coverage comparison key leaves out the group, so frames with the same file name collide** — correctness · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/mask_trial.rs:719` (also `mask_trial.rs:656`, `mask_trial.rs:721`)
- **What:** The coverage map is keyed by file stem, so two folders with the same frame name collide.
- **Scenario:** A future list with a stem used twice gives false coverage differences.
- **Fix (recommendation):** Key by list index or full path.
- **Verifier:** Confirmed; the current lists have unique stems.

**QLT-98 · Argument parsing silently accepts typos: any non-'cpu' provider means GPU; an unknown --only id runs nothing** — ux · CONFIRMED · found by U38
- **Where:** `crates/vision/examples/mask_trial.rs:93` (also `mask_trial.rs:94`, `mask_trial.rs:174`; `crates/vision/examples/person_trial.rs:87-91`)
- **What:** Typos are silently accepted.
- **Scenario:** `--providers cpu,cpy` runs the GPU twice.
- **Fix (recommendation):** Return an error for unknown provider tokens and `--only` ids.
- **Verifier:** Confirmed.

**QLT-99 · Fit's doc says 'square input' and names a nonexistent `scale` field, and stretch's Fit is discarded by its only caller** — docs-drift · CONFIRMED · found by U31
- **Where:** `crates/vision/src/geom.rs:72` (also `geom.rs:127`; `crates/vision/src/rtdetr.rs:68`; `crates/vision/src/yunet.rs:97`)
- **What:** The fields are `scale_x` / `scale_y` and canvases can be non-square. The only caller of `stretch` drops its Fit.
- **Scenario:** geom.rs:72 names a field that doesn't exist.
- **Fix (recommendation):** Reword the doc, and have `stretch` return only the image (or say why it keeps the Fit).
- **Verifier:** Confirmed.

**QLT-100 · yolo.rs extracts the output tensor twice: once to copy the data, once more for its shape** — style · CONFIRMED · found by U31
- **Where:** `crates/vision/src/yolo.rs:76` (also `crates/vision/src/lib.rs:83`)
- **What:** `output_f32` discards the shape, so the next line extracts the tensor again to read it.
- **Scenario:** The same output is extracted on two back-to-back lines. The cost is negligible.
- **Fix (recommendation):** Have `output_f32` return the shape too.
- **Verifier:** Confirmed; YOLO is trial-only.

### Already tracked, still true

- **QLT-7 · Arrow-stepping the Analysis view starts a full measure per frame that is never cancelled, outside the task system:** tracked in REVIEWS-WANTED (Analysis view MED, arrow-stepping queues decodes never cancelled). CONFIRMED.
  - Each step does a bare `spawn_blocking` with no registration or cancel, at normal priority. 30 steps start 30 concurrent decodes.
- **QLT-12 · Blown area measured on the embedded JPEG caps exposure and acceptability with a hard min, so highlights the raw can recover still score as failures:** tracked in REVIEWS-WANTED (Analysis view / blown area MED-HIGH) and TODO #170. CONFIRMED.
  - It waits on JW's ruling. `min_score` is chosen by the caller, not fixed at 2.0.
- **QLT-41 · STORYLIGHT_VISION_PROVIDER defaults to GPU in crates/vision but CPU in the app:** tracked as TODO #191. CONFIRMED.
  - Also covers QLT-66 (tracked as TODO #191 and REVIEWS-WANTED Subjects LOW): `Want::from_env` is dead code. The provider label comes from the person session only, and the provider is not part of the models id.
- **QLT-58 · full_res_gf margin too small for the colour key: +key crop cells are not what a whole-frame key would give:** probably tracked under REVIEWS-WANTED Masking trial LOW 'the crop margin' and TODO #176. CONFIRMED.
  - The margin needed is 3×key_radius+2r, not key_radius+2r+2.
- **QLT-64 · MODELS.md describes the model files as trial downloads; the app now needs two of them and fetches all 1.4 GB:** tracked as TODO #190 and REVIEWS-WANTED (fetch-models 1.4 GB, LOW). CONFIRMED.
- **QLT-75 · The stats and quality passes start together over the same frames in the same order, and collide on the per-frame claim:** partly tracked as TODO #186. PLAUSIBLE.
  - The overlap is intended, and how often the passes collide is not established.
  - The stats pass is not fully redundant, because it alone writes the catalog stats rows.
  - Also see QLT-2: this same concurrent start is the precondition for the deadlock.
