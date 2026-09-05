# Documentation audit — summary

**Method.** This audit checked the Markdown docs of Storylight at snapshot `1eef2fc` (2026-08-30). Fifteen doc reviewers (D01-D15, plus a second pass, D15c) covered every tracked `.md` file. The frozen archives in `docs/old/` were skipped, except `docs/old/TODO-2026-08-29.md`, which is still the live todo import source. Each reviewer read with five lenses:
- **accuracy:** does the doc match the code and git history?
- **currency:** are its status lines still true?
- **consistency:** does it agree with the other docs?
- **reasonableness:** do its claims and decisions rest on evidence?
- **usability:** can a fresh session follow its instructions safely?

Reviewers raised 284 findings. Each finding then went to an adversarial verifier who checked both sides. After merging and dropping, 242 were kept (196 confirmed, 46 plausible) and 3 were refuted. A separate code audit checked routine doc accuracy for the architecture and design docs; its findings use the `DOC-` prefix and are not repeated here. The full write-ups are in the section files `20-docs-process.md` (PRC), `21-docs-decisions.md` (DEC), `22-docs-trackers.md` (TRK), `23-docs-architecture-docs.md` (ARC), `24-docs-design-docs.md` (DSN) and `25-docs-doc-consistency.md` (DXC). Main has moved on since the snapshot (facerank and rawblown are now merged), so a few items may have changed. Recheck each one before fixing it.

## Counts

| Area | CRITICAL | HIGH | MED | LOW | NIT | Total |
|---|---|---|---|---|---|---|
| Process docs (PRC) | 0 | 2 | 9 | 26 | 2 | 39 |
| DECISIONS-TO-REVIEW (DEC) | 0 | 2 | 6 | 23 | 4 | 35 |
| Open trackers (TRK) | 0 | 2 | 9 | 28 | 7 | 46 |
| Architecture and product docs (ARC) | 0 | 2 | 21 | 19 | 1 | 43 |
| Design docs and trials (DSN) | 0 | 3 | 12 | 14 | 1 | 30 |
| Cross-doc consistency (DXC) | 0 | 4 | 19 | 23 | 3 | 49 |
| **Total** | **0** | **15** | **76** | **133** | **18** | **242** |

No finding was rated CRITICAL. Most findings are stale status lines and facts that have drifted between docs. The HIGH findings are instructions that would make a session do something harmful (kill JW's app, write a column whose edits never stamp, auto-reject good frames), or that silently lose tracked work.

## Fix first

All 15 HIGH findings, roughly in order of harm:

1. **DXC-1**: `docs/architecture/shell.md:19`. The "stop only the dev build" command (`Where-Object Path -like '*\target\debug\*'`) also force-kills JW's main-checkout app, and pending sidecar writes are lost. app.md and README say "kill it first". Replace all three with "kill only the PID you launched; ask JW to close his".
2. **ARC-1**: `docs/architecture/data.md:127`. This tells builders to add new content columns to `EDITED_BY`, but that list only feeds the v6 migration. A column added that way never stamps `edited_at`. Document the real step instead: a new migration that recreates the `photos_edited` / `develop_edits_edited` trigger.
3. **DXC-2**: `TODO.md:37` and others. Four docs give four different answers about where the todo list lives. The import is compiled in and runs once, so an exe built before the latest archive edit silently drops #174-#191. State that the archive is the live list until the store exists, and say which exe must create the store.
4. **PRC-1**: `TODO.md:30`. "An edit there is imported" is wrong. JW's main-checkout exe on disk (built 15:01, before `1eef2fc`) meets the stated condition but would drop #187-#191. Fix the condition. Recommendation: hash the imported text and warn on mismatch.
5. **TRK-2**: `docs/old/TODO-2026-08-29.md:261` and others. The importer marks every `~~struck~~` item done, so open work written inside struck items disappears. Examples: #56's MCP bus-event notifications and #60's mtime-based scan epoch. Split the open halves into their own items before the store is created.
6. **TRK-1**: `docs/REVIEWS-WANTED.md:18`. The queue says "(none waiting)", but six code commits merged after the 08-30 review were never queued. They include the fixes for two HIGH findings and `4e3d774` ("NOT compiled or verified"). Queue them.
7. **PRC-2**: `docs/guides/creating-html-photo-albums-hosted-on-github.md:38` and the album skill. Neither says that `render_frames` ignores Develop edits and crops, so an edited set goes public unedited. Say so, and tell the assistant to ask the user.
8. **DSN-1**: `docs/design/best-of-stack.md:189`. Auto-reject is defined as acceptability rounding to F. Acceptability now includes blown and face/subject issues, and DECISIONS says auto-reject must use the soft issue only. Rewrite the bullet before anyone builds it.
9. **ARC-2**: `docs/async.md:252`. The bus "Producers" list names topics nobody publishes and says only flags are requests. That steers new mutations toward command-plus-announcement. Split the list into requests and facts.
10. **DEC-2**: `docs/DECISIONS-TO-REVIEW.md:848`. "Actions never run the detectors" is false: the Analysis view and `get_frame_analysis` detect, and they can wait behind the chore's detector session. Correct the entry and put the on-demand question to JW.
11. **DEC-1**: `docs/DECISIONS-TO-REVIEW.md:22`. Grouping-by-message (#168) is called "Applied", but the UI still awaits `library_scan_progress`. Mark it "decided, not built".
12. **DXC-3**: `docs/async.md:274`. README ranks good neighbour above actions, but the gate docs and `tasks.rs` let actions skip the health gate as "principle 3 over 2". JW needs to rule on the order (see the recommendations below).
13. **DXC-4**: `README.md:180`. README's empty-tile rule ("not rendered until its thumbnail is in hand") reverses JW's recorded bar and the shipped placeholder, and it still says none of the three rules is met. Use async.md's wording.
14. **DSN-2**: `docs/design/focus-map.md:3`. The doc says "not started", but unmerged `wt/focusmap` has built step 1 and the measure it assumes has failed (#187). Update the status and add a Measure section that cites Zhuo & Sim and S3.
15. **DSN-3**: `docs/design/masking-trial.md:227`. The doc still says the sky key "fixes it" and quotes back-to-back DirectML timings, while DECISIONS puts the recommendation ON HOLD and sends JW to this doc to rule. Add the hold banner and the per-frame figures.

Next in line, each MED but with a concrete trap: ARC-16 (pipeline.md's cross-thread MoveWindow brings back the hang), ARC-17 (putting a chore on `index_pool` repeats the scan starvation), DXC-18 / ARC-13 (data.md says the next migration is v14, but v14 is taken), PRC-5 (two cargo queues with no precedence rule), PRC-7 / DXC-5 / DXC-12 (`build.ps1` and the README/app.md commands ignore `-j 2`).

## Trackers to clean up

Items listed as open, unbuilt or pending that are actually done. Each is listed with the finding that shows it. The reverse problem is worse. Open work is hidden inside items marked done (TRK-2), and fixes count as closed without review (TRK-1). Fix those two first.

**CODE-REVIEW-FINDINGS.md**
- #38, import bypasses seed_sidecars: fixed in `84b66c2` (TRK-12).
- #29, display-name fallback: fixed in `1a2e66a` (TRK-13).
- #33, five copies of the media predicate: fixed in `83877f2`; only slcli's inline check remains (TRK-14).
- #35, a renamed slider silently stops LR export: now caught by two tests; only a refactor idea remains (TRK-15).

**docs/old/TODO-2026-08-29.md** (still imported, so this matters)
- #61, "one flat date-sorted list": collections have nested since `892cc20`; narrow the item to non-collection folders (TRK-6).
- #184, empty `storylight-wt\license` folder: gone (TRK-32).
- #140, manual pile reorder: built 2026-08-29 but not struck (TRK-30).
- #52 lists #162 and #163 as open: both done 2026-08-23 (TRK-21).
- #80 runtime, #120 people/face tier, #121 "boxes not investigated", and the #80 gating in #151 and #162: the ONNX runtime, person/face tags and boxes ship (TRK-4).
- #56, undo/attribution "still open": done; only the confirm policy and the notifications remain (TRK-22).
- Loading-screen note, "#136 is still open": #136 is struck done (TRK-33).
- #170, colourfulness candidate: built in `da724e2` (TRK-34).
- #134, "needs a rebuild to verify": stale caveat (TRK-42).
- #164, focus map "Design, not started": built on unmerged `wt/focusmap` and tracked again as #187 (TRK-9). This one is not done on main.

**docs/DECISIONS-TO-REVIEW.md**
- The "waiting Bus.request is TODO #169": #169 done 2026-08-29 (DXC-10).
- open_image's GPU half "still on the window thread": the render thread replaced that (DEC-3, DXC-22).
- #101, slcli keeps its own extension lists: reversed the same day in `0228ddb` (DEC-11).
- Max zoom "until #146 step 2": step 2 is built (DEC-13).
- Persontrial entry, "vision out of the default build": both claims false, and the entry is superseded (DEC-9).
- Entries JW has already ruled on still sit in the queue: lines 435, 532, 563, 646, 662, 807 and 863 (PRC-3, DEC-7).

**docs/REVIEWS-WANTED.md**
- One "Notes left" block says no findings are left, but it is still there (DXC-40). Two 10-07 items have changed shape (TRK-19).

**Docs that call shipped work unbuilt or open**
- README, pile MCP tools "not built": shipped 2026-08-23 (ARC-10, DXC-9).
- README, health gate "what's next": built (ARC-11).
- README / app.md, Develop undo "session only": persisted since `3a3d2b8` (ARC-12, DXC-20).
- Four docs, last collection "not restored": restored since `ed4b9e5` (DXC-21).
- app.md Known gaps: the base tone curve, thumbnail cache eviction, sharpness-only quality, auto-advance, collection restore, person/face tags and the keymap settings UI are all closed (ARC-14).
- README, full-res zoom demosaic "still ahead": built (DXC-26).
- task-system.md / async.md / mutations-refactor.md, first real collection cycle (#52) "not done": ran 2026-08-23 (DXC-15).
- task-system.md, `library_update_pile` and the merge/split commands "still exist": gone (DSN-8).
- color-profiles.md, #124 open: done 2026-08-23 (DSN-12).
- auto-and-fix-it.md and best-of-stack.md, detectors and face boxes "unbuilt": built (DSN-14, DSN-10).
- mutations-refactor.md, "planned, not active": its core is built (DSN-16, TRK-5).
- CONTRIBUTING §6a, decode problems in the present tense: fixed in #165 (PRC-13). CONTRIBUTING §6b and messaging.md still name `bus_await`, which was removed (PRC-19, DXC-37).
- Incident doc, the three "wipe suspect" findings "are real code weaknesses": fixed by 2026-08-09 (PRC-23).

## Decisions JW may want to revisit

These are AI recommendations, not rulings. Each needs JW's call.

**Process and tooling**
- **PRC-7**: Enforce the `-j 2` limit in `.cargo/config.toml` (`[build] jobs = 2`) instead of relying on memory. It would also apply to JW's own terminal builds. To reverse it, remove the line or pass `-j`.
- **DEC-31**: The dev store will be the only copy of the todo list: un-backed-up, in `.git`, in a repo with no remote. Recommendation: commit the markdown export on a cadence. JW keeps the current ruling if he judges the todo data cheap to lose.
- **DEC-21**: Have the relay send `list_changed` when dev mode is toggled. Today the decision text omits the two ways a session can already reach the `dev_` tools.

**Product behaviour**
- **DEC-5**: Import, the heaviest disk writer, has no disk-full stop and no free-space check. Recommendation: compare `bytes_total` with free space before importing, or stop at DiskFull.
- **DEC-10**: `EVENT_EDITS` holds a lock across a full card rescan, which goes against JW's 08-29 no-locking-while-waiting ruling. Narrow the lock to the read-modify-write.
- **DEC-25**: Sharpening Amounts saved before 08-29 now render about 8.8x stronger, and there is no migration. Rescale them once, or recheck on a second frame first.
- **DEC-26**: Revisit "left before the scan started, start nothing" once #168 provides one owner per folder.
- **DEC-27**: Face-sharpness thresholds are absolute variance-of-Laplacian values, so noise and light affect them. Normalise them before they drive the rank.
- **DEC-29**: Measure tone and develop-state stats from one image, so the tags and the rank cannot disagree about brightness.
- **DXC-16**: Reset to drafts runs an unregistered, unpausable full re-cluster that the UI awaits. Classify it as an action or a chore and register it as a task. This is the case async.md says should reopen the taxonomy.

**Architecture and data**
- **ARC-18**: "The catalog is never the only copy of user judgment" is false for piles, order, names and history. Narrow the invariant, or mirror pile identity, position and name outside the database.
- **ARC-42**: The triggers-not-call-sites decision may have reached its own reversal condition (the v14 trigger rewrite, the single write path). Note it for review.
- **DSN-5**: Retire task-system's "if it changes what's on screen, it isn't a message". The render thread is already a message queue, and JW's 08-29 directive points the other way.
- **DXC-44**: The SeqId seam does nothing. Either store seq so a chained sequence undoes as one step, or remove `sequence_id` from the MCP tool until something uses it.

**Spec and design scope**
- **ARC-21**: Record whether MCP plus external Claude replaces SPEC's in-app chat panel, and whether undoable writes replace propose-then-confirm.
- **ARC-22**: Record whether the bus request topics are SPEC's "command registry", and whether user config belongs in the catalog or in JSON5 files.
- **DXC-17**: masking.md recommendation 5 (AI masks become vector paths) meets its own fallback condition after the trial. Recommendation: keep a raster soft-mask type for AI masks.
- **PRC-33**: The cost of the concerns.md CLIP deferral is overstated now that ONNX/DirectML ships. Revisit it on its result, not on the amount of work.

**Other open questions for JW** (not tagged reconsider-decision, but each needs a ruling):
- DXC-3: the order of actions versus the good-neighbour principle.
- DXC-15: does the scheduler pass go ahead now that #52 has run?
- DSN-1: hold auto-reject until #69 is solved?
- DSN-6: make Develop's live save a request with one writer.
- DSN-15: one receiver for all catalog mutations, so a quick Ctrl+Z cannot overtake the change it is meant to undo.
- PRC-5: when, if ever, `max_builds` above 1 is allowed.
- ARC-8: where HDR, 10-bit and monitor-profile display sit in the roadmap.
- TRK-10: a ruling on the interim blown-area cap.

## Recurring documentation problems

Each pattern below comes with a suggested rule. All the rules are AI recommendations for JW to accept or reject.

1. **Status lines and "not built yet / what's next" go stale when the code lands.** Examples: the schema version is stated as 12, 13 and 14; messaging coverage; Develop undo; the pile tools; the #80 gating; focus-map; the Known-gaps lists. About a third of all findings are this pattern.
   *Recommendation:* add a step to the CONTRIBUTING finishing checklist (PRC-15): before landing, grep the docs for the todo number and the feature name, and update every status line that mentions them. Do not write numbers that change into prose; refer to the source (`CURRENT_VERSION`, `dev_list_schema_claim`) instead.

2. **The same fact is kept in several docs, and the copies drift.** Examples: where the todo list lives (four versions), the build and kill instructions (three), the four principles (README vs async.md), the gap lists (app.md vs pipeline.md), the 1568 px vision figure (about seven places) (DXC-23).
   *Recommendation:* one owner doc per fact, and every other doc links to it. README becomes an index of one-line summaries with links, not a second copy of CONTRIBUTING and async.md.

3. **The trackers are not pruned, and fixes skip review.** Examples: DECISIONS-TO-REVIEW has grown into a 925-line log, the opposite of the queue its header describes; REVIEWS-WANTED's "Notes left" blocks never leave; fixed CODE-REVIEW-FINDINGS stay listed; fix commits delete a finding without queuing themselves for review (PRC-3, DEC-7, TRK-1, DXC-40).
   *Recommendation:* tag every DECISIONS entry `[awaiting JW]` or `[ruled: date]`, and move ruled entries to their home doc in the same commit as the ruling. A commit that fixes a review finding adds its own REVIEWS-WANTED line before it removes the finding.

4. **Process docs describe a transition as if it had finished, and safety limits live only in prose.** Examples: the dev store is described as live but doesn't exist; the build lease and the board slot both run with no precedence rule; `-j 2` is in the docs but not in `build.ps1` or the cargo config; the kill command contradicts "don't kill JW's app" (PRC-1, PRC-5, PRC-9, DXC-1, DXC-5).
   *Recommendation:* when a mechanism replaces another, the docs lead with today's state and the fallback ("until X exists, do Y"). Any rule whose breach freezes the PC or loses data is enforced in config or scripts, not left to memory. A short tracked `CLAUDE.md` could carry the hard rules as one-line pointers (DXC-45).

5. **History is narrated inside docs that should describe current behaviour.** Examples: "used to", "until 2026-08-15", first-person incident stories, and present-tense descriptions of bugs that are fixed. This appears across README, async.md, STYLE, the reviewer guide, task-system and color-profiles. The rule that docs describe current behaviour exists only in per-user agent memory (DXC-36).
   *Recommendation:* add the rule to CONTRIBUTING §8 in one paragraph, with history going to commit messages, and say whether CONTRIBUTING's own "the mistake is named" style is an exception.

6. **Claims are stated more strongly than their evidence.** Examples: "Proven against real user data" (ARC-9), "already validated" sharpness tuned on about six frames (ARC-28, DSN-13), a default tone curve fitted to one frame from one camera (DEC-17), trial figures tuned on their own test frames (DSN-27), licence analysis presented as settled (DEC-30), back-to-back timings used for on-demand decisions (DSN-24).
   *Recommendation:* every measured claim carries n, date, source and a label: "calibrated on" (fitted to these frames) or "validated on" (held-out frames). AI analysis is labelled as such. "Proven" is reserved for paths that real failures have exercised.

## Not covered

**Not read.** D15 did not read every paragraph of the long design docs (`task-system.md`, `masking*.md`, `person-detection-trial.md`, `best-of-stack.md`, `auto-and-fix-it.md`, `color-profiles.md`, `focus-map.md`), nor all 925 lines of `DECISIONS-TO-REVIEW.md`. It read only the sections that touch the cross-doc facts. D15 also did not check:
- the open items in `CODE-REVIEW-FINDINGS.md` or the truth of each todo archive item (the trackers reviewers' job);
- the body of `concerns.md` beyond its two entries;
- the incident doc beyond its head;
- `docs/old/ASYNC-AND-MEM-FOUNDATION-PLAN.md` and `TODO-done-2026-09.md`;
- the skills' tool descriptions against `tools.json` (the code audit covers that).

The live dev store does not exist at the snapshot, so no reviewer could check todo state there. Several "plausible" verdicts rest on that.

**Left out by reviewers** (minor, out of scope, or covered elsewhere). Code issues noticed in passing are unverified and belong to the code audit.

- **D01:** §1 says a `git commit` after `merge --squash` is safe alongside other sessions' uncommitted edits, but it would also commit anything they had already staged. The 3-claims-per-branch limit counts by branch name, so recreating a deleted branch with the same name is still refused, while the refusal text says to start a fresh branch. §5 prefers behavioural tests, yet the sync-commands guard (`sync_commands.rs`) reads source text; that is acceptable for a guard. The adversarial reviewer's "Monitor", "30 min expiry" and `wc -l` advice depends on the harness tooling. CODE-REVIEW-FINDINGS and REVIEWS-WANTED open items were not rechecked (other assignments).
- **D02:** *Possible code bug, not verified in the app.* `gridCols()` (`ui/library.js:2426-2431`) reads `getComputedStyle(grid).gridTemplateColumns`. The drawer's `.frame-grid` is `display:flex` (`ui/index.html:1028-1031`), so in the drawer this returns `none` and `gridCols` returns 1. ArrowUp/ArrowDown in the drawer (`library.js:2490-2491`) would then move one frame instead of one row. Checked and fine: the drawer's dismissal and suspend claims, and the packery section (`renderHome`, `layoutDrawer` and helpers). Both concerns.md entries are still open: one is tracked as todos #64/#65, the other has no todo.
- **D03:** *Code issues for the code audit:*
  - `render_frames` and slcli apply only EXIF orientations 3, 6 and 8, so mirrored orientations 2, 4, 5 and 7 are ignored. Yet the guides promise "orientation-corrected" output and the reviewer guide asks for tests of orientations 5-8 (`crates/ingest/src/lib.rs:442-447`, `crates/cli/src/main.rs:684-689`).
  - `render_frames` names each output `{stem}.jpg`, so a RAW+JPEG pair, or two files with the same name after the camera's counter wraps, silently overwrite each other in `out_dir` (`mcp.rs:1129-1131`).

  Two slcli wording points went unreported: the base is the raw nearest the median EV, not "the middle of the spread"; and the lrcat snapshot uses one fixed temp name, so two slcli runs at once collide.
- **D04:** Not filed: the header at DECISIONS line 14 is dated 2026-08-23 but its entries are 08-29 (covered by the queue-vs-log finding). Checked against the code and found to match: the mcp-lhf profile-wait entry, the v14 migration details (`schema.rs:733-793`), the pace numbers (200/500 ms), `RED_NOTICE_AFTER`, the `dcp-index.tsv` path, the tech-order localStorage key, the `DETAIL_*` constants and `COLOR_NR_MIX`.
- **D05:** Not filed: `tone.rs` counts `hi_clip` from luma 250, while `blown.rs` and `clip_high` use 251, so the analysis shows two different "clipped" lines. The `models_dir` search would pick up a stray `C:\models` in a release build; that belongs with #175. At the snapshot `models_dir` requires both model files, so RT-DETR is not yet optional as JW asked on 08-30; the doc correctly says wt/facerank is building this.
- **D06:** Many claims were checked and found to hold, among them:
  - the sccache wrapper, `WAIT_TIMEOUT_SECS`, `caller()`, the `timed_out`/`seen_at` migration and `DB_FILE` resolved via `git-common-dir`;
  - `cargo sweep --time 14`, and build.ps1's 15 s close and relay stop;
  - `tone_measure` / `rubric::tone`, the shared grade letter, and the presenter order;
  - `subjects_failed`, and the LICENSE blob size.

  Not raised: RT-DETR is not optional at the snapshot (`subjects.rs:181`), as also noted by D05. "Leaves two cores free" (line 622) is weaker now that ONNX threads run at lowest priority, and 1x6 threads measured 12% faster.
- **D07:** Noticed outside the assignment, not fully verified:
  - (a) DECISIONS:454-458 says `ANALYSIS_VERSION` is unchanged because tone sub-scores are stored, but `da724e2` stores measurements, so the entry is probably stale (since filed as DEC-6).
  - (b) The code comment at `main.rs:1042` still says "Storylight drains every 2 s", which contradicts the #26 fix.
  - (c) The reviewer guide uses he/his for JW (see Refuted).
  - (d) `docs/old/README.md`'s table omits `TODO-2026-08-29.md` (folded into DXC-2).
  - (e) The `crates/catalog/src/lib.rs:2595-2600` comment narrates old behaviour.

  Still open and still accurate: CODE-REVIEW-FINDINGS #19 residue, #21 core, #31 and #36. Also still accurate: the 08-30 REVIEWS-WANTED items (dev-store LOWs, DirectML unverified, fetch-models, the provider default mismatch, the bare-spawn Analysis decode queue, the sky key cutoff).
- **D08:** Checked and still accurate: #45-#47, #50, #53, #57, #58, #63-#67, #133, #153-#159, and #131's v14 entries. Worth a look: #45/#46 are "deferred until #52", and #52 first ran on 2026-08-23, so the deferral condition may be partly met (see DXC-15).
- **D09:** Checked and still accurate as open: #71, #72, #74, #76, #78, #79, #87-#90, #92/#143, #93, #94/#21, #99, #102, #104, #118, #119, #122, #123, #132, #141, #144-#150 and #161. No item marked done was found undone in the code. Left out: #142 could cite the zoom-trail outline drawn in wgpu.
- **D10:** Checked and still accurate as open: #111, #114, #117, #137, #161, #166(c)/(d), #174, #176-#180, #182, #186, #187, #189, #190 and #191. Done claims checked and true: #136, #139, #163, #165, #166(a)/(b), #169 and #181. Not reported: commit `4e3d774` ("WIP ... NOT compiled") is reachable from main, though `da724e2` followed it (see TRK-1).
- **D11:** Not filed:
  - ARCHITECTURE.md:146 says sidecars carry "flags + develop edits", but they also carry labels.
  - SPEC N-7 assumes models are "downloaded on first use", while README says a developer script fetches them into the repo.
  - README's "anything slow returns a task resource" convention is not followed by `render_frames`.
  - `tools.json`'s update_frame description still says it is "the one MCP tool that changes your library".
- **D12:** Not filed:
  - The decode is "~1 s" in pipeline.md:26 but "~800 ms" in app.md:369.
  - library.md:88 says the score comes from "the sharpest region"; the code uses the second-highest tile.
  - app.md's MCP list (234-249) omits `get_frame_analysis`, `list_capture_times` and `get_crop`.
  - app.md:557-567 says "Two limits:" and then lists three.
- **D13:** Not filed:
  - task-system.md:8-9 calls itself "a decision record, not a description of what exists", yet carries many as-built notes.
  - §8 (601-604) still names undo as something only the app could add, but undo is built.
  - async.md:286-288 omits the quality-ranking `run_blocking` chore (`library_cmds.rs:1224`).
  - §5's "set_flag does not yet store Actor" is stale; this is folded into DXC-44.
- **D14:** Not filed:
  - The analysis presenter shows a person threshold of 0.45 while `subjects.rs` uses 0.4 (0.6 for small boxes); `presenter.rs:655`, a code issue.
  - masking-trial recommendation 4's "2048 px image the analysis already decodes": the analysis holds the full preview plus a 1280 px downscale.
  - masking-trial:121's "pixels per mask pixel" is a linear ratio, not an area.
  - The licence caveats are not carried into masking recommendations 2-3.
  - SPEC N-7's "<30 MB installer" against +22 MB of static ONNX Runtime (filed separately as DXC-46).
- **D15:**
  - `docs/design/mutations-refactor.md` duplicates the archive's Planned section; that is expected.
  - README.md:233's "0-4 per frame" against a score table that goes to 4.3 is left to the code audit; see ARC-29.
  - `ASYNC-AND-MEM-FOUNDATION-PLAN.md` still lists the real-Lightroom sidecar interop test as a loose end; nobody checked whether a todo tracks it.
  - "The dev store stays un-backed-up" plus "this repo has no remote" (filed as DEC-31).

  All relative links, @paths and quoted section names resolve, apart from the TODO.md stub pointers (DXC-28).
- **D15c:** Not filed:
  - README.md:175's "none of them satisfied today" duplicates the async.md text that says the scan is now pausable (covered by DXC-4 / ARC-7).
  - `pipeline_common.wgsl` comments `vig_grain.w` as "unused", but `display.wgsl:338` uses it as the dormant preview flag; a code comment.
  - task-system.md:75 uses "his" for JW (see Refuted).
  - person-detection-trial.md:286's "No feature uses this yet" (covered by DSN-21).

  All other @references checked resolve.

## Refuted

| Area | Title | Location | Why refuted |
|---|---|---|---|
| Trackers | #125 refers to JW as "his" | `docs/old/TODO-2026-08-29.md:500` | Line 500 does say "his sidecars", but no they/them convention exists: CONTRIBUTING, CLAUDE.md and `docs/*.md` have no pronoun rule. The same file uses he/him/his for JW at lines 995, 997, 1074 and 1095, so "his" is consistent with the rest of the doc. |
| Design docs | task-system.md refers to JW as "his" and uses JW's full first name | `docs/design/task-system.md:75` | The quote is accurate, but nothing in the snapshot sets up a "JW, they/them" convention. README itself uses "his" (README.md:56, :75), and so does color-profiles.md:78. The README byline uses the full name (README.md:455). The doc matches how the project already writes. |
| Doc consistency | JW is referred to as he/his in several docs | `docs/guides/adversarial-reviewer.md:137` | README, the reviewer guide and CONTRIBUTING all use he/his for JW, and none uses "they", so the "inconsistent with each other" claim fails. The only basis for "they/them" was the audit brief, not JW or any repo convention. Raise it with JW only if they want it. |

For the same reason, the "use neutral wording for JW" part of PRC-23's fix does not stand. The rest of PRC-23 (put the three fixed weaknesses in the past tense) does.
