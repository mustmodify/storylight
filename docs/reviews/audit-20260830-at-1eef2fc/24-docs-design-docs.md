## Design docs and trials (DSN)

The design docs mostly still describe the plans as they stood when each was written. Many status lines no longer match what is built or what JW has ruled since. The worst gaps would send a builder the wrong way. **DSN-1**: best-of-stack's auto-reject would reject on any F, not only on the soft issue, and false Fs are already known. **DSN-2**: focus-map.md says "not started", although an unmerged branch has built step 1 and the measure it assumes has already failed. **DSN-3**: masking-trial.md, the document JW is pointed to for the ruling, still says the sky key "fixes it" and does not mention the ON HOLD findings. **DSN-4** and **DSN-6**: task-system.md and messaging.md still count announcements, and a synchronous develop_save, as "converted to messaging".

### HIGH

**DSN-1 · Auto-reject trigger (acceptability F) contradicts DECISIONS and the known false-F evidence** — contradiction · CONFIRMED · found by D14
- **Where:** `docs/design/best-of-stack.md:189` (also :208, :222)
- **What:** The doc defines auto-reject trash as any frame whose acceptability score rounds to 0/F. Acceptability is now the minimum over several issues: soft, blown, subject-blown, face-dark/bright, face-darker-than-background, face-uneven-light and face-soft. DECISIONS says the reject must look at the soft issue only. Even a soft-only F has known false positives (#69: fog and sunset frames; shallow-DoF and through-the-crowd frames from the #52 run). A builder following this doc would write reject flags and XMP to good frames.
- **Evidence:** best-of-stack.md:189-195 ("Trash = the existing acceptability score rounding to 0 / F") and :219-222. DECISIONS-TO-REVIEW.md:442-444 ("a blown F must not auto-reject a frame ... needs to look at the \"soft\" issue only"). crates/library/src/lib.rs:1431-1468 (subject and face issues feed acceptability) and :1523 (`fold(4.0, f32::min)`). docs/old/TODO-2026-08-29.md:385-395 (#69 false-F cases).
- **Fix (recommendation):** Rewrite the auto-reject bullet to use the soft issue only, and link DECISIONS 2026-08-29. Recommendation for JW to decide: hold auto-reject until #69 is solved, or limit it to frames that are soft relative to the rest of their pile. The absolute variance-of-Laplacian F band misfires on low-texture and shallow-DoF frames.
- **Verifier:** Both sides check out. Auto-reject is not built (it appears only in these docs) and the text is unchanged on current main. Kept HIGH: it writes flags and XMP to good frames. U undoes it, so it is not CRITICAL.

**DSN-2 · focus-map.md says 'not started' though a branch has built step 1 and the measure failed** — stale-status · CONFIRMED · found by D14, D15c
- **Where:** `docs/design/focus-map.md:3` (also :55-68, :135-151, :160-164, :169; `docs/old/TODO-2026-08-29.md:912-917`)
- **What:** Main's doc says "design, not started (2026-08-23)", and its first step (§7) is to extend the sharpness pass. The unmerged wt/focusmap branch already holds the map, a Raster type, the cache and the overlay, and JW renamed the feature "Sharpness map" there. Archive #187 records that three hand-made measures failed on JW's frames, so the next step is Zhuo & Sim 2011 and then S3. Main's doc names no prior art and still builds on variance of Laplacian, so a fresh session would redo the branch's work on a measure already shown to fail.
- **Evidence:** focus-map.md:3, :8-11, :160-164. docs/old/TODO-2026-08-29.md:1319-1333 (#187). `git show wt/focusmap:docs/design/focus-map.md` ("step 1 in progress (2026-08-29)", renamed Sharpness map).
- **Fix (recommendation):** Update the status line with the branch, what it holds, that it is unmerged, and the failed measures. Add a "Measure" section that cites Zhuo & Sim 2011 and S3 (Vu & Chandler), and point to #187 for the yardstick frames.
- **Verifier:** wt/focusmap is unmerged (+1247 lines over 21 files), and the only pointer to it from main is the archived TODO. The branch's own doc does not cite Zhuo & Sim either, so the Measure section has to be written fresh.

**DSN-3 · masking-trial.md still presents the sky key as the fix; the reviewer findings that put it ON HOLD are only in DECISIONS** — missing · CONFIRMED · found by D15c
- **Where:** `docs/design/masking-trial.md:227` (also :3, :168-175, :237-246, :312-329)
- **What:** The doc says the sky colour key "fixes it, and makes the small model as good as the large one", and recommendation 1 rests on that. Recommendation 3 cites DirectML at 355 ms. The reviewer found that the key returns nothing on darker skies, including a deep-blue daytime sky, but the doc's only caveat is night and dark storm skies. The reviewer also found the DirectML figures are back-to-back runs; per-frame, m2f is 565 ms, b1 278 ms and l2 451 ms. DECISIONS and #176 put the recommendation ON HOLD and then send JW to this doc to rule.
- **Evidence:** docs/DECISIONS-TO-REVIEW.md:770-774. docs/old/TODO-2026-08-29.md:1245-1253 (#176, ending "Then JW rules: docs/design/masking-trial.md"). refine.rs has not changed since the trial.
- **Fix (recommendation):** Add an ON HOLD banner to the status line that lists the reviewer's findings, or link #176. Qualify the "+key fixes it" claim and recommendation 1. Give the per-frame DirectML figures next to the back-to-back ones in the timing table and in recommendation 3.
- **Verifier:** A grep finds no "ON HOLD", no #176 and no per-frame figures in the doc. One correction to the evidence: refine.rs's last commit is d5cbd8a (2026-08-30), not e1abfc2/73a1dac. The substance holds.

### MED

**DSN-4 · task-system.md still presents 'actions publish their completions' as the action conversion, the overclaim JW rejected** — unsound-reasoning · CONFIRMED · found by D13
- **Where:** `docs/design/task-system.md:705` (also :3-9, :184-191; `README.md:248-250`)
- **What:** The §11 note says the health gate landed "alongside rather than after the action conversion; the library actions now publish their completions". That treats announcements sent after direct calls as the conversion, which was found on 2026-08-23 to be an overclaim. The top status and the §3 banner describe the bus only as publish/subscribe, and the doc never links messaging.md. README still says the conversion and then the gate are "what's next", although the gate was built on 2026-08-16 and requests on 2026-08-23.
- **Evidence:** docs/design/messaging.md:11-17 ("only added announcements after still-direct calls … this is the fix"). crates/bus/src/lib.rs:52-75 (the Requests contract). Commit 7d406f1 (2026-08-23).
- **Fix (recommendation):** In the §11 note and the top status, say what is converted: requests with one receiver for flags, pile edits, names, order, cover, Reset and Develop. Say what is not: grouping (#168), import, recycle, and the develop_save live save. Link messaging.md and CONTRIBUTING 6b, say plainly that announcements are not conversion, and fix README.md:248-250 the same way.
- **Verifier:** All quotes confirmed. Rated MED, not HIGH: the header defers to async.md and the code, and the async.md section it cites already corrects the claim.

**DSN-5 · task-system's rule 'if it changes what's on screen right now, it isn't a message' contradicts the built render thread and JW's 2026-08-29 directive** — reconsider-decision · CONFIRMED · found by D13
- **Where:** `docs/design/task-system.md:234` (also :51-53)
- **What:** §3 says SetBrightness is not a message because "routing it through a queue would add latency", and generalises that into a rule which the principle map repeats. The latency argument has no numbers, which the project treats as a known-bad argument. The built code contradicts the rule: set_params is a message on the render thread's channel, with latest-wins batching, and JW said messaging is very fast and blocking is very bad.
- **Evidence:** app/src-tauri/src/main.rs:929-933 (set_params sends render::Msg::Params). app/src-tauri/src/render.rs:1-19 ("everything that draws into it reaches it as a message on one channel"). CONTRIBUTING.md:380-388 (message cost under 0.01 ms; "adds a hop … is not a measurement").
- **Fix (recommendation):** Recommendation for JW to decide: retire the general rule. Replace it with the as-built shape: on-screen changes are messages to the render thread, coalesced latest-wins, and never awaited on the window thread. Point to render.rs and CONTRIBUTING 6b, and keep only the measured part of the claim (the shader redraw takes about 0.5 ms).
- **Verifier:** The contradiction holds: the render channel is a queue, even though it is not the crates/bus bus. Rated MED because the header says the code wins where they disagree.

**DSN-6 · Develop is called 'requests and undoable', but the live save is still a direct synchronous command and there are two writers** — inaccurate · CONFIRMED · found by D13
- **Where:** `docs/design/messaging.md:3`
- **What:** The status says Develop edits are requests, and item 2 describes only develop/set. During a drag, the UI still saves through `invoke('develop_save')`. That is a synchronous Tauri command, so the catalog is written on the window thread. The develop/set receiver also writes the "after" state, so the same row has two writers on two paths. messaging.md never mentions develop_save.
- **Evidence:** ui/develop.js:1580, :1600. app/src-tauri/src/main.rs:1020-1030 (a synchronous `#[tauri::command]` that calls cat.develop_set). app/src-tauri/src/sync_commands.rs:36 ("catalog write, order matters: TODO #166(d)"). mutations/develop.rs:1-10, :74-76.
- **Fix (recommendation):** In messaging.md, state that live saves still use the synchronous develop_save, and add that to "Not done yet". Recommendation for JW to decide: make the live save a request on the develop receiver, or on a sibling topic with one receiver. That gives #166(d) its sequenced queue, takes the catalog write off the window thread, and leaves one writer per edit.
- **Verifier:** Confirmed. The gap is acknowledged only in a code comment (mutations/develop.rs:5-7); the design doc's status overclaims.

**DSN-7 · messaging.md's request/reply mechanics are stale since 9078f98 (bus_await is deleted; UI replies arrive as never-dropped broadcasts)** — stale-status · CONFIRMED · found by D13
- **Where:** `docs/design/messaging.md:35` (also :25, :29-31; `CONTRIBUTING.md:370` still names bus_await)
- **What:** The doc says "bus_await collects the reply" through a private waiting channel. bus_await was deleted on 2026-08-29: a UI request now settles when its `<topic>/done` reply arrives over the bridge. The table calls broadcast "best-effort; drops when flooded" without saying that replies are exempt; they go through deliver(), which never drops. The doc also presents bus().call as a peer of request, without JW's order of preference.
- **Evidence:** Commit 9078f98 ("No waiting on the bus … the bus never drops a reply"). crates/bus/src/lib.rs:563-571. app/src-tauri/src/bus_bridge.rs:91-112. tools/ui-smoke/checks.js:1084.
- **Fix (recommendation):** Rewrite the JS bullet: bus_request queues the request with a UUID minted by the UI, and Bus.request settles on the reply broadcast (it logs after 10 s and fails after 60 s). Note in the table that replies are never dropped. Link CONTRIBUTING 6b, and say bus().call is for MCP-style callers only.
- **Verifier:** Confirmed. bus().call still exists (lib.rs:501), so only the framing is stale, not the API.

**DSN-8 · task-system §3 note and §15 status cite library_update_pile and 'still-existing' merge/split commands; both are gone, but two other dead welded commands remain** — stale-status · CONFIRMED · found by D13
- **Where:** `docs/design/task-system.md:228` (also :844-849, :217-226)
- **What:** The doc says the UI's pile actions call library_update_pile, and that the merge and split commands "still exist". library_update_pile is gone (pile edits are pile/update requests), and merge and split were deleted in 92cb7d2. Not covered by any doc: library_new_pile and library_dissolve_pile are still registered with no UI caller. They write the catalog directly, record no undo entry, publish no pile/changed, and end in a full library_scan.
- **Evidence:** No library_update_pile appears in app/ or ui/. 92cb7d2 (2026-08-23). app/src-tauri/src/library_cmds.rs:1366-1406. main.rs:1740-1741.
- **Fix (recommendation):** Update both passages: pile edits are pile/update requests, and merge and split are deleted. Flag library_new_pile and library_dissolve_pile as dead welded commands to delete, so nobody wires them back up and bypasses undo.
- **Verifier:** Confirmed by grep across app/, ui/ and crates/. Nothing in ui/ calls the two remaining commands.

**DSN-9 · Import is listed as a gated chore in task-system §7, but it is an action that is paced** — contradiction · CONFIRMED · found by D13, D15c
- **Where:** `docs/design/task-system.md:552` (also :744; `docs/async.md:286-288`)
- **What:** §7 lists import among the gated run_blocking chores. Since JW's 2026-08-23 ruling, import is an Action: it is never held at red and is instead paced at 200 ms (orange) or 500 ms (red). Decision #25's reversal example ("e.g. import as an action") describes a change already made. Neither doc lists the post-import analysis chore, which is gated.
- **Evidence:** app/src-tauri/src/ingest_cmds.rs:292 (class: Action), :357-363 (post-import analysis is a Chore). tasks.rs:548-550, :601-605 (pace_for).
- **Fix (recommendation):** Remove import from the gated list and add the post-import analysis pass. Note that import is paced via tasks::pace, and reword #25's reversal example to say import has already been reclassified.
- **Verifier:** Confirmed. The practical cost is modest.

**DSN-10 · best-of-stack.md's face plan contradicts JW's 2026-08-29 'no weights' ruling and calls built work unbuilt** — contradiction · CONFIRMED · found by D14, D15c
- **Where:** `docs/design/best-of-stack.md:132` (also :80-86, :108-122, :145-148, :177-178; `crates/library/src/lib.rs:1302-1303`)
- **What:** The doc plans a high-weight face sub-score "with the global terms renormalized". It says the ONNX seam and the detectors are not built, and that people shots rank on global sharpness and exposure only. JW ruled on 2026-08-29 that face and subject problems are named issues that may cap exposure, with "no weights", and that is built. The doc also plans a bundled Tier 1 verified with blake3, but bundling is undecided (#175) and the code uses sha256.
- **Evidence:** docs/DECISIONS-TO-REVIEW.md:563-570, :646-651. crates/library/src/lib.rs:1321-1350 (rank_parts caps exposure by subject_light_score). Cargo.toml:4 (crates/vision is a default member). MODELS.md and fetch-models.ps1 use sha256.
- **Fix (recommendation):** Replace "How faces enter the rank score" with JW's ruling (issues plus caps, no weights) and link the DECISIONS entry. Mark the face model plan as superseded by person-detection-trial.md and the 2026-08-29 ruling. Split "Deferred — need a model" into built and open, and note that Tier-1 bundling is undecided (#175).
- **Verifier:** Lowered from HIGH to MED. wt/facerank has since merged with no new weight, and main no longer has the "renormalized" text. Line 114 ("faces not yet considered"), line 149 (blake3) and the lib.rs comment are still stale.

**DSN-11 · masking.md is stale on the pipeline and never points to the masking trial that superseded its AI-mask recommendation** — stale-status · CONFIRMED · found by D14, D15c
- **Where:** `docs/design/masking.md:208` (also :3-6, :33-35, :274-288)
- **What:** Section 5's facts "checked against the code" are out of date in three ways. Params is now 15 vec4s, not nine, and the slot it calls unused (vig_grain.w) is now the preview flag. Zoom and full-res zoom are built. #151 is no longer blocked on #80, because the ort runtime ships. masking.md also never links masking-trial.md, and its AI-mask recommendation (SAM, CRF, vectorise to a path) is not reconciled with the trial's (EfficientViT B1 plus a colour key, store the computed raster).
- **Evidence:** pipeline_common.wgsl struct Params (15 vec4 fields). display.wgsl:338. Archive #77 done 2026-08-23. Cargo.toml:4. masking-trial.md:312-340. A grep for "masking-trial" does not find masking.md.
- **Fix (recommendation):** Update section 5 (Params size, zoom built, vig_grain.w in use). Add a status line that links masking-trial.md and the ON HOLD decision (#176). Mark recommendation 5 (AI masks author a vector shape) as unresolved against the trial's "store the computed mask", and update the #151/#80 gate in section 7.
- **Verifier:** Confirmed. That zoom is built was taken from the archive entry, not re-checked. The wgsl comment at line 23 still says "w: unused".

**DSN-12 · color-profiles.md (required reading for pipeline work) lists #124 as open and omits the 2026-08-29 default-look changes** — stale-status · CONFIRMED · found by D14, D15c
- **Where:** `docs/design/color-profiles.md:3` (also :8-15, :82-91, :171-182)
- **What:** The doc says the profile choice is not remembered (#124) and lists where to store it as undecided. #124 was done on 2026-08-23, stored as `profile` in the params blob, as recommended. The doc omits the 2026-08-29 decisions: Adobe Standard as the default, the fitted base tone curve, gets_base_look and adobe_standard_direct. It is also silent on the fact that DCP calibrations were not blended until 08-29.
- **Evidence:** docs/old/TODO-2026-08-29.md:482-485. docs/DECISIONS-TO-REVIEW.md:350-376. crates/pipeline/src/lib.rs (gets_base_look, adobe_standard_direct). crates/pipeline/src/color.rs (from_dcp_for_light).
- **Fix (recommendation):** Mark #124 as built and the storage question as settled. Add a "Default look (2026-08-29)" section, or link the DECISIONS entry. Say that the dual-illuminant work in 2026-09 covered the camera matrix, and that DCP blending landed on 2026-08-29.
- **Verifier:** Confirmed. pipeline.md:230 makes this doc required reading. "Dual illuminant — done" is true for the camera matrix but misleading for DCPs.

**DSN-13 · 'Already validated' sharpness metric and one-frame weight tuning** — unsupported-claim · CONFIRMED · found by D14
- **Where:** `docs/design/best-of-stack.md:61` (also :66-73)
- **What:** The doc calls variance-of-Laplacian sharpness "already validated" and gives it 0.60 of the rank. The project's own evidence says otherwise. #69 records false Fs on low-texture and shallow-DoF frames. #52 records rank_stack's winner disagreeing with JW's eye in 4 of 5 piles. The weights were moved to satisfy one frame in one burst.
- **Evidence:** docs/old/TODO-2026-08-29.md:210-220 (#52), :385-395 (#69). focus-map.md:36-38, :66-68.
- **Fix (recommendation):** Replace "already validated" with the known limits and link #69 and #52. Say the weights were set from one frame's example against JW's rule, not fitted. Note that #52 (4 of 5 piles wrong) is the open quality problem for ranking.
- **Verifier:** "Already validated" is the real defect. The weights are labelled "initial guess" and the tuning paragraph is open about its single example, so the "calibration presented as tuning" charge is partly overstated.

**DSN-14 · auto-and-fix-it says the model runtime, subject tags and face boxes are unbuilt** — stale-status · CONFIRMED · found by D14, D15c
- **Where:** `docs/design/auto-and-fix-it.md:171` (also :3-6, :19, :182-188, :195-197)
- **What:** The doc says subject tags and Fix it need the model runtime (#80), and that bounding boxes are "not yet investigated". ONNX Runtime is in the default build. The person, people, face and no-people tags come from the detectors, and person and face boxes (with landmarks) are stored and drawn. The status line lists only #120 as built.
- **Evidence:** crates/library/src/tags.rs:10-11, :47-51. crates/library/src/presenter.rs:63-86. DECISIONS-TO-REVIEW.md:561-650.
- **Fix (recommendation):** Update the status line and the Semantic tags, Bounding boxes and Sharpness-and-skin sections. Subject tags and face boxes exist; scene tags and skin-aware sharpening remain. Fix it's blocker is now the teacher model and its licence, not the runtime.
- **Verifier:** Confirmed. Scene tags and skin-aware sharpening are still unbuilt, as stated.

**DSN-15 · Request ordering is per topic, not across the catalog: a change followed quickly by Ctrl+Z can reach the undo receiver first** — unsound-reasoning · PLAUSIBLE · found by D13
- **Where:** `docs/design/messaging.md:26` (also `docs/design/mutations-refactor.md:79-81`, `docs/design/task-system.md:376-377`)
- **What:** Hypothesis: "FIFO per receiver" holds only within one topic. Each topic has its own receiver thread, so a flag followed quickly by Ctrl+Z sends two requests to two threads, and they compete for the catalog mutex in either order. If the undo commits first, it would undo the previous entry rather than the flag. mutations-refactor.md treats holding the mutex as the depth-1 write serialisation, which confuses mutual exclusion with ordering.
- **Evidence:** app/src-tauri/src/mutations/mod.rs:35-70 (one bus().receive per topic). crates/bus/src/lib.rs:421-437 (one inbox and one thread per receiver). ui/library.js:2234 (flag/set, not awaited), :2349 (history/undo). Inferred from the code; not reproduced in the app.
- **Fix (recommendation):** Document that ordering is guaranteed only within a topic. Recommendation for JW to decide: give all catalog mutations, including undo and redo, one receiver thread, or have the UI wait for in-flight requests before it sends history/undo. Correct mutations-refactor.md:79-81.
- **Verifier:** The code side is confirmed and the wrong-entry undo is inferred. It is most likely with slow receivers (pile/update, pile/reset) or with MCP and the UI acting at once.

### LOW

**DSN-16 · mutations-refactor.md says 'planned, not active', but its core is built, and its 'thin Tauri command' shape contradicts the messaging design** — stale-status · CONFIRMED · found by D13
- **Where:** `docs/design/mutations-refactor.md:1`
- **What:** The mutations/ registry and CatalogTx are built, and mutations/mod.rs cites this doc's directory layout. The plan says each mutation is called from a "thin" `#[tauri::command]`. As built, the sender posts a request and a bus receiver calls the mutation. The planned file names, the "#42–#44 below" reference, the unnamed "§14 note" and the #102 "3 unlinked copies" line are all stale.
- **Evidence:** app/src-tauri/src/mutations/mod.rs:1-14, :16-22. crates/catalog/src/lib.rs:364, :1523 (added in 11bdd88). Commit d2d65c9 (develop_js_sends_only_fields_that_exist).
- **Fix (recommendation):** Change the status to "partly built" and list what exists. Replace the thin-command line with "a request topic with one receiver (messaging.md)". Update the file list and fix the #42-#44, §14 and #102 references.
- **Verifier:** Downgraded: the banner at lines 3-9 already warns readers to check the code before acting. The §14 reference resolves to task-system.md:768.

**DSN-17 · The attribution legend's 'this session' (2026-08-09) is reused for decisions made by later sessions** — attribution · CONFIRMED · found by D13
- **Where:** `docs/design/task-system.md:84` (also :22, :456, :742-744; `docs/design/mutations-refactor.md:48`)
- **What:** The legend defines "this session" as the 2026-08-09 conversation. Decisions #23, #24 and #25 and the §7 notes also say "this session", but they come from later sessions. Other design docs cite §12 as the attribution convention, so the ambiguity spreads to them.
- **Evidence:** task-system.md:84-86, :742-744. mutations-refactor.md:48. masking.md:16.
- **Fix (recommendation):** Replace "this session" with dated session labels (for example "bus session 2026-08-16"), and amend the convention to require dates.
- **Verifier:** git blame dates #23, #24 and #25 to 2026-08-16, 2026-08-22 and 2026-08-23. Only #25 carries a date of its own.

**DSN-18 · The score-to-letter description says 'rounding', but the code uses cut points (F below 0.7)** — inaccurate · CONFIRMED · found by D13
- **Where:** `docs/design/task-system.md:447`
- **What:** The doc says the letter is read off the score "by rounding". The code uses cut points (A ≥3.5, B ≥2.5, C ≥1.5, D ≥0.7, F otherwise), so 0.5-0.69 is an F, not a D. The doc's own as-built line (~512) says red is below 0.7, so the doc contradicts itself, and :508-509 ("2 throttles") are also out of step.
- **Evidence:** crates/metrics/src/lib.rs:76-77, :99. The test bands_follow_the_score_table at :427-436.
- **Fix (recommendation):** State the cut points, as storylight_grade::letter does.
- **Verifier:** Confirmed. Lines 508-509 are only partly flagged inline.

**DSN-19 · messaging.md's status line is dated and incomplete (no pile order; 'schema v13'; 'not yet tried in the running app')** — stale-status · CONFIRMED · found by D13
- **Where:** `docs/design/messaging.md:3`
- **What:** The status line is dated 2026-08-23. It omits pile order (added 2026-08-29) and says schema v13, though the current schema is v14. It still says "Not yet tried in the running app", and nothing says whether a human check happened or where one is tracked.
- **Evidence:** crates/catalog/src/schema.rs:30 (CURRENT_VERSION = 14). Commit 47e99c8 edited this file without updating the status line.
- **Fix (recommendation):** Refresh the status: list pile order, write "schema v13+; current v14", and either record the in-app check or link its REVIEWS-WANTED entry.
- **Verifier:** Confirmed. "Pile edits" arguably covers reordering, but the status is stale either way.

**DSN-20 · +key refinement cost overstated about 2x by the example's per-megapixel maths** — inaccurate · CONFIRMED · found by D14
- **Where:** `docs/design/masking-trial.md:194`
- **What:** The doc gives the colour key plus full-resolution filter as 721 ms/MP, "~32 s per 45 MP mask". The example divides the time by the crop plus the guided-filter margin (about 0.30 MP), but the code also filters a 128 px key margin (about 0.65 MP). So the figure is about 2.15x too high: roughly 15 s per 45 MP, not 32 s.
- **Evidence:** crates/vision/examples/mask_trial.rs:822 (`mp = (side + 4*gff_radius + 4)^2`), :349 (`margin = 2*r + 2 + key_radius`), :824.
- **Fix (recommendation):** Correct the +key row, or mark it as overstated, and fix the example to divide by the region it actually filters. The conclusion that refinement needs real engineering stands either way.
- **Verifier:** The arithmetic is confirmed (512→804 px side). LOW because the doc already calls these figures an upper bound.

**DSN-21 · person-detection-trial contradicts its own status line in places** — stale-status · CONFIRMED · found by D14
- **Where:** `docs/design/person-detection-trial.md:286` (also :232-235; `docs/DECISIONS-TO-REVIEW.md:552-555`)
- **What:** The status line says the detectors now run in the analysis decode. "Not verified" still says "No feature uses this yet", and "Build cost" says the crate is outside default-members and nothing depends on it. Both are now false.
- **Evidence:** person-detection-trial.md:3-8, :232-235, :286. Cargo.toml:4. crates/library/Cargo.toml:26. crates/library/src/subjects.rs:1-30.
- **Fix (recommendation):** Mark both lines as true at the time of the trial, or update them.
- **Verifier:** Confirmed. The status disclaimer ("the trial as it was run") softens it. DECISIONS:552 was not checked.

**DSN-22 · Wrong tie-break description; session-relative status wording** — inaccurate · CONFIRMED · found by D14
- **Where:** `docs/design/best-of-stack.md:152` (also :3-4, :145-148, :194)
- **What:** The doc says rank ties are broken "by sharpness, then filename". The UI breaks ties by capture order. The "Draft v0.1 (… autonomous overnight session)", "tonight" and "Not built tonight" wording reads as one session's diary, not as current state.
- **Evidence:** ui/library.js:1622-1640 (`br - ar || a.i - b.i`).
- **Fix (recommendation):** State the real tie-break, or change the code if sharpness first was intended. Replace the session wording with a current status line (built / designed / open).
- **Verifier:** Confirmed. No sharpness tie-break exists anywhere.

**DSN-23 · Old-bug history kept in design docs** — history-narration · CONFIRMED · found by D14
- **Where:** `docs/design/color-profiles.md:28` (also :116-117, :122-140; `docs/design/focus-map.md:75`)
- **What:** Passages such as "What was broken (fixed 2026-08-15)", "the one this document originally implied" and "Three things were confidently wrong before adversarial review" narrate history, which belongs in commit messages. The lasting facts should stay, restated as current constraints and pitfalls.
- **Evidence:** color-profiles.md:28-37, :116-117, :122-140. focus-map.md:75-76.
- **Fix (recommendation):** Rewrite these as current constraints and pitfalls (rawler xyz_to_cam, normalise in sRGB, `cargo check --tests`, valScale), and drop the before/after narration.
- **Verifier:** The text is as quoted. The rule is stated in the repo only for lists (CONTRIBUTING.md:452-458), so this sits closer to NIT-LOW.

**DSN-24 · Mask2Former DirectML recommendation rests on a back-to-back figure that does not fit on-demand use** — unsound-reasoning · PLAUSIBLE · found by D14
- **Where:** `docs/design/masking-trial.md:325` (also :164-175, :201, :307-309)
- **What:** Recommendation 3 uses 355 ms as the test for which machines get the large model. That is the median of 3 back-to-back runs on one frame after a warm-up. Masks are made on demand (recommendation 4), so the hypothesis is that the first mask costs the 3.5-4.5 s session start plus first-run compilation, and that per-frame runs are slower, as the person trial measured.
- **Evidence:** crates/vision/examples/mask_trial.rs:678-694 (the bench is 3 runs on frame 0). person-detection-trial.md:183-186.
- **Fix (recommendation):** Label 355 ms as back-to-back with n=3 on one frame. Measure the cold path and a per-frame DirectML loop, and use session creation plus first-run time as the machine test.
- **Verifier:** The doc does disclose the session cost (:309). The 2x loop penalty is an analogy from the person trial, not a measurement. This is optional-download guidance.

**DSN-25 · Noise-correction proposal assumes white noise the preview does not have** — unsound-reasoning · PLAUSIBLE · found by D14
- **Where:** `docs/design/focus-map.md:140` (also :55-62)
- **What:** Hypothesis: subtracting 20σ² is correct only for spatially independent noise. Camera previews have been through in-camera noise reduction and JPEG, which make the noise spatially correlated, so a fixed factor would mis-correct. Established estimators (Immerkær 1996; wavelet MAD, Donoho) are not cited. Minor: "raw sharpness values" (:55) conflicts with the 2.7 KB size, which implies one byte per cell.
- **Evidence:** focus-map.md:55-62, :140-151.
- **Fix (recommendation):** Label the correction as valid for raw-sourced data only. Measure it on JW's ISO series before adopting it, cite the prior art, and state the per-cell storage format.
- **Verifier:** The reasoning is sound but unmeasured. The doc hedges ("For even noise", "proposed"). As a proposal it costs little.

**DSN-26 · The 'reverse-engineer sliders from a brightness curve' bridge overstates what a curve can show** — unsound-reasoning · PLAUSIBLE · found by D14
- **Where:** `docs/design/auto-and-fix-it.md:52` (also :76-93)
- **What:** A 1D brightness map can recover only the tone sliders. Texture, clarity, dehaze, encrisp, vignette, grain and colour are also global sliders, so a fuzzy curve does not measure "what global sliders cannot express". "Fast enough across the whole library" is unmeasured, and prior art (Tseng et al. 2019; Bychkovsky et al. 2011) is not cited.
- **Evidence:** auto-and-fix-it.md:52-68. crates/pipeline/src/shaders/pipeline_common.wgsl:20-25.
- **Fix (recommendation):** Restrict the curve-fit claim to the tone sliders. Fit the rest by rendering through our pipeline (an image-space fit), label the speed claim as an estimate, and cite the prior art.
- **Verifier:** A valid critique of a brainstorm-stage note that is unlikely to cost time soon.

**DSN-27 · Colour key tuned on its test frames; established matting and refinement methods not tried** — unsupported-claim · PLAUSIBLE · found by D14
- **Where:** `docs/design/masking-trial.md:227` (also :96-104, :312-319, :383-385)
- **What:** Hypothesis: the headline result is optimistic. The key's spread was widened from 0.1 to 0.2 to fix T1A9133, one of the frames it is then judged on, and "Not verified" does not mention that. Alpha matting, sky-replacement refinement and DenseCRF (named in masking.md §3) are missing from "Not tried".
- **Evidence:** crates/vision/src/refine.rs:166-216. person-detection-trial.md:292.
- **Fix (recommendation):** Add the spread fit and the number of sky crops inspected to "Not verified". Add the matting and CRF options to "Not tried", with reasons, before JW rules on recommendation 1.
- **Verifier:** The gaps are real but largely subsumed by the #176 hold (see DSN-3).

**DSN-28 · Provider-agreement claim is not what the example checks** — unsupported-claim · PLAUSIBLE · found by D14
- **Where:** `docs/design/masking-trial.md:201` (also :354)
- **What:** The doc says DirectML coverage "matched the CPU's to 4 decimals". mask_trial records coverage only for the first provider and flags only differences above 0.01. So the comparison was presumably made by hand across separate runs, and mean coverage does not show that the masks match pixel by pixel.
- **Evidence:** crates/vision/examples/mask_trial.rs:24-27, :714-726.
- **Fix (recommendation):** Say how the comparison was made, and call mean-coverage agreement a weak check.
- **Verifier:** Confirmed that one run cannot show 4-decimal agreement. The design conclusion stands.

**DSN-29 · 'Lightroom compatibility is a courtesy … nothing bought' sits uneasily with the profile decision** — unsound-reasoning · PLAUSIBLE · found by D14
- **Where:** `docs/design/auto-and-fix-it.md:113`
- **What:** FiveK's Adobe slider values would buy free labels that avoid the ill-conditioned inverse fit, which the doc itself names as the risk. They would also give a slider mapping that LR-edited libraries arguably need.
- **Evidence:** auto-and-fix-it.md:109-117. color-profiles.md:39-54.
- **Fix (recommendation):** Keep the recommendation but state the trade honestly. Note that FiveK values could seed the fit as a cheap initial guess.
- **Verifier:** The free-labels point is valid. The link to color-profiles is weaker, so this is partly a judgement call.

### NIT

**DSN-30 · Person trial's 'back-to-back' figures interleave detectors** — inaccurate · CONFIRMED · found by D14
- **Where:** `docs/design/person-detection-trial.md:159`
- **What:** "30 runs in a row on one frame" is really 30 rounds, each running every detector in turn, so one model's runs are not consecutive. The warm-up ran on a flat grey image.
- **Evidence:** crates/vision/examples/person_trial.rs:313-318, :331-339.
- **Fix (recommendation):** Describe it as "30 rounds of all detectors on one frame".
- **Verifier:** Confirmed. The GPU stays busy either way, so the conclusion likely holds.
