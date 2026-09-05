## Documentation vs code (DOC)

This area checks the architecture docs, design docs, README, CONTRIBUTING, the assistant skill, MCP tool texts and code comments against what the code does at this snapshot. There are no wrong-behaviour bugs here, but the docs have fallen well behind the code. Several are stale in ways that would steer a builder into a real defect: claiming an existing schema number, editing a trigger list that no longer takes effect, putting a chore on the pool it was moved off, or adding a second copy of something already built. Fix these first:

- **DOC-1:** data.md's schema version and its EDITED_BY instruction.
- **DOC-2 and DOC-7:** async.md and messaging.md still describe the old bus model.
- **DOC-4:** the missing chore pool.
- **DOC-13:** comments that justify locks with mechanisms that no longer exist.

A lot of the remaining drift comes from docs that narrate history instead of describing what exists now (DOC-20).

### MED

**DOC-1 · data.md schema section is stale: v12 heading, 'current is 13, next is v14+', missing tables and columns, and an EDITED_BY instruction that no longer works** — docs-drift · CONFIRMED · found by R05, U09, S04, U10, U11, U35, S10, R01 (×8)
- **Where:** `docs/architecture/data.md:143` (also :35/:42 heading, :38 cache row, :17-25 hierarchy, :44-100 table list, :127-129 EDITED_BY note, :150-153 writers; `crates/catalog/src/schema.rs:30`, `:400-403`, `:665-670`)
- **What:** data.md says the current schema is 13 and the next migration is v14+, but `CURRENT_VERSION` is 14. The heading says v12. The table list leaves out `history`, `last_change`, `collections.cover_path`, `photos.decode_error` and the `uuid` columns. The doc tells builders to add content columns to `EDITED_BY`, but v14 drops and recreates `photos_edited` with its own hard-coded column list, so editing `EDITED_BY` changes nothing on any catalog. The cache row still names `sharpness\<blake3>.txt`, which is now `analysis\<hash>.json`, and the hierarchy diagram says "grouping" where the rest of the docs say "pile".
- **Scenario:** A builder adds a content column and edits `EDITED_BY` as the doc says. Edits to that column never bump `edited_at`, so the sidecar drain's compare-and-swap and the reconcile pass never notice them, and the XMP goes stale. Separately, a builder who trusts "next is v14+" writes a second v14. A catalog already at v14 skips it, so the new columns never arrive.
- **Fix (recommendation):** Rewrite the schema list for v14, including the missing tables and columns. Replace the EDITED_BY note with "add the column in a new migration that recreates photos_edited / develop_edits_edited". Fix the cache row and the hierarchy word.
- **Verifier:** Confirmed CURRENT_VERSION = 14 against the doc's "13/v14+". Migrations run in order, and v14 (schema.rs:666-669) recreates photos_edited with a list that differs from EDITED_BY, so editing EDITED_BY never reaches the live trigger. analysis.rs:139 writes analysis/ JSON; sharpness/ is only a legacy read fallback.

**DOC-2 · docs/async.md still says actions are Tauri commands with announcements; lists pile/* topics that no longer exist** — docs-drift · CONFIRMED · found by R05, S08, U26, R01, R04 (×5)
- **Where:** `docs/async.md:252` (also :248-264; `app/src-tauri/src/mutations/mod.rs:31-70`, `mutations/pile.rs:26-29`, `docs/design/task-system.md:705-712`)
- **What:** async.md says actions are still Tauri commands followed by announcements, with flags as the one exception. It lists the facts as pile/updated, pile/named, pile/merged, pile/split, pile/created and pile/dissolved. In the code, flag/set, pile/update, pile/name, pile/order, pile/reset, cover/set, develop/set and history/undo|redo are all request receivers. The only pile fact published is `pile/changed`. Four of the listed topics are not published anywhere.
- **Scenario:** A builder subscribes to `pile/updated` or `pile/merged` to repaint after a pile edit, and nothing ever arrives. Or they add a new pile action as a `library_*` command plus a broadcast, which bypasses the receivers that record undo.
- **Fix (recommendation):** Rewrite the Producers bullet. Requests go through `mutations::*` (list the topics). Facts are flag/changed, pile/changed, develop/changed, collection/cover, scan/*, task/*, health/sample, gate/*, quality/ranked, file/recycled and develop/saved. Drop the four dead topics, and drop pile/created and pile/dissolved once their dead commands are removed.
- **Verifier:** mutations/mod.rs:33-70 registers the receivers, and ui/library.js sends Bus.request for them. A grep finds pile/updated|named|merged|split only in async.md. pile/created and pile/dissolved are still published at library_cmds.rs:1386/1403.

**DOC-3 · app.md says Develop undo history is session-only and not persisted, but it is stored per photo in the catalog** — docs-drift · CONFIRMED · found by R03, R05, U17, S05 (×4)
- **Where:** `docs/app.md:355` (also `README.md:265`, `ARCHITECTURE.md:177`, `app/src-tauri/src/mutations/develop.rs:1-31`, `ui/develop.js:1642-1728`, `crates/catalog/src/schema.rs:604-640`, `docs/architecture/pipeline.md:61`)
- **What:** app.md says Develop's Ctrl+Z history lasts only for the app session and is not persisted. In the code, each gesture sends `develop/set`, which records a `history` row in scope `image:<path>` that survives restarts. Ctrl+Z sends `history/undo {image}`, and the MCP undo, redo and list_history tools work on the same history.
- **Scenario:** JW or a builder expects a restart to clear Develop undo. In fact, Ctrl+Z (or an assistant's `undo`) after a restart reverts the previous session's slider edits. A builder might also add a second, in-memory undo stack.
- **Fix (recommendation):** Say Develop keeps one persisted history per photo (scope `image:<path>`), recording only the settings each gesture changed, and point to messaging.md.
- **Verifier:** develop.rs:4-5 says "kept across restarts", scope() returns `image:<canon path>`, the v13 history table is a catalog table, and develop.js:1689 sends history/undo|redo {image}. The doc's TODO pointer is stale too (develop.rs:5 says it absorbs TODO #81).

**DOC-4 · async.md's 'concurrency model (as built)' omits the chore pool; code docs still put the analysis chores on the index pool** — docs-drift · CONFIRMED · found by R04, U18, S07, P03 (×4)
- **Where:** `docs/async.md:127` (also `crates/library/src/lib.rs:304-316`, `:339`, `:1182-1183`, `app/src-tauri/src/tasks.rs:249`, `docs/architecture/library.md:158-162`)
- **What:** async.md says the grouping fingerprint and sharpness both run on one below-normal index pool. In the code, sharpness, image stats and the post-import analysis pass run on a separate `chore_pool`. It runs at THREAD_PRIORITY_LOWEST and pauses for each frame while any grouping scan is running. The pool was split out because rayon workers finish their queue first, so a chore on the shared pool held a just-opened collection at "Grouping 0/N". The image_stats_under doc, the `Resource::IndexCpu` doc and library.md repeat the old model. The index_pool doc also narrates history ("on 2026-08-16 ...").
- **Scenario:** A builder adds a per-frame chore to `index_pool`, following the as-built model. That brings back the "Grouping 0/N" stall, so the user's visible scan waits behind background work.
- **Fix (recommendation):** Document both pools in async.md and library.md. Fix the image_stats_under and IndexCpu doc comments. Consider renaming IndexCpu (Cpu, or ScanCpu/ChoreCpu). Move the 2026-08-16 story out of the comment.
- **Verifier:** collection_quality_progress (lib.rs:1514), image_stats_under (:1203) and the post-import pass (:1230) all use chore_pool. index_pool is used only by the scan/EXIF paths (:500, :547, :582). The open_preview references attached to this finding were not assessed.

**DOC-5 · best-of-stack.md still says faces are not considered in the rank and the face slot is 'not yet wired'** — docs-drift · CONFIRMED · found by U29, R04, S07 (×3)
- **Where:** `docs/design/best-of-stack.md:80` (also :46-47, :132-138, :145-148; `docs/design/auto-and-fix-it.md:3-6`, `:171-172`; `crates/library/src/lib.rs:1290-1339`)
- **What:** The rank's design doc says people bursts rank on global sharpness and exposure only, that the face slot is "designed, not yet wired", and that the detectors were "not built tonight". It lists only SharpnessRamp and rubric::tone as the rank's rubrics. In the code, `rank_parts` caps the exposure sub-score at the blown-area score and at the worst subject/face light grade, and crates/vision has the detectors. The lib.rs comment saying faces "wait on the model runtime (#80)" is stale too.
- **Scenario:** The wt/facerank work (face sharpness in the rank, which JW asked for on 08-30) follows the doc and adds a high-weight face term. Face light is then counted twice: once through the existing exposure cap and once through the new term.
- **Fix (recommendation):** Rewrite the Signals, Deferred and "How faces enter the rank" sections to describe the current exposure caps and list every rubric that feeds the rank. Leave the "tonight" narrative to git history.
- **Verifier:** rank_parts (lib.rs:1313-1324) caps exposure at rubric::blown::score_area and subject_light_score. yunet/yolo/rtdetr exist in crates/vision. The double-counting risk is real.

**DOC-6 · color-profiles.md says the profile choice is not remembered and its storage is undecided; it is stored in the develop edit** — docs-drift · CONFIRMED · found by R04, U05, S06 (×3)
- **Where:** `docs/design/color-profiles.md:3` (also :13-15, :105-107, :166-167, :177-179; `docs/architecture/pipeline.md:149`, `:208-210`)
- **What:** The doc says the profile choice resets on reopen (#124) and lists "where the choice is stored" as undecided. In the code, `DevelopEdit.profile` is stored in the develop_edits blob for the reason the doc recommended. open_image reads the stored edit before decoding, and develop.js keeps the profile outside Reset and undo on purpose.
- **Scenario:** A session picks up #124 from this doc and rebuilds persistence that already exists, or adds a column and the trigger rebuild the code deliberately avoided.
- **Fix (recommendation):** Mark #124 as built: stored in the params blob, written to XMP, outside undo and Reset. Remove it from Still undecided.
- **Verifier:** main.rs:835-846 (DevelopEdit.profile), main.rs:609 (open_image falls back to the stored profile), develop.js:188-195 (outside reset/undo).

**DOC-7 · messaging.md says `bus_await` collects the UI's reply; it was deleted and the UI now settles on the broadcast reply** — docs-drift · CONFIRMED · found by U26, R04 (×2)
- **Where:** `docs/design/messaging.md:38` (also :29-31, `CONTRIBUTING.md:370`)
- **What:** messaging.md says `bus_await` collects the reply to a UI request, and that replies travel over a private channel. TODO #169 deleted bus_await. The UI promise now settles on the bridged `<topic>/done|failed` broadcast reply, which `deliver` never drops, and a ui-smoke check asserts that nothing calls bus_await. The private reply channel exists only for Rust `Bus::call`. CONTRIBUTING.md:370 still gives bus_await as an example, even though CONTRIBUTING:376-379 describes the new behaviour correctly.
- **Scenario:** A builder adding a UI request looks for bus_await or re-adds it as a blocking command, which CONTRIBUTING 6b forbids on the window thread. Or they build a private reply path that bypasses the bridge.
- **Fix (recommendation):** Rewrite the JS bullet: Bus.request mints a UUID, `bus_request` only queues the request, and the promise settles on the bridged reply, logging at 10 s and giving up at 60 s. Remove bus_await from CONTRIBUTING's example list.
- **Verifier:** There is no `bus_await` command in app/src-tauri. bus_bridge.rs:106 only queues the request. ui-smoke checks.js:1084 asserts the absence.

**DOC-8 · task-system.md says the dead merge/split commands still exist and that import passes the health gate** — docs-drift · CONFIRMED · found by R04, U25 (×2)
- **Where:** `docs/design/task-system.md:231` (also :142, :335-338, :552, :682, :847-849; `docs/async.md:127`, `:180`)
- **What:** task-system.md says `library_merge_groupings` and `library_split_grouping` still exist; neither appears anywhere in the code. It says the gate covers import, but import is `Class::Action`, which `gate()` returns from immediately. Import is paced, as async.md correctly says. The gated chores now include the post-import analysis pass. Smaller drift: §5 says actor/seq do not reach the row, but history rows store the actor. The `display.wgsl:70` reference is now :323, and the reader is the private `reader()`, not `Catalog::read`.
- **Scenario:** A reader asks whether import holds at red. task-system.md says yes, while async.md and the code say no, so a builder might add red-state handling to the import UI. A reader looking for the merge weld finds no such command.
- **Fix (recommendation):** Mark merge/split as deleted. Change §7's list to "sharpness, EXIF read, image stats, post-import analysis; import is an action, paced". Update §5 and the line references.
- **Verifier:** A grep finds neither command in any .rs or .js file. Import is Class::Action (ingest_cmds.rs:292), and gate() returns at once for an action (tasks.rs:549-551).

**DOC-9 · pipeline.md says Rust MoveWindows the child, the exact call that hangs from the render thread** — docs-drift · CONFIRMED · found by U24, S15 (×2)
- **Where:** `docs/architecture/pipeline.md:18` (also :26-35, :287-289; `app/src-tauri/src/render.rs:31-34`, `README.md:225`)
- **What:** The seam section says the child window is moved with MoveWindow. The render thread actually posts `SetWindowPos(HWND_TOP, SWP_NOACTIVATE|SWP_SHOWWINDOW|SWP_ASYNCWINDOWPOS)`, and CONTRIBUTING 6b records that MoveWindow from that thread hung every time. Trap 2 presents open_preview as part of every open, but it is dormant. The "0.5 ms core / 2.4 ms round-trip" figures come from the walking skeleton and predate CONTRIBUTING's measured ~3 ms drag render and ~4.5 ms move+resize+render.
- **Scenario:** A builder adds a second native overlay, follows pipeline.md (which shell.md cites as the in-depth source) and calls MoveWindow from a worker thread. The window thread hangs whenever it is busy.
- **Fix (recommendation):** Describe the SetWindowPos call and link CONTRIBUTING 6b. Mark open_preview as dormant. Replace the old latency figures with the 6b table, or remove them.
- **Verifier:** render.rs:258-286 posts SetWindowPos. shell.md:48-50 is correct, so pipeline.md contradicts it. No UI file invokes open_preview. The old figures also appear in app.md:267, ARCHITECTURE.md:39 and SPEC.md:288.

**DOC-11 · storylight_bus docs say 'no addressing and no reply' while the same crate implements request/reply; ARCHITECTURE/README repeat it** — docs-drift · CONFIRMED · found by R01
- **Where:** `crates/bus/src/lib.rs:13` (also :1, :6-7, :52-75; `ARCHITECTURE.md:70`, `README.md:195-196`, `README.md:245-246`, `app/src-tauri/src/bus_bridge.rs:3-4`, `ui/bus.js:3`)
- **What:** The crate doc calls the bus a broadcast/subscribe transport with "no addressing and no reply". Its own Requests section and `receive`/`request`/`request_with_reply`/`call` implement the addressed request/reply that every mutation and MCP write runs on. ARCHITECTURE, README, bus_bridge and bus.js describe only the broadcast half.
- **Scenario:** Someone reads the crate summary or the crate table, takes the bus to be announcement-only, and adds work as a Tauri command plus a broadcast. JW has already corrected exactly that mistake once ("messaging means real request/reply messages").
- **Fix (recommendation):** Change the summary lines to "broadcast facts + addressed requests with one receiver and a reply". Delete the "no addressing and no reply" clause, or limit it to the broadcast half.
- **Verifier:** Confirmed that the crate doc contradicts itself and that the summaries and crate tables describe only broadcast. The README line is 195-196, not the cited 194.

**DOC-12 · Docs describe features and pools the code no longer has (split by shift-click, merges/splits, library_update_pile, sharpness on the index pool, capture-time gap)** — docs-drift · CONFIRMED · found by S03
- **Where:** `docs/app.md:177` (also `ui/library.js:1477`, `docs/design/task-system.md:228-232`, `:845-849`, `docs/async.md:127-130`, `docs/architecture/library.md:21`, `:159-163`, `crates/library/src/lib.rs:1182-1183`, `app/src-tauri/src/library_cmds.rs:1227`, `:1316-1319`, `docs/app.md:162`)
- **What:** app.md says shift-clicking a frame splits the pile, but in the library shift-click is range-select and nothing writes grouping splits any more. task-system.md names `library_update_pile` and `library_merge_groupings`; both are gone, and the former is now the `pile/update` topic. Sharpness and image-stats docs say they run on the index pool (overlaps DOC-4 and DOC-8). library.md and app.md say "capture-time gap", while `cluster_items` uses file mtime.
- **Scenario:** A builder looks for the split handler that app.md describes, or puts a chore on `index_pool` thinking sharpness runs there. That chore then competes with grouping instead of waiting in `wait_for_scans`.
- **Fix (recommendation):** Rewrite these passages to match the code. Either feed `cluster_items` the stored `captured_at` when there is one, or say "mtime" in the docs.
- **Verifier:** Most sub-claims hold. Two are weak: the Reset tooltip is accurate (reset still deletes legacy merge/split rows), and the "capture-time" wording is loose rather than wrong, since app.md:127 documents mtime as the proxy for capture time.

**DOC-13 · Comments that justify code with retired mechanisms (--mcp second process, pid-based temp names, the JSON ledger)** — docs-drift · CONFIRMED · found by R01
- **Where:** `app/src-tauri/src/library_cmds.rs:1437` (also `app/src-tauri/src/main.rs:1644-1646`, `:165-167`; `crates/catalog/src/lib.rs:1080-1082`, `:296`, `:4-7`; `crates/library/src/lib.rs:73`; `app/src-tauri/src/uistate.rs:6-8`; `library_cmds.rs:17-18`, `:26-28`)
- **What:** Several comments give a reason that no longer exists:
  - The safety-ordering doc in `library_new_collection` says it saves "the ledger", but the code writes the catalog.
  - The UI-screen cell's comment describes a pipe served to `--mcp` processes, but the cell is a plain Arc.
  - `busy_timeout` is justified by `--mcp` opening the same file.
  - DrainLock is justified by a pid-based temp-file race that write_atomic removed. The lock still matters, because it stops two drains racing `mark_clean`, but its comment doesn't say so.
  - Others mention the "import ledger", or say `image:` scopes are "later" when they already exist.
- **Scenario:** Someone deciding whether DrainLock or busy_timeout can go reads a false reason, so they either remove a lock that still matters or keep it for the wrong reason. Someone checking the data-safety order of new_collection reads the wrong steps.
- **Fix (recommendation):** Rewrite each comment with the current reason: the catalog write order, DrainLock serialising drain passes for mark_clean's compare-and-swap, and busy_timeout for the reader pool vs the writer and slcli/tools. Move the history narration into commit messages.
- **Verifier:** library_cmds.rs:1518-1522 writes the catalog, not a ledger. main.rs:1644 is a plain Arc. write_atomic uses a counter (ingest lib.rs:38-46) and xmp.rs:401 uses it. develop.rs:30 already uses `image:` scopes.

**DOC-14 · Docs, MCP tool texts and the assistant skill still describe quality as sharpness-only and faces as not built** — docs-drift · CONFIRMED · found by R05
- **Where:** `skills/storylight/SKILL.md:72` (also SKILL.md:66/71, `docs/app.md:553`, `:557-567`, `crates/mcp-proxy/tools.json:256`, `crates/library/src/lib.rs:1375-1416`)
- **What:** The acceptability grade is built from soft, blown and subject/face issues (face-dark, face-bright, face-soft, subject-blown and more). The skill says the grade is sharpness-only and that there is "no faces model yet". app.md says quality is sharpness-only and that scene tags such as `face` aren't built, which contradicts its own :464-469. The render_frames `min_score` text names only sharpness and blown highlights.
- **Scenario:** An assistant following the skill explains a D grade on a backlit portrait as a sharpness problem. The real cause is the dark face capping exposure, so it gives JW the wrong advice.
- **Fix (recommendation):** Update SKILL.md steps 2-3, app.md's Known gaps and the render_frames/get_frame_metrics texts to say acceptability is the weakest of soft, blown and the people/face issues. Remove "no faces model yet".
- **Verifier:** issues_of pushes soft, blown and subject_issues, including face-soft (lib.rs:1468). tools.json:181's "e.g. soft" is not wrong.

**DOC-15 · The 'authoritative' gap lists claim things are missing that are built: thumbnail eviction, non-sharpness quality, base tone curve, face tags, restoring the last location** — docs-drift · CONFIRMED · found by R03
- **Where:** `docs/app.md:551` (also :538, :553, :556, :566; `docs/architecture/library.md:76`, `:172`; `docs/architecture/shell.md:96`; `README.md:233`, `:300`)
- **What:** README and ARCHITECTURE call app.md's "Known gaps" the authoritative list, but it lists five things that are already built:
  1. Thumbnail eviction: `thumb_cache_sweep` runs at launch with a 2 GiB cap.
  2. Quality from more than sharpness: blown and face issues feed the grade.
  3. A base tone curve: base_tone.rs applies Lightroom's measured default look.
  4. Face/person tags: subjects.rs emits them.
  5. Restoring the last location: `restoreLocationOnce` reopens the last collection.

  library.md and README also still say other issue kinds can be "added later".
- **Scenario:** Someone planning work from the gap list starts on eviction, a tone curve or face tags, all of which exist. An assistant tells JW about missing features that he already has.
- **Fix (recommendation):** Delete gaps 1-4. Rewrite gap 5 as "opens on Welcome; the first Library visit restores the last collection; selection and drawer are not restored". List the current issue kinds in library.md and README.
- **Verifier:** Each listed gap was confirmed built: ingest lib.rs:613 and main.rs:1473, base_tone.rs, subjects.rs:723-740, library.js:391-421.

### LOW

**DOC-16 · shell.md: wrong view count, script list missing analysis.js, 'view state is in memory' no longer true** — docs-drift · CONFIRMED · found by S15, U22, U23, R05, R03, S02, R01, U13 (×8)
- **Where:** `docs/architecture/shell.md:28` (also :22-24, :59-71, :96-98, :115; `ui/index.html:1221-1227`, `:1406-1412`; `ui/library.js:374-421`; `app/src-tauri/src/main.rs:1284-1300`; `docs/app.md:61`, `:556`; `docs/architecture/library.md:171-173`; `README.md:95-97`, `:205`; `ARCHITECTURE.md:46`)
- **What:** shell.md says there are four views, but showView switches five, including Analysis. The script order leaves out analysis.js, which loads last and overrides `tabs.develop.onclick`. The doc says view state is in memory and nothing is restored, but `ui_location_get/set` (#112) and `restoreLocationOnce` restore the last collection. The command lists leave out set_zoom_panes, clear_decode_cache, list_profiles, photo_shot_info, bus_request, dev_settings_*, ui_location_* and others. The Develop panel is described as "Basic", but it is now six tabs. The doc has no section on startup or shutdown order.
- **Scenario:** A builder adding a sixth view misses Analysis's showView path. Another builder, told that nothing is restored, adds a second location-restore mechanism next to ui_location.
- **Fix (recommendation):** Update the view list, script order, command groups and view-state paragraph to match main.js, index.html and library.js.
- **Verifier:** Confirmed: main.js:351-384 (analysis view), index.html:1412 (analysis.js), main.rs:1293-1299 and library.js:391-419 (restore), main.rs:1680-1706 (the missing commands are registered).

**DOC-17 · ARCHITECTURE/README crate tables: grade missing; slcli described as 'the same core' using metrics and culling** — docs-drift · CONFIRMED · found by R01, R03, U32 (×3)
- **Where:** `ARCHITECTURE.md:71` (also :54, :60-75, :197-198; `README.md:189-196`; `docs/architecture/data.md:150-152`; `crates/cli/Cargo.toml`; `docs/design/color-profiles.md:167`)
- **What:** slcli depends only on ingest and pipeline. It opens no Storylight catalog, does no culling and doesn't use metrics, yet ARCHITECTURE calls it "the same core, driven headlessly (contact sheets, culling)" and lists it as a metrics consumer. The `grade` crate, which holds the shared A-F bands that metrics and library use, has no row. README leaves out vision, grade and mcp-proxy. data.md lists slcli among the catalog writers.
- **Scenario:** A builder treats "slcli still works" as evidence that a catalog or metrics change is safe. Another builder changing grade bands edits metrics and never finds `crates/grade::BANDS`.
- **Fix (recommendation):** Add a grade row. Describe slcli as a standalone contact-sheet tool (scene split plus LR catalog read) that does not use the Storylight catalog. Remove slcli from the metrics consumers and from data.md's writers.
- **Verifier:** cli/Cargo.toml depends only on ingest and pipeline (plus rusqlite, for the .lrcat). There is no grade row.

**DOC-18 · building-mcp-tools.md API table names a missing grade() and the wrong tags_for signature, and carries dated history** — docs-drift · CONFIRMED · found by U32, U14, S11 (×3)
- **Where:** `docs/building-mcp-tools.md:86` (also :69, :100-105; `app/src-tauri/src/mcp.rs:563`; `crates/library/src/rubric/mod.rs:58`)
- **What:** The table lists `grade(score)` in mcp.rs, which doesn't exist; the letter comes from `Score::letter()`. It gives `tags_for(exif, stats)`, but the real signature is `tags_for(path, exif, stats)`. The Writes section says the 2026-08-23 messaging work "moves" flag writes, as if that were still pending, and refers vaguely to "whatever the current mutation path is".
- **Scenario:** A tool author calls the documented API and the build fails. A write-tool author reads the "moves" line as optional and writes to the catalog directly.
- **Fix (recommendation):** Fix the two table rows. Rewrite Writes in present tense: library writes send the UI's own bus requests, tagged Actor::Assistant.
- **Verifier:** There is no grade() in mcp.rs (the only grade() is metrics lib.rs:78, which is unrelated). tags_for at mcp.rs:563 takes path first.

**DOC-19 · masking.md's 'facts checked against the code' says there is no zoom, pan or 1:1 path and a nine-vec4 uniform** — docs-drift · CONFIRMED · found by R04, S13, U30 (×3)
- **Where:** `docs/design/masking.md:215` (also :3-4, :33, :206-217, :287-288; `crates/pipeline/src/shaders/pipeline_common.wgsl:11-52`; `docs/app.md:310-312`)
- **What:** §5 says the image is half-resolution and fit-view only, with no zoom, pan or 1:1 path, and that Params is nine vec4s with one unused slot. Params now has 15 or more vec4s (view, outline, label, band, detail, sharpening). Full-resolution windows and `set_zoom_panes` exist.
- **Scenario:** Someone planning #147/#148 budgets for zoom/pan and 1:1 as unbuilt prerequisites, and sizes per-mask parameters from a stale uniform count.
- **Fix (recommendation):** Re-check §5 and §7 against the current Params struct and the zoom/full-res code. The conclusion that masks need a storage buffer still holds.
- **Verifier:** pipeline_common.wgsl:11-52 has 15+ vec4s, and set_zoom_panes is at main.rs:982.

**DOC-20 · Docs narrate history instead of describing current behaviour** — comment-rule · CONFIRMED · found by R03, U19, U01 (×3)
- **Where:** `README.md:276` (also README:239, :284; `docs/app.md:90`, `:130`, `:224`, `:279`, `:327`, `:374`, `:435-436`; `docs/architecture/pipeline.md:151-153`, `:160`, `:205-207`, `:242-244`; `docs/architecture/data.md:8`, `:126`, `:131-147`; `docs/architecture/library.md:71`, `:143`; `docs/architecture/ingest.md:7`, `:31`; `docs/architecture/shell.md:94`)
- **What:** The Part-1 docs are full of "until 2026-08-15…", "used to freeze", "an earlier open was tried and reverted", "no rows of their own any more", "rewritten after an adversarial review found 11 data-loss bugs", "the old CPU loop was ~950 ms", and data.md has a v7-v13 changelog.
- **Scenario:** The narration crowds out the current description and goes stale itself: data.md's false "current is 13" (DOC-1) sits inside that changelog.
- **Fix (recommendation):** Keep the current fact and its reason, and move dates, before/after comparisons and incident stories to commit messages or docs/old/. Make data.md one line per table or column, with no version history.
- **Verifier:** Confirmed at the cited lines. The rule comes from JW's "comments describe current only" memory, and CONTRIBUTING doesn't state it explicitly. This affects maintainability only.

**DOC-21 · data.md's XMP section omits crop, crs read-back and the label/ProcessVersion claim rules** — docs-drift · CONFIRMED · found by U12
- **Where:** `docs/architecture/data.md:199` (also :194, :219-221; `crates/catalog/src/xmp.rs:1-21`)
- **What:** The section lists the eight crs sliders plus ProcessVersion. It leaves out the crop block (HasCrop, Crop*, the negated CropAngle, CropConstrainToWarp), the rule that zero sliders and an absent crop are not claimed, the rule that xmp:Label is never removed, and the crs read-back into `crs_params`, which nothing uses yet.
- **Scenario:** A builder adding a crs property claims it unconditionally. That brings back the "blank Lightroom's values" bug that the stop-gap in `our_props` prevents.
- **Fix (recommendation):** Add the crop mapping, the claim and label rules, and the crs read-back (noting it has no consumer yet) to data.md.
- **Verifier:** Confirmed at xmp.rs:101-186 and :449/:592. The xmp.rs module doc does cover the crop, and the claim rule sits where a builder would make the edit, which limits the risk.

**DOC-22 · Docs and comments describe the embedded-preview first paint as live, but the UI never calls open_preview** — docs-drift · CONFIRMED · found by S14
- **Where:** `docs/architecture/pipeline.md:28` (also `app/src-tauri/src/main.rs:491-498`, `:570-576`; `docs/architecture/shell.md:67`; `docs/concerns.md:50`)
- **What:** No UI, bus or MCP path calls open_preview, and concerns.md says it is deliberately dormant. Yet pipeline.md trap 2, open_preview's doc comment and open_image's Blank comment all describe it as part of the current open sequence. In practice, Develop shows a blank viewport until the full decode lands, about 800 ms cold.
- **Scenario:** A builder tunes open_image around a `showing_preview()` state that is never true, or wires a feature to the "existing" preview, which then ships without ever running.
- **Fix (recommendation):** Mark open_preview as dormant in its doc comment and in pipeline.md, pointing to concerns.md, or delete the command until it is revisited.
- **Verifier:** Its only reference is the registration at main.rs:1677. The shell.md:67 citation is weak, because it only lists a command that is registered. This overlaps the trap-2 part of DOC-9.

**DOC-23 · Stale or misattached docs and comments around the pipeline** — docs-drift · CONFIRMED · found by P05
- **Where:** `crates/pipeline/src/lib.rs:2403` (also :865, :1807-1816, :2542-2547; `shaders/display.wgsl:5`, `shaders/pipeline_common.wgsl:3`, `:41`; `app/src-tauri/src/main.rs:612`; `docs/architecture/pipeline.md:28-33`, `:288`; `docs/app.md:384`)
- **What:**
  - lib.rs:2403 and pipeline_common.wgsl:41 say the histogram ignores the crop, but `histogram.wgsl` `inside_crop` masks against it.
  - demosaic_half's doc sits on `exif_orientation`, and load_image_with's doc runs into decode_raw's.
  - :865 names `ensure_look`; the function is `upload_look`.
  - The shaders cite a `pipeline.rs` that doesn't exist.
  - main.rs:612 says "main thread" where it is the render thread.
  - app.md:384 says the histogram skips orientation, which is partly stale.
- **Scenario:** A builder adds crop masking to the histogram that it already does, or believes window-thread work remains in the open path.
- **Fix (recommendation):** Correct each line, and move the misplaced doc blocks onto demosaic_half and load_image_with.
- **Verifier:** histogram() at :2484-2498 passes the effective crop. upload_look is at :762.

**DOC-24 · app.md Develop/MCP details are stale: 'eleven vec4s, 176 bytes', get_sheet 'capped at 30', and the '← grouping / ‹ n of m ›' back-link** — docs-drift · CONFIRMED · found by R03
- **Where:** `docs/app.md:310` (also :242, :364; `app/src-tauri/src/mcp.rs:650`; `ui/library.js:3176`, `:3203`)
- **What:**
  - app.md:310 says eleven vec4s/176 bytes, while :322 says fifteen. Fifteen (240 bytes) is right.
  - get_sheet's limit is 60 (`SHEET_MAX_TILES`); 30 is only the default.
  - The header back-link "← grouping / ‹ n of m ›" was removed. The position is now in the window title and the links are in the Info card, and library.js:3203 still names the removed button.
- **Scenario:** An assistant tells JW to click "← grouping", which no longer exists, or a builder sizes sheet requests on a cap of 30.
- **Fix (recommendation):** Delete the eleven-vec4 sentence. Write "default 30, at most 60". Describe the Info card links and the window-title position, and fix library.js:3203.
- **Verifier:** PARAMS_FLOATS=60 (pipeline lib.rs:1053). SHEET_MAX_TILES=60, and the default of 30 is at mcp.rs:1339.

**DOC-25 · Rustdoc fragments attached to the wrong item (docs drifted when functions moved)** — docs-drift · CONFIRMED · found by R01
- **Where:** `crates/catalog/src/lib.rs:1333` (also :2037-2038, :2060-2065, :2242; `crates/ingest/src/capture.rs:180-183`; `crates/pipeline/src/lib.rs:2542-2545`; `crates/library/src/lib.rs:870-871`)
- **What:** Six doc comments sit on the wrong item:
  - `set_decode_error` opens with flags_under's doc, and flags_under has none.
  - `collections_with_ids` opens with "All piles".
  - piles_with_ids contradicts itself.
  - raw_metadata carries read_exif's doc.
  - `exif_orientation` carries demosaic_half's doc, including "Placeholder until the WGSL demosaic lands".
  - collections_from_registry mentions the "import ledger".
- **Scenario:** Exact mismatch: the rendered docs for these functions each begin by describing a different function.
- **Fix (recommendation):** Move each fragment back onto its function and delete the obsolete phrases. A `cargo doc` pass or clippy's `too_long_first_doc_paragraph` lint would catch these.
- **Verifier:** All six confirmed at the cited lines.
- Also covers part of DOC-28 (the flags_under doc stranded on set_decode_error).

**DOC-26 · Stale and misplaced doc comments describe code that has moved or changed** — docs-drift · CONFIRMED · found by R02
- **Where:** `ui/library.js:3772` (also `ui/library.js:3257-3260`, `:3593-3596`, `:3609-3617`; `ui/develop.js:1`, `:4-7`; `ui/main.js:91-92`, `:409-410`; `ui/index.html:59-60`, `:905`)
- **What:**
  - collectionTile's doc sits above childCollectionsHtml and describes a "framed" option that no longer exists.
  - The control-table doc sits above DEVELOP_TABS.
  - "The catalog stores no dimensions" is wrong since #141.
  - `flyAnimationsReady` is said to live in library.js, but it is in main.js.
  - A comment says "eleven sites"; there are 17.
  - Comments mention a header breadcrumb that is gone.
  - goBack claims to use Escape's order.
  - fillerStatus/validateFiller now also gate covers and nominees.
- **Scenario:** A reader looks for `k`/`min`/`fmt` fields on DEVELOP_TABS, or adds a thumbnail probe for dimensions the catalog already stores.
- **Fix (recommendation):** Move the two docstrings onto their declarations, delete the obsolete sentences, rename fillerStatus/validateFiller to thumbStatus/validateThumb, and fix the file and site references.
- **Verifier:** Confirmed. collectionTile is at :3797, and probeOrientation's own doc (:3706-3710) contradicts :3595.

**DOC-27 · Stale comments and docs about the Develop back-links, stack selection and Home tiles** — docs-drift · CONFIRMED · found by U08
- **Where:** `ui/library.js:3203` (also :3212-3213, :3257-3260, :3333-3334, :3582, :3604, :3772-3777; `docs/app.md:206`, `:364-366`)
- **What:**
  - backToGrouping/backToCollection name the removed ← button and crumbs.
  - goBack claims Escape's order. Escape in Develop calls backToGrouping directly, while goBack zooms out first.
  - The marquee comment cites the stacks' checkboxes, which were removed.
  - "Persisted per user" is said of a const.
  - The homeHist shape lists `width`, but the code returns `edges`.
  - The collectionTile doc says four nominee frames; large tiles show 5.
  - app.md says Ctrl toggles one tile, and that Develop is entered only from a grouping.
- **Scenario:** Readers trust these comments about navigation and selection behaviour that the code no longer has.
- **Fix (recommendation):** Rewrite each comment to the current behaviour, move the collectionTile doc onto collectionTile, and fix app.md:206 and :364-366.
- **Verifier:** Confirmed. This largely duplicates DOC-24 (back-link) and DOC-26 (collectionTile, goBack); keep the fixes together.

**DOC-28 · Smaller stale comments and docs on the thumbnail path** — docs-drift · CONFIRMED · found by S14
- **Where:** `ui/library.js:16` (also :2082, :3594-3596; `crates/catalog/src/lib.rs:1333-1334`, `:1342-1343`; `ui/loading.js:202`; `docs/architecture/shell.md:95-97`; `docs/app.md:556`)
- **What:**
  - `undecodable` is said to be keyed by lowercased filename, but the key is the full path.
  - The drawer is said to learn aspects from thumbnails, but the stored dimensions come first.
  - "The catalog stores no dimensions" is wrong.
  - set_decode_error canonicalises the path twice.
  - loading.js shows "Warming thumbnails" while nothing warms them.
  - The restore docs repeat DOC-16.
- **Scenario:** Someone tuning Welcome believes there are no stored dimensions and keeps the six-image probe path alive.
- **Fix (recommendation):** Fix each line, and move the stray doc lines back onto flags_under (see DOC-25).
- **Verifier:** Confirmed: library.js:59/:143 (full-path key), catalog lib.rs:1342-1343 (double canonicalise), library.js:391-414 (restore). Raised to LOW because the restore docs mislead.

**DOC-29 · live-tests README: the parity test silently ignores formats find_blown recommends; the GPU test does not 'always run'** — docs-drift · CONFIRMED · found by U37
- **Where:** `crates/pipeline/live-tests/README.md:8` (also :6-7, :15-16; `crates/pipeline/examples/find_blown.rs:21-23`; `crates/pipeline/src/lib.rs:4276-4279`, `:4366`)
- **What:** The README says the parity test decodes every raw in the directory. The test filters on 9 extensions, while find_blown, which the README uses to pick candidates, scans 14 (adding sr2, srw, raw, 3fr and iiq). Other files are dropped without a message. "Always run" is also wrong: the blown-neutral test skips when there is no DX12 adapter.
- **Scenario:** A builder copies a blown .SRW that find_blown reported. The test skips it without a message, and parity for that format is never checked.
- **Fix (recommendation):** Share one extension list between the two, or print each skipped file. Say the test runs wherever a DX12 adapter exists.
- **Verifier:** Confirmed at lib.rs:4366/4372-4377, find_blown.rs:22 and lib.rs:4276-4278.

**DOC-30 · pipeline.md's op chain omits Texture/Clarity/Dehaze/Encrisp and puts sharpening nowhere** — docs-drift · CONFIRMED · found by U04
- **Where:** `docs/architecture/pipeline.md:45` (also `crates/pipeline/src/shaders/pipeline_common.wgsl:270-291`, `display.wgsl:345-379`)
- **What:** The canonical op order leaves out texture/clarity, dehaze and encrisp, which run between the tone curve and the colour boost. It also leaves out sharpening, which runs after display encode and before the crop guides.
- **Scenario:** A builder adding an op by the doc's chain places it wrongly relative to local contrast or sharpening.
- **Fix (recommendation):** Add the local-contrast ops after the tone curve, and add "→ sharpening (encoded brightness)" after display encode.
- **Verifier:** Confirmed at pipeline_common.wgsl:287-289 and display.wgsl:354-375.

**DOC-32 · Masking doc says b1t runs 6 tiles; the code runs 9, and the 2x resize is left out of b1t's timing** — docs-drift · CONFIRMED · found by U38
- **Where:** `docs/design/masking-trial.md:171` (also :73, :247; `crates/vision/examples/mask_trial.rs:253-262`)
- **What:** On an R5 frame, the 1536x1024 image with 768x512 tiles and 128 overlap gives 3x3 = 9 tiles, not 6. The doc's own "9x the cost" fits 9. The resize to the 2x image is never added to `pre_ms`.
- **Scenario:** Someone sizing a tiled pass assumes 6 model runs per frame instead of 9. The b1t timing also leaves out the resize, which is roughly 30 ms, about 3% (estimated by scaling the doc's 482 ms for the 45 MP shrink).
- **Fix (recommendation):** Change the table to "9 tiles (3x3)", and time the resize inside run_semantic_tiled.
- **Verifier:** tile.rs:25-31 gives n=3 on each axis, and the resize at mask_trial.rs:254 is outside any timing.

**DOC-33 · person-detection doc says the vision crate is outside default-members and nothing depends on it** — docs-drift · CONFIRMED · found by U38
- **Where:** `docs/design/person-detection-trial.md:234` (also :18-20; `Cargo.toml:3-4`; `crates/vision/Cargo.toml:7-10`)
- **What:** The Build cost section says ort and its roughly 25 packages build only for `-p storylight-vision`. In fact, vision is a default member and storylight-library depends on it, as the same doc says at :18-20.
- **Scenario:** A builder expects plain `cargo build`/`cargo test` to skip ONNX Runtime (31 MB download, 343 MB unpacked, minutes of cold build). Every default build includes it.
- **Fix (recommendation):** Say the crate is a default member and an app dependency, so every build compiles ort.
- **Verifier:** Confirmed at Cargo.toml:4 and crates/library/Cargo.toml:26.

**DOC-34 · README status claims are false: pile MCP tools 'not built', full-res zoom 'still ahead', Score::band is 'the one implementation', 'none satisfied today (2026-08-09)'** — docs-drift · CONFIRMED · found by R03
- **Where:** `README.md:382` (also :146, :175, :283; `crates/mcp-proxy/tools.json:335`; `crates/grade/src/lib.rs:20`)
- **What:**
  - The README says create_pile/update_pile/delete_pile are "not built", but all three ship.
  - It says full-res-for-zoom is "still ahead", but it is built.
  - It says `Score::band` is the one implementation of the grade rule, but the rule is `storylight_grade::BANDS`. The table's +/- letters are never produced.
  - "None satisfied today (2026-08-09)" is a dated snapshot. It is likely that at least two of those three rules are met now, but this was not verified.
- **Scenario:** An assistant tells JW the pile tools don't exist, or a builder changing grade boundaries edits metrics instead of crates/grade.
- **Fix (recommendation):** Mark the pile tools as built, remove the zoom line, name crates/grade as the single rule, and re-check the three rules without the date.
- **Verifier:** tools.json:335/364/413 define the pile tools. pipeline.md:248-249 documents demosaic_full_cs. Whether the 08-09 rules are met now was not verified.

**DOC-36 · CONTRIBUTING 5's ui-smoke command writes out.html into the checkout, which build.js says to keep out of the repo** — docs-drift · CONFIRMED · found by U34
- **Where:** `CONTRIBUTING.md:260` (also `tools/ui-smoke/build.js:14-15`, `:260`; `.gitignore:1-19`; `tools/ui-smoke/README.md:16`)
- **What:** CONTRIBUTING gives `node tools/ui-smoke/build.js out.html`. Run from the repo root, that writes the page into the worktree, and .gitignore has no entry for it.
- **Scenario:** A builder follows CONTRIBUTING 5 and then runs `git add -A`, picking up an untracked out.html of about 0.5 MB (estimated: 536,047 bytes of inputs).
- **Fix (recommendation):** Use a temp path in the example, as the ui-smoke README does, or default build.js to os.tmpdir(). Optionally ignore `/ui-smoke*.html`.
- **Verifier:** Confirmed. The primary line is CONTRIBUTING.md:260.

**DOC-37 · KEYMAP comment and docs/app.md still say there is no settings UI for key bindings** — docs-drift · CONFIRMED · found by U06
- **Where:** `ui/library.js:186` (also `docs/app.md:175-176`, `:210-212`)
- **What:** library.js:186-187 and app.md say there is no settings panel for key bindings yet. The press-to-bind keymap editor (#110) is in Settings. app.md also still describes a "checkbox selection", which was replaced by rubber-band selection.
- **Scenario:** A builder concludes there is no keymap UI and builds a second one, or documents checkbox selection that does not exist.
- **Fix (recommendation):** Describe the Settings keymap editor and rubber-band selection.
- **Verifier:** The editor starts at library.js:224-227, and the checkbox removal is noted at library.js:1708-1709.

**DOC-38 · The 'State on disk' table omits the signatures cache and doesn't say the caches are shared by every build** — docs-drift · CONFIRMED · found by P-C1
- **Where:** `docs/app.md:516` (also `crates/library/src/lib.rs:248-289`)
- **What:** The table lists thumbs\ and analysis\ but not `signatures\<blake3>.sig`, which grouping reads instead of decoding. It also doesn't say that every exe, from any worktree or branch, reads and writes these same directories.
- **Scenario:** A builder testing a grouping change clears thumbs\ and analysis\ as the doc suggests. The stale signatures are still read, so the change appears to do nothing.
- **Fix (recommendation):** Add a signatures row and one line on sharing across builds.
- **Verifier:** Confirmed. The .sig key is canon path + mtime + size with no algorithm version (:264-266), so stale signatures survive an algorithm change.

**DOC-39 · pathkey doc says nothing between the key and the filesystem needs to convert, which is not true for the shell API, \\?\ paths or command lines** — docs-drift · CONFIRMED · found by P-C2
- **Where:** `crates/ingest/src/pathkey.rs:15` (also `app/src-tauri/src/library_cmds.rs:1602`, `app/src-tauri/src/ingest_cmds.rs:417`)
- **What:** The module doc says Windows accepts forward-slash keys natively, so nothing needs to convert them. That holds for Win32/Rust std file APIs on non-verbatim paths. It does not hold for shell APIs (SHFileOperationW), verbatim `\\?\` paths, or command lines. ingest_reveal converts by hand, while recycle() passes the key unchanged.
- **Scenario:** A builder who trusts the doc passes keys straight to the shell or to an external process, as recycle() already does.
- **Fix (recommendation):** Narrow the claim to Win32/std file APIs. Name the exceptions, and route them through one helper (for example pathkey::native).
- **Verifier:** Confirmed that the doc overclaims. Whether recycle actually fails on a forward-slash key is a separate correctness question and was not tested.

### NIT

**DOC-40 · TODO.md describes history ("used to sit at the top of this file")** — comment-rule · CONFIRMED · found by U15
- **Where:** `TODO.md:39`
- **What:** The line narrates where the mutations-refactor text used to be. That is history, and it belongs in a commit message.
- **Scenario:** The line reads "The planned mutations refactor that used to sit at the top of this file is @docs/design/mutations-refactor.md".
- **Fix (recommendation):** "The planned mutations refactor is @docs/design/mutations-refactor.md."
- **Verifier:** Confirmed at TODO.md:39-40.

**DOC-42 · Mask2Former export output is called 'per-class probabilities' but is unnormalised sums over queries** — docs-drift · CONFIRMED · found by U31
- **Where:** `crates/vision/export-seg-models.py:18` (also `crates/vision/MODELS.md:50`, `crates/vision/src/segment.rs:57`, `:83`)
- **What:** The output sums softmax(class) × sigmoid(mask) over all queries, so a pixel's 150 values can total more or less than 1; the test uses a pixel that sums to 1.8. The docstring, MODELS.md and `Scores::Probs` call them probabilities.
- **Scenario:** A builder thresholds a raw class value at 0.5 without the per-pixel normalisation that group_probs applies. Pixels where overlapping queries sum high then pass far more often than intended.
- **Fix (recommendation):** Call them "per-class scores (query sums; normalise per pixel)" in all three places.
- **Verifier:** Confirmed. group_probs normalises, so app code is fine and only the docs are wrong.

### Already tracked, still true

- **DOC-10 · pipeline.md and an ensure_detail comment say the full-resolution window is built on the window thread; the Viewport lives on the render thread.** Tracked as TODO #166(a) (done); the docs were not updated. CONFIRMED (MED). See `docs/architecture/pipeline.md:288`, `crates/pipeline/src/lib.rs:1722-1725` and `app/src-tauri/src/main.rs:612`.
- **DOC-31 · focus-map.md says 'design, not started' while wt/focusmap holds the map, overlay and three failed measures.** Tracked as TODO #187. CONFIRMED (LOW). The doc also says a 6x4 grid is kept and that catalog rows compete for v14; both are stale.
- **DOC-35 · README says fetch-models downloads ~81 MB; the script fetches the whole 1.4 GB trial set.** Tracked as TODO #190. CONFIRMED (LOW). `crates/vision/fetch-models.ps1:8-19` downloads 9 files with no switch to skip any.
- **DOC-41 · CODE-REVIEW-FINDINGS #38 still lists a fixed issue in ingest_cmds.** Tracked as TODO #160 (done). CONFIRMED (NIT). The entry should be removed, per CONTRIBUTING:452-458.
