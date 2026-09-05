## Open trackers: are the listed open items still true? (TRK)

The trackers (docs/REVIEWS-WANTED.md, CODE-REVIEW-FINDINGS.md and the frozen-but-still-imported docs/old/TODO-2026-08-29.md) have drifted a long way from the code. Some open items have been finished and are still listed as open. Some finished-looking items still contain open work. The review queue claims nothing is waiting when six code commits are. The most important fixes are these. **TRK-1**: queue the unreviewed commits, including the fixes for two HIGH findings. **TRK-2**: split the open halves out of struck items before the dev-store importer marks them done. **TRK-4**: stop gating people/face work on #80, which has shipped. **TRK-5**: replace the month-old status block that describes the mutations refactor as unstarted.

### HIGH

**TRK-1 · REVIEWS-WANTED says no code is waiting, but six code commits merged after the 08-30 review have no queue line** — stale-status · CONFIRMED · found by D07
- **Where:** `docs/REVIEWS-WANTED.md:18`
- **What:** The Code queue reads '(none waiting)'. Every code commit merged after the 08-30 review (8eed96b) is missing from it: 72fa698 and 2ae3b90 (analysistags), 6e36c81 (the subjects HIGH/MED fixes), 03501f1 (the dev-store HIGH/MED fixes), and 4e3d774 + da724e2 (tonestore; 4e3d774's subject says 'NOT compiled or verified'). The fix commits deleted the finding lines but did not queue themselves, so the fixes for two HIGH findings count as closed without review. Current main (556d457) adds only facerank.
- **Evidence:** `git log --no-merges 8eed96b..1eef2fc -- '*.rs' '*.js' '*.json' '*.ps1'` lists those six commits. `git show 03501f1 6e36c81 -- docs/REVIEWS-WANTED.md` shows only line removals. Line 8 of the file says 'after merging code, add a line'.
- **Fix (recommendation):** Add queue lines for analysistags (72fa698, 2ae3b90), devfix (03501f1), subjectsfix (6e36c81) and tonestore (4e3d774..da724e2). Make the rule explicit: a fix commit for a review finding is queued for review before the finding's line is removed.
- **Verifier:** Both sides checked at 1eef2fc and 556d457. No commit in the range adds a queue line, and the HIGH stands because open work is hidden as finished.

**TRK-2 · Importer marks every ~~struck~~ item done, so open work written inside those items vanishes from dev_list_todo** — missing · CONFIRMED · found by D08, D10
- **Where:** `docs/old/TODO-2026-08-29.md:261` (plus :352-359 #60, :363-370 #62, :405 #130, :416-424 #134, :206 #51, :402 #70, :979; outside lines 900-1360 the same pattern hits #56, #60, #99, #127, #141, #142)
- **What:** The importer decides an item is done by one test: does its text start with `~~`? Several struck items still name open work in their body, and the default `dev_list_todo` (active) will hide it. #56's 'Still open: ... forwarding bus events as MCP notifications' is still unbuilt. #60's 'scan's internal frame epoch ... is still mtime-based' is still true. Moot or absorbed items (#51, #70) also import as 'done', not 'dropped'.
- **Evidence:** `app/src-tauri/src/devtools.rs:367` `done: rest.starts_with("~~")`, :425-427 mark_done, :519 active default. `crates/library/src/lib.rs:625` `epoch: mtime.timestamp()`. `app/src-tauri/src/mcp.rs:1540` does no bus-event notification forwarding.
- **Fix (recommendation):** Split the open halves into their own open items (MCP bus-event notifications, scan epoch moving to captured_at), or have the importer flag a done item whose body contains 'Still open'/'open:'. The import runs once into an empty store, so any store already created needs these items added by hand.
- **Verifier:** Importer behaviour and the open halves were confirmed, and 'epoch' is tracked nowhere else. One sub-claim is wrong: #62's 'recluster from scratch' is already built as 'Reset to drafts'. The #51/#70 point is LOW on its own.

### MED

**TRK-3 · Finding #21 (sidecar seeding cost) still holds, but its triggers and every line reference are out of date** — stale-status · CONFIRMED · found by D07
- **Where:** `CODE-REVIEW-FINDINGS.md:71`
- **What:** `read_sidecar` still parses each .xmp before the freshness check. But seeding now runs on library_open, a full scan or reset, and import, not on merge, split or rename, which are now pile/update messages. The line refs ~2046, ~2021 and ~229 are now 2616, 2591 and 223.
- **Evidence:** `crates/catalog/src/lib.rs:2591`, :2616, :2625-2632. Callers: `library_cmds.rs:516`, :543 (also reached from `mutations/mod.rs:79`), `ingest_cmds.rs:348`. Comment at `library_cmds.rs:519-521`.
- **Fix (recommendation):** Change the triggers to 'every collection open, full scan/reset and import', fix or drop the line refs in favour of function names, and keep the fix (compare mtime before parsing).
- **Verifier:** Core claim, call sites and stale refs confirmed. MED because the overstated triggers distort how this gets prioritised.

**TRK-4 · Entries still gated on the local AI runtime (#80), which has shipped: person/face tags and face boxes exist** — stale-status · CONFIRMED · found by D08, D09, D10
- **Where:** `docs/old/TODO-2026-08-29.md:467` (plus :432, :226 #52, :383-384 #68, :399-400 #69, :467-470 #120, :473-476 #121, :544-547 #80, :723-725 #151, :909-910 #162)
- **What:** #120 lists face/faces tags as needing #80. #121 says boxes are 'not yet investigated'. #151 says 'do not start this before' #80. #162 says 'once #80 lands'. #80 still reads as a trial. On main, the ort runtime (RT-DETR + YuNet) produces person/people/face/no-people tags, and the Analysis view draws person and face boxes.
- **Evidence:** `crates/library/src/tags.rs:47-50`, :65-71. `crates/library/src/subjects.rs:723-736`. `ui/analysis.js:19-57`. `crates/library/src/analysis.rs:42-47,102`. Commits ffa0667, f3a125c, 5f7ea94. `docs/DECISIONS-TO-REVIEW.md:532` 'JW ruled 2026-08-29: adopted (RT-DETR + YuNet)'.
- **Fix (recommendation):** Mark #120's people/face tier done. Note in #121 that person and face boxes exist. Update #80 to say the runtime is built and raw denoise, denoise and super-res remain. Drop the #80 gating from #151 and #162.
- **Verifier:** Text and code confirmed. The file is frozen but is still the live import source, and no dev store exists yet, so the stale text would be imported as-is.

**TRK-5 · Status block and 'Planned (not active)' mutations section are a month stale and contradict the file itself** — stale-status · CONFIRMED · found by D08
- **Where:** `docs/old/TODO-2026-08-29.md:21` (plus `docs/design/mutations-refactor.md:1`)
- **What:** The 2026-08-23 status block says 'Schema is at v13 ... next migration is v14' and that the mutations refactor is 'still planned, not active'. Line 36 of the same file says CURRENT_VERSION is 14. app/src-tauri/src/mutations/ has existed since 2026-08-23, with one-file receivers inside `cat.transaction`. A fresh session would start the refactor from scratch.
- **Evidence:** `crates/catalog/src/schema.rs:30` CURRENT_VERSION = 14. `app/src-tauri/src/mutations/mod.rs:1-14`. Commits 7d406f1 and 1ca792d. CatalogTx at `crates/catalog/src/lib.rs:364` (11bdd88).
- **Fix (recommendation):** Replace the status block with a current one, or point to the dev store. Reduce the mutations section to a pointer to the design doc, noting that mutations/ and CatalogTx exist and that DataProducts and the scheduler remain.
- **Verifier:** Confirmed. TODO.md partly mitigates this by pointing to the design doc for this section.

**TRK-6 · #61 'one flat date-sorted list today' is false; collections nest under parents since 2026-08-09** — fixed-but-listed-open · CONFIRMED · found by D08
- **Where:** `docs/old/TODO-2026-08-29.md:360`
- **What:** The library root lists only top-level collections, and opening a parent shows its child collections above its piles. That answers the 'both a collection and a parent' question. What remains is whether folders that are not collections should appear as levels.
- **Evidence:** `app/src-tauri/src/library_cmds.rs:44-70`, :72-128. Commits 892cc20 and e2e8c57 (2026-08-09).
- **Fix (recommendation):** Mark #61 partly done (cite 892cc20) and narrow it to the question about intermediate non-collection folders.
- **Verifier:** Confirmed, and the narrowing is fair.

**TRK-7 · #152 still reserves schema v14 for masks; v14 has been taken since 2026-08-29** — stale-status · CONFIRMED · found by D09
- **Where:** `docs/old/TODO-2026-08-29.md:746` (plus :25-26)
- **What:** #152 says 'whichever lands first takes v14'. #131 landed as v14 (`entries`), so masks need v15 or later. The header still calls v14 the next migration.
- **Evidence:** `crates/catalog/src/schema.rs:30`, :111 `14 => v14_entries(tx)`. Commit 921155d. The same file's line 36 says 'CURRENT_VERSION is 14'.
- **Fix (recommendation):** Rewrite #152 to say v14 is taken and masks should claim the next free number (v15+). Fix header lines 25-26.
- **Verifier:** Confirmed. A mask builder could try to claim v14, and the file contradicts itself.

**TRK-8 · #124 says a null profile means the camera's own matrix; since #167 it means Adobe Standard** — inaccurate · CONFIRMED · found by D09
- **Where:** `docs/old/TODO-2026-08-29.md:492`
- **What:** Since #167, a null profile opens with DEFAULT_PROFILE (Adobe Standard) when it is installed, and falls back to the camera matrix otherwise. Reasoning from #124 gets the default render and the XMP interop wrong.
- **Evidence:** `crates/pipeline/src/color.rs:53-55`. `crates/pipeline/src/lib.rs:1879`. `app/src-tauri/src/main.rs:835-839`. Commit 0d74819.
- **Fix (recommendation):** Say that `null` means the default profile (Adobe Standard when installed, otherwise the camera matrix; see #167).
- **Verifier:** Confirmed against the code and against the same file's #167 text.

**TRK-9 · #164 says the focus map is 'Design, not started' while #187 and wt/focusmap show it built and parked** — stale-status · CONFIRMED · found by D09, D10
- **Where:** `docs/old/TODO-2026-08-29.md:916` (plus `docs/design/focus-map.md:3`, `app/src-tauri/src/devtools.rs:1550`)
- **What:** Unmerged branch wt/focusmap holds the map, Raster, cache and S overlay. #187 records it as built, with a measure that failed on JW's frames. The work is tracked twice under two names ('Focus map' and 'Sharpness map'). A session picking up #164 would redo it.
- **Evidence:** wt/focusmap commits f9314af and df3cb18, not an ancestor of main. TODO :1319-1333 (#187). focus-map.md:3.
- **Fix (recommendation):** Change #164's status to 'built on wt/focusmap (unmerged); measure being replaced, see #187', or fold #187 into it. Update the design doc's status. Keep the phrase 'Focus map', or update the tests at devtools.rs:1550 and :1842.
- **Verifier:** Branch state, duplication and the test assertions confirmed.

**TRK-10 · The blown-area MED-HIGH finding asks JW for a ruling, but the question is not in DECISIONS-TO-REVIEW or any todo** — missing · PLAUSIBLE · found by D07
- **Where:** `docs/REVIEWS-WANTED.md:33`
- **What:** Hypothesis: the 'JW to rule on the interim behaviour' request about the hard `min` blown-area cap lives only in this file ('Owner: unassigned'). DECISIONS records 'blown area counts' as decided but asks no question about the interim cap, and no archived todo covers it.
- **Evidence:** `crates/library/src/presenter.rs:402`. `docs/DECISIONS-TO-REVIEW.md:435-445`, :473-475. `docs/old/TODO-2026-08-29.md:1237-1351`.
- **Fix (recommendation):** For JW to decide: add a 'JW to decide' entry with the AI recommendation and its evidence (e.g. a soft weight, or no acceptability cap until raw clipping #170 exists) and what would reverse it.
- **Verifier:** Not confirmed. The live dev store could not be queried, and JW's 08-29 ruling (8eed96b '(JW's call)') may already cover the cap.

**TRK-11 · #168: the grouping/done reply path would hit Bus.request's 60 s give-up on any real grouping job** — unclear-instruction · PLAUSIBLE · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1015`
- **What:** Hypothesis: #168 routes grouping/done through the #169 reply path, and Bus.request logs at 10 s and rejects at 60 s. Grouping a fresh import takes minutes (#186), so a builder who reuses Bus.request as-is would hit an error and rejection on every large grouping.
- **Evidence:** `ui/bus.js:35-36` (REPLY_SLOW_MS 10000, REPLY_GIVE_UP_MS 60000), :144-146. TODO :1051-1058 (#169), :1293-1311 (#186).
- **Fix (recommendation):** Name the path in #168: either fire-and-forget `bus_request` with grouping/done heard as a reply-addressed message with no timer, or a per-request timeout that the heartbeat resets.
- **Verifier:** The text is confirmed. #168 also says the UI 'waits for nothing', and none of this is built yet, so this is a design ambiguity rather than a live bug.

### LOW

**TRK-12 · Finding #38 (import bypasses seed_sidecars) was fixed on 08-23 but is still listed open** — fixed-but-listed-open · CONFIRMED · found by D07
- **Where:** `CODE-REVIEW-FINDINGS.md:98`
- **What:** The import now calls the logging wrapper `crate::library_cmds::seed_sidecars`, and the TODO archive marks #160 done.
- **Evidence:** `app/src-tauri/src/ingest_cmds.rs:348`. Commit 84b66c2. `docs/old/TODO-2026-08-29.md:882`.
- **Fix (recommendation):** Remove #38 and cite 84b66c2 in the commit message.
- **Verifier:** Confirmed. The only direct call left is inside the wrapper. Stale but harmless.

**TRK-13 · Finding #29 (display-name fallback): all three cited sites now use pathkey::display_name** — fixed-but-listed-open · CONFIRMED · found by D07
- **Where:** `CODE-REVIEW-FINDINGS.md:83`
- **What:** migrate.rs and both library_cmds.rs sites now call `pathkey::display_name`. The `file_name()` calls that remain are photo filenames or an error path, not this fallback.
- **Evidence:** `crates/catalog/src/migrate.rs:65`, `app/src-tauri/src/library_cmds.rs:1077`, :1380. Commit 1a2e66a (TODO #101).
- **Fix (recommendation):** Remove #29 and cite 1a2e66a. If library_add_collection's `ok_or("Folder has no name")` should also use display_name, file that as a new item.
- **Verifier:** Confirmed. The add-collection error is a different behaviour.

**TRK-14 · Finding #33 (five copies of the media-extension predicate) was fixed on 08-09; the suggestion also names the wrong crate** — fixed-but-listed-open · CONFIRMED · found by D07
- **Where:** `CODE-REVIEW-FINDINGS.md:90`
- **What:** Since 83877f2 there is one definition, `storylight_ingest::is_media_path`, which library re-exports. One leftover remains: slcli's inline `RAW_EXTS || IMG_EXTS` at crates/cli/src/main.rs:387.
- **Evidence:** `crates/ingest/src/lib.rs:60-72` (comment cites #33). `crates/library/src/lib.rs:95-98`.
- **Fix (recommendation):** Remove #33, or shrink it to the slcli inline check and point it at storylight_ingest::is_media_path.
- **Verifier:** Confirmed. ingest's private `is_media` includes video, so it is a different predicate, not a copy.

**TRK-15 · Finding #35's stated danger (a renamed slider silently stops exporting to LR) is now caught by two tests** — inaccurate · CONFIRMED · found by D07
- **Where:** `CODE-REVIEW-FINDINGS.md:92`
- **What:** `develop_edit_keys_exist` and `develop_js_sends_only_fields_that_exist` pin all three copies, so a rename no longer fails silently. What remains is a refactor idea: move DevelopEdit into the catalog crate and derive CRS_MAPPED.
- **Evidence:** `app/src-tauri/src/main.rs:1816-1838`, :1934. `crates/catalog/src/xmp.rs:406-426`. Commits 83877f2 and d2d65c9.
- **Fix (recommendation):** Reword #35 to 'pinned by tests (...); remaining idea is to move DevelopEdit into the catalog crate and derive CRS_MAPPED', or remove it.
- **Verifier:** Confirmed. Minor wording point: a rename fails the tests, not the build.

**TRK-16 · The 08-30 review block points to 'the commit message of this change' for full write-ups, but that message is a summary and the details lived in chat.txt** — broken-reference · CONFIRMED · found by D07
- **Where:** `docs/REVIEWS-WANTED.md:25`
- **What:** 8eed96b's message is a seven-line summary. The details went to chat.txt, which is gitignored and disposable. 'This change' is also ambiguous now that 03501f1 and 6e36c81 have edited the block.
- **Evidence:** `git show -s 8eed96b`. `docs/old/TODO-2026-08-29.md:1246`, :1257 cite 'chat.txt 2026-08-30 13:02/14:06'.
- **Fix (recommendation):** Point to TODO #176, #178, #179/#180 and #189-#191 and to 8eed96b, with each todo number on its bullet.
- **Verifier:** Confirmed. The details can be recovered from the TODO archive, so LOW.

**TRK-17 · CODE-REVIEW-FINDINGS status header: wrong Tier 1 count, #19 called removed but still listed, 're-verified' line numbers that are not** — stale-status · CONFIRMED · found by D07
- **Where:** `CODE-REVIEW-FINDINGS.md:3`
- **What:** 'All ten of Tier 1' were not removed: #4 stayed open until 08-23, so it was nine. #19 is listed as removed but is still in the body as a residue. The 're-verified' line numbers have drifted. The stacked dated UPDATE blocks are a changelog, which the header itself says belongs in commits.
- **Evidence:** The first version and 9297ea4 show '4. **[OPEN]**' under Tier 1. The dde551e diff adds '#19 ... removed' while rewriting #19 as '(Residue only)'.
- **Fix (recommendation):** Replace the UPDATE blocks with one current status line ('Open: ...; last verified <date> at <sha>').
- **Verifier:** Confirmed. 9 + 8 + #20 + #30 = 19, which matches the header's own count.

**TRK-18 · Finding #19 (Welcome tiles unversioned) still holds, but its line references are stale** — stale-status · CONFIRMED · found by D07
- **Where:** `CODE-REVIEW-FINDINGS.md:63`
- **What:** The Welcome filler still uses bare `thumbSrc(t.path)`, and PhotoCard has no epoch. The immutable header is now at main.rs:1359 (not ~1021), and thumbVersions/thumbSrc are at ui/main.js:55-86 (not 38-64).
- **Evidence:** `app/src-tauri/src/main.rs:1359`. `ui/main.js:58`, :83-86. `ui/library.js:4010`. `library_cmds.rs:1162-1169`. noteThumbVersions is called only at library.js:997 and :1442.
- **Fix (recommendation):** Update the refs or use function names. Name the fix: add `epoch` to PhotoCard and pile samples, and call noteThumbVersions in the Welcome render.
- **Verifier:** Confirmed. Caveat: a path the grid has already seen this session is still versioned.

**TRK-19 · Two 10-07 items have changed shape: the masking dataset caveat is now in DECISIONS, and the re-decode no longer involves subjects** — stale-status · CONFIRMED · found by D07
- **Where:** `docs/REVIEWS-WANTED.md:39` (also :35)
- **What:** DECISIONS' ON HOLD note (1896dd9) and masking-trial.md already carry the dataset caveat. Only the recommendation bullets still lack it. After 6e36c81, actions no longer run subject detection, so the re-decode comes from `blown: true` alone. tools.json still says 'near-instant once warm'.
- **Evidence:** `docs/DECISIONS-TO-REVIEW.md:770-774`. `docs/design/masking-trial.md:56-59`. `crates/library/src/lib.rs:1241-1248`. `crates/mcp-proxy/tools.json:160`.
- **Fix (recommendation):** Narrow both bullets to what remains, and update TODO #180 to match.
- **Verifier:** Confirmed. TODO #180's text was not seen, because it is in the dev store.

**TRK-20 · The Docs-only queue stopped at 08-23 commits** — stale-status · CONFIRMED · found by D07
- **Where:** `docs/REVIEWS-WANTED.md:67`
- **What:** Every 'Docs only' entry is from 08-23. Later docs merges are missing: a476469 (the reviewer guide this file says to read first), 1896dd9, 1c5c8d1, 6e4902a/1eef2fc and f27a567. Listed entry 61929a8 is a code merge, not a DECISIONS entry.
- **Evidence:** `git show -s` on the listed entries (all 2026-08-23). `git log 8eed96b..1eef2fc`.
- **Fix (recommendation):** Queue the later docs merges, or state that docs-only merges are no longer queued and remove the section.
- **Verifier:** Confirmed. 61929a8 touches only library_cmds.rs, checks.js and library.js.

**TRK-21 · #52 lists #162 and #163 as still open; both were done 2026-08-23** — stale-status · CONFIRMED · found by D08
- **Where:** `docs/old/TODO-2026-08-29.md:225`
- **What:** #163 is struck done, and #162 is built as MCP get_crop. Only #162's focus-point and face defaults remain.
- **Evidence:** `docs/old/TODO-2026-08-29.md:905`, :911. `crates/mcp-proxy/tools.json:100`.
- **Fix (recommendation):** Trim #52's still-open list to #69 and the WRITE run, plus #162's remaining defaults.
- **Verifier:** Confirmed. It was already stale when the file was frozen.

**TRK-22 · #55 and #43 describe command names and the bus flow that messaging replaced; #56 lists undo/attribution as open** — inaccurate · CONFIRMED · found by D08
- **Where:** `docs/old/TODO-2026-08-29.md:243` (plus :153-155 #43, :267-268 #56)
- **What:** update_frame now sends the `flag/set` request, and the receiver publishes `flag/changed`. `library_set_flag` and `library_update_pile` no longer exist. #56's 'still open' undo/attribution conflicts with #55's update, which leaves only a confirm policy.
- **Evidence:** `app/src-tauri/src/mcp.rs:1207-1210`. No `fn library_set_flag` or `fn library_update_pile` in app/. Commits 7d406f1 and 1ca792d.
- **Fix (recommendation):** Describe the flag/set request and flag/changed repaint in #55. Reduce #56's 'still open' to the confirm policy (#55c) plus bus-event notifications, and split the notifications out (see TRK-2).
- **Verifier:** Confirmed. Impact is limited because this is the archive and #43 is done.

**TRK-23 · #59 says collections.source is 'never selected'; it is selected, then dropped by every caller** — inaccurate · CONFIRMED · found by D08
- **Where:** `docs/old/TODO-2026-08-29.md:351`
- **What:** Catalog::collections() selects `source`, but every library command discards it as `_source`, so nothing reaches the UI.
- **Evidence:** `crates/catalog/src/lib.rs:1225-1229`, :2729. `app/src-tauri/src/library_cmds.rs:67`, :94.
- **Fix (recommendation):** Reword to 'pass collections.source through library_collections / library_child_collections to the tile (read but discarded today)'.
- **Verifier:** Confirmed.

**TRK-24 · #122 says Stage 1 of #71 'computes these internally', but #71 is unbuilt and Whites/Blacks sliders already exist** — inaccurate · CONFIRMED · found by D08
- **Where:** `docs/old/TODO-2026-08-29.md:477`
- **What:** No auto-tone implementation exists. Develop has had Whites/Blacks sliders since 2026-08-08, and #122 does not say how an 'explicit' point slider would differ from them.
- **Evidence:** `ui/develop.js:78-79`. Commit 914e03d. The only auto-tone hit is a doc comment at `crates/library/src/lib.rs:1030`.
- **Fix (recommendation):** State the difference (e.g. absolute input-level points vs LR's relative Whites/Blacks), and change 'computes' to 'would compute (design)'.
- **Verifier:** Confirmed.

**TRK-25 · #147 gives the display Params uniform as eleven vec4s / 176 bytes; it is fifteen (240 bytes)** — inaccurate · CONFIRMED · found by D09
- **Where:** `docs/old/TODO-2026-08-29.md:683`
- **What:** The label, band, detail and sharpen vec4s have joined since. The conclusion (use a storage buffer) still holds.
- **Evidence:** `crates/pipeline/src/shaders/pipeline_common.wgsl` `struct Params`. Sharpen was added in 605d6bf.
- **Fix (recommendation):** Say 'fifteen vec4s today, and growing', or drop the exact count.
- **Verifier:** Confirmed: 8 + 7 = 15 vec4s.

**TRK-26 · #106 understates ui/library.js: 4,054 lines / ~120 functions, not ~2000 / 51** — stale-status · CONFIRMED · found by D09
- **Where:** `docs/old/TODO-2026-08-29.md:877`
- **What:** The file has doubled since the 2026-08-09 count, which makes the refactor more urgent than the entry suggests.
- **Evidence:** `wc -l ui/library.js` = 4054, with 120 function declarations. The wording dates from 9297ea4.
- **Fix (recommendation):** Update to 'about 4,000 lines and 120 functions (2026-08-30)', or say 'the largest JS file, still growing'.
- **Verifier:** Confirmed.

**TRK-27 · #103 names a SidecarWriter that does not exist and assumes slcli writes the catalog** — inaccurate · CONFIRMED · found by D09
- **Where:** `docs/old/TODO-2026-08-29.md:872`
- **What:** The write-behind is `drain_sidecars` plus a debounce thread in main.rs. No SidecarWriter type exists. slcli has no catalog dependency. The TODO drops CODE-REVIEW-FINDINGS #36's conditional framing.
- **Evidence:** `app/src-tauri/src/main.rs:165-175`, :1610-1641. `crates/cli/Cargo.toml`. `crates/cli/src/main.rs` (only `sheets`). `CODE-REVIEW-FINDINGS.md:95-97`.
- **Fix (recommendation):** Reword to: 'Move the XMP write-behind (`drain_sidecars` and its debounce thread) into the catalog crate, needed before any non-app process writes flags or edits.'
- **Verifier:** Confirmed.

**TRK-28 · #151 cites @TODO.md for a quote that now lives only in this frozen file** — broken-reference · CONFIRMED · found by D09
- **Where:** `docs/old/TODO-2026-08-29.md:724`
- **What:** TODO.md is now a pointer to the dev store. 'The biggest bet here' is in #80 at line 545 of this file.
- **Evidence:** TODO.md (the whole file is the pointer). `docs/old/TODO-2026-08-29.md:544-545`.
- **Fix (recommendation):** Change to '(#80 above calls that "the biggest bet here")'.
- **Verifier:** Confirmed.

**TRK-29 · #75 guided filter: a reference implementation now exists in the repo, and the entry does not mention it** — missing · CONFIRMED · found by D09
- **Where:** `docs/old/TODO-2026-08-29.md:515`
- **What:** The masking trial added a CPU colour-guided fast guided filter (He, Sun and Tang). It is not the GPU version #75 needs, but it is tested prior art a builder should start from.
- **Evidence:** `crates/vision/src/refine.rs:1-14`. `crates/pipeline/src/shaders/pipeline_common.wgsl:134-146` (still the mip blend).
- **Fix (recommendation):** Add: 'CPU reference: crates/vision/src/refine.rs (masking trial); port to a compute pass.'
- **Verifier:** Confirmed. A low-stakes addition.

**TRK-30 · #140 manual pile reorder is built but not struck, and still reads as a plan to reconcile before building** — stale-status · CONFIRMED · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1150`
- **What:** The lead says 'Built 2026-08-29 with #131', but the body is still the plan, and the item is not struck, so it imports as open. Only an in-app check remains.
- **Evidence:** Commits fb68773 and 921155d. `ui/library.js:2747` dropZoneAt. `app/src-tauri/src/mutations/order.rs`. `crates/catalog/src/lib.rs:640-663`. `docs/architecture/data.md:90-93`.
- **Fix (recommendation):** Strike #140 as done (not tried in the app), and replace the plan text with the remaining in-app check: no reshuffle of new photos, and Similarity/Reset fall back to capture order.
- **Verifier:** Confirmed. LOW because the lead sentence already says it is built.

**TRK-31 · #168's 'Sequenced after zoom-ui's wt/pileorder (schema v14)' is stale** — stale-status · CONFIRMED · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1049` (plus `docs/DECISIONS-TO-REVIEW.md:399`)
- **What:** v14 landed on 2026-08-29 and pile order is built, so nothing blocks #168. The rest of #168 is still accurate.
- **Evidence:** `crates/catalog/src/schema.rs:30`. Commit 921155d. `library_cmds.rs:585` library_scan_progress. No grouping/ensure anywhere in the code.
- **Fix (recommendation):** Replace with 'Unblocked: v14 landed (921155d). Coordinate with #186, which touches the same grouping path.'
- **Verifier:** Confirmed. DECISIONS:399 has the same stale framing.

**TRK-32 · #184 is done: the empty storylight-wt\license folder no longer exists** — fixed-but-listed-open · CONFIRMED · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1284`
- **What:** The folder is gone. storylight-wt now holds only the active worktrees.
- **Evidence:** `ls C:/Users/jw/storylight-wt/license` returns No such file or directory (2026-08-30).
- **Fix (recommendation):** Strike #184 as done, or drop it before the store imports it as open.
- **Verifier:** Confirmed.

**TRK-33 · Loading-screen note says #136 is still open (it is struck done) and is mostly history narration** — history-narration · CONFIRMED · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1110` (plus :1175-1176 #140 provenance, :985-986 #167 'today 83, now 104', :1080 and :1231 '[new this session]' tags)
- **What:** The blockquote narrates the 2026-08-23 perf investigation and ends with '#136 ... is still open', but #136 is struck done just below. The importer stores the blockquote as the section note, so the stale claim and the history go into the store.
- **Evidence:** TODO :1084-1112 vs :1114. `devtools.rs:370-378` stores '>' lines as section notes.
- **Fix (recommendation):** Cut the note to one or two lines of current state (the four modes, where the code is, the MAX_PX cap and why), and delete the '#136 still open' sentence.
- **Verifier:** Confirmed.

**TRK-34 · #170: the 'none is built' list is partly out of date and cites #81 for faces** — stale-status · CONFIRMED · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1212`
- **What:** The raw colourfulness index has been stored and shown since da724e2. '#80/#81' is cited for faces, but #81 is develop undo, and faces already exist on main.
- **Evidence:** `crates/library/src/presenter.rs:523-529`, :660, :763-827. `crates/library/src/analysis.rs:82-90`. TODO :548.
- **Fix (recommendation):** Drop the colourfulness candidate. Change 'faces, eyes open, objects (#80/#81)' to 'eyes open, objects' with a pointer to the subjects/facerank work. Change 'none is built' to 'none of these is built'.
- **Verifier:** Confirmed.

**TRK-35 · #116 GitHub Pages publishing doesn't mention the album skill that already publishes to Pages** — missing · CONFIRMED · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1180`
- **What:** skills/storylight-photo-album already publishes a per-shoot album to Pages and covers the public-repo caveat. The in-app per-catalog export is still open.
- **Evidence:** `skills/storylight-photo-album/SKILL.md:3`, :8-9, :107-108.
- **Fix (recommendation):** Add: 'An agent-driven per-shoot album exists (skills/storylight-photo-album); this item is the in-app, per-catalog version.'
- **Verifier:** Confirmed. A pointer-only addition.

**TRK-36 · REVIEWS-WANTED's rules contradict each other, and 'Notes left' entries can never be retired** — unclear-instruction · PLAUSIBLE · found by D07
- **Where:** `docs/REVIEWS-WANTED.md:10`
- **What:** Hypothesis: the intro (09-05) and the 'being fixed' section (22-23) give different homes for findings. The 08-30 findings are tracked both here and as TODO #176-#191 ('Owner: unassigned'). The 'Notes left' paragraphs (43-65) are accepted limitations that no fix will ever delete, and the format is mixed.
- **Evidence:** REVIEWS-WANTED.md:10-12 vs :22-23, :43-65. TODO #178-#180 and #189-#191 duplicate lines 28-35. `CONTRIBUTING.md:142`.
- **Fix (recommendation):** For JW to decide in CONTRIBUTING: one home per finding (either todos only, with this file holding the queue plus todo numbers, or this file only). Move accepted 'Notes left' limitations to the relevant architecture doc or to a todo.
- **Verifier:** Partly confirmed. The two rules are mostly two stages of one flow, but the duplication and the un-retirable notes are real. This is a process recommendation, not a defect.

**TRK-37 · The float-raw truncation note says 'file as a future fix', but it was never filed, and the truncation now also runs in the full-resolution path** — missing · PLAUSIBLE · found by D07
- **Where:** `CODE-REVIEW-FINDINGS.md:108`
- **What:** Hypothesis: the `*f as u16` truncation (black float DNGs) is deferred to the demosaic work, but #76 does not mention it and no other todo does.
- **Evidence:** `crates/pipeline/src/lib.rs:1910`, :2650-2651. `docs/old/TODO-2026-08-29.md:517-518` (#76).
- **Fix (recommendation):** Add it to todo #76, or a new todo, with both sites, and point the note there.
- **Verifier:** Not filed in any .md. The live store was not checked. The 'full-resolution path added 08-23' part is wrong: both sites predate it (eacb700/93e16c1, f9130a7). It matters more because SPEC plans float DNG output from HDR merge.

**TRK-38 · #84 Export does not mention the existing render_frames export, and cites a file that does not exist** — missing · PLAUSIBLE · found by D09
- **Where:** `docs/old/TODO-2026-08-29.md:557`
- **What:** Hypothesis: MCP `render_frames` already exports orientation-corrected JPEGs from the preview or a raw decode, without develop edits. So what is open is a developed-image export plus a UI for it, and #84 does not say so.
- **Evidence:** `crates/mcp-proxy/tools.json:255`. `app/src-tauri/src/mcp.rs:1417`. Commit 37448d7. There is no `mutations/export.rs`.
- **Fix (recommendation):** Add: 'MCP render_frames already writes JPEGs from the preview or a plain raw decode (no develop edits, no UI); open is export of the developed image, a UI, and the planned mutations/export.rs home.'
- **Verifier:** The omission is real. The 'nonexistent file' part is weak, because export.rs is presented as the planned home. Whether render_frames applies develop edits was not checked beyond its description.

**TRK-39 · #27 piles_query 'measured and closed' was measured on the pre-v14 member table** — unsupported-claim · PLAUSIBLE · found by D09
- **Where:** `docs/old/TODO-2026-08-29.md:831`
- **What:** Hypothesis: the 2.83 ms closure measured `pile_members`. Since v14, `members_of` reads `entries JOIN photos`, and nobody has re-measured. The bench header says 4097 frames where the entry says 4,398 members.
- **Evidence:** `crates/catalog/src/lib.rs:3045-3053`. `crates/catalog/examples/piles_query_bench.rs:16-18` (last touched ed4b9e5). Commit 921155d.
- **Fix (recommendation):** Add 'measured before v14; re-run piles_query_bench on the entries schema', or record the new number.
- **Verifier:** The query has the same shape, so the closure probably still holds, but the number is unverified. The two counts may measure different things.

### NIT

**TRK-40 · Finding #36's example rests on slcli writing flags, which it cannot do** — unsupported-claim · CONFIRMED · found by D07
- **Where:** `CODE-REVIEW-FINDINGS.md:95`
- **What:** slcli does not link storylight_catalog. It reads Lightroom catalogs. The structural point (the drain loop lives in the app shell) stands, but the example is hypothetical.
- **Evidence:** No storylight_catalog import in `crates/cli/src/main.rs`. `drain_sidecars` at `app/src-tauri/src/main.rs:175`.
- **Fix (recommendation):** Reword to 'any future non-app writer (e.g. if slcli ever writes flags)', or close it while the app is the only writer.
- **Verifier:** Confirmed via crates/cli/Cargo.toml (ingest and pipeline only).

**TRK-41 · #54 uses 'Action/DataProduct/Reconciliation', the vocabulary the same file retired** — contradiction · CONFIRMED · found by D08
- **Where:** `docs/old/TODO-2026-08-29.md:230`
- **What:** Lines 51-56 settle on Mutation/DataProduct/Reconciliation and reject 'actions', because 'action' is the priority class. #54 still says 'Action'.
- **Evidence:** `docs/old/TODO-2026-08-29.md:51-56` vs :230.
- **Fix (recommendation):** Rename to 'Mutation/DataProduct/Reconciliation'.
- **Verifier:** Confirmed.

**TRK-42 · #134 still says 'needs a rebuild to verify' a month after landing; the #153-159 lead-in paragraph gets imported into #58** — stale-status · CONFIRMED · found by D08
- **Where:** `docs/old/TODO-2026-08-29.md:416` (plus :285-287)
- **What:** layoutDrawer is live and many rebuilds have happened since, so the caveat is stale. The indented #153-159 lead-in follows #58, and the importer appends indented lines to the open item, so the lead-in becomes part of #58's text.
- **Evidence:** `app/src-tauri/src/devtools.rs:331-336`. `ui/library.js:1927`.
- **Fix (recommendation):** Drop the caveat or replace it with 'not checked in the app'. Turn the lead-in into a heading or blockquote, or move it into #153.
- **Verifier:** Confirmed. The lead-in is at 285-287. Neither issue costs real time.

**TRK-43 · Done items cite catalog/ingest line numbers that have drifted** — inaccurate · CONFIRMED · found by D09
- **Where:** `docs/old/TODO-2026-08-29.md:763` (plus :827-828 #97)
- **What:** #86's lib.rs:1702 is now 2602. #97's lib.rs:616 is now ~1157, and ingest lib.rs:479 is now 682.
- **Evidence:** `crates/catalog/src/lib.rs:2602`, :1157. `crates/ingest/src/lib.rs:682`.
- **Fix (recommendation):** Cite function names (`seed_dir_from_sidecars`, `Catalog::open_at` quick_check, `thumbnail_cached`).
- **Verifier:** Confirmed. Cosmetic, since these are done items in an archive.

**TRK-44 · Numbering is unique, but 171-173 are skipped with no note** — missing · CONFIRMED · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1237`
- **What:** The backlog jumps from #170 to #174 with nothing explaining the gap. A reader may hunt for 171-173 in the store.
- **Evidence:** grep of the numbered items gives ...169 170 174 175.... No #171-#173 exists in any commit, doc or branch.
- **Fix (recommendation):** Add '(171-173 unused)' above #174, or leave it, since the store continues from max+1 either way.
- **Verifier:** Confirmed. The chat.txt 'up to #173' reference was later called moot.

**TRK-45 · Section header credits photo-session for #187-#191, which zoom-ui added** — attribution · CONFIRMED · found by D10
- **Where:** `docs/old/TODO-2026-08-29.md:1235` (plus #166's sub-items ordered (a), (b), (d), (c) at :954-978)
- **What:** The importer uses the header as each item's section, so the provenance in the store is wrong. #186 (from detail) is misattributed too.
- **Evidence:** `git show 1eef2fc`. 6e4902a added only 174-185. `devtools.rs:351-365`.
- **Fix (recommendation):** Rename the header to a neutral one (e.g. 'Open from 2026-08-30'), or add a second header for #187-#191.
- **Verifier:** Confirmed. 1eef2fc merged at 15:44, not 15:57. Provenance only.

**TRK-46 · CODE-REVIEW-FINDINGS cites 'TODO #N' numbers that TODO.md no longer holds** — broken-reference · PLAUSIBLE · found by D07
- **Where:** `CODE-REVIEW-FINDINGS.md:99`
- **What:** Hypothesis: 'TODO #N' references now resolve only through the dev store or the archive files.
- **Evidence:** `TODO.md:1-6`. `CODE-REVIEW-FINDINGS.md:21-25`, 31, 79, 99.
- **Fix (recommendation):** Add one line under the title: 'TODO #N = the dev store (dev_list_todo {"id": N}) or docs/old/TODO-2026-08-29.md'.
- **Verifier:** Overstated. TODO.md says the numbers are unchanged and points to the dev tools, so the reference resolves in one hop. The pointer would be a nicety.
