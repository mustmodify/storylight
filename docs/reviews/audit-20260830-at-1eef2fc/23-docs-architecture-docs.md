## Architecture and product docs (ARC)

The architecture and product docs explain the design well, but in many places they lag behind the code. The v14 entries model, the bus request/receiver messaging, the render thread, chore_pool and persistent Develop history all landed without the matching doc updates. Several "how to build X" instructions now point builders at dead mechanisms. The most important fixes: ARC-1, because following data.md's EDITED_BY instruction produces edits that never stamp. ARC-2, because async.md's bus topic list names topics nobody publishes and would steer new mutations away from messaging. ARC-16, because pipeline.md's MoveWindow description would bring back the cross-thread hang. And ARC-17, because putting a chore on index_pool repeats the scan-starvation bug.

### HIGH

**ARC-1 · data.md tells builders to add new content columns to EDITED_BY, but that list only feeds the v6 migration** — unclear-instruction · CONFIRMED · found by D12
- **Where:** `docs/architecture/data.md:127` (also `ARCHITECTURE.md:92-93`)
- **What:** The doc says a new column must be added to EDITED_BY in schema.rs, or edits to it will not stamp. EDITED_BY is read only by the v6 migration. Later migrations recreate the live photos_edited and develop_edits_edited triggers with their own hard-coded column lists. A new column added the documented way never bumps edited_at, so the sidecar compare-and-swap and the reconcile pass miss the edit.
- **Evidence:** schema.rs:400-403 (EDITED_BY, used only at :438 in v6); schema.rs:666-667 (v14 DROP/CREATE TRIGGER photos_edited with list path, mtime, size, flag, label_slot, decode_error; collection_id and filename left out on purpose, :657-662); schema.rs:835 (develop_edits_edited recreated with `AFTER UPDATE OF params, params_version`).
- **Fix (recommendation):** State the real procedure: a new content column needs a new migration that recreates the photos_edited / develop_edited trigger with the column added, and the column goes into the next migration's list. Say that EDITED_BY is the frozen v6 list. Make the same fix at ARCHITECTURE.md:93.
- **Verifier:** Confirmed. Even a fresh catalog ends up with triggers that ignore EDITED_BY, so a builder who follows the doc gets a real bug.

**ARC-2 · async.md's bus 'Producers' list names topics that no longer exist and says only flags are requests** — stale-status · CONFIRMED · found by D13
- **Where:** `docs/async.md:252` (also `docs/async.md:256`: "the rest move the same way" reads as a plan, but most of it is done)
- **What:** The doc says library actions are announcements after a direct call, with flags the only exception. It then lists pile/updated, pile/named, pile/merged, pile/split, pile/created, pile/dissolved and pile/reset as announcements. Pile edits, names, order, cover, Reset and Develop are now request topics with receivers. Four of the listed topics are published nowhere, and the facts that are actually published are missing from the list.
- **Evidence:** mutations/mod.rs:35-70 registers receivers for flag/set, pile/update, pile/reset, pile/order, develop/set, cover/set, pile/name, history/undo and history/redo. A grep finds no publisher of pile/updated, pile/named, pile/merged or pile/split. pile.rs:29 has `CHANGED = "pile/changed"`. pile/created and pile/dissolved are published only from library_new_pile and library_dissolve_pile (library_cmds.rs:1386/1403), which nothing in ui/ calls.
- **Fix (recommendation):** Split the bullet into requests (flag/set, pile/update, pile/name, pile/order, pile/reset, cover/set, develop/set, history/undo, history/redo; link messaging.md) and facts (flag/changed, pile/changed, collection/cover, develop/changed, file/recycled, develop/saved, quality/ranked, scan/*, task/*, gate/*, health/sample, bus/warning). List separately what is still a direct command: grouping, recycle, import, collection add and the develop_save live save.
- **Verifier:** Confirmed. A subscriber to the listed topics gets nothing. "The action itself is still a Tauri command" would also lead a builder to write a new mutation as a command plus an announcement, against the messaging design.

### MED

**ARC-3 · building-mcp-tools 'Writes' section is stale: every write already goes through bus requests** — stale-status · CONFIRMED · found by D03
- **Where:** `docs/building-mcp-tools.md:103`
- **What:** The section hedges with "whatever the current mutation path is (the messaging work of 2026-08-23 moves flag writes...)" and links task-system.md section 5. Every MCP write already sends a bus request to a mutations/ receiver with actor Assistant. The doc never names bus_request, mutations/ or docs/design/messaging.md.
- **Evidence:** mcp.rs:140-150 (bus_request; comment "Nothing here writes the catalog directly"), mcp.rs:191-290 (pile tools), mcp.rs:1206-1216 (update_frame sends mutations::flag::TOPIC); app/src-tauri/src/mutations/{flag,pile,name,history,cover,develop,order}.rs.
- **Fix (recommendation):** State the rule: a write tool calls bus_request(TOPIC, payload with `actor: Actor::Assistant`, plus seq where steps chain) and never writes the catalog. Link messaging.md and mutations/, and drop the 2026-08-23 sentence.
- **Verifier:** Doc text matches word for word, and the code shows the work is done.

**ARC-4 · building-mcp-tools leaves out the HEAVY mutex that image-decoding tools must join** — missing · CONFIRMED · found by D03
- **Where:** `docs/building-mcp-tools.md:17`
- **What:** The doc says "Two places, both required" (tools.json and the handler arm). A third list also matters: respond's hard-coded HEAVY match, which makes image-decoding tools run one at a time across all sessions (a recorded decision based on principle 2). A new decoding tool left out of it runs concurrently, and no test catches that.
- **Evidence:** mcp.rs:1287-1296 (HEAVY: get_sheet, get_crop, rank_stack, get_frame_metrics, get_frame_analysis, render_frames); docs/DECISIONS-TO-REVIEW.md:187-192; HEAVY appears nowhere in the doc.
- **Fix (recommendation):** Add a third item ("a tool that decodes images: add its name to the HEAVY match in respond") and the same line to the checklist.
- **Verifier:** Confirmed. Side note: the DECISIONS entry lists 5 tools, but the code has 6 (get_frame_analysis came later).

**ARC-5 · Smoke-test and build instructions skip the cargo slot rules and leave unclear which exe JW should run** — unclear-instruction · CONFIRMED · found by D03
- **Where:** `docs/building-mcp-tools.md:114` (also `docs/building-mcp-tools.md:132`, where the checklist runs cargo test without -j 2; `docs/slcli.md:8-11`, the build line)
- **What:** The doc says to run `cargo build -p storylight -p storylight-mcp`, then "have the app restarted on the new build". It gives no -j 2, no build lease or cargo slot, and does not say the new exe is in the worktree. JW runs main's exe, and only one app instance can run at a time. The doc also never warns that a branch with a migration will upgrade JW's catalog.
- **Evidence:** CONTRIBUTING.md:58-62 (-j 2, one cargo command at a time), 92 and 105-120 (build lease), 212-225 (JW runs main's exe; single instance), 236-252 (migrations); mcp-proxy/src/main.rs:57 (one fixed pipe name).
- **Fix (recommendation):** Take the lease or slot and build with -j 2. Ask JW to close the app and run `<worktree>/target/debug/storylight.exe`, never on a branch with an unlanded migration. Then call the worktree's own storylight-mcp.exe. Link CONTRIBUTING sections 1-4 instead of restating them.
- **Verifier:** The core gaps (parallelism, worktree exe, migration risk) are confirmed. The sccache part is weak, because .cargo/config.toml sets the wrapper itself.

**ARC-6 · Checklist says slow tools should return a task resource, but no MCP task mechanism exists** — unclear-instruction · CONFIRMED · found by D03
- **Where:** `docs/building-mcp-tools.md:131` (also line 9)
- **What:** The checklist says "minutes -> a task resource", but respond handles only initialize, tools/list, tools/call and ping. No helper or pattern exists for returning a task, and existing tools already block for up to a minute.
- **Evidence:** mcp.rs:1260-1548 (no resources or task methods); README.md:391-397 ("neither exists as an MCP tool yet"); rank_stack description ("a 40-frame pile can take a minute"); old TODO #58 narrowed in ff8a292.
- **Fix (recommendation):** Mark the convention as not yet buildable. Until the task surface exists, state the cost in the tool description and keep the call bounded. Point to the todo that builds it.
- **Verifier:** Confirmed. Nobody can satisfy this checklist item as written.

**ARC-7 · README's priority-section rules are stale and one contradicts JW's recorded tile bar** — contradiction · CONFIRMED · found by D11
- **Where:** `README.md:180` (also `README.md:175`; `ARCHITECTURE.md:28-29`)
- **What:** README says "A tile is not rendered until its thumbnail is in hand" and that none of the three rules is satisfied today (2026-08-09). JW's recorded bar is the reverse: a visible loading frame is acceptable, and only a completely blank tile is not. The scan has also been pausable since then. A builder following README could remove the placeholder JW accepted.
- **Evidence:** docs/async.md:48-49 and :59-61; ui/index.html:282 `.thumb.ph`. Commit e6cddbc claims to have updated README, but its README diff touched only lines 183-185; git blame shows lines 175-182 still carry the 85d83f00 text.
- **Fix (recommendation):** Copy async.md's wording into README ("Never a completely blank tile: a lit loading frame is acceptable, a real picture is better"). Replace "none satisfied" with the current status of each rule. In ARCHITECTURE.md:28-29, phrase the rule as a goal.
- **Verifier:** Downgraded to MED (a contradictory rule, no data risk). The ARCHITECTURE sub-point is at most a phrasing nit: async.md:294's "ungated" refers to metric gating, and the scan does pause for actions.

**ARC-8 · Display colour fidelity (HDR, 10-bit, monitor ICC) is presented as built but is absent, and no doc lists it as a gap** — unsupported-claim · CONFIRMED · found by D11
- **Where:** `docs/SPEC.md:288` (also `docs/SPEC.md:82`, `:106`; `README.md:199-201`; `ARCHITECTURE.md:35-37`)
- **What:** SPEC marks the Phase 0 "native HDR viewport" as Done and justifies the hybrid architecture by HDR output and full ICC handling. The code configures a plain SDR swapchain with no monitor profile or HDR handling, and it works in linear sRGB rather than Rec.2020. No known-gaps list mentions this.
- **Evidence:** crates/pipeline/src/lib.rs:1426-1440 (`.find(|f| !f.is_srgb())`, no HDR colour space); demosaic.wgsl:4,25 (cam_to_srgb) against SPEC.md:106 ("linear Rec.2020"); docs/app.md:525-570 (Known gaps) and :279 (camera profiles only).
- **Fix (recommendation):** Change Phase 0 to "native GPU viewport (SDR, sRGB output assumed)". Add a known gap to README and app.md: no monitor profile, no 10-bit or HDR output, and a linear-sRGB working space that clips wide-gamut camera colour. This was the core argument for option C, so JW may want to decide where it sits in the roadmap (AI recommendation; JW decides).
- **Verifier:** Lowered from HIGH: SPEC section 3 carries a "target design, partly superseded" banner, and Phase 3 still lists HDR display/export. The remaining errors are the Phase 0 "Done" wording and the missing known-gap entry.

**ARC-9 · ARCHITECTURE calls the catalog's crash-safety paths 'Proven ... against real user data'; other docs say they are untested in the field** — contradiction · CONFIRMED · found by D11
- **Where:** `ARCHITECTURE.md:186` (also `README.md:272-275`; `docs/app.md:530-534`)
- **What:** ARCHITECTURE says migration retry, corruption rebuild and the decode catch_unwind boundary were all verified against real user data after a real incident. Two bullets later the same file calls the catalog "new and lightly travelled", and README and app.md say these paths still need real-world mileage. The cited incident was AppData virtualization, not corruption, and concerns.md does not contain it.
- **Evidence:** ARCHITECTURE.md:186-190 against :193; docs/concerns.md (entries only for 2026-08-22 and 2026-08-09); docs/incident-2026-08-08-appdata-and-review.md:13-20 ("Not a data wipe"); the sentence dates from cf8c778.
- **Fix (recommendation):** Keep only the decode catch_unwind boundary under Proven (a real DNG hit it). Move migration retry and corruption rebuild to Scaffolding with app.md's wording. Fix the citation or drop it.
- **Verifier:** Rated MED. JW's own catalog is arguably real user data, but the "Proven" label and the citation are wrong.

**ARC-10 · README says the create_pile, update_pile and delete_pile MCP tools are not built; they shipped 2026-08-23** — stale-status · CONFIRMED · found by D11
- **Where:** `README.md:382`
- **What:** README presents the three pile tools as the pattern "a future pile surface would follow — not built". All three exist and are handled in the app.
- **Evidence:** crates/mcp-proxy/tools.json:335, :364, :413; app/src-tauri/src/mcp.rs:191, :280, :1507; added in f628429 (2026-08-23), while the README line dates from dde551e (2026-08-23).
- **Fix (recommendation):** List them as real tools next to update_frame and drop "not built".
- **Verifier:** Confirmed. Related: the update_frame description in tools.json still says it is "the one MCP tool that changes your library".

**ARC-11 · README's message-bus bullet says the health gate and action conversion are 'what's next'; the gate is built and flags are converted** — stale-status · CONFIRMED · found by D11
- **Where:** `README.md:248`
- **What:** README names the scan and task registry as the first producers and calls action conversion, then the health gate, the next step. The gate is built, flags have used request/receiver messaging since 2026-08-23, and the real next items are the remaining actions, completion accounting and the AIMD cap.
- **Evidence:** docs/async.md:254-256, :272-285, :318-319.
- **Fix (recommendation):** Rewrite: producers are the scan, the task registry, library announcements and the health monitor. Flags are converted and the dispatch gate is built. Next are the remaining actions (messaging.md), the AIMD cap and per-resource queues.
- **Verifier:** Confirmed against three async.md passages.

**ARC-12 · app.md says Develop undo history is lost on restart; it has been persisted since 3a3d2b8** — stale-status · CONFIRMED · found by D11, D12
- **Where:** `docs/app.md:355` (also `README.md:265`, `ARCHITECTURE.md:177-178`)
- **What:** The doc says Ctrl+Z history lasts only for the app session and is not persisted. Develop gestures now go through develop/set into the v13 history table under scope `image:<path>`, which survives a restart. app.md:247-248 already contradicts the stale text.
- **Evidence:** ui/develop.js:1639 ("kept in the catalog across restarts"); mutations/develop.rs:30; commit 3a3d2b8 (2026-08-23).
- **Fix (recommendation):** Say undo/redo is per photo, stored in the catalog's history table and kept across restarts, and link messaging.md.
- **Verifier:** Confirmed.

**ARC-13 · data.md states three different schema versions; 'a new migration is v14+' is wrong** — stale-status · CONFIRMED · found by D12
- **Where:** `docs/architecture/data.md:143` (also data.md:42, :73; docs/SPEC.md:290 says "schema v12")
- **What:** The heading says v12, the body says the current version is 13 and the next migration is v14+, and the same doc describes the v14 `entries` table. The code is at 14, so a builder could plan a migration under a number that has already shipped.
- **Evidence:** crates/catalog/src/schema.rs:30 `pub const CURRENT_VERSION: i64 = 14;`; CONTRIBUTING.md:248.
- **Fix (recommendation):** Make the heading "The schema (v14)". Point to CURRENT_VERSION and dev_list_schema_claim instead of writing a number that goes stale, and add v14 to the "Schema vN" paragraphs. The meta table bullet also lacks ui_location.
- **Verifier:** Confirmed. The ui_location sub-claim was not checked.

**ARC-14 · app.md Known gaps lists several items the code shows are closed** — fixed-but-listed-open · CONFIRMED · found by D12
- **Where:** `docs/app.md:535` (also app.md:212, the keymap's "no settings UI"; `docs/architecture/library.md:172-173` and `docs/architecture/shell.md:96-98`, "collection and selection are not restored"; library.md:76-84, the sharpness "one-line push")
- **What:** These gaps are closed: the base tone curve, thumbnail cache eviction, sharpness-only quality, the auto-advance culling mode, restoring the last Library collection, face/person scene tags and the keymap settings UI. The "union pile" drag-to-stack wording describes the pre-v14 model.
- **Evidence:** base_tone.rs (0d74819); thumb_cache_sweep at crates/ingest/src/lib.rs:613, called at main.rs:1473 (870a6cc); ui/library.js:1465 (auto-advance) and :391-414 (restoreLocationOnce, ed4b9e5); ui/index.html:1352 "Keyboard"; crates/library/src/subjects.rs:723-736; crates/library/src/lib.rs:1401 "blown".
- **Fix (recommendation):** Prune the list against the code. Keep only open items: no export in the UI (MCP render_frames exists), no label UI, the LR interop test and non-scene tags beyond people. Delete the keymap clause.
- **Verifier:** All items except (g) confirmed in code. The union-pile wording was not checked.

**ARC-15 · app.md describes shift-click split and splits-before-merges re-applied on rescan; that is the retired model** — inaccurate · CONFIRMED · found by D12
- **Where:** `docs/app.md:175`
- **What:** In the drawer, shift-click is now range-select. Grouping-scope merges and splits are no longer written. Piles are read from `entries` with no re-cluster, and every edit goes through update_pile, as app.md:53-56 and library.md:53-61 themselves say.
- **Evidence:** ui/library.js:1723-1730 (shiftKey = range select); set_merges/set_splits are called only from ingest_cmds.rs:100-150 (event scope); library_cmds.rs:196-216 only reads legacy merges/splits.
- **Fix (recommendation):** Replace the paragraph with the v14 model (name, drag-to-merge and carve all go through pile/update and are stored as entries), and note that legacy merges/splits are read-only migrated data.
- **Verifier:** Confirmed.

**ARC-16 · pipeline.md says Rust MoveWindows the child; the code posts SetWindowPos from the render thread because cross-thread MoveWindow hangs** — inaccurate · CONFIRMED · found by D12
- **Where:** `docs/architecture/pipeline.md:17` (also pipeline.md:288-289, where "built on the window thread (TODO #166)" is unclear now that the render thread exists)
- **What:** The doc says Rust MoveWindows the child. The render thread actually calls SetWindowPos with SWP_ASYNCWINDOWPOS, because the #166 measurement found that a cross-thread MoveWindow is exactly the call that hangs. The section never mentions the render thread, so it contradicts shell.md:42-52.
- **Evidence:** app/src-tauri/src/render.rs:32, :258-286; docs/old/TODO-2026-08-29.md:948-953.
- **Fix (recommendation):** Say that the render thread (render.rs) owns Viewport and posts SetWindowPos with SWP_ASYNCWINDOWPOS, never MoveWindow across threads. Link shell.md's viewport-seam section.
- **Verifier:** Confirmed. Following the doc could bring back the hang, which puts this close to HIGH.

**ARC-17 · library.md puts the sharpness pass on index_pool; chores moved to a separate lowest-priority chore_pool** — stale-status · CONFIRMED · found by D12, D13
- **Where:** `docs/architecture/library.md:159` (also `docs/app.md:227`, "below-normal"; docs/async.md:127)
- **What:** Since 57f7e51 the analysis chores run on chore_pool at the lowest priority and wait while any grouping scan runs. Sharing index_pool was the HIGH finding fixed there, because it starved the scan. A builder who follows this doc repeats that bug.
- **Evidence:** crates/library/src/lib.rs:332-352 (chore_pool), :356-380 (wait_for_scans); commit 57f7e51 (2026-08-23).
- **Fix (recommendation):** Describe both pools: index_pool for the grouping scan (below normal) and chore_pool for analysis chores (lowest, parked during scans), and say why they are separate.
- **Verifier:** Confirmed. The app.md "below-normal" wording is still right for the metadata pass, so that sub-claim is weaker.

**ARC-18 · Invariant 'the catalog is never the only copy of user judgment' is false for piles, order, names and history** — reconsider-decision · CONFIRMED · found by D12
- **Where:** `docs/architecture/data.md:241`
- **What:** Pile membership, kept piles, pile names, the grid order, the undo history and (per data.md:213-217) the flag and edits of a non-raw beside a same-stem raw all live only in the catalog. Corruption recovery rebuilds only flags and edits, so a corrupt catalog with no usable .bak loses every hand-made pile and order.
- **Evidence:** crates/catalog/src/schema.rs:674-686 (entries is catalog-only); crates/catalog/src/xmp.rs writes only Flag/ParamsVersion/Params/crs/label; data.md:216-217, :225-232.
- **Fix (recommendation):** Rewrite the invariant to list exactly what is mirrored and what is catalog-only, with backups as the only protection. Log the question in DECISIONS-TO-REVIEW: should JW narrow the invariant, or mirror pile identity, position and name outside the DB (e.g. the storylight: XMP namespace)?
- **Verifier:** The doc fix is grounded. Whether to mirror piles is JW's call.

**ARC-19 · 'Verified import of exactly this content' overstates the delete-from-card guard** — unsupported-claim · CONFIRMED · found by D12
- **Where:** `docs/architecture/ingest.md:38` (also `docs/app.md:136-138`; `docs/architecture/data.md:237-238`)
- **What:** The guard compares a caller-supplied content_hash with the stored record. That hash covers only filenames. The `shots` list that actually gets deleted is never re-hashed or checked against the record, so a mismatched caller could delete unverified files. This is the app's one irreversible operation.
- **Evidence:** crates/ingest/src/lib.rs:291-301 (hash of s.filename only); app/src-tauri/src/ingest_cmds.rs:384-411; ui/main.js:1033-1037.
- **Fix (recommendation):** Make the doc state what is actually checked. Separately, recommend that the guard recompute the hash from `shots` (and ideally check that each path is in the verified import) before deleting.
- **Verifier:** The doc overstates the guard; the command's doc comment and SPEC L-5.10 repeat the claim. The risk is latent, since exploiting it needs a mismatched caller.

**ARC-20 · library.md says 'new collection' is the only file-moving operation; library_recycle_file also removes originals** — inaccurate · CONFIRMED · found by D12
- **Where:** `docs/architecture/library.md:6` (also library.md:142; `docs/architecture/data.md:239-240`)
- **What:** library_recycle_file sends undecodable originals to the Recycle Bin, and XMP sidecars are written next to originals. On a volume without a Recycle Bin (removable or network drives, which cards are), FOF_ALLOWUNDO with FOF_NOCONFIRMATION likely deletes permanently with no warning, although the UI promises the delete can be undone.
- **Evidence:** app/src-tauri/src/library_cmds.rs:1569-1610; ui/library.js:132-142 ("This can be undone from the Recycle Bin"); registered at main.rs:1739.
- **Fix (recommendation):** List library_recycle_file among the file-touching operations with its safety posture. Raise the removable-volume case as a review item: check the drive type, or warn that the delete will be permanent.
- **Verifier:** Confirmed. data.md:239 allows "user-invoked delete", so the docs are only partly inconsistent.

**ARC-21 · SPEC's AI-chat section never mentions the built MCP route; no recorded decision on whether the in-app chat panel is still planned** — reconsider-decision · PLAUSIBLE · found by D11
- **Where:** `docs/SPEC.md:222` (also SPEC.md:20, :110, :272)
- **What:** Hypothesis: SPEC section 10 specifies an in-app chat panel that proposes picks and writes them only on confirmation (A-10.7). What was built is external Claude talking to an in-app MCP server whose update_frame writes flags directly as one undoable step. No doc appears to record whether the panel is still planned or whether undo replaces propose-then-confirm.
- **Evidence:** docs/SPEC.md:110, :222-228, :272; docs/design/task-system.md:559-571; tools.json:293 (update_frame); README.md:369-407.
- **Fix (recommendation):** For JW to decide: record in SPEC section 10 whether MCP plus external Claude replaces the chat panel, and whether undoable writes replace propose-then-confirm. Add a pointer to README's MCP section.
- **Verifier:** SPEC names the mcp-proxy crate once (line 95), but never describes the MCP route in section 10. This is a decision gap, not a code contradiction.

**ARC-22 · SPEC's 'command registry in week one' and 'config in JSON5 files' have diverged from what was built, with no recorded decision** — reconsider-decision · PLAUSIBLE · found by D11
- **Where:** `docs/SPEC.md:208` (also SPEC.md:210, :216, :294)
- **What:** Hypothesis: SPEC calls for one command registry and for config in git-versionable JSON5 files. No registry exists, key-binding overrides persist to the catalog, and actions are moving to bus request topics. Nothing found records why.
- **Evidence:** docs/SPEC.md:208-216 against :294; README.md:257-258; ARCHITECTURE.md:164-166; docs/async.md:254-256.
- **Fix (recommendation):** For JW to decide: either declare the bus request topics to be the command registry (so hotkeys, menus, palette and MCP bind to them) or record why not. Also decide whether user config belongs in the catalog or in files, and update C-9.1 and C-9.7 to match.
- **Verifier:** The quotes are accurate. DECISIONS was not checked for an existing record.

**ARC-23 · SPEC mixes JW requirements with the original AI recommendations without marking which is which** — attribution · PLAUSIBLE · found by D11
- **Where:** `docs/SPEC.md:89`
- **What:** Hypothesis: much of SPEC reads as an AI answer addressed to JW ("Verdict: Option C. If you'd rather..."). It sets likely AI-chosen specifics (Svelte, linear Rec.2020, a Lightroom-mirroring keymap in C-9.1, the scale and latency targets) beside JW-sourced requirements without tags. A builder therefore cannot apply README's "can you state JW's reason?" test.
- **Evidence:** docs/SPEC.md:42, :54, :62, :89, :100, :106, :144, :210; README.md:53-73.
- **Fix (recommendation):** Tag SPEC requirements as JW, AI-proposed or accepted (with date), at least for the section 2 verdict, the section 3 stack rows and C-9.1. Rewrite section 2 as a record.
- **Verifier:** The text is as quoted. Which items are AI choices is inferred from the voice, not proven.

### LOW

**ARC-24 · API table names helpers that no longer exist or have changed** — inaccurate · CONFIRMED · found by D03
- **Where:** `docs/building-mcp-tools.md:86` (also building-mcp-tools.md:69, 121-122)
- **What:** mcp.rs has no `grade(score)`: letters come from `rubric::Score::new(s).letter()`. tags_for takes `(path, exif, stats)`, not `(exif, stats)`. The relay exit codes leave out 2 (bad usage).
- **Evidence:** mcp.rs:24, 340-347, 563-565, 1847-1849 (old_grade, test only); crates/mcp-proxy/src/main.rs:45-46.
- **Fix (recommendation):** Replace the grade row, fix the tags_for signature and add exit code 2.
- **Verifier:** Confirmed. The finding's evidence path omits `crates/`.

**ARC-25 · Album skill doesn't forbid launching the app when it is down** — missing · CONFIRMED · found by D03
- **Where:** `skills/storylight-photo-album/SKILL.md:26`
- **What:** The skill only says "Ask the user to open it." It lacks the storylight skill's unattended rule: stop and report, and never launch, kill or restart the app. An agent-launched copy sees a different catalog through MSIX AppData redirection.
- **Evidence:** skills/storylight/SKILL.md:118-120; docs/app.md:15-28.
- **Fix (recommendation):** Add: "Nobody to ask? Stop and report; never launch, kill or restart Storylight yourself (see the storylight skill)."
- **Verifier:** Confirmed.

**ARC-26 · Album skill points to a repo path a using Claude cannot see** — broken-reference · CONFIRMED · found by D03
- **Where:** `skills/storylight-photo-album/SKILL.md:129`
- **What:** The skill points to docs/guides/creating-html-photo-albums-hosted-on-github.md "in the Storylight repo". The skill's audience runs in other folders and never sees the repo.
- **Evidence:** docs/old/TODO-2026-08-29.md:318-327 (#157 rationale).
- **Fix (recommendation):** Drop the pointer or mark it "for Storylight developers", and make sure every trap the guide explains is also in the skill's checklist.
- **Verifier:** Confirmed.

**ARC-27 · The vision downscale figure (~1.15 MP / 1568 px) is undated and unattributed** — unsupported-claim · CONFIRMED · found by D03
- **Where:** `docs/slcli.md:153`
- **What:** A model- and client-specific limit is stated as universal fact with no date or source. It drives the sheet sizing advice.
- **Evidence:** docs/slcli.md:153-166; tools.json get_sheet description. The verifier also found it in SPEC.md:238, skills/storylight/SKILL.md:66, tools.json:85/:123, mcp.rs:648 and sheet.rs:51/74.
- **Fix (recommendation):** Add the model or client, the date checked and the source, and keep the figure in one place.
- **Verifier:** Confirmed. It is repeated in about seven places, so this is a single-source problem too.

**ARC-28 · Sharpness and grouping are filed under 'Proven/validated', but the evidence is one shoot with no held-out check** — unsupported-claim · CONFIRMED · found by D11
- **Where:** `ARCHITECTURE.md:183` (also `README.md:230-237`, `README.md:301-303`)
- **What:** The thresholds were fitted to about six hand-labelled frames from one concert, and the eval checks those same frames. That is calibration, not validation.
- **Evidence:** crates/library/src/lib.rs:1287-1296; crates/library/examples/sharpness_eval.rs:8-10; docs/concerns.md:61.
- **Fix (recommendation):** Label both "calibrated on one shoot (n frames), not yet validated on a held-out collection", or move them out of Proven.
- **Verifier:** Downgraded to LOW. "Tuned" is already honest, and README and app.md state the recalibration caveat.

**ARC-29 · README's score table promises a 4.3 A+ ceiling and plus/minus grades the Rust code never produces** — inaccurate · CONFIRMED · found by D11
- **Where:** `README.md:121`
- **What:** Every Rust score is clamped to 0..4.0, and the letter rule prints only A-D and F. Only ui/score.js accepts up to 4.3.
- **Evidence:** crates/metrics/src/lib.rs:69-71; crates/library/src/rubric/mod.rs (Score::MAX = 4.0); crates/grade/src/lib.rs:20-25; ui/score.js:23.
- **Fix (recommendation):** Mark the +/- column as human vocabulary and say the code clamps at 4.0, or ask JW whether 4.3 should be reachable.
- **Verifier:** README already calls 4.3 a vocabulary, but it never says the code prints only A-F.

**ARC-30 · README and ARCHITECTURE say there are four views; an Analysis tab now exists** — stale-status · CONFIRMED · found by D11
- **Where:** `README.md:205` (also `ARCHITECTURE.md:46`; `README.md:425`)
- **What:** Both list Home, Import, Library and Develop, but app.md documents an Analysis tab, and README.md:425 refers to it.
- **Evidence:** docs/app.md:390-396; ui/analysis.js.
- **Fix (recommendation):** Add Analysis and its source anchors to both.
- **Verifier:** Confirmed.

**ARC-31 · SPEC roadmap status lines are stale or overstated** — stale-status · CONFIRMED · found by D11
- **Where:** `docs/SPEC.md:290` (also SPEC.md:5, :289, :302)
- **What:** Phase 2 says schema v12 (the current version is 14) and "colour labels persist" (they exist in the schema only, with no UI). Phase 1 calls the tone curve built, but only the region sliders exist. The header date predates the last edit, and Risk 1 still says the seam was "prototyped".
- **Evidence:** crates/catalog/src/schema.rs:30; docs/app.md:534, :543-545; last edit dde551e (2026-08-23).
- **Fix (recommendation):** Update the lines to v14, "labels in schema, no UI" and "tone-curve region sliders; point/RGB curves not built". Bump or drop the header date.
- **Verifier:** Confirmed.

**ARC-32 · README's quality-scoring bullet says more than sharpness can be 'added later'; blown highlights are already an issue** — stale-status · CONFIRMED · found by D11
- **Where:** `README.md:236` (also `docs/app.md:553`)
- **What:** issues_of already emits "blown" next to "soft". rank_score uses exposure, contrast and colour sub-scores, and face/eye ranking is in progress.
- **Evidence:** crates/library/src/lib.rs:1375-1405; tools.json render_frames description; crates/library/src/rubric/{face,subject,tone,blown}.rs.
- **Fix (recommendation):** List the current issue kinds (soft, blown) and point to best-of-stack.md for the rank signals.
- **Verifier:** Confirmed.

**ARC-33 · README's 'known-unknowns' list carries history narration** — history-narration · CONFIRMED · found by D11
- **Where:** `README.md:276` (also `README.md:239`, `README.md:284`)
- **What:** "Colour is managed now, and it wasn't before. Until 2026-08-15 ..." describes a past bug, not an unknown. The "(was ~950 ms on the CPU)" asides are old-behaviour narration too.
- **Evidence:** README.md:276-282, :239, :284.
- **Fix (recommendation):** Replace the colour bullet with what is actually unknown about colour (e.g. the display side, see ARC-8) and drop the "was ~950 ms" asides.
- **Verifier:** Confirmed. app.md:540 has the same aside.

**ARC-34 · shell.md's command convention leaves out the no-sync-command rule and its enforcing test** — missing · CONFIRMED · found by D12
- **Where:** `docs/architecture/shell.md:78`
- **What:** The convention mentions only spawn_blocking. It does not say that a plain sync command runs on the window thread, or that every command must be async unless sync_commands.rs lists it with a reason, which a test enforces.
- **Evidence:** app/src-tauri/src/sync_commands.rs:1-40; CONTRIBUTING.md:328-330 (section 6b).
- **Fix (recommendation):** Add a line: every command is async unless listed with a reason in sync_commands.rs (test-enforced); see CONTRIBUTING 6b.
- **Verifier:** Downgraded to LOW. The test catches violations.

**ARC-35 · data.md's on-disk table presents the legacy sharpness cache as current and omits the analysis cache** — stale-status · CONFIRMED · found by D12
- **Where:** `docs/architecture/data.md:38`
- **What:** data.md lists the `sharpness\<blake3>.txt` cache as current and has no row for `analysis\<hash>.json`. app.md has that row and calls the sharpness files legacy.
- **Evidence:** crates/library/src/analysis.rs:139; docs/app.md:517.
- **Fix (recommendation):** Replace the row with the analysis cache, note that old sharpness files are still read, and add the history and last_change tables (also missing from app.md's table).
- **Verifier:** Confirmed.

**ARC-36 · app.md gives two different Params uniform sizes and narrates the old one** — history-narration · CONFIRMED · found by D12
- **Where:** `docs/app.md:310`
- **What:** The doc says "eleven vec4s in a 176-byte uniform", then twelve lines later "Params are now fifteen vec4s". pipeline.md:56 correctly says fifteen vec4s, 240 bytes.
- **Evidence:** crates/pipeline/src/shaders/pipeline_common.wgsl:11-53.
- **Fix (recommendation):** Delete the eleven/176 sentence and state the layout once, or link pipeline.md.
- **Verifier:** Confirmed. The cost is minor.

**ARC-37 · History narration in current-behaviour docs** — history-narration · CONFIRMED · found by D12
- **Where:** `docs/app.md:89` (also docs/app.md:279-282; `docs/architecture/pipeline.md:151-153`, `:160-162`; `docs/architecture/library.md:70-72`, `:142-144`)
- **What:** Several passages describe old behaviour ("used to freeze the window", "before this, raw camera RGB...", "Until 2026-08-15...", "replaced the old ScanControl mailbox", "11 data-loss bugs in the first version"). library.md says "re-read the review findings first" but gives no link to them.
- **Evidence:** The lines cited; the project rule that docs describe current behaviour; CONTRIBUTING.md:451-457.
- **Fix (recommendation):** Cut the before/after framing and keep the current rule. For library.md:143-154, link the review findings so the "re-read" instruction can be followed.
- **Verifier:** All six passages confirmed. The missing link is the only part with practical cost.

**ARC-38 · data.md: 'Every table carries created_at and updated_at ... no exceptions' is false since v13** — inaccurate · CONFIRMED · found by D12
- **Where:** `docs/architecture/data.md:102`
- **What:** The v13 `history` table has only created_at (REAL), `last_change` has neither column, and neither table is in STAMPED.
- **Evidence:** crates/catalog/src/schema.rs:620-636 (DDL), :264-285 (STAMPED).
- **Fix (recommendation):** Name history and last_change as deliberate exceptions, or scope the rule.
- **Verifier:** Confirmed. Nothing breaks unless something relies on updated_at for those two tables.

**ARC-39 · 'Every pile edit is the one call update_pile' is not enforced; two registered commands bypass it and undo** — inaccurate · CONFIRMED · found by D12
- **Where:** `docs/architecture/library.md:53`
- **What:** library_new_pile and library_dissolve_pile are still registered. They write piles directly through Catalog::pile_create and pile_dissolve_containing, bypassing update_pile, pile/update and undo. Nothing calls them today.
- **Evidence:** app/src-tauri/src/library_cmds.rs:1366-1408; crates/catalog/src/lib.rs:2151, :2214; main.rs:1740-1741; no ui/*.js callers.
- **Fix (recommendation):** Remove the two dead commands (a code task), or have the doc name them as legacy bypasses.
- **Verifier:** Confirmed. The commands are dead but reachable, with no current user impact.

**ARC-40 · slcli.md: stale 'not built yet' items and spec references** — stale-status · PLAUSIBLE · found by D03
- **Where:** `docs/slcli.md:188` (also slcli.md:195-197, 207-209)
- **What:** Hypothesis: the doc cites "Spec L-5.9", which is now L-5.9a and L-5.9b. It says no face/eye crop pass exists, though the app has get_crop and a face/eye pass. The 08-08 field notes recommend things the app has since built.
- **Evidence:** docs/SPEC.md:147-148; tools.json get_crop; the facerank commits; crates/cli/src/main.rs is 847 lines.
- **Fix (recommendation):** Change the reference to L-5.9b. Optionally note the app's equivalents (piles, get_crop and the face/eye pass) and mark the field-note recommendation as done in the app.
- **Verifier:** Only partly valid. The limitations are already scoped to the CLI, and the field notes are a dated historical record. The spec reference is the real fix.

**ARC-41 · Zoom marked 'untried in the app', but a JW behaviour change on 08-30 implies it was used** — stale-status · PLAUSIBLE · found by D12
- **Where:** `docs/app.md:312` (also app.md:320-321, :346)
- **What:** Hypothesis: commit 1ab9062 changed context-pane clicks because the old behaviour "read as dismissing it", which suggests JW used the zoom. If so, the "untried" tags here and on full resolution, sharpening and noise reduction may be stale.
- **Evidence:** git show 1ab9062.
- **Fix (recommendation):** Confirm with JW, update or drop the tags, and record trial status in REVIEWS-WANTED rather than inline.
- **Verifier:** The commit fits JW having used the zoom but does not prove it. Only JW can confirm.

**ARC-42 · The triggers-not-call-sites decision may have hit its own reversal condition** — reconsider-decision · PLAUSIBLE · found by D12
- **Where:** `docs/architecture/data.md:149`
- **What:** Hypothesis (an AI observation, not a ruling): v14 had to rewrite photos_edited because the trigger fired on every pile write, which is action at a distance, and mutations/ is moving toward a single write path. Both are named as reversal conditions for the 2026-08-09 decision. The doc does not say who decided it.
- **Evidence:** crates/catalog/src/schema.rs:657-662; app/src-tauri/src/mutations/; docs/design/mutations-refactor.md.
- **Fix (recommendation):** Add the decider to the attribution. Note the v14 trigger change in DECISIONS-TO-REVIEW for JW to judge.
- **Verifier:** The evidence is weak. The trigger issue was caught while writing the migration, so it cost nobody a debugging session, and photos_edited stamps edited_at, not the stamps the decision covers. Recording it for JW is fair, but it should not be presented as a condition being hit.

### NIT

**ARC-43 · README claims 'sub-millisecond slider latency'; the measured round trip is 2.4 ms** — inaccurate · CONFIRMED · found by D11
- **Where:** `README.md:201`
- **What:** README.md:225 gives the measured figures as a 0.5 ms core render and a 2.4 ms round trip.
- **Evidence:** README.md:224-225; docs/SPEC.md:288.
- **Fix (recommendation):** Say "single-digit-millisecond slider latency (0.5 ms render, 2.4 ms round trip)".
- **Verifier:** Confirmed. The wording slightly overstates the latency a user feels.
