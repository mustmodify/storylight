## DECISIONS-TO-REVIEW (DEC)

The doc no longer works as the queue its header describes. It has become a growing log: ruled entries keep their old "JW's call" text, and earlier entries contradict later ones. Several entries describe unbuilt designs as applied, or describe behaviour the code has since changed. The most important fixes: DEC-1 (grouping-by-message is called "Applied" but the UI still awaits `library_scan_progress`), DEC-2 ("actions never run the detectors" is false: the Analysis view and get_frame_analysis detect and can wait behind a chore), DEC-4 (the disk-full thresholds are stated about 2.5× too low), and DEC-7 (tag each entry's state and prune ruled or superseded entries, as the header says to).

### HIGH

**DEC-1 · DECISIONS says grouping-by-message (#168) is 'applied'; the code still awaits library_scan_progress** — inaccurate · CONFIRMED · found by D04, D05, D15c
- **Where:** `docs/DECISIONS-TO-REVIEW.md:22` (also :22-24 'Applied'; :385-402, the 'Decision: grouping is driven by messages, never awaited' entry, which never says it is unbuilt; :310-313, where afterGrouping runs only after the awaited scan reply; :398-399 zoom-ui/pileorder sequencing; `CONTRIBUTING.md:393`, `:399-400`, which call #168 'the worked example' of a pattern that is not implemented)
- **What:** Lines 22-24 say grouping (TODO #168) is "Applied" as send-and-forget, and the 2026-08-29 entry describes the design in the present tense. None of it is built: grouping is still a blocking awaited invoke. The same bullet says the waiting Bus.request is open as TODO #169, but #169 is done.
- **Evidence:** `ui/library.js:841` calls `invoke("library_scan_progress", ...)` and then `const result = await scanP`. `library_scan_progress` is defined at `app/src-tauri/src/library_cmds.rs:585` and registered at `main.rs:1725`. No `grouping/` topic exists in app/, ui/ or crates/. Archive #168 (`docs/old/TODO-2026-08-29.md:996-1050`) is still an open 'Target'; #169 is marked done 2026-08-29 (:1051).
- **Fix (recommendation):** Change 22-24 to "Planned (TODO #168, not built): grouping will send...". Mark the 08-29 grouping entry "decided, not built; today the UI awaits library_scan_progress". Drop the stale #169 clause. In CONTRIBUTING, say #168 is unbuilt (MED on its own).
- **Verifier:** Both sides checked. 'Applied' presents an open item as done, and the file contradicts itself at :310-313.

**DEC-2 · 'Actions never run the detectors' is false: the Analysis view and get_frame_analysis run them and wait on the chore's session pair** — inaccurate · CONFIRMED · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:848` (also `crates/library/src/lib.rs:1243-1245`, a doc comment with the same 'only the quality pass' claim)
- **What:** The 08-30 subjects-review entry says only the collection quality pass (a chore) runs the person/face detectors. Yet the "reverse" it names, letting an action detect while waiting behind the chore, is already how the Analysis view and MCP get_frame_analysis behave. The image-stats pass is a second chore that detects. The entry tells JW the waiting problem is closed when a user-facing path still waits behind a chore and then detects at lowest priority.
- **Evidence:** `presenter.rs:177` FrameFacts::gather uses `Want{... subjects: true}`; `presenter.rs:307-308` photo_report calls gather; `library_cmds.rs:1843-1847` (photo_analysis) and `mcp.rs:939-952` (get_frame_analysis) call photo_report; `subjects.rs:305-345` Detectors::with blocks on `returned.wait` when the single pair (SESSIONS=1, :224) is lent out; `subjects.rs:297` ORT threads at lowest priority. `lib.rs:1208` (image-stats pass) wants subjects:true. Only rank_stack/get_frame_metrics/render_frames use `quality_inputs(.., false)` (lib.rs:1353,1372).
- **Fix (recommendation):** Correct the entry to list which paths detect: the quality pass, the stats pass, post-import analyse_folder, and the Analysis view / get_frame_analysis. Then JW decides whether the Analysis view may detect on demand or should read stored detections and show "not measured yet". Either way, record that it can wait for the chore's pair today.
- **Verifier:** Both sides checked. The blanket claim is false and hides an open UX wait on one user-facing path. The entry's own examples (rank_breakdown, frame_issues) are correct.

### MED

**DEC-3 · open_image entry says its GPU half still runs on the window thread; the render thread moved it** — stale-status · CONFIRMED · found by D04, D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:318` (also :239-241; :343-348; :404-416, the render-thread entry that contradicts 318)
- **What:** Lines 318-323 say open_image's GPU half, set_params, histogram, zoom, the crop tool and the viewport rect "still run" on the main thread until #166's render thread exists. The render thread is built, and all of these are now messages to it. Lines 347-348 also say the render thread "is where decodes get a real owner", but the built render thread does not own decodes.
- **Evidence:** Commit c6e3b72 ('The render thread: one thread owns the Develop viewport... (TODO #166(a))'). `main.rs:555-559` (open_image doc: the viewport work is a message to the render thread); `render.send(...)` at `main.rs:488,575,652,931,960,993,1012`. `docs/old/TODO-2026-08-29.md:967-969` keeps decode concurrency open as "the decode side, not the render thread".
- **Fix (recommendation):** Delete the 318-323 bullet, since the 08-29 render-thread entry resolves it. In 343-348, replace the render-thread clause with the real open item (a decode owner / decode concurrency limit) and its todo number.
- **Verifier:** Confirmed against main.rs and archived TODO 967-969. The 239-241 aside is minor.

**DEC-4 · Disk-full threshold is stated as 'under 3% and under 10 GiB'; red actually starts at about 5% and 26 GiB** — inaccurate · CONFIRMED · found by D04
- **Where:** `docs/DECISIONS-TO-REVIEW.md:95`
- **What:** 3% and 10 GiB are where the storage score reaches 0. The gate and the DiskFull banner fire at band red (score < 0.7): free < ~5.1% AND free < ~25.75 GiB. They clear only at score 1.0 (≥ ~6% or ≥ ~32.5 GiB). A 500 GB drive with 25 GiB free already stops all disk chores.
- **Evidence:** `crates/metrics/src/lib.rs:224-227` (`by_frac = 4*ramp(free_frac, 0.03, 0.15)`, `by_abs = 4*ramp(free_gib, 10, 100)`, score = max); grade BANDS below 0.7 is F, mapped to Band::Red at metrics `lib.rs:85-93`; `tasks.rs:494-497` (disk_full at Red) and `:520` (`DISK_FULL_CLEARS_AT: f32 = 1.0`).
- **Fix (recommendation):** State the real thresholds: red below ~5% and ~26 GiB free (whichever is more generous), clearing at ~6% or ~32 GiB. Or derive them from score_storage in one place so the entry doesn't drift when the knees are refit (#47).
- **Verifier:** The arithmetic checks out. Line 95 gives the zero-score knees, not the stop point.

**DEC-5 · Recommendation for JW: import, the heaviest disk writer, has no disk-full stop or free-space check** — reconsider-decision · CONFIRMED · found by D04
- **Where:** `docs/DECISIONS-TO-REVIEW.md:88` (and the disk-full entry at :92-101)
- **What:** Import pacing deliberately ignores the disk score (88-91), and the disk-full stop only counts waiting chores (92-101). Import is an action, so it keeps copying onto a nearly full drive and the banner never says so. import_group sums bytes_total but never compares it with free space at the destination.
- **Evidence:** `tasks.rs:612-619` (pace uses only processor and memory); `tasks.rs:505-508` (DiskFull needs waiting Io/CatalogWrite chores); `ingest_cmds.rs:289-292` (import is Resource::Io, Class::Action); `crates/ingest/src/lib.rs:743-780` (bytes_total computed, no free-space check). A grep finds no free-space check in ingest or ingest_cmds.
- **Fix (recommendation):** AI recommendation, JW decides: a pre-import check (bytes_total vs destination free space, with a clear message), or stop the import at DiskFull. What would reverse it: JW preferring that an import always runs to the last file that fits. In either case, add a line to both entries saying import is not covered by the disk-full stop, and record JW's ruling.
- **Verifier:** The gap is real and grounded in the code. It is not data loss (a copy that fails on a full disk should error), hence MED.

**DEC-6 · Rubrics bullet describes tone scores stored and a grade/letter disagreement that tonestore has since removed** — stale-status · CONFIRMED · found by D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:454` (454-465)
- **What:** The 08-29 bullet says the record still stores scored tone sub-scores, so a rubric change needs a bump, and that metrics::Score::grade disagrees with Score::letter for 0.5-0.7. JW's 08-30 tonestore rulings (line 861+) built both changes, so the bullet now states the opposite of the code.
- **Evidence:** `analysis.rs:90` `pub tone_measure: Option<crate::tone::ToneMeasure>`, with `:130-131` judging via rubric::tone; `metrics/src/lib.rs:79` `self.points().map(storylight_grade::letter)`; DECISIONS 865-887.
- **Fix (recommendation):** Cut the "price is a bump" sentence, the ToneMeasure alternative and the Score::grade disagreement, and point to the 08-30 tonestore entry. Recheck the "band and ui/score.js spell the edges again" remark.
- **Verifier:** Confirmed. metrics band is now the letter's colour (ui/score.js not checked). The 08-29 header does not flag that it was superseded.

**DEC-7 · DECISIONS-TO-REVIEW is a growing log, not the queue it says it is; superseded entries contradict later ones** — contradiction · CONFIRMED · found by D15c
- **Where:** `docs/DECISIONS-TO-REVIEW.md:8` (also :14, 446-465, 530-559; `docs/design/person-detection-trial.md:232-235`, contradicted by its own lines 18-20)
- **What:** The header says to delete reviewed entries ("a queue, not a log"). Yet many ruled entries keep their original "AI recommendation, JW's call" text, nothing marks which entries still await JW, and earlier entries contradict later ones: the rubric entry vs 08-30 entries A and C, and the persontrial "out of the default build" vs line 645. The line-14 heading says "being built" for items that are built.
- **Evidence:** Ruled entries still queued at lines 435, 532, 563, 646, 662, 807, 863. `Cargo.toml:4` includes crates/vision. `crates/grade/src/lib.rs` (one letter rule: 0.5-0.7 is F).
- **Fix (recommendation):** Tag each entry [awaiting JW] / [ruled: date]. Move ruled entries to their home doc (rubric, pipeline, CONTRIBUTING) and delete them here. At minimum, strike the superseded rubric and persontrial sentences.
- **Verifier:** Confirmed on header, ruled entries, Cargo.toml:4 vs 552-555, and metrics lib.rs:79 vs 463-465.

**DEC-8 · Wrong demosaic for X-Trans, four-colour and monochrome raws is noted only inside a decision entry** — missing · PLAUSIBLE · found by D04
- **Where:** `docs/DECISIONS-TO-REVIEW.md:228`
- **What:** Lines 228-230 say non-Bayer raws are "wrong at every zoom; not fixed here". This may be a correctness bug for whole camera families (Fujifilm X-Trans is common among amateurs), parked in a queue meant to be deleted once reviewed. The only other mention is `docs/architecture/pipeline.md:250-253`, and the 08-29 TODO snapshot appears to have no item for it.
- **Evidence:** `docs/old/TODO-2026-08-29.md:517-518` (#76 covers only the RCD upgrade). A grep for 'X-Trans|non-Bayer|monochrome' in TODO/REVIEWS-WANTED/CODE-REVIEW-FINDINGS finds nothing. `crates/pipeline/src/lib.rs:1905` (`is_bayer_2x2` gates only the full-res window).
- **Fix (recommendation):** Check the dev store first. If missing, open a todo, e.g. "non-Bayer raws decoded as Bayer quads: refuse them, or show the embedded preview, until supported", and link it from this entry.
- **Verifier:** Doc text confirmed. Plausible only because the live dev-store todo list could not be checked.

### LOW

**DEC-9 · Persontrial entry says crates/vision is out of the default build and nothing depends on it; both are now false** — contradiction · CONFIRMED · found by D05, D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:552` (also :556-559, which duplicates the #175 'still JW's call' item; :645)
- **What:** The bullet contradicts line 645 of the same file and the code. The entry header (532) says it was adopted and built in the next entry, so under the queue rule it should have been removed. A fresh session could expect a plain cargo build to skip ONNX Runtime.
- **Evidence:** `Cargo.toml:4` default-members includes "crates/vision"; `crates/library/Cargo.toml:26` `storylight-vision = { path = "../vision" }`; DECISIONS:645.
- **Fix (recommendation):** Delete the persontrial entry (530-559). Model delivery (#175) is already carried at 652-654. Move the model-choice rationale (CPU vs DirectML, not YOLO) to `crates/vision/MODELS.md` or `docs/design/person-detection-trial.md`.
- **Verifier:** Confirmed. Downgraded because the header warns the entry is superseded.

**DEC-10 · Recommendation for JW: EVENT_EDITS holds a lock across a full card rescan** — reconsider-decision · CONFIRMED · found by D04, D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:324`
- **What:** The 08-23 decision serializes merge/unmerge/split/forget under one lock, and that lock is held through `ingest_scan`, a full card rescan. A second quick edit blocks a pool thread for the whole rescan, although only the read-modify-write of stored merges/splits needs protecting. JW's 08-29 ruling against locking while waiting came after this decision.
- **Evidence:** `ingest_cmds.rs:97-101` (`let _edit = EVENT_EDITS.lock()` ... `ingest_scan(cat, root, volume_id)` inside the guard); same at :111, :128, :145. `CONTRIBUTING.md:370-373`.
- **Fix (recommendation):** AI recommendation, JW decides: narrow the lock to the catalog read-modify-write (or a transaction) and rescan outside it, or send event edits to one owner in order. Record the ruling. If the lock stays, say why the rescan must sit inside it (e.g. reply ordering).
- **Verifier:** Grounded in the code and JW's stated preference (lines 16-29). Properly left to JW.

**DEC-11 · The #101 entry still says slcli keeps its own extension lists; that was reversed the same day** — stale-status · CONFIRMED · found by D04
- **Where:** `docs/DECISIONS-TO-REVIEW.md:159`
- **What:** Lines 159-162 offer "add the dependency and use is_media_path" as the reverse, but that already happened. The entry asks JW to rule on a choice that no longer exists.
- **Evidence:** Commit 0228ddb 'One media/raw extension check: ingest::is_raw_path, used by slcli too (#101)'; `crates/cli/src/main.rs:18` imports `is_raw_path`; `docs/old/TODO-2026-08-29.md:849-855`.
- **Fix (recommendation):** Delete the entry. The remaining exception (`examples/find_blown.rs`) is already recorded in TODO #101.
- **Verifier:** Confirmed. `crates/cli/Cargo.toml:24` depends on storylight-ingest.

**DEC-12 · The list of serialized 'heavy' MCP tools omits get_frame_analysis** — inaccurate · CONFIRMED · found by D04
- **Where:** `docs/DECISIONS-TO-REVIEW.md:188`
- **What:** The HEAVY mutex also covers get_frame_analysis, which line 188 does not list.
- **Evidence:** `mcp.rs:1292-1297`: `Some("get_sheet" | "get_crop" | "rank_stack" | "get_frame_metrics" | "get_frame_analysis" | "render_frames")`.
- **Fix (recommendation):** Add get_frame_analysis, or describe the set as "tools that decode images" and point to mcp.rs.
- **Verifier:** Confirmed at mcp.rs:1295.

**DEC-13 · The max-zoom reason ('until #146 step 2') is stale and is contradicted later in the same doc** — contradiction · CONFIRMED · found by D04
- **Where:** `docs/DECISIONS-TO-REVIEW.md:109` (also :212, :245-248; `ui/develop.js:780`)
- **What:** Lines 109-111 justify the 8× cap with "nothing more to see until #146 step 2". Step 2 is built, and lines 245-248 give a different reason. The develop.js comment has the same stale reason.
- **Evidence:** DECISIONS:212 ('Built TODO #146 step 2'); `ui/develop.js:780` `// 2×, 4×, 8× — the working image is half-res (#77)`.
- **Fix (recommendation):** Edit the ui-lhf entry in place to carry the current reason and the open question ("deeper is JW's call"), and drop the second entry.
- **Verifier:** Confirmed. The later entry flags the change, but the first entry and the code comment are stale.

**DEC-14 · The 'chores never run at red' entry has no who, why or reverse** — attribution · CONFIRMED · found by D04
- **Where:** `docs/DECISIONS-TO-REVIEW.md:102`
- **What:** Lines 102-103 give the rule and "relayed by gate-red, merged in 19415dc". They don't say it is JW's ruling or how to reverse it, which the file's own contract (lines 7-9) requires.
- **Evidence:** JW's words are in the code at `tasks.rs:703` ('JW 2026-08-23: "No chores when red." No time-based escape hatch'). `tasks.rs:409` RED_NOTICE_AFTER = 15 min.
- **Fix (recommendation):** Add: JW 2026-08-23 "No chores when red"; replaced the 20 s forward-progress floor; reverse via gate_action / RED_NOTICE_AFTER in tasks.rs. Or move it to async.md as a settled rule.
- **Verifier:** Confirmed. The quote is at tasks.rs:703, not the 387-389 originally cited.

**DEC-15 · Two different blown-area grade curves in the same entry; only the second matches the code** — contradiction · CONFIRMED · found by D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:470` (and :515-518)
- **What:** Lines 470-472 give 0.1%/5% (largest region) and 0.2%/10% (blown pixels). Lines 515-518 give the "Chosen thresholds" 0.25%/2.5% and 2%/10%. The code uses the second set.
- **Evidence:** `crates/library/src/rubric/blown.rs:30-34` LARGEST_GOOD 0.0025, LARGEST_BAD 0.025, SHARE_GOOD 0.02, SHARE_BAD 0.10.
- **Fix (recommendation):** Replace the 470-472 bullet with the chosen numbers, or say it was the first pass that the "real numbers" section replaced. Better still, keep only the chosen set.
- **Verifier:** Confirmed. Downgraded because line 470 labels its set "a first pass, not fitted".

**DEC-16 · Grouping decision says the UI 'publishes' grouping/ensure, contradicting its own '(b) direct message' and CONTRIBUTING** — contradiction · CONFIRMED · found by D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:386` (also :394-395)
- **What:** The bullet says "a direct message for the request" (option b) and then "the UI publishes `grouping/ensure`". In this file, publish means (a), broadcast and forget. A builder could implement the wrong primitive.
- **Evidence:** DECISIONS:19 '(a) is a bus `publish`; (b) a bus `request`'; `docs/old/TODO-2026-08-29.md:1003-1007` ('sends `grouping/ensure {path, params}` as a bus `request` ... requests are never dropped').
- **Fix (recommendation):** Change "the UI publishes" to "the UI sends `grouping/ensure` as a bus request (not awaited)", and fix "re-publishes" / "re-entering publishes" at 394-395 the same way.
- **Verifier:** Confirmed. Low because the bullet's parenthetical states the right intent.

**DEC-17 · Default-look decision omits that the tone curve is fitted to a single frame from one camera** — unsupported-claim · CONFIRMED · found by D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:352` (352-362)
- **What:** The entry changes how every raw looks by default using a curve fitted to one Lightroom export (_T1A8902), with no caveat that this is one scene on one R5. TODO #167 lists re-running lr_calibrate on different scenes and per camera as still to do.
- **Evidence:** `docs/old/TODO-2026-08-29.md:990-995`.
- **Fix (recommendation):** Add "Evidence: one frame, one camera (R5); not yet checked on a bright beach/night scene or other bodies (todo #167)".
- **Verifier:** Confirmed. The sharpening bullet at 259 does carry "One frame only".

**DEC-18 · Blown-area cost estimate uses two chore threads (the pool has five on JW's machine) and a resize that subjects showed can be about 4x cheaper** — unsound-reasoning · CONFIRMED · found by D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:520` (estimate at :526)
- **What:** "About 9 minutes at two chore threads" does not match the pool, which is (cores/2)-1 threads (five on a 12-core machine). 322 ms of the 0.57 s/frame is a full-resolution Triangle resize to 512 px. The subjects session measured box pre-shrink + Triangle at 86 ms vs 315 ms, but the stats image still uses the slow path.
- **Evidence:** `crates/library/src/lib.rs:341-345` (chore_pool); `lib.rs:1163-1164` `resize(rgb, 512, 512, FilterType::Triangle)`; `subjects.rs:511` box_down + Triangle; DECISIONS:626-627.
- **Fix (recommendation):** Restate the estimate for the real pool size, or mark it superseded by the measured analyse_folder numbers at 629-634. AI recommendation: a todo to reuse box_down for rgb_for_stats, after a rubric check because the stats values shift slightly.
- **Verifier:** Confirmed. Low because the estimate is labelled unmeasured and has since been superseded.

**DEC-19 · Masking 'ON HOLD' note lists 3 of the reviewer's findings; the recommendations still state the disputed figures** — missing · CONFIRMED · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:770` (also :781-782, :791-792, :797-799)
- **What:** The hold note names three findings. Todo #176 also lists refine's ~4.5 GB full-resolution memory on a 45 MP frame, the crop margin, the export revision pin, the provider-parity claim and segment.rs panics. The bullets still say "0.35 s DirectML" and "DirectML and CPU agreed to 4 decimals" without qualification. The 4.5 GB cost bears directly on the "full-resolution guided filter" recommendation.
- **Evidence:** `docs/old/TODO-2026-08-29.md:1245-1253`; `crates/vision/src/refine.rs:194,202-206` colour_key unchanged (luma^4 weight, 0.01 cut-off).
- **Fix (recommendation):** List every #176 finding in the hold note, or point to #176 as the full list. Mark the disputed figures inline "(disputed, see hold note)".
- **Verifier:** Confirmed. Downgraded because the note cites #176, and the entry is on hold, so JW is not asked to rule from it now.

**DEC-20 · 'Storing every box down to a floor is a bigger change, so it is reported, not changed' weighs change size as a cost** — unsound-reasoning · CONFIRMED · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:924` (921-925)
- **What:** The detection thresholds decide which boxes are stored, so a threshold change re-decodes and re-detects every frame. The entry declines to store measurements only because it is "a bigger change". The project rejects size as an argument. The comparison should be re-detection cost vs record size. JW's ruling A ("store measurements, not scores") points toward the floor.
- **Evidence:** `subjects.rs:49` RULES_VERSION=1; `:57-67` PERSON_THRESHOLD/SMALL_PERSON_THRESHOLD/FACE_THRESHOLD/TILED_FACE_THRESHOLD; ~0.35 s per frame (line 852).
- **Fix (recommendation):** Restate it as an AI recommendation with the real trade: storing boxes down to a floor (e.g. 0.2) costs N bytes per record and removes the full re-detect on every threshold change. Leave the call to JW.
- **Verifier:** Confirmed. LOW because the entry already sits in JW's queue. The flaw is the missing trade-off.

**DEC-21 · 'No list_changed on toggle' omits the relay's own list_changed and the CLI workaround** — reconsider-decision · CONFIRMED · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:763`
- **What:** The entry says a session sees dev_ tools only if dev mode was on when it started. But the relay sends notifications/tools/list_changed after serving its fallback list, and `storylight-mcp.exe call dev_...` reaches the tools from any session.
- **Evidence:** `crates/mcp-proxy/src/main.rs:403-409` (owes_refresh -> list_changed), `:391` advertises listChanged; `CONTRIBUTING.md:122-124`.
- **Fix (recommendation):** Add the two ways a session can reach dev_ tools today. Put to JW as a reversible option (AI recommendation): the relay sends list_changed when the app flags a dev-mode change, e.g. in a reply field.
- **Verifier:** Confirmed. The entry's "only if dev mode was on when it started" is inexact.

**DEC-22 · Schema claim refusal is 'at or below' CURRENT_VERSION, not 'below'** — inaccurate · CONFIRMED · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:757`
- **What:** The code also refuses the current version itself, since that schema has shipped. A session reading "below" might try to claim v14 when CURRENT_VERSION is 14.
- **Evidence:** `devtools.rs:1233-1235` `if number <= shipped { return Err("Refused: schema v{number} has shipped ...") }`; `crates/catalog/src/schema.rs:30` CURRENT_VERSION = 14.
- **Fix (recommendation):** Say "a number at or below CURRENT_VERSION (already shipped) is refused; claim CURRENT_VERSION+1 or later".
- **Verifier:** Confirmed. The refusal message names the right number, so the cost is small.

**DEC-23 · Unclear attribution: a 10-08 item filed under the 08-29 devfollowup heading says 'mine'** — attribution · CONFIRMED · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:704` (699-705, under the heading at 662)
- **What:** The build.ps1 bullet (JW 2026-08-30) sits under "DECIDED by JW (2026-08-29), recorded by devfollowup" and ends "The 15 s and the relay handling are mine." The change came from wt/devfix, so "mine" names no session.
- **Evidence:** `git show 03501f1` (2026-08-30, build.ps1, branch wt/devfix per merge 16834c2).
- **Fix (recommendation):** Name the session (e.g. "devfix's calls: the 15 s wait and stopping the relay outright") and move the bullet under a 08-30 heading.
- **Verifier:** Confirmed against commit 03501f1 and the doc's who-decided rule.

**DEC-24 · 'A dev build finds the repo's models\' does not hold in a worktree** — missing · CONFIRMED · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:637`
- **What:** models_dir walks up from the exe, so a build in `storylight-wt\<name>\target\debug` never reaches `%USERPROFILE%\storylight\models`. Builders work in worktrees, so they get "detector not available" unless they set STORYLIGHT_MODELS or run fetch-models.ps1 there (a large download).
- **Evidence:** `crates/library/src/subjects.rs:176-203` (ancestors of current_exe only). Models exist only under `%USERPROFILE%\storylight\models`.
- **Fix (recommendation):** Add: "in a worktree, set STORYLIGHT_MODELS=%USERPROFILE%\storylight\models (or run fetch-models.ps1 there)".
- **Verifier:** Confirmed. The error names fetch-models.ps1, which limits lost time.

**DEC-25 · Recommendation for JW: sharpening amounts saved before 08-29 have no migration** — reconsider-decision · PLAUSIBLE · found by D04
- **Where:** `docs/DECISIONS-TO-REVIEW.md:272` (272-278)
- **What:** zoomres changed the stored Amount's meaning to Lightroom's scale × SHARPEN_GAIN 5.5, calibrated on one R5 frame. Saved explicit Amounts may now render much stronger (~8.8× at the default). "Reverse: no migration exists" leaves JW only a per-photo reset.
- **Evidence:** `crates/pipeline/src/lib.rs:578` (`SHARPEN_GAIN: f32 = 5.5`) and `:2422`; `main.rs:862-869` (explicit Amount used as stored); the entry's own "One frame only" (259) and "fit view is uncalibrated" (277).
- **Fix (recommendation):** AI recommendation, JW decides: a one-time rescale of explicit pre-10-04 Amounts, or a re-check on a second frame (#78) before relying on the new scale. Record how many saved edits carry an explicit sharpen_amount.
- **Verifier:** 8.8× checks out (40*5.5/25). The entry is honest about it. The count of affected edits was not established.

**DEC-26 · Recommend revisiting the 'left before the scan started, start nothing' exception once #168 exists** — reconsider-decision · PLAUSIBLE · found by D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:333` (333-342)
- **What:** The entry says the alternative needs "a low-priority mode and a per-folder dedupe". #168's one-owner-per-folder design supplies the dedupe. JW's rule is that background grouping continues when you leave. Today a folder you glance at and leave is not grouped until a later visit. The hypothesis is that #168 removes one of the two reasons; a low-priority mode is a separate need.
- **Evidence:** `ui/library.js:802-809` (`if (!here()) return;` after library_open); `docs/async.md:135-143`; `docs/old/TODO-2026-08-29.md:1008-1012`.
- **Fix (recommendation):** AI recommendation for JW: add "Revisit when #168 is built" to the entry and mirror it in `docs/async.md:138-143`. When #168 lands, consider letting the owner group the folder at chore priority.
- **Verifier:** Grounded but only half covered by #168. This is a revisit note, not a defect.

**DEC-27 · Face-sharpness thresholds are absolute variance-of-Laplacian values; recommend normalising before they drive the rank** — reconsider-decision · PLAUSIBLE · found by D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:590` (also :593-595, :599-600, :649-651)
- **What:** The entry calls the face-sharpness rubric (4 from 30, 0 at 5) "the least sure" and light/ISO-dependent (median 430 on Witchy, 79 on Gertrude; Gertrude gets 91 face-soft issues). JW's 08-30 answer puts face sharpness into the rank. Hypothesis: noise inflates Laplacian variance, so an absolute threshold mixes "soft" with "low light".
- **Evidence:** `crates/library/src/rubric/face.rs:71-72` SHARP_GOOD 30.0 / SHARP_BAD 5.0; `subjects.rs:629` face.sharp = sharpness_of(...).overall.
- **Fix (recommendation):** AI recommendation, JW decides: before it drives the rank, normalise it (against the frame's own sharpness or a noise estimate, or use an established no-reference blur measure). Add this as an open point under JW's 08-30 answers or as a wt/facerank todo.
- **Verifier:** Text and thresholds confirmed. The noise effect is general knowledge and was not measured here.

**DEC-28 · Several entries don't say whose call each bullet is, or omit why/reverse** — attribution · PLAUSIBLE · found by D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:418` (also :7-9, :350-376, :418-431, :446-465)
- **What:** The 08-29 import entry does not say whose call Finish import and the dialog labels were, and 427-428 has no reverse. The 08-29 default-render bullets don't attribute the Adobe-Standard default. The 08-29 Rubrics bullet (446-465) has no reverse.
- **Evidence:** DECISIONS:7-9 (who/what/why/reverse rule) against the cited ranges.
- **Fix (recommendation):** Prefix each bullet with its decider ("render-prep's call:" / "JW:" / "reviewer proposed"), and add a reverse to 427-428 and 446.
- **Verifier:** Partly overstated. The 08-29 header names render-prep and 427-428 gives a why. Only minor gaps remain.

**DEC-29 · Two 'mean brightness' measurements on different images: the entry names the better fix but doesn't put it to JW** — reconsider-decision · PLAUSIBLE · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:894` (896-906)
- **What:** Light's 512 px develop-state stats drive the underexposed/flat tags, and Tone's 320 px thumbnail drives the rank. Their numbers "differ slightly". The hypothesis is that a frame could be tagged underexposed yet score well on exposure, and that two brightness rows would confuse an amateur. The entry itself calls one image for both "the better fix".
- **Evidence:** `presenter.rs:382,390` ('Mean brightness (512 px)', 'Brightness deviation (512 px)'), Tone section at `presenter.rs:211`; `analysis.rs:262-265` (320 px thumbnail); `presenter.rs:165` tags read stored.stats.
- **Fix (recommendation):** AI recommendation for JW: queue "measure tone and develop-state stats from one image" as a todo with the rubric check, link it from the entry, and note the tag/rank disagreement as the cost.
- **Verifier:** Text matches. The entry is already in JW's queue. The dev store was not checked, and the disagreement was not shown on a real frame.

**DEC-30 · Licence consequences are AI analysis presented as settled and too broad** — unsound-reasoning · PLAUSIBLE · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:813` (also `crates/vision/MODELS.md:14`)
- **What:** "AGPL-3.0 models are usable (GPLv3 section 13); non-commercial / research-only weights are not" is not labelled as the session's own reading. It omits AGPL's network-use obligation. Whether licence terms reach separately downloaded weights depends on delivery, which is still open (#175), so the flat "not usable" may be too broad.
- **Evidence:** DECISIONS:813-815; `docs/old/TODO-2026-08-29.md:1241-1244` (#175 undecided); MODELS.md:14.
- **Fix (recommendation):** Label these as the session's reading, not legal advice. Note that AGPL's network clause applies to the AGPL part. Tie the non-commercial question to the #175 delivery decision.
- **Verifier:** It sits under an ON HOLD heading. The network clause has little effect on a desktop app, and the download point is a legal judgement, not code evidence.

**DEC-31 · Worth reconsidering: the only copy of the todo list will be an un-backed-up SQLite file in .git, in a repo with no remote** — reconsider-decision · PLAUSIBLE · found by D15c
- **Where:** `docs/DECISIONS-TO-REVIEW.md:697` (697-698)
- **What:** JW decided "The dev store stays un-backed-up". After the import, about 190 todo items, including recorded JW decisions and reviewer findings, live only in an untracked storylight-dev.sqlite in .git, and the repo has no remote. TODO.md used to be versioned with every commit. The project's own rule is that chat.txt is "never the only home for anything".
- **Evidence:** DECISIONS:697-698; `CONTRIBUTING.md:441`; `devtools.rs:35` (DB_FILE in .git); `TODO.md:36-38`.
- **Fix (recommendation):** AI recommendation, JW decides: keep the store, and commit the existing markdown export (`dev_list_todo {status:'all', format:'markdown'}`) on a cadence, e.g. from scripts/build.ps1 or when a claim is marked done. What would keep the current decision: JW judging the todo data cheap to lose. If kept, say in TODO.md that the store has no history or backup.
- **Verifier:** The facts check out, but JW already ruled on this. The risk is to dev todo data, not the catalog.

### NIT

**DEC-32 · Some entries are session narration or implementation detail, not decisions for JW** — history-narration · CONFIRMED · found by D04
- **Where:** `docs/DECISIONS-TO-REVIEW.md:155` (also :131, :155-158, :163-164, :169, :174-176)
- **What:** Lines 155-158 (TODOs one session skipped), 163-164 (the ui-smoke localStorage stub) and 174-176 (overlays tracked by name) offer JW nothing to approve or reverse. "This morning" (131, 169) loses its meaning over time.
- **Evidence:** The cited lines. Project rule: docs describe current behaviour, and history goes in commits.
- **Fix (recommendation):** Delete these bullets or move the lasting facts to CONTRIBUTING / docs/app.md. Use absolute dates.
- **Verifier:** Confirmed. Style and length only.

**DEC-33 · Garbled sentence order in the queue-replay bullet** — unclear-instruction · CONFIRMED · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:723` (717-724)
- **What:** "So a lease's final state doesn't depend on when someone next happens to call." follows the zoom-ui "Reverse:" clause but explains the replay rule at 717-720. The line also runs past the wrap width.
- **Evidence:** DECISIONS:717-724.
- **Fix (recommendation):** Move the "So..." sentence to the end of the replay sentence (after 720), and keep the zoom-ui estimate rule and its reverse as their own sentences.
- **Verifier:** Confirmed. Wording and wrap only; no rule changes.

**DEC-34 · Old-behaviour narration in decision bullets** — history-narration · PLAUSIBLE · found by D05
- **Where:** `docs/DECISIONS-TO-REVIEW.md:365` (also :320-321, :399-400)
- **What:** "The app used to take the first, tungsten, for every shot" (365), the DXGI-deadlock reason (320-321) and "My first version used request/reply ... JW rejected that" (399-400) narrate past states.
- **Evidence:** DECISIONS:320-321, :365-366, :399-400.
- **Fix (recommendation):** Reword to the current reason (e.g. "the shot's light picks the blend, per the DNG spec") and leave the history to commits 0d74819/43fcbdf and 8da7b1e.
- **Verifier:** Only the tungsten sentence is pure narration. The DXGI line and the JW-rejection line carry decision-relevant information.

**DEC-35 · History narration in decision entries** — history-narration · PLAUSIBLE · found by D06
- **Where:** `docs/DECISIONS-TO-REVIEW.md:836` (also :756, :700, :882)
- **What:** The case-insensitive key bullet (836-842), the grade-letter bullet (882-883), "what the commit-to-main rule bought before" (756) and "after leaving it on 08-30" (700) tell bug history instead of the current rule and its reverse.
- **Evidence:** DECISIONS 836-842, 882-883, 756, 699-700; the facts are in commits 6e36c81, da724e2, 03501f1.
- **Fix (recommendation):** Keep the current rule, why and reverse, and drop the narrative clauses.
- **Verifier:** Parts of 836-842 carry a current consequence (search misses people tags until a chore reaches a frame). The "no history in docs" rule is only partly in CONTRIBUTING. At most style.
